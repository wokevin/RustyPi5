"""Exercise guest filesystem operations and recovery on a copied QEMU test image."""

import argparse
import hashlib
from pathlib import Path
import re
import shutil
import struct
import subprocess
import tempfile
import threading
import time
import zlib

PROMPT = b"User A [ring 3]$ "
ROOT_OFFSET = 133120 * 512


def boot(qemu, image, variables, rtc=None):
    """Boot an image and yield a command helper until the guest process exits."""
    firmware = qemu.parent / "share"
    def escape(path):
        return str(path).replace(",", ",,")
    args = [str(qemu), "-machine", "pc", "-accel", "tcg", "-cpu", "max", "-smp", "4",
            "-m", "512", "-display", "none", "-nic", "none", "-serial", "stdio",
            "-monitor", "none", "-no-reboot", "-no-shutdown",
            "-drive", f"if=pflash,format=raw,unit=0,readonly=on,file={escape(firmware / 'edk2-x86_64-code.fd')}",
            "-drive", f"if=pflash,format=raw,unit=1,file={escape(variables)}",
            "-drive", f"if=ide,index=0,format=raw,file={escape(image)}"]
    if rtc is not None:
        args.extend(["-rtc", f"base={rtc},clock=vm"])
    process = subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    output = bytearray()
    def collect():
        while True:
            data = process.stdout.read(1)
            if not data:
                return
            output.extend(data)
    thread = threading.Thread(target=collect, daemon=True)
    thread.start()
    def wait_prompt(start):
        deadline = time.monotonic() + 60
        while time.monotonic() < deadline:
            if PROMPT in output[start:]:
                return bytes(output[start:])
            if process.poll() is not None:
                break
            time.sleep(0.025)
        raise AssertionError(f"Guest did not reach prompt: {bytes(output).decode(errors='replace')}")
    def command(text, *, allow_unknown=False):
        start = len(output)
        for byte in text.encode("ascii") + b"\n":
            process.stdin.write(bytes([byte]))
            process.stdin.flush()
            time.sleep(0.001)
        result = wait_prompt(start)
        if not allow_unknown and b"Unknown command." in result:
            raise AssertionError(f"Guest did not recognize command {text[:80]!r}: {result[-500:]!r}")
        return result
    try:
        wait_prompt(0)
        yield command
    finally:
        process.terminate()
        try:
            process.wait(timeout=10)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait(timeout=10)
        thread.join(timeout=2)


def checksum_boot(image):
    """Hash the image prefix before the RustyPi5 root partition."""
    with image.open("rb") as stream:
        return hashlib.sha256(stream.read(ROOT_OFFSET)).digest()


def inject_committed_entry(image, name, directory):
    """Write a valid committed journal transaction creating a fixture inode."""
    root = ROOT_OFFSET // 512
    with image.open("r+b") as stream:
        def read(sector):
            stream.seek(sector * 512)
            return bytearray(stream.read(512))
        def write(sector, data):
            stream.seek(sector * 512)
            stream.write(data)
        superblock = read(root)
        count = struct.unpack_from("<I", superblock, 24)[0]
        bitmap = read(root + 8)
        bitmap[count // 8] |= 1 << (count % 8)
        inode_sector = root + 24 + count // 4
        inodes = read(inode_sector)
        record = bytearray(128)
        kind, mode = (1, 0o700) if directory else (2, 0o600)
        struct.pack_into("<IIIIII", record, 0, kind, 1000, 1000, mode, 4, len(name))
        record[40:40 + len(name)] = name
        struct.pack_into("<I", record, 124, zlib.crc32(record[:124]))
        inodes[count % 4 * 128:count % 4 * 128 + 128] = record
        struct.pack_into("<I", superblock, 24, count + 1)
        struct.pack_into("<I", superblock, 40, zlib.crc32(superblock[:40]))
        changes = [(root + 8, bitmap), (inode_sector, inodes), (root, superblock)]
        header = bytearray(512)
        header[:8] = b"RPJTEST1"
        struct.pack_into("<I", header, 8, len(changes))
        for index, (sector, data) in enumerate(changes):
            struct.pack_into("<QI", header, 16 + index * 16, sector, zlib.crc32(data))
            write(root + 3 + index, data)
        struct.pack_into("<I", header, 12, zlib.crc32(header))
        write(root + 2, header)
        write(root + 8, bitmap)
        stream.flush()
        import os
        os.fsync(stream.fileno())


def inject_copy_on_write(image, content, committed):
    """Stage a two-block write and optionally persist its committed metadata."""
    root = ROOT_OFFSET // 512
    if not 4096 < len(content) <= 6144:
        raise ValueError("Recovery fixture must span two file blocks")
    with image.open("r+b") as stream:
        def read(sector):
            stream.seek(sector * 512)
            data = bytearray(stream.read(512))
            if len(data) != 512:
                raise AssertionError(f"Short read from sector {sector}")
            return data

        def write(sector, data):
            if len(data) != 512:
                raise AssertionError("Sector writes must be exactly 512 bytes")
            stream.seek(sector * 512)
            stream.write(data)

        superblock = read(root)
        count = struct.unpack_from("<I", superblock, 24)[0]
        total_blocks = struct.unpack_from("<Q", superblock, 16)[0]
        records = []
        inode = None
        for index in range(count):
            sector = root + 24 + index // 4
            inodes = read(sector)
            offset = index % 4 * 128
            record = bytearray(inodes[offset:offset + 128])
            kind = struct.unpack_from("<I", record, 0)[0]
            length = struct.unpack_from("<I", record, 20)[0]
            first, size = struct.unpack_from("<QQ", record, 24)
            records.append((kind, first, size))
            if kind == 2 and record[40:40 + length] == b"example.txt":
                if inode is not None:
                    raise AssertionError("example.txt fixture name is ambiguous")
                inode = index
                inode_sector = sector
                old_inodes = inodes
                old_record = record
        if inode is None:
            raise AssertionError("example.txt not found")
        if any(read(root + 2)):
            raise AssertionError("Journal must be empty before fault injection")
        first = 11
        last = total_blocks
        for index, (kind, block, size) in enumerate(records):
            if kind not in (2, 3) or not size or index == inode:
                continue
            if index < inode:
                first = max(first, block + (size + 4095) // 4096)
            else:
                last = min(last, block)
                break
        bitmaps = {}
        run = []
        for block in range(first, last):
            sector = root + 16 + block // 4096
            if sector not in bitmaps:
                bitmaps[sector] = read(sector)
            bit = block % 4096
            if bitmaps[sector][bit // 8] & (1 << (bit % 8)):
                run.clear()
            else:
                run.append(block)
                if len(run) == 2:
                    break
        if len(run) != 2:
            raise AssertionError("No free ordered two-block extent for recovery fixture")
        original_bitmaps = {root + 16 + block // 4096: bytes(bitmaps[root + 16 + block // 4096]) for block in run}
        for block in run:
            bit = block % 4096
            bitmaps[root + 16 + block // 4096][bit // 8] |= 1 << (bit % 8)
        padded = content.ljust(2 * 4096, b"\0")
        for index in range(16):
            write(root + run[0] * 8 + index, padded[index * 512:(index + 1) * 512])
        inodes = bytearray(old_inodes)
        record = bytearray(old_record)
        struct.pack_into("<QQ", record, 24, run[0], len(content))
        struct.pack_into("<I", record, 124, zlib.crc32(record[:124]))
        offset = inode % 4 * 128
        inodes[offset:offset + 128] = record
        changes = [(inode_sector, inodes)] + [(sector, bitmaps[sector]) for sector in original_bitmaps]
        header = bytearray(512)
        header[:8] = b"RPJTEST1"
        struct.pack_into("<I", header, 8, len(changes))
        for index, (target, payload) in enumerate(changes):
            struct.pack_into("<QI", header, 16 + index * 16, target, zlib.crc32(payload))
            write(root + 3 + index, payload)
        if committed:
            struct.pack_into("<I", header, 12, zlib.crc32(header))
            write(root + 2, header)
            write(inode_sector, inodes)
        stream.flush()
        import os
        os.fsync(stream.fileno())
    return inode_sector, bytes(inodes if committed else old_inodes), {
        sector: bytes(bitmaps[sector]) if committed else original
        for sector, original in original_bitmaps.items()
    }


def verify_copy_on_write(image, expected):
    """Compare recovered inode, allocation bitmap, and cleared journal bytes."""
    inode_sector, inodes, bitmaps = expected
    with image.open("rb") as stream:
        def read(sector):
            stream.seek(sector * 512)
            data = stream.read(512)
            if len(data) != 512:
                raise AssertionError(f"Short read from sector {sector}")
            return data
        if any(read(ROOT_OFFSET // 512 + 2)):
            raise AssertionError("Journal was not cleared after copy-on-write recovery")
        if read(inode_sector) != inodes:
            raise AssertionError("Unexpected inode after copy-on-write recovery")
        for sector, bitmap in bitmaps.items():
            if read(sector) != bitmap:
                raise AssertionError("Unexpected block bitmap after copy-on-write recovery")


def inject_committed_delete(image, name):
    """Create a committed tombstone and bitmap release for the named test file."""
    root = ROOT_OFFSET // 512
    with image.open("r+b") as stream:
        def read(sector):
            stream.seek(sector * 512)
            data = bytearray(stream.read(512))
            if len(data) != 512:
                raise AssertionError(f"Short read from sector {sector}")
            return data

        def write(sector, data):
            stream.seek(sector * 512)
            stream.write(data)

        count = struct.unpack_from("<I", read(root), 24)[0]
        for inode in range(1, count):
            inode_sector = root + 24 + inode // 4
            inodes = read(inode_sector)
            offset = inode % 4 * 128
            record = inodes[offset:offset + 128]
            length = struct.unpack_from("<I", record, 20)[0]
            if record[40:40 + length] == name:
                break
        else:
            raise AssertionError(f"File not found for deletion recovery: {name!r}")
        kind = struct.unpack_from("<I", record, 0)[0]
        first, size = struct.unpack_from("<QQ", record, 24)
        if kind != 2 or size != 6144 or first < 11:
            raise AssertionError("Unexpected deletion recovery fixture inode")
        tombstone = bytearray(128)
        struct.pack_into("<I", tombstone, 124, zlib.crc32(tombstone[:124]))
        inodes[offset:offset + 128] = tombstone
        inode_bitmap = read(root + 8)
        if not inode_bitmap[inode // 8] & (1 << (inode % 8)):
            raise AssertionError("Recovery fixture inode is not allocated")
        inode_bitmap[inode // 8] &= ~(1 << (inode % 8))
        bitmaps = {}
        blocks = range(first, first + (size + 4095) // 4096)
        for block in blocks:
            sector = root + 16 + block // 4096
            if sector not in bitmaps:
                bitmaps[sector] = read(sector)
            bit = block % 4096
            if not bitmaps[sector][bit // 8] & (1 << (bit % 8)):
                raise AssertionError("Recovery fixture block is not allocated")
            bitmaps[sector][bit // 8] &= ~(1 << (bit % 8))
        changes = [(inode_sector, inodes), (root + 8, inode_bitmap), *bitmaps.items()]
        if len(changes) > 4:
            raise AssertionError("Deletion exceeds journal capacity")
        if any(read(root + 2)):
            raise AssertionError("Journal must be empty before fault injection")
        header = bytearray(512)
        header[:8] = b"RPJTEST1"
        struct.pack_into("<I", header, 8, len(changes))
        for index, (sector, data) in enumerate(changes):
            struct.pack_into("<QI", header, 16 + index * 16, sector, zlib.crc32(data))
            write(root + 3 + index, data)
        struct.pack_into("<I", header, 12, zlib.crc32(header))
        write(root + 2, header)
        write(inode_sector, inodes)
        stream.flush()
        import os
        os.fsync(stream.fileno())
    return inode, list(blocks)


def verify_deleted_allocation(image, inode, blocks):
    """Verify replay cleared the journal and released the fixture inode/blocks."""
    root = ROOT_OFFSET // 512
    with image.open("rb") as stream:
        def read(sector):
            stream.seek(sector * 512)
            data = stream.read(512)
            if len(data) != 512:
                raise AssertionError(f"Short read from sector {sector}")
            return data
        if any(read(root + 2)):
            raise AssertionError("Journal was not cleared after deletion replay")
        if read(root + 8)[inode // 8] & (1 << (inode % 8)):
            raise AssertionError("Deletion replay did not free the inode")
        for block in blocks:
            bit = block % 4096
            if read(root + 16 + block // 4096)[bit // 8] & (1 << (bit % 8)):
                raise AssertionError(f"Deletion replay did not free block {block}")


def main():
    """Run guest filesystem commands and simulated crash-recovery scenarios."""
    if not __debug__:
        raise RuntimeError("Run integration tests without Python optimization (-O)")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--qemu", type=Path, required=True)
    parser.add_argument("--image", type=Path, required=True, help="prepared test image; copied, never modified")
    args = parser.parse_args()
    from contextlib import contextmanager
    run = contextmanager(boot)
    with tempfile.TemporaryDirectory(prefix="rustypi5-mkdir-") as temp:
        path = Path(temp)
        image = path / "disk.img"
        variables = path / "vars.fd"
        shutil.copyfile(args.image, image)
        shutil.copyfile(args.qemu.parent / "share" / "edk2-i386-vars.fd", variables)
        original = checksum_boot(image)
        with run(args.qemu, image, variables) as command:
            help_output = command("help")
            help_text = help_output.split(b"Commands:\r\n", 1)[1].split(PROMPT, 1)[0]
            help_lines = help_text.splitlines()
            assert help_lines and all(line.startswith(b"  ") and line[13:15] == b"  "
                                      and line[15:].strip() for line in help_lines), help_text
            entries = {line[2:13].rstrip(): line[15:] for line in help_lines}
            assert len(entries) == len(help_lines), help_text
            assert set(entries) == {b"help", b"ps", b"kill", b"echo", b"clear", b"exit",
                                    b"pwd", b"ls", b"cd", b"cat", b"mkdir", b"mkfile", b"writefile",
                                    b"rm", b"rmdir", b"truncate", b"mv", b"bin", b"restore", b"purge",
                                    b"removedir", b"recycle", b"recycle-dir", b"script", b"run", b"path",
                                    b"date", b"desktop", b"net status", b"udp"}, help_text
            assert b"Unknown command." in command("agent ask hello", allow_unknown=True)
            assert entries[b"pwd"] == b"Print Working Directory: show current directory"
            assert entries[b"removedir"].startswith(b"Permanently delete an empty directory")
            assert entries[b"purge"].startswith(b"Permanently delete a recycled entry")
            assert b"append" not in help_text and b"unlink" not in help_text, help_text
            assert b"demo" not in help_text.lower(), help_text
            assert b"/home/usera" in command("pwd")
            result = command("mkdir folder1")
            assert b"filesystem:" not in result, result
            assert b"folder1/" in command("ls")
            assert b"already exists" in command("mkdir folder1")
            assert b"Path unavailable" in command("mkdir /etc/denied")
            assert b"Shell paths cannot contain spaces" in command("mkdir new folder")
            assert b"filesystem:" not in command("mkdir folder1/nested")
            assert b"nested/" in command("ls folder1")
            assert b"filesystem:" not in command("mkfile folder1/example.txt")
            assert b"filesystem:" not in command("mv folder1/example.txt folder1/nested/example.txt")
            assert b"filesystem:" not in command("mv folder1/nested/example.txt folder1/example.txt")
            assert b"Path unavailable" in command("mv /system folder1/system")
            assert b"example.txt\r\n" in command("ls folder1")
            assert b"filesystem:" not in command("cat folder1/example.txt")
            result = command("writefile folder1/example.txt hello world")
            assert b"filesystem:" not in result, result
            assert b"hello world" in command("cat folder1/example.txt")
            assert b"filesystem:" not in command("append folder1/example.txt again")
            assert command("cat folder1/example.txt").endswith(b"hello worldagain" + PROMPT)
            assert b"filesystem:" not in command("writefile folder1/example.txt " + "x" * 3000)
            assert b"filesystem:" not in command("append folder1/example.txt " + "y" * 3144)
            assert command("cat folder1/example.txt").endswith(b"x" * 3000 + b"y" * 3144 + PROMPT)
            assert b"filesystem:" not in command("writefile folder1/example.txt " + "x" * 6144)
            assert command("cat folder1/example.txt").endswith(b"x" * 6144 + PROMPT)
            assert b"File content exceeds 6 KiB limit" in command("append folder1/example.txt y")
            assert b"File content exceeds 6 KiB limit" in command("writefile folder1/example.txt " + "y" * 6145)
            assert command("cat folder1/example.txt").endswith(b"x" * 6144 + PROMPT)
            assert b"Path unavailable" in command("writefile /README.txt denied")
            assert b"Input too long; command discarded" in command("writefile folder1/example.txt " + "z" * 8192)
            assert command("cat folder1/example.txt").endswith(b"x" * 6144 + PROMPT)
            assert b"Usage:" in command("writefile folder1/example.txt")
            assert b"already exists" in command("mkfile folder1/example.txt")
            assert b"already exists" in command("mkfile welcome.txt")
            assert b"Path unavailable" in command("mkfile /etc/denied")
            assert b"Invalid file name" in command("mkfile folder1/bad/")
            assert b"filesystem:" not in command("mkdir emptydir")
            assert b"filesystem:" not in command("rmdir emptydir")
            assert b"Path unavailable" in command("cat emptydir")
            assert b"filesystem:" not in command("mkfile recycle-test")
            assert b"filesystem:" not in command("writefile recycle-test saved")
            assert b"Path unavailable" in command("recycle /README.txt")
            assert b"filesystem:" not in command("rm recycle-test")
            assert b"Path unavailable" in command("cat recycle-test")
            listing = command("bin")
            match = re.search(rb"(\d+) parent=\d+ recycle-test\r\n", listing)
            assert match, listing
            recycle_id = match.group(1).decode("ascii")
            assert b"filesystem:" not in command("restore " + recycle_id)
            assert command("cat recycle-test").endswith(b"saved" + PROMPT)
            assert b"filesystem:" not in command("recycle recycle-test")
            assert b"filesystem:" not in command("purge " + recycle_id)
            assert b"Path unavailable" in command("restore " + recycle_id)
            assert b"filesystem:" not in command("mkfile truncate-test")
            assert b"filesystem:" not in command("writefile truncate-test " + "t" * 6144)
            assert b"Path unavailable" in command("truncate /README.txt")
            assert b"Usage:" in command("truncate")
            assert b"filesystem:" not in command("truncate truncate-test")
            assert command("cat truncate-test").endswith(PROMPT)
            assert b"filesystem:" not in command("writefile truncate-test reused")
            assert command("cat truncate-test").endswith(b"reused" + PROMPT)
            assert b"filesystem:" not in command("unlink truncate-test")
            assert b"filesystem:" not in command("mkfile multi-delete")
            assert b"filesystem:" not in command("writefile multi-delete " + "d" * 6144)
            assert b"filesystem:" not in command("unlink multi-delete")
            assert b"Path unavailable" in command("cat multi-delete")
            assert b"filesystem:" not in command("mkfile recovery-delete")
            assert b"filesystem:" not in command("writefile recovery-delete " + "r" * 6144)
        inode, blocks = inject_committed_delete(image, b"recovery-delete")
        with run(args.qemu, image, variables) as command:
            assert b"Path unavailable" in command("cat recovery-delete")
            assert b"folder1/" in command("ls")
            assert b"nested/" in command("ls folder1")
            assert b"example.txt\r\n" in command("ls folder1")
            assert command("cat folder1/example.txt").endswith(b"x" * 6144 + PROMPT)
            assert b"already exists" in command("mkdir folder1")
        verify_deleted_allocation(image, inode, blocks)
        staged = inject_copy_on_write(image, b"s" * 6144, committed=False)
        with run(args.qemu, image, variables) as command:
            assert command("cat folder1/example.txt").endswith(b"x" * 6144 + PROMPT)
        verify_copy_on_write(image, staged)
        committed = inject_copy_on_write(image, b"c" * 6144, committed=True)
        with run(args.qemu, image, variables) as command:
            assert command("cat folder1/example.txt").endswith(b"c" * 6144 + PROMPT)
        verify_copy_on_write(image, committed)
        with run(args.qemu, image, variables) as command:
            assert command("cat folder1/example.txt").endswith(b"c" * 6144 + PROMPT)
        verify_copy_on_write(image, committed)
        inject_committed_entry(image, b"recovered", True)
        with run(args.qemu, image, variables) as command:
            assert b"recovered/" in command("ls")
            assert b"folder1/" in command("ls")
        inject_committed_entry(image, b"recovered.txt", False)
        with run(args.qemu, image, variables) as command:
            assert b"recovered.txt\r\n" in command("ls")
            assert b"Directory is not empty" in command("rmdir folder1")
            assert b"Not a regular file" in command("rm folder1")
            assert b"Not a directory" in command("rmdir folder1/example.txt")
            assert b"filesystem:" not in command("rm folder1/example.txt")
            assert b"Path unavailable" in command("cat folder1/example.txt")
            assert b"filesystem:" not in command("cat recovered.txt")
        with run(args.qemu, image, variables) as command:
            assert b"example.txt\r\n" not in command("ls folder1")
            assert b"Path unavailable" in command("cat folder1/example.txt")
        assert checksum_boot(image) == original, "Boot area changed"
    print("PASS: guest filesystem operations, copy-on-write crash states, deletion replay, persistence, and boot-area preservation")


if __name__ == "__main__":
    main()
