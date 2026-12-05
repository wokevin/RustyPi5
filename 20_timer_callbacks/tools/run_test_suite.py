#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0

"""Run portable RustyPi5 host test suites on Windows or Linux."""

import argparse
import os
from pathlib import Path
import subprocess
import sys
import tempfile

PROJECT = Path(__file__).resolve().parents[1]
ROOT = PROJECT.parent


def run(command, *, cwd=PROJECT, env=None):
    print("\n+", subprocess.list2cmdline([str(part) for part in command]), flush=True)
    subprocess.run([str(part) for part in command], cwd=cwd, env=env, check=True)


def cargo_tests(*packages):
    command = ["cargo", "test", "--locked"]
    for package in packages:
        command.extend(["-p", package])
    run(command)


def rust_tests(source, directory, env=None, cfg=(), extra_args=()):
    binary = directory / (source.stem + (".exe" if os.name == "nt" else ""))
    command = ["rustc", "--edition=2021", "--test"]
    for value in cfg:
        command.extend(["--cfg", value])
    run([*command, *extra_args, source, "-o", binary])
    run([binary], env=env)


def unit(directory):
    cargo_tests("model-format", "model-compute")
    for source in [
        "block_allocator_tests.rs", "calendar_tests.rs", "device_tree_tests.rs",
        "interrupt_tests.rs", "network_tests.rs", "nvme_controller_identity_tests.rs",
        "nvme_namespace_tests.rs", "script_tests.rs", "topology_tests.rs",
        "user_range_tests.rs", "write_journal_tests.rs",
    ]:
        rust_tests(PROJECT / "tests" / source, directory)
    rust_tests(PROJECT / "tests" / "framebuffer_descender_tests.rs", directory, cfg=('feature="qemu"',))
    rust_tests(PROJECT / "ai" / "tests" / "agent_request_tests.rs", directory)
    for path, pattern in [(ROOT / "common" / "tests", "test_*.py"),
                          (ROOT / "tests", "test_devtool_tools.py"),
                          (PROJECT / "tests", "test_*.py"),
                          (PROJECT / "tools", "test_build_pi5_*.py"),
                          (PROJECT / "tools", "test_prepare_pi5_usb_selftest.py")]:
        run([sys.executable, "-B", "-m", "unittest", "discover", "-s", path, "-p", pattern, "-v"], cwd=ROOT)


def integration(directory):
    cargo_tests("rustypi5-installer")
    run(["cargo", "build", "--locked", "-p", "model-format", "-p", "model-compute"])
    model_env = os.environ.copy()
    model_env["RUSTYPI5_TEST_PYTHON"] = sys.executable
    dependencies = PROJECT / "target" / "debug"
    rust_tests(PROJECT / "tests" / "integration" / "model_partition_tests.rs", directory,
               env=model_env, cfg=('feature="pi5_nvme_model_partition_probe"',),
               extra_args=("-L", f"dependency={dependencies / 'deps'}",
                           "--extern", f"model_compute={dependencies / 'libmodel_compute.rlib'}",
                           "--extern", f"model_format={dependencies / 'libmodel_format.rlib'}"))
    sys.path.insert(0, str(PROJECT / "tools"))
    import disk_image

    shim = directory / "fixture.efi"
    kernel = directory / "fixture.elf"
    image = directory / "fixture.img"
    shim.write_bytes(b"MZ" + bytes(512))
    kernel.write_bytes(b"ELF" + bytes(512))
    disk_image.create_disk(image, shim, kernel)
    env = os.environ.copy()
    env["RUSTYPI5_TEST_IMAGE"] = str(image)
    for source in ["filesystem_tests.rs", "mkdir_persistence_tests.rs", "storage_range_tests.rs"]:
        rust_tests(PROJECT / "tests" / "integration" / source, directory, env)


def regression(directory):
    run([sys.executable, "-B", "-m", "unittest", "discover", "-s",
         PROJECT / "tests" / "integration", "-p", "test_disk_image.py", "-v"])
    cargo_tests("model-format", "model-compute", "rustypi5-installer")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("suite", choices=("unit", "integration", "regression"))
    args = parser.parse_args()
    if not __debug__:
        parser.error("Python optimization is not supported by these tests")
    os.environ["PYTHONDONTWRITEBYTECODE"] = "1"
    try:
        with tempfile.TemporaryDirectory(prefix="rustypi5-tests-") as temporary:
            {"unit": unit, "integration": integration, "regression": regression}[args.suite](Path(temporary))
    except (OSError, subprocess.CalledProcessError) as error:
        print(f"{args.suite} suite failed: {error}", file=sys.stderr)
        return 1
    print(f"\nPASS: {args.suite} suite")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
