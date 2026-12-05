#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0

"""Tests for the read-only Pi 5 USB self-test package builder."""

import hashlib
import importlib.util
import io
from pathlib import Path
import tarfile
import tempfile
import unittest
from unittest import mock
import zipfile


SCRIPT = Path(__file__).resolve().parent / "prepare_pi5_usb_selftest.py"
SPEC = importlib.util.spec_from_file_location("prepare_pi5_usb_selftest", SCRIPT)
module = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(module)


class Pi5UsbSelftestTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.project = Path(self.temp.name)
        self.target = self.project / "target"
        self.target.mkdir()
        self.archive = self.project / "selftest.zip"
        self.firmware = self.project / "bootfiles.bin"
        self.output = self.target / "usb-selftest"
        with zipfile.ZipFile(self.archive, "w") as archive:
            archive.writestr("boot.img", b"verified self-test image")
        with tarfile.open(self.firmware, "w") as archive:
            info = tarfile.TarInfo("2712/bootcode5.bin")
            info.size = 8
            archive.addfile(info, io.BytesIO(b"firmware"))
        patches = [
            mock.patch.object(module, "PROJECT", self.project),
            mock.patch.object(module, "IMAGE_SHA256", hashlib.sha256(b"verified self-test image").hexdigest()),
            mock.patch.object(module, "FIRMWARE_SHA256", module.digest_file(self.firmware)),
        ]
        for patch in patches:
            patch.start()
            self.addCleanup(patch.stop)

    def test_prepares_isolated_read_only_self_test_files(self):
        self.assertEqual(module.prepare(self.archive, self.firmware, self.output), self.output.resolve())
        self.assertEqual({p.name for p in self.output.iterdir()}, {"boot.img", "bootfiles.bin", "config.txt"})
        self.assertEqual((self.output / "boot.img").read_bytes(), b"verified self-test image")
        self.assertEqual((self.output / "bootfiles.bin").read_bytes(), self.firmware.read_bytes())
        self.assertEqual((self.output / "config.txt").read_bytes(), module.CONFIG)

    def test_rejects_existing_output_and_path_outside_target(self):
        self.output.mkdir()
        for output in (self.output, self.project / "outside", self.target):
            with self.subTest(output=output), self.assertRaises(ValueError):
                module.prepare(self.archive, self.firmware, output)

    def test_rejects_bad_firmware_before_output_creation(self):
        self.firmware.write_bytes(b"not verified")
        with self.assertRaisesRegex(ValueError, "firmware SHA-256"):
            module.prepare(self.archive, self.firmware, self.output)
        self.assertFalse(self.output.exists())

    def test_rejects_wrong_image_and_reports_incomplete_directory(self):
        with zipfile.ZipFile(self.archive, "w") as archive:
            archive.writestr("boot.img", b"wrong")
        with self.assertRaisesRegex(RuntimeError, "incomplete.*SHA-256"):
            module.prepare(self.archive, self.firmware, self.output)
        self.assertFalse((self.output / "bootfiles.bin").exists())
        self.assertFalse((self.output / "config.txt").exists())

    def test_rejects_missing_or_oversized_image(self):
        for name, image in (("other.img", b"x"), ("boot.img", b"1234")):
            with self.subTest(name=name):
                with zipfile.ZipFile(self.archive, "w") as archive:
                    archive.writestr(name, image)
                with mock.patch.object(module, "IMAGE_LIMIT", 3):
                    with self.assertRaises(ValueError):
                        module.prepare(self.archive, self.firmware, self.output)
                self.assertFalse(self.output.exists())

    def test_refuses_firmware_without_pi5_bootcode(self):
        with tarfile.open(self.firmware, "w") as archive:
            info = tarfile.TarInfo("other")
            info.size = 1
            archive.addfile(info, io.BytesIO(b"x"))
        with mock.patch.object(module, "FIRMWARE_SHA256", module.digest_file(self.firmware)):
            with self.assertRaises(KeyError):
                module.prepare(self.archive, self.firmware, self.output)
        self.assertFalse(self.output.exists())


if __name__ == "__main__":
    unittest.main()
