#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
# Copyright (c) 2019-2023 Andre Richter <andre.o.richter@gmail.com>

"""Run boot, console I/O, and exit-code kernel tests under QEMU.

Usage: python3 ../common/tests/dispatch.py QEMU [QEMU options] -kernel IMAGE
Console fixtures provide SUBTESTS: (name, optional bytes to send, expected string
or compiled regular expression). Expectations consume output in order.
"""

import importlib.util
import os
from pathlib import Path
import queue
import re
import subprocess
import sys
import threading
import time

EXPECT_TIMEOUT = 3.0
CONSOLE_TIMEOUT = 20.0
EXIT_TIMEOUT = 5.0
# These integration binaries park after producing output and require assertions.
CONSOLE_FIXTURES = frozenset((
    "00_console_sanity", "03_exception_restore_sanity", "05_backtrace_sanity",
    "06_backtrace_invalid_frame", "07_backtrace_invalid_link",
))


class TestFailure(Exception):
    pass


def load_fixture(path):
    spec = importlib.util.spec_from_file_location("kernel_test_fixture", path)
    if spec is None or spec.loader is None:
        raise TestFailure(f"Cannot load test fixture: {path}")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def identify_test(args, root):
    try:
        index = args.index("-kernel")
        binary = args[index + 1]
    except (ValueError, IndexError):
        raise TestFailure("QEMU arguments must include -kernel IMAGE") from None
    if not binary or binary.startswith("-"):
        raise TestFailure("QEMU arguments must include -kernel IMAGE")
    kernel_project = (root / "kernel" / "Cargo.toml").is_file()
    tests = root / ("kernel/tests" if kernel_project else "tests")
    name = Path(binary.replace("\\", "/")).name
    if name in ("kernel8.img", "kernel_2712.img"):
        fixture_name = "kernel_boot_test_string.py" if kernel_project else "jtag_boot_test_string.py"
        fixture = load_fixture(tests / fixture_name)
        return "Boot test", [(f"Checking for the string: '{fixture.EXPECTED_PRINT}'", None, fixture.EXPECTED_PRINT)]
    name = name.split("-", 1)[0]
    if name.endswith(".img"):
        name = name[:-4]
    if name == "libkernel":
        return "Kernel library unit tests", None
    fixture_path = tests / (name + ".py")
    if fixture_path.is_file():
        return name + ".rs", load_fixture(fixture_path).SUBTESTS
    if name in CONSOLE_FIXTURES:
        raise TestFailure(f"Required console fixture is missing: {fixture_path}")
    return name + ".rs", None


class Console:
    def __init__(self, process):
        self.process = process
        self.events = queue.Queue()
        self.pending = ""
        self.log = bytearray()
        self.deadline = time.monotonic() + CONSOLE_TIMEOUT
        self.reader = threading.Thread(target=self._read, daemon=True)
        self.reader.start()

    def _read(self):
        try:
            while True:
                chunk = os.read(self.process.stdout.fileno(), 4096)
                if not chunk:
                    break
                self.events.put(chunk)
        except OSError as error:
            self.events.put(error)
        finally:
            self.events.put(None)

    def expect(self, pattern):
        deadline = min(self.deadline, time.monotonic() + EXPECT_TIMEOUT)
        regex = re.compile(re.escape(pattern)) if isinstance(pattern, str) else pattern
        while True:
            match = regex.search(self.pending)
            if match:
                self.pending = self.pending[match.end():]
                return
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                if time.monotonic() >= self.deadline:
                    raise TestFailure(f"Overall time for tests exceeded ({CONSOLE_TIMEOUT:g}s)")
                raise TestFailure(f"Timeout while expecting: {pattern!r}")
            try:
                event = self.events.get(timeout=remaining)
            except queue.Empty:
                continue
            if event is None:
                raise TestFailure(f"QEMU quit before expected output: {pattern!r}")
            if isinstance(event, OSError):
                raise TestFailure(f"QEMU output error: {event}")
            self.log.extend(event)
            self.pending += event.decode("latin-1")


def stop(process):
    if process.poll() is None:
        process.terminate()
        try:
            process.wait(timeout=2)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()
    for stream in (process.stdin, process.stdout):
        if stream is not None:
            stream.close()


def run_console(args, name, subtests):
    process = subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, bufsize=0)
    console = Console(process)
    error = None
    try:
        print(f"Running {len(subtests)} console I/O tests: {name}")
        for number, (description, send, expected) in enumerate(subtests, 1):
            print(f"{number:3}. {description:.<58}", end="", flush=True)
            if send is not None:
                process.stdin.write(send)
                process.stdin.flush()
            console.expect(expected)
            print("[ok]")
    except (TestFailure, OSError) as exc:
        error = str(exc)
        print("[failed]")
    finally:
        stop(process)
        console.reader.join(timeout=1)
        while not console.events.empty():
            event = console.events.get_nowait()
            if isinstance(event, bytes):
                console.log.extend(event)
    print("\nConsole log:")
    print(console.log.decode("utf-8", errors="replace"), end="\n")
    if error:
        print(f"Failure: {name}: {error}", file=sys.stderr)
        return 1
    print(f"Success: {name}")
    return 0


def run_exit_code(args, name):
    process = subprocess.Popen(args, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    try:
        try:
            output, _ = process.communicate(timeout=EXIT_TIMEOUT)
            error = None if process.returncode == 0 else f"QEMU exit status {process.returncode} != 0"
        except subprocess.TimeoutExpired:
            process.kill()
            output, _ = process.communicate()
            error = f"Timed out waiting for test ({EXIT_TIMEOUT:g}s)"
    finally:
        if process.poll() is None:
            process.kill()
            process.wait()
    print(output.decode("utf-8", errors="replace"), end="")
    if error:
        print(f"\nFailure: {name}: {error}", file=sys.stderr)
        return 1
    print(f"\nSuccess: {name}")
    return 0


def main(args=None):
    args = sys.argv[1:] if args is None else args
    if not args:
        print(__doc__, file=sys.stderr)
        return 1
    try:
        name, subtests = identify_test(args, Path.cwd())
        return run_exit_code(args, name) if subtests is None else run_console(args, name, subtests)
    except (TestFailure, OSError, AttributeError, ImportError, SyntaxError) as error:
        print(f"Failure: {error}", file=sys.stderr)
        return 1
    except KeyboardInterrupt:
        print("\nInterrupted", file=sys.stderr)
        return 130


if __name__ == "__main__":
    raise SystemExit(main())
