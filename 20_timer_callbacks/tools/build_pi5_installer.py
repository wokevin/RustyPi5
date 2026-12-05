#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0

"""Build the experimental standalone Pi 5 NVMe installer binary."""

import argparse
import hashlib
import os
import shutil
import struct
import subprocess
import sys
import tempfile
from pathlib import Path


def project_path() -> Path:
    return Path(__file__).resolve().parents[1]


def existing_file(value: str, label: str) -> Path:
    path = Path(value).resolve()
    if not path.is_file():
        raise ValueError(f"{label} does not exist: {path}")
    return path


def validate_kernel(path: Path) -> None:
    data = path.read_bytes()
    if len(data) < 64:
        raise ValueError("kernel payload is shorter than an AArch64 Linux Image header")
    branch, reserved_word = struct.unpack_from("<II", data, 0)
    text_address, image_size, flags = struct.unpack_from("<QQQ", data, 8)
    reserved = struct.unpack_from("<QQQ", data, 32)
    magic, reserved_tail = struct.unpack_from("<II", data, 56)
    if branch != 0x14000010:
        raise ValueError("kernel payload has an invalid AArch64 Image branch instruction")
    if text_address != 0x80000:
        raise ValueError("kernel payload is not linked at physical address 0x80000")
    if image_size < len(data) or image_size & 0xffff or image_size > 0x40000000 - 0x80000:
        raise ValueError("kernel payload has an invalid or truncated Image size")
    if flags != 6:
        raise ValueError("kernel payload flags are not the project's 64 KiB-page setting")
    if magic != 0x644D5241:
        raise ValueError("kernel payload does not contain the ARM64 Image magic")
    if reserved_word or any(reserved) or reserved_tail:
        raise ValueError("kernel payload has nonzero reserved Image header fields")


def validate_device_tree(path: Path) -> None:
    data = path.read_bytes()
    if len(data) > 2 * 1024 * 1024:
        raise ValueError("device-tree payload exceeds the installer's 2 MiB limit")
    if len(data) < 40:
        raise ValueError("device-tree payload is shorter than an FDT header")
    if struct.unpack_from(">I", data, 0)[0] != 0xd00dfeed:
        raise ValueError("device-tree payload does not contain FDT magic")
    total_size = struct.unpack_from(">I", data, 4)[0]
    if total_size < 40 or total_size > len(data):
        raise ValueError("device-tree payload has an invalid or truncated FDT size")


def validate_boot_capacity(kernel_size: int, dtb_size: int) -> None:
    kernel_clusters = (kernel_size + 511) // 512
    dtb_clusters = (dtb_size + 511) // 512
    if kernel_clusters + dtb_clusters > 131072 - (32 + 2 * 1024) - 2:
        raise ValueError("kernel and device-tree payloads exceed installer boot partition capacity")


def sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as source:
        for chunk in iter(lambda: source.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def verify_digest(path: Path, expected: str | None, label: str) -> str:
    actual = sha256(path)
    if expected is not None:
        normalized = expected.lower()
        if len(normalized) != 64 or any(c not in "0123456789abcdef" for c in normalized):
            raise ValueError(f"invalid {label} SHA-256 value")
        if actual != normalized:
            raise ValueError(f"{label} SHA-256 mismatch: expected {normalized}, got {actual}")
    return actual


def run(command: list[str], env: dict[str, str] | None = None) -> None:
    result = subprocess.run(command, cwd=project_path(), env=env)
    if result.returncode != 0:
        raise RuntimeError(f"command failed ({result.returncode}): {' '.join(command)}")


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--kernel", required=True, help="Existing prepatched Pi 5 kernel binary")
    parser.add_argument("--dtb", required=True, help="Existing Pi 5 Model B device tree")
    parser.add_argument("--kernel-sha256", help="Optional exact SHA-256 for the kernel payload")
    parser.add_argument("--dtb-sha256", help="Optional exact SHA-256 for the DTB payload")
    parser.add_argument("--output", help="Output .bin under target (default: target/rustypi5-nvme-installer.img)")
    parser.add_argument("--boot-directory", help="Create a new directory under target with installer boot files")
    args = parser.parse_args(argv)

    try:
        project = project_path()
        kernel = existing_file(args.kernel, "kernel")
        dtb = existing_file(args.dtb, "device tree")
        validate_kernel(kernel)
        validate_device_tree(dtb)
        validate_boot_capacity(kernel.stat().st_size, dtb.stat().st_size)
        kernel_digest = verify_digest(kernel, args.kernel_sha256, "kernel")
        dtb_digest = verify_digest(dtb, args.dtb_sha256, "DTB")

        print(f"Kernel SHA-256: {kernel_digest}")
        print(f"DTB SHA-256: {dtb_digest}")

        target = project / "target" / "aarch64-unknown-none-softfloat" / "release"
        elf_raw = target / "rustypi5-nvme-installer"
        elf_patched = target / "rustypi5-nvme-installer_ttabled"
        binary = Path(args.output).resolve() if args.output else (project / "target" / "rustypi5-nvme-installer.img").resolve()
        if args.output:
            try:
                binary.relative_to((project / "target").resolve())
            except ValueError:
                raise ValueError("installer output must be under the project target directory")
            if binary.suffix.lower() != ".bin":
                raise ValueError("installer output must use the .bin extension")
        if binary == kernel or binary == dtb:
            raise ValueError("installer output must not overwrite an input payload")
        boot_directory = None
        if args.boot_directory:
            boot_directory = Path(args.boot_directory).resolve()
            try:
                relative = boot_directory.relative_to((project / "target").resolve())
            except ValueError:
                raise ValueError("boot directory must be under the project target directory")
            if not relative.parts or boot_directory.exists():
                raise ValueError("boot directory must be a new directory under target")
            if boot_directory == binary:
                raise ValueError("boot directory and installer output must be different paths")
            if not boot_directory.parent.is_dir():
                raise ValueError("boot directory parent must already exist")
        objcopy = shutil.which("rust-objcopy") or shutil.which("llvm-objcopy")
        if objcopy is None:
            raise RuntimeError("neither rust-objcopy nor llvm-objcopy is available on PATH")

        env = os.environ.copy()
        env["RUSTYPI5_INSTALL_KERNEL"] = str(kernel)
        env["RUSTYPI5_INSTALL_DTB"] = str(dtb)
        env["CARGO_TARGET_DIR"] = str(project / "target")
        link_path = project / "kernel" / "src" / "bsp" / "raspberrypi"
        env["LD_SCRIPT_PATH"] = str(link_path)
        env["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join([
            "-C", "target-cpu=cortex-a76",
            "-C", "force-frame-pointers",
            "-C", f"link-arg=--library-path={link_path}",
            "-C", "link-arg=--script=kernel.ld",
        ])

        run([
            "cargo", "rustc", "--manifest-path", "installer/Cargo.toml",
            "--target=aarch64-unknown-none-softfloat", "--features", "pi5-nvme",
            "--bin", "rustypi5-nvme-installer", "--release", "--offline",
        ], env)

        shutil.copyfile(elf_raw, elf_patched)
        run([
            sys.executable, "-B", "tools/translation_tools/main.py",
            "rpi5", str(elf_patched),
        ])
        verify_digest(kernel, kernel_digest, "kernel")
        verify_digest(dtb, dtb_digest, "DTB")

        with tempfile.TemporaryDirectory(prefix="installer-build-", dir=binary.parent) as directory:
            temporary = Path(directory) / binary.name
            run([objcopy, "--strip-all", "-O", "binary", str(elf_patched), str(temporary)], env)
            validate_kernel(temporary)
            temporary.replace(binary)

        if boot_directory is not None:
            boot_directory.mkdir()
            try:
                shutil.copyfile(binary, boot_directory / "kernel8.img")
                shutil.copyfile(dtb, boot_directory / "rpi5.dtb")
                verify_digest(boot_directory / "rpi5.dtb", dtb_digest, "boot DTB")
                (boot_directory / "config.txt").write_bytes(
                    b"arm_64bit=1\nos_check=0\nkernel=kernel8.img\n"
                    b"device_tree=rpi5.dtb\nenable_uart=1\n"
                )
            except (OSError, ValueError) as error:
                raise RuntimeError(f"boot directory is incomplete at {boot_directory}: {error}") from error
            print(f"Installer boot files: {boot_directory}")
        print(f"Installer ELF: {elf_patched}")
        print(f"Installer binary: {binary}")
        return 0
    except (ValueError, RuntimeError, OSError) as error:
        print(f"Installer build stopped: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
