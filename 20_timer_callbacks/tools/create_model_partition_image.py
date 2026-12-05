#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0

"""Create a new, non-bootable GPT image containing a read-only GGUF model partition."""

import argparse
import os
from pathlib import Path
import stat
import struct
import sys
import uuid

import disk_image

SECTOR = 512
START = 2048
MODEL_TYPE = uuid.UUID("60c8a9b5-d689-4bb5-b97a-356d59682d13").bytes_le


def create_image(model, output):
    """Stream a stable regular GGUF file into an exclusively created .img file.

    This is not a boot image or an installer. A failure after creation may leave
    a partial output; the caller must remove that specific file after inspection.
    """
    output = disk_image.check_image_path(output)
    model = Path(model)
    if model.is_symlink() or str(model).startswith(("\\\\.\\", "\\\\?\\")):
        raise ValueError("Model must be a regular file, not a device or symlink")
    with model.open("rb") as source:
        before = os.fstat(source.fileno())
        if not stat.S_ISREG(before.st_mode) or before.st_size < 24:
            raise ValueError("Model must be a regular GGUF file with a complete header")
        if source.read(8) != b"GGUF\x03\x00\x00\x00":
            raise ValueError("Only little-endian GGUF version 3 is supported")
        source.seek(0)
        size = before.st_size
        payload_sectors = (size + SECTOR - 1) // SECTOR
        last_partition = START + payload_sectors
        total = last_partition + 34
        if total > (1 << 64) - 1:
            raise ValueError("Model image is too large")
        entries = bytearray(16384)
        entries[:128] = disk_image.partition(MODEL_TYPE, START, payload_sectors + 1, "RustyPi5 model")
        disk_id = uuid.uuid4().bytes_le

        def header(current, backup, table):
            data = bytearray(SECTOR)
            struct.pack_into("<8sIIIIQQQQ16sQIII", data, 0, b"EFI PART", 0x10000,
                             92, 0, 0, current, backup, 34, total - 34,
                             disk_id, table, 128, 128, disk_image.crc(entries))
            struct.pack_into("<I", data, 16, disk_image.crc(data[:92]))
            return data

        with output.open("xb") as destination:
            destination.truncate(total * SECTOR)
            mbr = bytearray(SECTOR)
            mbr[450] = 0xee
            struct.pack_into("<II", mbr, 454, 1, min(total - 1, 0xffffffff))
            mbr[510:] = b"\x55\xaa"
            disk_image.write_at(destination, 0, mbr)
            disk_image.write_at(destination, SECTOR, header(1, total - 1, 2))
            disk_image.write_at(destination, 2 * SECTOR, entries)
            disk_image.write_at(destination, (total - 33) * SECTOR, entries)
            disk_image.write_at(destination, (total - 1) * SECTOR, header(total - 1, 1, total - 33))
            partition_header = bytearray(SECTOR)
            partition_header[:8] = b"RPI5MOD1"
            struct.pack_into("<Q", partition_header, 8, size)
            disk_image.write_at(destination, START * SECTOR, partition_header)
            destination.seek((START + 1) * SECTOR)
            remaining = size
            while remaining:
                chunk = source.read(min(1024 * 1024, remaining))
                if not chunk:
                    raise ValueError("Model changed or was truncated during copy")
                if destination.write(chunk) != len(chunk):
                    raise OSError("Short model image write")
                remaining -= len(chunk)
            after = os.fstat(source.fileno())
            if (after.st_size, after.st_mtime_ns) != (before.st_size, before.st_mtime_ns):
                raise ValueError("Model changed during copy; image is incomplete")
            destination.flush()
            os.fsync(destination.fileno())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("model", type=Path)
    parser.add_argument("image", type=Path, help="New regular .img file; never an existing image or physical disk")
    args = parser.parse_args()
    try:
        create_image(args.model, args.image)
    except (OSError, ValueError) as error:
        print(f"Model image creation failed: {error}. If created, the output may be partial.", file=sys.stderr)
        return 1
    print(f"Created non-bootable model image: {args.image}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
