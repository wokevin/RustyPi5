# SPDX-License-Identifier: MIT OR Apache-2.0

"""Exercise safe creation and GPT layout of standalone model images."""

import hashlib
from pathlib import Path
import struct
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tools"))
import create_model_partition_image as image
import disk_image


class ModelPartitionImageTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.model = self.root / "input.gguf"
        self.output = self.root / "model.img"
        self.payload = b"GGUF\x03\x00\x00\x00" + bytes(16) + bytes(range(256)) * 300
        self.model.write_bytes(self.payload)

    def test_created_image_contains_gpt_header_exact_length_and_model(self):
        image.create_image(self.model, self.output)
        with self.output.open("rb") as stream:
            stream.seek(512)
            primary = bytearray(stream.read(512))
            stored_crc = struct.unpack_from("<I", primary, 16)[0]
            struct.pack_into("<I", primary, 16, 0)
            self.assertEqual(stored_crc, disk_image.crc(primary[:92]))
            stream.seek(1024)
            table = stream.read(16384)
            self.assertEqual(disk_image.crc(table), struct.unpack_from("<I", primary, 88)[0])
            self.assertEqual(table[:16], image.MODEL_TYPE)
            first, last = struct.unpack_from("<QQ", table, 32)
            self.assertEqual(first, image.START)
            self.assertEqual(last - first, (len(self.payload) + 511) // 512)
            stream.seek(first * 512)
            header = stream.read(512)
            self.assertEqual(header[:8], b"RPI5MOD1")
            self.assertEqual(struct.unpack_from("<Q", header, 8)[0], len(self.payload))
            self.assertEqual(header[16:], bytes(496))
            self.assertEqual(hashlib.sha256(stream.read(len(self.payload))).digest(),
                             hashlib.sha256(self.payload).digest())
            stream.seek((self.output.stat().st_size // 512 - 33) * 512)
            self.assertEqual(stream.read(16384), table)

    def test_existing_destination_is_unchanged(self):
        self.output.write_bytes(b"existing")
        with self.assertRaises(FileExistsError):
            image.create_image(self.model, self.output)
        self.assertEqual(self.output.read_bytes(), b"existing")

    def test_invalid_source_or_output_is_rejected_before_creation(self):
        self.model.write_bytes(b"invalid" * 10)
        with self.assertRaises(ValueError):
            image.create_image(self.model, self.output)
        self.assertFalse(self.output.exists())
        self.model.write_bytes(self.payload)
        with self.assertRaises(ValueError):
            image.create_image(self.model, self.root / "NUL.img")


if __name__ == "__main__":
    unittest.main()
