#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Copyright (c) 2018-2023 Andre Richter <andre.o.richter@gmail.com>

"""Minimal serial chainboot pusher. Install host dependencies from requirements.txt."""

import struct
import sys
import time

try:
    import serial  # pyserial
except ImportError:
    serial = None

import miniterm

BAUD_RATE = 921_600
CHUNK_SIZE = 512
REQUEST_TOKEN = b"\x03\x03\x03"
PROTOCOL_TIMEOUT = 10.0


class ProtocolError(Exception):
    """The target did not complete the chainboot handshake or transfer."""


def wait_for_payload_request(ser):
    """Forward target output until three consecutive request bytes arrive.

    As in the original uploader, the request timeout starts at the first byte,
    allowing the user to power the target after starting the command.
    """
    print("[MP] Please power the target now")
    count = 0
    deadline = None
    while True:
        if deadline is not None and time.monotonic() >= deadline:
            raise ProtocolError("Timed out waiting for the payload request")
        data = ser.read(1)
        if not data:
            continue
        if deadline is None:
            deadline = time.monotonic() + PROTOCOL_TIMEOUT
        if data == b"\x03":
            count += 1
            if count == len(REQUEST_TOKEN):
                return
        else:
            count = 0
            sys.stdout.buffer.write(data)
            sys.stdout.buffer.flush()


def write_all(ser, data):
    """Write every byte; a stalled or failed write must never count as success."""
    offset = 0
    while offset < len(data):
        written = ser.write(data[offset:])
        if not isinstance(written, int) or written <= 0 or written > len(data) - offset:
            raise ProtocolError("Serial write did not complete")
        offset += written


def read_ack(ser):
    deadline = time.monotonic() + PROTOCOL_TIMEOUT
    ack = bytearray()
    while len(ack) < 2:
        if time.monotonic() >= deadline:
            raise ProtocolError(f"Timed out waiting for 'OK', received {bytes(ack)!r}")
        ack.extend(ser.read(2 - len(ack)))
    if bytes(ack) != b"OK":
        raise ProtocolError(f"Expected 'OK', got {bytes(ack)!r}")


def send_payload(ser, payload):
    """Send the little-endian 32-bit payload size, await ``OK``, then stream data."""
    size = len(payload)
    if size > 0xffffffff:
        raise ProtocolError("Payload is too large for the 32-bit size field")
    write_all(ser, struct.pack("<L", size))
    read_ack(ser)
    sent = 0
    while sent < size:
        chunk = payload[sent:sent + CHUNK_SIZE]
        write_all(ser, chunk)
        sent += len(chunk)
        pct = int((sent / size) * 100)
        print(f"\r[MP] Pushing {sent // 1024} KiB {pct}%", end="", flush=True)
    print()


def run_terminal(ser):
    """Run the same bidirectional, raw-mode terminal used by miniterm."""
    print("[MP] Entering terminal mode (Ctrl+C to exit)")
    miniterm.terminal(ser)


def main(argv=None):
    """Connect at the chainboot baud rate and push the image."""
    argv = sys.argv[1:] if argv is None else argv
    if len(argv) != 2:
        print(f"Usage: {sys.argv[0]} <serial_device> <payload_path>")
        return 1
    if serial is None:
        print("pyserial is required: python -m pip install -r requirements.txt", file=sys.stderr)
        return 1
    device, payload_path = argv
    try:
        with open(payload_path, "rb") as f:
            payload = f.read()
        while True:
            uploading = False
            try:
                with serial.Serial(device, BAUD_RATE, timeout=0.1, write_timeout=1) as ser:
                    wait_for_payload_request(ser)
                    uploading = True
                    send_payload(ser, payload)
                    run_terminal(ser)
                break
            except (serial.SerialException, OSError) as exc:
                if uploading:
                    raise ProtocolError(f"Connection lost during or after transfer: {exc}") from exc
                print(f"\n[MP] Connection error: {exc}; waiting to reconnect")
                time.sleep(1)
    except KeyboardInterrupt:
        print("\n[MP] Interrupted", file=sys.stderr)
        return 130
    except (ProtocolError, OSError, RuntimeError) as exc:
        print(f"\n[MP] Error: {exc}", file=sys.stderr)
        return 1
    print("\n[MP] Bye")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
