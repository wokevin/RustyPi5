#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0

"""Host checks for Pi 5 installer payload header validation."""

import contextlib
import importlib.util
import io
import struct
import tempfile
import unittest
from pathlib import Path
from unittest import mock


SCRIPT = Path(__file__).resolve()
spec = importlib.util.spec_from_file_location("build_pi5_installer", SCRIPT.parent / "build_pi5_installer.py")
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)


def kernel_header() -> bytes:
    data = bytearray(65536)
    struct.pack_into("<I", data, 0, 0x14000010)
    struct.pack_into("<Q", data, 8, 0x80000)
    struct.pack_into("<Q", data, 16, 65536)
    struct.pack_into("<Q", data, 24, 6)
    struct.pack_into("<I", data, 56, 0x644D5241)
    return bytes(data)


class PayloadValidationTests(unittest.TestCase):
    def test_builder_preserves_spaced_link_path_and_existing_output_on_failure(self):
        with tempfile.TemporaryDirectory(prefix="pi5 installer ") as directory:
            project = Path(directory)
            kernel = project / "kernel.bin"
            kernel.write_bytes(kernel_header())
            dtb = project / "pi5.dtb"
            dtb.write_bytes(b"\xd0\x0d\xfe\xed" + (40).to_bytes(4, "big") + bytes(32))
            output = project / "target" / "installer.bin"
            elf = project / "target" / "aarch64-unknown-none-softfloat" / "release" / "rustypi5-nvme-installer"
            elf.parent.mkdir(parents=True)
            output.write_bytes(b"previous")
            elf.write_bytes(b"elf")

            def run_command(command, env=None):
                if command[0] == "objcopy":
                    Path(command[-1]).write_bytes(b"incomplete")
                    raise RuntimeError("conversion failed")

            with mock.patch.object(module, "project_path", return_value=project), \
                    mock.patch.object(module.shutil, "which", return_value="objcopy"), \
                    mock.patch.object(module, "run", side_effect=run_command) as run, \
                    contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
                self.assertEqual(module.main(["--kernel", str(kernel), "--dtb", str(dtb), "--output", str(output)]), 1)
            env = run.call_args_list[0].args[1]
            self.assertIn(f"link-arg=--library-path={project / 'kernel' / 'src' / 'bsp' / 'raspberrypi'}",
                          env["CARGO_ENCODED_RUSTFLAGS"].split("\x1f"))
            self.assertEqual(env["RUSTYPI5_INSTALL_KERNEL"], str(kernel.resolve()))
            self.assertEqual(env["RUSTYPI5_INSTALL_DTB"], str(dtb.resolve()))
            self.assertEqual(env["CARGO_TARGET_DIR"], str(project / "target"))
            self.assertEqual(output.read_bytes(), b"previous")
            with mock.patch.object(module, "project_path", return_value=project), \
                    contextlib.redirect_stderr(io.StringIO()), contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(module.main(["--kernel", str(kernel), "--dtb", str(dtb), "--output", str(kernel)]), 1)
            self.assertEqual(kernel.read_bytes(), kernel_header())

            def invalid_command(command, env=None):
                if command[0] == "objcopy":
                    Path(command[-1]).write_bytes(b"invalid installer")

            with mock.patch.object(module, "project_path", return_value=project), \
                    mock.patch.object(module.shutil, "which", return_value="objcopy"), \
                    mock.patch.object(module, "run", side_effect=invalid_command), \
                    contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
                self.assertEqual(module.main(["--kernel", str(kernel), "--dtb", str(dtb), "--output", str(output)]), 1)
            self.assertEqual(output.read_bytes(), b"previous")

            def successful_command(command, env=None):
                if command[0] == "objcopy":
                    Path(command[-1]).write_bytes(kernel_header())

            boot_directory = project / "target" / "installer-boot"
            arguments = ["--kernel", str(kernel), "--dtb", str(dtb), "--output", str(output),
                         "--boot-directory", str(boot_directory)]
            with mock.patch.object(module, "project_path", return_value=project), \
                    mock.patch.object(module.shutil, "which", return_value="objcopy"), \
                    mock.patch.object(module, "run", side_effect=successful_command), \
                    contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(module.main(arguments), 0)
            self.assertEqual(output.read_bytes(), kernel_header())
            self.assertEqual((boot_directory / "kernel8.img").read_bytes(), output.read_bytes())
            self.assertEqual((boot_directory / "rpi5.dtb").read_bytes(), dtb.read_bytes())
            self.assertEqual((boot_directory / "config.txt").read_bytes(),
                             b"arm_64bit=1\nos_check=0\nkernel=kernel8.img\n"
                             b"device_tree=rpi5.dtb\nenable_uart=1\n")
            with mock.patch.object(module, "project_path", return_value=project), \
                    mock.patch.object(module, "run") as run, \
                    contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
                self.assertEqual(module.main(arguments), 1)
                run.assert_not_called()
            self.assertEqual((boot_directory / "kernel8.img").read_bytes(), kernel_header())

    def test_accepts_project_pi5_image_header(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "kernel_2712.img"
            path.write_bytes(kernel_header())
            module.validate_kernel(path)

    def test_rejects_bad_kernel_header_fields(self):
        for offset in (0, 4, 8, 16, 24, 32, 40, 48, 56, 60):
            data = bytearray(kernel_header())
            data[offset] ^= 1
            with tempfile.TemporaryDirectory() as directory:
                path = Path(directory) / "bad.img"
                path.write_bytes(data)
                with self.assertRaises(ValueError):
                    module.validate_kernel(path)
        data = bytearray(kernel_header())
        struct.pack_into("<Q", data, 16, 0x40000000)
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "bad.img"
            path.write_bytes(data)
            with self.assertRaises(ValueError):
                module.validate_kernel(path)

    def test_rejects_payloads_exceeding_installer_limits_before_build(self):
        capacity = (131072 - (32 + 2 * 1024) - 2) * 512
        module.validate_boot_capacity(capacity - 512, 512)
        with self.assertRaises(ValueError):
            module.validate_boot_capacity(capacity - 512, 513)
        with tempfile.TemporaryDirectory() as directory:
            project = Path(directory)
            kernel = project / "kernel.bin"
            kernel.write_bytes(kernel_header())
            dtb = project / "pi5.dtb"
            dtb.write_bytes(b"\xd0\x0d\xfe\xed" + (40).to_bytes(4, "big") + bytes(32))
            dtb.write_bytes(dtb.read_bytes() + bytes(2 * 1024 * 1024))
            with self.assertRaises(ValueError):
                module.validate_device_tree(dtb)
            dtb.write_bytes(b"\xd0\x0d\xfe\xed" + (40).to_bytes(4, "big") + bytes(32))
            data = bytearray(kernel_header())
            struct.pack_into("<Q", data, 16, 0x04000000)
            kernel.write_bytes(data)
            with kernel.open("r+b") as output:
                output.truncate((131072 - (32 + 2 * 1024) - 2) * 512)
            with mock.patch.object(module, "project_path", return_value=project), \
                    mock.patch.object(module, "run") as run, \
                    contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
                self.assertEqual(module.main(["--kernel", str(kernel), "--dtb", str(dtb)]), 1)
                run.assert_not_called()

    def test_optional_sha256_pins(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "payload.bin"
            path.write_bytes(b"payload")
            actual = module.sha256(path)
            self.assertEqual(module.verify_digest(path, actual, "kernel"), actual)
            with self.assertRaises(ValueError):
                module.verify_digest(path, "0" * 64, "kernel")
            with self.assertRaises(ValueError):
                module.verify_digest(path, "not-a-digest", "kernel")

    def test_rejects_truncated_and_bad_dtb(self):
        with tempfile.TemporaryDirectory() as directory:
            dtb = Path(directory) / "bad.dtb"
            dtb.write_bytes(b"\xd0\x0d\xfe\xed")
            with self.assertRaises(ValueError):
                module.validate_device_tree(dtb)

            dtb.write_bytes(b"\xd0\x0d\xfe\xed" + b"\x00" * 36)
            data = bytearray(dtb.read_bytes())
            struct.pack_into(">I", data, 4, 40)
            dtb.write_bytes(data)
            module.validate_device_tree(dtb)


if __name__ == "__main__":
    unittest.main()
