"""Verify the retired agent shell command and QEMU UTC clock on a disposable disk."""

import argparse
from contextlib import contextmanager
from pathlib import Path
import shutil
import sys
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "tests" / "integration"))
from mkdir_qemu_tests import boot


def main():
    if not __debug__:
        raise RuntimeError("Run integration tests without Python optimization (-O)")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--qemu", type=Path, required=True)
    parser.add_argument("--image", type=Path, required=True)
    args = parser.parse_args()
    run = contextmanager(boot)
    with tempfile.TemporaryDirectory(prefix="rustypi5-agent-") as temporary:
        path = Path(temporary)
        image = path / "disk.img"
        variables = path / "vars.fd"
        shutil.copyfile(args.image, image)
        shutil.copyfile(args.qemu.parent / "share" / "edk2-i386-vars.fd", variables)
        log_path = f"/home/usera/agent-{time.time_ns()}.log"
        with run(args.qemu, image, variables, rtc="2024-02-29T12:00:00") as command:
            assert b"2024-02-29T12:" in command("date")
            assert b"agent        " not in command("help")
            for text in ("agent", "agent ask hello", "agent add request", "agent review", "agent clear"):
                assert b"Unknown command." in command(text, allow_unknown=True)
            assert b"hello" in command("echo hello")
            assert b"filesystem:" not in command(f"mkfile {log_path}")
            assert b"filesystem:" not in command(f"writefile {log_path} preserved")
        with run(args.qemu, image, variables, rtc="2024-03-01T12:00:00") as command:
            assert b"2024-03-01T12:" in command("date")
            assert b"preserved" in command(f"cat {log_path}")
        with run(args.qemu, image, variables, rtc="2024-12-31T23:59:30") as command:
            assert b"2024-12-31T23:59:" in command("date")
            deadline = time.monotonic() + 60
            while b"2025-01-01T00:00:" not in command("date"):
                if time.monotonic() >= deadline:
                    raise AssertionError("RTC did not cross midnight")
                time.sleep(1)
    print("PASS: agent shell command removed; UTC clock and existing log files preserved")


if __name__ == "__main__":
    main()
