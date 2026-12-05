#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0

"""Build the Pi 5 kernel ELF, patch its translation tables, and emit a raw binary."""

import argparse
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path


PROJECT = Path(__file__).resolve().parents[1]
TARGET = "aarch64-unknown-none-softfloat"


def run(command: list[str], env: dict[str, str] | None = None) -> None:
    result = subprocess.run(command, cwd=PROJECT, env=env)
    if result.returncode:
        raise RuntimeError(f"command failed ({result.returncode}): {' '.join(command)}")


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--nvme-root", action="store_true", help="Build the experimental writable NVMe root console")
    mode.add_argument("--pcie-probe", action="store_true", help="Build the experimental non-writing PCIe diagnostic")
    mode.add_argument("--model-partition-probe", action="store_true", help="Build the read-only NVMe model partition probe")
    args = parser.parse_args(argv)
    try:
        objcopy = shutil.which("rust-objcopy") or shutil.which("llvm-objcopy")
        if objcopy is None:
            raise RuntimeError("neither rust-objcopy nor llvm-objcopy is available on PATH")

        if args.nvme_root:
            directory, binary_name, features = "pi5-root-build", "rustypi5-pi5-root.bin", "bsp_rpi5,pi5_nvme_root"
        elif args.pcie_probe:
            directory, binary_name, features = "pi5-pcie-probe-build", "rustypi5-pi5-pcie-probe.bin", "bsp_rpi5,pi5_pcie_probe"
        elif args.model_partition_probe:
            directory, binary_name, features = "pi5-model-partition-build", "rustypi5-pi5-model-probe.bin", "bsp_rpi5,pi5_nvme_model_partition_probe"
        else:
            directory, binary_name, features = "pi5-kernel-build", "rustypi5-pi5-kernel.bin", "bsp_rpi5"
        output = PROJECT / "target" / directory
        elf = output / TARGET / "release" / "RustyPi5"
        patched = output / TARGET / "release" / "RustyPi5_ttabled"
        binary = output / binary_name
        linker = PROJECT / "kernel" / "src" / "bsp" / "raspberrypi"

        env = os.environ.copy()
        env["LD_SCRIPT_PATH"] = str(linker)
        env["CARGO_TARGET_DIR"] = str(output)
        env["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join([
            "-C", "target-cpu=cortex-a76",
            "-C", "force-frame-pointers",
            "-C", f"link-arg=--library-path={linker}",
            "-C", "link-arg=--script=kernel.ld",
        ])
        run([
            "cargo", "rustc", "--manifest-path", "kernel/Cargo.toml",
            "--target", TARGET, "--no-default-features", "--features", features,
            "--bin", "RustyPi5", "--release", "--offline", "-Z", "build-std=core,alloc",
        ], env)
        shutil.copyfile(elf, patched)
        run([sys.executable, "-B", "tools/translation_tools/main.py", "rpi5", str(patched)])
        with tempfile.TemporaryDirectory(prefix="kernel-build-", dir=output) as directory:
            temporary = Path(directory) / binary.name
            run([objcopy, "--strip-all", "-O", "binary", str(patched), str(temporary)])
            temporary.replace(binary)
        print(f"Pi 5 kernel ELF: {patched}")
        print(f"Pi 5 kernel binary: {binary}")
        return 0
    except (OSError, RuntimeError) as error:
        print(f"Pi 5 kernel build failed: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
