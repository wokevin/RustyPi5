"""Exercise the request-only agent prototype on a disposable QEMU disk copy."""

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
        with run(args.qemu, image, variables, rtc="2024-02-29T12:00:00") as command:
            assert b"2024-02-29T12:" in command("date")
            assert b"agent        Collect and review" in command("help")
            assert b"Usage: agent ask" in command("agent")
            assert b"Usage: agent ask" in command("agent nonsense")
            assert b"Usage: agent ask" in command("agent add")
            assert b"Usage: agent ask" in command("agent ask")
            result = command("agent ask who are you?")
            assert b"I'm sorry Dave, I can't do that until I'm implemented.\r\n" in result
            assert b"Agent unavailable: no model or inference runtime connected; question not saved." in result
            assert b"Request is empty." in command("agent review")
            assert b"no model connected" in command("agent add first request")
            assert b"hello" in command("echo hello")
            assert b"no model connected" in command("agent add second detail")
            assert b"question not saved" in command("agent ask another question")
            result = command("agent review")
            assert b"another question" not in result
            assert b"Request (session only):\r\nfirst request\r\nsecond detail\r\n" in result
            assert b"No code generated, built, approved, or installed" in result
            assert b"Request cleared." in command("agent clear")
            assert b"Request is empty." in command("agent review")
            assert b"no model connected" in command("agent add " + "x" * 2046)
            assert b"request too long; request unchanged" in command("agent add overflow")
            result = command("agent review")
            assert b"Request (session only):\r\n" + b"x" * 2046 + b"\r\n" in result
            assert b"overflow" not in result
            assert b"Input too long; command discarded" in command("agent add " + "y" * 8192)
            assert b"Request (session only):\r\n" + b"x" * 2046 + b"\r\n" in command("agent review")
            assert b"Request cleared." in command("agent clear")
            assert b"Request is empty." in command("agent review")
            log = command("cat /home/usera/agent-2024-02-29.log")
            assert b"2024-02-29T12:" in log
            assert b"question not answered: inference unavailable\r\n" in log
            assert b"request added\r\n" in log
            assert b"request reviewed\r\n" in log
            assert b"request cleared\r\n" in log
            assert b"request rejected: capacity exceeded\r\n" in log
            assert b"first request" not in log and b"another question" not in log
        with run(args.qemu, image, variables, rtc="2024-02-29T13:00:00") as command:
            persisted = command("cat /home/usera/agent-2024-02-29.log")
            assert b"question not answered: inference unavailable\r\n" in persisted
            assert b"request added\r\n" in persisted
            assert b"filesystem:" not in command("writefile /home/usera/agent-2024-02-29.log " + "x" * 6144)
            result = command("agent ask test")
            assert b"Agent unavailable" in result
            assert b"Activity log full (6 KiB); event not confirmed recorded" in result
            assert b"Agent activity logging failed" in result
            assert command("cat /home/usera/agent-2024-02-29.log").endswith(b"x" * 6144 + b"User A [ring 3]$ ")
        with run(args.qemu, image, variables, rtc="2024-03-01T12:00:00") as command:
            assert b"2024-03-01T12:" in command("date")
            result = command("agent ask next day")
            assert b"Agent activity logging failed" not in result
            log = command("cat /home/usera/agent-2024-03-01.log")
            assert b"2024-03-01T12:" in log
            assert b"question not answered: inference unavailable" in log
            assert command("cat /home/usera/agent-2024-02-29.log").endswith(b"x" * 6144 + b"User A [ring 3]$ ")
        with run(args.qemu, image, variables, rtc="2024-12-31T23:59:30") as command:
            assert b"2024-12-31T23:59:" in command("date")
            assert b"Agent activity logging failed" not in command("agent ask before midnight")
            deadline = time.monotonic() + 60
            while b"2025-01-01T00:00:" not in command("date"):
                if time.monotonic() >= deadline:
                    raise AssertionError("RTC did not cross midnight")
                time.sleep(1)
            assert b"Agent activity logging failed" not in command("agent ask after midnight")
            assert b"2024-12-31T23:59:" in command("cat /home/usera/agent-2024-12-31.log")
            assert b"2025-01-01T00:00:" in command("cat /home/usera/agent-2025-01-01.log")
    print("PASS: UTC calendar, live midnight rotation, persistent agent log, and full-log reporting")


if __name__ == "__main__":
    main()
