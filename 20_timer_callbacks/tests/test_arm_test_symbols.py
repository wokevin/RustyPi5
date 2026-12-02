# SPDX-License-Identifier: MIT OR Apache-2.0

"""Check ARM test-symbol patching and failure behavior with a synthetic ELF."""

import importlib.util
from pathlib import Path
import struct
import subprocess
import tempfile
import unittest
from unittest import mock

PATH = Path(__file__).resolve().parents[1] / "tools" / "patch_arm_test_symbols.py"
SPEC = importlib.util.spec_from_file_location("patch_arm_test_symbols", PATH)
patcher = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(patcher)


class Symbol(dict):
    def __init__(self, name, **values):
        super().__init__(values)
        self.name = name


class PatchArmTestSymbolsTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.image = Path(self.temporary.name) / "test.elf"
        self.original = bytes(256)
        self.image.write_bytes(self.original)
        table = mock.Mock()
        table.get_symbol_by_name.return_value = [Symbol("NUM_KERNEL_SYMBOLS", st_size=8, st_shndx=1, st_value=0x1020)]
        table.iter_symbols.return_value = [Symbol("_ZN4test4nameE", st_info={"type": "STT_FUNC"}, st_size=4, st_value=0x2000)]
        section = {"sh_type": "SHT_PROGBITS", "sh_addr": 0x3000, "sh_offset": 128, "sh_size": 64}
        counter = {"sh_addr": 0x1000, "sh_offset": 0, "sh_size": 64}
        elf = mock.Mock(elfclass=64, little_endian=True)
        elf.get_machine_arch.return_value = "AArch64"
        elf.get_section_by_name.side_effect = lambda name: {".symtab": table, ".kernel_symbols": section}[name]
        elf.get_section.return_value = counter
        self.elf = elf

    def run_patch(self, blob):
        def run(command, **kwargs):
            if command[0] == "rustfilt":
                return subprocess.CompletedProcess(command, 0, stdout="test::name\n")
            if command[0] == "rust-objcopy":
                Path(command[-1]).write_bytes(blob)
            return subprocess.CompletedProcess(command, 0)

        with mock.patch.object(patcher, "ELFFile", return_value=self.elf), \
                mock.patch.object(patcher.subprocess, "run", side_effect=run), \
                mock.patch.dict(patcher.os.environ, {"RUSTYPI5_OBJCOPY": "rust-objcopy"}):
            patcher.patch(self.image)

    def test_patches_symbol_blob_and_counter(self):
        self.run_patch(b"symbols")
        result = self.image.read_bytes()
        self.assertEqual(result[128:135], b"symbols")
        self.assertEqual(struct.unpack_from("<Q", result, 32)[0], 1)
        self.assertEqual(result[:32], self.original[:32])

    def test_oversized_blob_never_modifies_image(self):
        with self.assertRaisesRegex(ValueError, "reserved section"):
            self.run_patch(bytes(65))
        self.assertEqual(self.image.read_bytes(), self.original)

    def test_rejects_wrong_architecture_without_modifying_image(self):
        self.elf.get_machine_arch.return_value = "x64"
        with self.assertRaisesRegex(ValueError, "AArch64"):
            self.run_patch(b"symbols")
        self.assertEqual(self.image.read_bytes(), self.original)

    def test_demangler_failure_does_not_modify_image(self):
        with mock.patch.object(patcher, "ELFFile", return_value=self.elf), \
                mock.patch.object(patcher.subprocess, "run", side_effect=subprocess.CalledProcessError(1, "rustfilt")):
            with self.assertRaises(subprocess.CalledProcessError):
                patcher.patch(self.image)
        self.assertEqual(self.image.read_bytes(), self.original)


if __name__ == "__main__":
    unittest.main()
