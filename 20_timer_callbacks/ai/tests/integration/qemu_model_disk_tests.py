#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0

"""Exercise the opt-in model disk with a disposable QEMU boot disk."""

import argparse
import hashlib
from pathlib import Path
import shutil
import subprocess
import tempfile
import threading
import time


def digest(path):
    value = hashlib.sha256()
    with path.open("rb") as source:
        for chunk in iter(lambda: source.read(1024 * 1024), b""):
            value.update(chunk)
    return value.digest()


def boot(qemu, disk, variables, model, expected, reject_prompt=False):
    def escape(path):
        return str(path).replace(",", ",,")
    firmware = qemu.parent / "share"
    args = [str(qemu), "-machine", "pc", "-accel", "tcg", "-cpu", "max", "-smp", "4",
            "-m", "1536", "-display", "none", "-nic", "none", "-serial", "stdio",
            "-monitor", "none", "-no-reboot", "-no-shutdown",
            "-drive", f"if=pflash,format=raw,unit=0,readonly=on,file={escape(firmware / 'edk2-x86_64-code.fd')}",
            "-drive", f"if=pflash,format=raw,unit=1,file={escape(variables)}",
            "-drive", f"if=ide,index=0,format=raw,file={escape(disk)}"]
    if model is not None:
        args.extend(["-drive", f"if=ide,index=2,format=raw,snapshot=on,file={escape(model)}"])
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
    try:
        deadline = time.monotonic() + 120
        while time.monotonic() < deadline:
            if expected in output:
                if reject_prompt and b"User A [ring 3]$ " in output:
                    raise AssertionError("Guest reached shell after model failure")
                return bytes(output)
            if process.poll() is not None:
                break
            time.sleep(0.05)
        raise AssertionError(f"Guest did not report {expected!r}: {bytes(output).decode(errors='replace')}")
    finally:
        process.terminate()
        try:
            process.wait(timeout=10)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait(timeout=10)
        thread.join(timeout=2)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--qemu", type=Path, required=True)
    parser.add_argument("--boot-image", type=Path, required=True)
    parser.add_argument("--model-image", type=Path, required=True)
    args = parser.parse_args()
    before = digest(args.model_image)
    with tempfile.TemporaryDirectory(prefix="rustypi5-model-disk-") as temporary:
        folder = Path(temporary)
        disk = folder / "disk.img"
        variables = folder / "vars.fd"
        shutil.copyfile(args.boot_image, disk)
        shutil.copyfile(args.qemu.parent / "share" / "edk2-i386-vars.fd", variables)
        output = boot(args.qemu, disk, variables, args.model_image, b"User A [ring 3]$ ")
        if b"QEMU model disk:" not in output or b"no inference performed" not in output:
            raise AssertionError(f"Missing model inspection: {output.decode(errors='replace')}")
        if b"tensors=201" not in output or b"bytes=637699456" not in output:
            raise AssertionError("Model metadata does not match the real TinyLlama image")
        output = boot(args.qemu, disk, variables, None, b"Cannot reserve kernel CPU:", reject_prompt=True)
        if b"QEMU model disk" not in output:
            raise AssertionError("Missing model device error")
        invalid = folder / "invalid.img"
        invalid.write_bytes(bytes(1024 * 1024))
        boot(args.qemu, disk, variables, invalid, b"Cannot reserve kernel CPU:", reject_prompt=True)
    if digest(args.model_image) != before:
        raise AssertionError("Read-only model image changed")
    print("PASS: real model inspected; absent and invalid disks rejected; model unchanged")


if __name__ == "__main__":
    main()
