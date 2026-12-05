#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0

"""Host checks for the Pi 5 kernel build command."""

import contextlib
import importlib.util
import io
import tempfile
import unittest
from pathlib import Path
from unittest import mock


SCRIPT = Path(__file__).resolve().parent / "build_pi5_kernel.py"
spec = importlib.util.spec_from_file_location("build_pi5_kernel", SCRIPT)
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)


class Pi5KernelBuildTests(unittest.TestCase):
    def test_build_uses_pi5_target_and_preserves_spaces_in_linker_path(self):
        with tempfile.TemporaryDirectory(prefix="pi5 build ") as directory:
            project = Path(directory)
            elf = project / "target" / "pi5-kernel-build" / module.TARGET / "release" / "RustyPi5"
            elf.parent.mkdir(parents=True)
            elf.write_bytes(b"kernel elf")

            def run_command(command, env=None):
                if command[0] == "objcopy":
                    Path(command[-1]).write_bytes(b"kernel binary")

            with mock.patch.object(module, "PROJECT", project), \
                    mock.patch.object(module.shutil, "which", return_value="objcopy"), \
                    mock.patch.object(module, "run", side_effect=run_command) as run, \
                    contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(module.main([]), 0)

            self.assertEqual((project / "target" / "pi5-kernel-build" / "rustypi5-pi5-kernel.bin").read_bytes(), b"kernel binary")
            self.assertEqual(run.call_count, 3)
            cargo = run.call_args_list[0].args[0]
            self.assertIn("--no-default-features", cargo)
            self.assertEqual(cargo[cargo.index("--features") + 1], "bsp_rpi5")
            self.assertEqual(cargo[cargo.index("--target") + 1], module.TARGET)
            env = run.call_args_list[0].args[1]
            flags = env["CARGO_ENCODED_RUSTFLAGS"].split("\x1f")
            self.assertIn(f"link-arg=--library-path={project / 'kernel' / 'src' / 'bsp' / 'raspberrypi'}", flags)
            self.assertEqual(run.call_args_list[1].args[0][3], "rpi5")
            self.assertEqual(run.call_args_list[2].args[0][0], "objcopy")

    def test_root_build_uses_separate_output_and_enables_root_feature(self):
        with tempfile.TemporaryDirectory(prefix="pi5 root ") as directory:
            project = Path(directory)
            output = project / "target" / "pi5-root-build"
            elf = output / module.TARGET / "release" / "RustyPi5"
            elf.parent.mkdir(parents=True)
            elf.write_bytes(b"kernel elf")

            def run_command(command, env=None):
                if command[0] == "objcopy":
                    Path(command[-1]).write_bytes(b"root kernel")

            with mock.patch.object(module, "PROJECT", project), \
                    mock.patch.object(module.shutil, "which", return_value="objcopy"), \
                    mock.patch.object(module, "run", side_effect=run_command) as run, \
                    contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(module.main(["--nvme-root"]), 0)
            cargo = run.call_args_list[0].args[0]
            self.assertEqual(cargo[cargo.index("--features") + 1], "bsp_rpi5,pi5_nvme_root")
            self.assertEqual((output / "rustypi5-pi5-root.bin").read_bytes(), b"root kernel")

    def test_pcie_probe_has_separate_output_and_no_nvme_io_features(self):
        with tempfile.TemporaryDirectory(prefix="pi5 pcie ") as directory:
            project = Path(directory)
            output = project / "target" / "pi5-pcie-probe-build"
            elf = output / module.TARGET / "release" / "RustyPi5"
            elf.parent.mkdir(parents=True)
            elf.write_bytes(b"kernel elf")

            def run_command(command, env=None):
                if command[0] == "objcopy":
                    Path(command[-1]).write_bytes(b"pcie probe kernel")

            with mock.patch.object(module, "PROJECT", project), \
                    mock.patch.object(module.shutil, "which", return_value="objcopy"), \
                    mock.patch.object(module, "run", side_effect=run_command) as run, \
                    contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(module.main(["--pcie-probe"]), 0)
            cargo = run.call_args_list[0].args[0]
            self.assertIn("--no-default-features", cargo)
            self.assertEqual(cargo[cargo.index("--features") + 1], "bsp_rpi5,pi5_pcie_probe")
            self.assertEqual((output / "rustypi5-pi5-pcie-probe.bin").read_bytes(), b"pcie probe kernel")

    def test_model_partition_probe_has_separate_output_and_feature(self):
        with tempfile.TemporaryDirectory(prefix="pi5 model ") as directory:
            project = Path(directory)
            output = project / "target" / "pi5-model-partition-build"
            elf = output / module.TARGET / "release" / "RustyPi5"
            elf.parent.mkdir(parents=True)
            elf.write_bytes(b"kernel elf")

            def run_command(command, env=None):
                if command[0] == "objcopy":
                    Path(command[-1]).write_bytes(b"model probe kernel")

            with mock.patch.object(module, "PROJECT", project), \
                    mock.patch.object(module.shutil, "which", return_value="objcopy"), \
                    mock.patch.object(module, "run", side_effect=run_command) as run, \
                    contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(module.main(["--model-partition-probe"]), 0)
            cargo = run.call_args_list[0].args[0]
            self.assertEqual(cargo[cargo.index("--features") + 1], "bsp_rpi5,pi5_nvme_model_partition_probe")
            self.assertEqual((output / "rustypi5-pi5-model-probe.bin").read_bytes(), b"model probe kernel")

    def test_missing_objcopy_fails_before_build(self):
        with mock.patch.object(module.shutil, "which", return_value=None), \
                mock.patch.object(module, "run") as run, \
                contextlib.redirect_stderr(io.StringIO()) as errors:
            self.assertEqual(module.main([]), 1)
        run.assert_not_called()
        self.assertIn("neither rust-objcopy nor llvm-objcopy", errors.getvalue())

    def test_cargo_failure_stops_before_patching(self):
        with mock.patch.object(module.shutil, "which", return_value="objcopy"), \
                mock.patch.object(module, "run", side_effect=RuntimeError("cargo failed")) as run, \
                contextlib.redirect_stderr(io.StringIO()) as errors:
            self.assertEqual(module.main([]), 1)
        self.assertEqual(run.call_count, 1)
        self.assertIn("cargo failed", errors.getvalue())

    def test_failed_conversion_keeps_previous_binary(self):
        with tempfile.TemporaryDirectory() as directory:
            project = Path(directory)
            output = project / "target" / "pi5-kernel-build"
            elf = output / module.TARGET / "release" / "RustyPi5"
            elf.parent.mkdir(parents=True)
            elf.write_bytes(b"kernel elf")
            binary = output / "rustypi5-pi5-kernel.bin"
            binary.write_bytes(b"previous binary")

            def run_command(command, env=None):
                if command[0] == "objcopy":
                    Path(command[-1]).write_bytes(b"incomplete")
                    raise RuntimeError("conversion failed")

            with mock.patch.object(module, "PROJECT", project), \
                    mock.patch.object(module.shutil, "which", return_value="objcopy"), \
                    mock.patch.object(module, "run", side_effect=run_command), \
                    contextlib.redirect_stderr(io.StringIO()) as errors:
                self.assertEqual(module.main([]), 1)
            self.assertEqual(binary.read_bytes(), b"previous binary")
            self.assertIn("conversion failed", errors.getvalue())


if __name__ == "__main__":
    unittest.main()
