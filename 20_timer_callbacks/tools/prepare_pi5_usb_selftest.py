#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0

"""Prepare Raspberry Pi's read-only USB-boot self-test in the project target directory."""

import argparse
import hashlib
from pathlib import Path
import shutil
import sys
import tarfile
import zipfile


PROJECT = Path(__file__).resolve().parents[1]
IMAGE_SHA256 = "e9e0f5189574423af4c852d2e02f7a1c2024a15f950b471dd835fa6564ab9a3a"
FIRMWARE_SHA256 = "77bb80cbd6b11909c32cf8ca7d890a02052c6681e01e3380dbc48997429c3b06"
IMAGE_LIMIT = 256 * 1024 * 1024
FIRMWARE_LIMIT = 8 * 1024 * 1024
CONFIG = b"boot_ramdisk=1\nuart_2ndstage=1\n"


def digest_file(path):
    digest = hashlib.sha256()
    with path.open("rb") as source:
        for chunk in iter(lambda: source.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def prepare(archive, firmware, output):
    archive, firmware, output = Path(archive), Path(firmware), Path(output)
    target = (PROJECT / "target").resolve()
    output = output.resolve()
    try:
        relative = output.relative_to(target)
    except ValueError as error:
        raise ValueError("Output must be a new directory under target") from error
    if not relative.parts or output.exists() or not output.parent.is_dir():
        raise ValueError("Output must be a new directory under an existing target parent")
    if not firmware.is_file() or firmware.stat().st_size > FIRMWARE_LIMIT:
        raise ValueError("Firmware archive is missing or exceeds the size limit")
    if digest_file(firmware) != FIRMWARE_SHA256:
        raise ValueError("USB boot firmware SHA-256 does not match the pinned release")
    with tarfile.open(firmware, "r:") as bundle:
        entry = bundle.getmember("2712/bootcode5.bin")
        if not entry.isfile() or not entry.size:
            raise ValueError("Firmware archive lacks Pi 5 bootcode")
    with zipfile.ZipFile(archive) as bundle:
        entries = [entry for entry in bundle.infolist() if entry.filename == "boot.img"]
        if len(entries) != 1 or entries[0].is_dir() or not 0 < entries[0].file_size <= IMAGE_LIMIT:
            raise ValueError("Self-test archive must contain exactly one bounded boot.img")
        output.mkdir()
        try:
            with bundle.open(entries[0]) as source, (output / "boot.img").open("xb") as destination:
                shutil.copyfileobj(source, destination, length=1024 * 1024)
            if digest_file(output / "boot.img") != IMAGE_SHA256:
                raise ValueError("Self-test boot.img SHA-256 does not match the pinned release")
            shutil.copyfile(firmware, output / "bootfiles.bin")
            if digest_file(output / "bootfiles.bin") != FIRMWARE_SHA256:
                raise ValueError("Copied firmware SHA-256 mismatch")
            (output / "config.txt").write_bytes(CONFIG)
        except (OSError, ValueError, zipfile.BadZipFile) as error:
            raise RuntimeError(f"Preparation failed; directory is incomplete at {output}: {error}") from error
    return output


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--self-test-zip", required=True, help="Official pinned self-test release ZIP")
    parser.add_argument("--bootfiles", required=True, help="Official pinned usbboot firmware/bootfiles.bin")
    parser.add_argument("--output", required=True, help="New directory under the project target directory")
    args = parser.parse_args(argv)
    try:
        output = prepare(args.self_test_zip, args.bootfiles, args.output)
    except (OSError, ValueError, RuntimeError, tarfile.TarError, KeyError, zipfile.BadZipFile) as error:
        print(f"USB self-test preparation failed: {error}", file=sys.stderr)
        return 1
    print(f"Read-only self-test package: {output}")
    print("Run the official rpiboot with -d and this directory; this does not install RustyPi5.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
