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
    parser.add_argument("--nvme-root", action="store_true", help="Build the experimental writable NVMe root console")
    args = parser.parse_args(argv)
    try:
        objcopy = shutil.which("rust-objcopy") or shutil.which("llvm-objcopy")
        if objcopy is None:
            raise RuntimeError("neither rust-objcopy nor llvm-objcopy is available on PATH")

        output = PROJECT / "target" / ("pi5-root-build" if args.nvme_root else "pi5-kernel-build")
        elf = output / TARGET / "release" / "RustyPi5"
        patched = output / TARGET / "release" / "RustyPi5_ttabled"
        binary = output / ("rustypi5-pi5-root.bin" if args.nvme_root else "rustypi5-pi5-kernel.bin")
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
        features = "bsp_rpi5,pi5_nvme_root" if args.nvme_root else "bsp_rpi5"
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
