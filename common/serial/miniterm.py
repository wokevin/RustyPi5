#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
# Copyright (c) 2020-2023 Andre Richter <andre.o.richter@gmail.com>

"""Interactive 921600-baud terminal. Install its dependency with pip install pyserial."""

import argparse
import os
import queue
import sys
import threading
import time

try:
    import serial
except ImportError:
    serial = None

BAUD_RATE = 921_600


class HostConsole:
    def __enter__(self):
        if not sys.stdin.isatty() or not sys.stdout.isatty():
            raise RuntimeError("An interactive terminal is required")
        if os.name != "nt":
            import termios
            import tty
            self.fd = sys.stdin.fileno()
            self.settings = termios.tcgetattr(self.fd)
            tty.setraw(self.fd)
        return self

    def __exit__(self, *args):
        if os.name != "nt":
            import termios
            termios.tcsetattr(self.fd, termios.TCSADRAIN, self.settings)

    def read(self):
        if os.name == "nt":
            import msvcrt
            if not msvcrt.kbhit():
                time.sleep(0.05)
                return b""
            char = msvcrt.getwch()
            if char in ("\x00", "\xe0"):
                msvcrt.getwch()
                return b""
            return char.encode("utf-8")
        import select
        ready, _, _ = select.select([self.fd], [], [], 0.05)
        return os.read(self.fd, 1) if ready else b""


def terminal(port):
    errors = queue.Queue()
    done = threading.Event()

    def receive():
        try:
            while not done.is_set():
                data = port.read(4096 if port.in_waiting >= 4096 else max(1, port.in_waiting))
                if data:
                    sys.stdout.buffer.write(data.replace(b"\n", b"\r\n"))
                    sys.stdout.buffer.flush()
        except Exception as exc:
            errors.put(exc)

    with HostConsole() as console:
        reader = threading.Thread(target=receive, daemon=True)
        reader.start()
        try:
            while True:
                if not errors.empty():
                    raise errors.get()
                data = console.read()
                if b"\x03" in data:
                    return
                while data:
                    written = port.write(data)
                    if not written:
                        raise OSError("Serial write did not make progress")
                    data = data[written:]
        finally:
            done.set()
            reader.join(timeout=1)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("device", help="serial port (for example /dev/ttyUSB0 or COM3)")
    args = parser.parse_args(argv)
    if serial is None:
        print("pyserial is required: python -m pip install pyserial", file=sys.stderr)
        return 1
    print("\nMiniterm 1.0\n")
    try:
        while True:
            try:
                with serial.Serial(args.device, BAUD_RATE, timeout=0.1, write_timeout=1) as port:
                    print("[MT] Serial connected (Ctrl+C to exit)")
                    terminal(port)
                    break
            except (serial.SerialException, OSError) as exc:
                print(f"\n[MT] Connection error: {exc}; waiting to reconnect")
                time.sleep(1)
    except KeyboardInterrupt:
        pass
    except RuntimeError as exc:
        print(f"[MT] {exc}", file=sys.stderr)
        return 1
    finally:
        print("\n[MT] Bye")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
