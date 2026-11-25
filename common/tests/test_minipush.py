# SPDX-License-Identifier: MIT OR Apache-2.0

import contextlib
import importlib.util
import io
from pathlib import Path
import struct
import sys
import types
import unittest
from unittest import mock

SERIAL_DIR = Path(__file__).resolve().parents[1] / 'serial'
sys.path.insert(0, str(SERIAL_DIR))
try:
    spec = importlib.util.spec_from_file_location('minipush', SERIAL_DIR / 'minipush.py')
    minipush = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(minipush)
finally:
    sys.path.remove(str(SERIAL_DIR))


class FakeSerialError(Exception):
    pass


class Port:
    def __init__(self, reads=(), max_write=None):
        self.reads = list(reads)
        self.writes = bytearray()
        self.max_write = max_write

    def read(self, size):
        if not self.reads:
            return b''
        chunk = self.reads.pop(0)
        if len(chunk) > size:
            self.reads.insert(0, chunk[size:])
            chunk = chunk[:size]
        return chunk

    def write(self, data):
        size = len(data) if self.max_write is None else min(len(data), self.max_write)
        self.writes.extend(data[:size])
        return size

    def __enter__(self):
        return self

    def __exit__(self, *args):
        pass


class MiniPushTests(unittest.TestCase):
    def test_request_requires_consecutive_bytes_and_forwards_output(self):
        port = Port([b'a', b'\x03', b'b', b'\x03', b'\x03', b'\x03'])
        raw = io.BytesIO()
        out = io.TextIOWrapper(raw, encoding='utf-8', write_through=True)
        with contextlib.redirect_stdout(out):
            minipush.wait_for_payload_request(port)
        self.assertIn(b'ab', raw.getvalue())

    def test_request_times_out_only_after_first_byte(self):
        port = Port([b'', b'\x03'])
        with mock.patch.object(minipush.time, 'monotonic', side_effect=[0, 0, 11]):
            with self.assertRaisesRegex(minipush.ProtocolError, 'payload request'):
                minipush.wait_for_payload_request(port)

    def test_partial_ack_empty_reads_and_partial_writes(self):
        payload = bytes(range(256)) * 3
        port = Port([b'', b'O', b'', b'K'], max_write=7)
        with contextlib.redirect_stdout(io.StringIO()):
            minipush.send_payload(port, payload)
        self.assertEqual(bytes(port.writes), struct.pack('<L', len(payload)) + payload)

    def test_invalid_and_partial_timeout_ack(self):
        with self.assertRaisesRegex(minipush.ProtocolError, "Expected 'OK'"):
            minipush.send_payload(Port([b'N', b'O']), b'data')
        with mock.patch.object(minipush.time, 'monotonic', side_effect=[0, 0, 0, 11]):
            with self.assertRaisesRegex(minipush.ProtocolError, "received b'O'"):
                minipush.send_payload(Port([b'O', b'']), b'data')

    def test_zero_progress_write_fails(self):
        with self.assertRaisesRegex(minipush.ProtocolError, 'write did not complete'):
            minipush.send_payload(Port(max_write=0), b'data')

    def test_main_enters_terminal_and_reports_transfer_failure(self):
        port = Port([b'\x03', b'\x03', b'\x03', b'O', b'K'])
        fake = types.SimpleNamespace(SerialException=FakeSerialError, Serial=mock.Mock(return_value=port))
        with mock.patch.object(minipush, 'serial', fake), \
             mock.patch('builtins.open', mock.mock_open(read_data=b'payload')), \
             mock.patch.object(minipush.miniterm, 'terminal') as terminal, \
             contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(minipush.main(['COM1', 'image']), 0)
            terminal.assert_called_once_with(port)
            self.assertEqual(bytes(port.writes), struct.pack('<L', 7) + b'payload')
        port = Port([b'\x03', b'\x03', b'\x03', b'N', b'O'])
        fake.Serial.return_value = port
        with mock.patch.object(minipush, 'serial', fake), \
             mock.patch('builtins.open', mock.mock_open(read_data=b'payload')), \
             mock.patch.object(minipush.miniterm, 'terminal') as terminal, \
             contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()) as err:
            self.assertEqual(minipush.main(['COM1', 'image']), 1)
            self.assertIn("Expected 'OK'", err.getvalue())
            terminal.assert_not_called()

    def test_interrupted_transfer_is_not_success(self):
        port = Port([b'\x03', b'\x03', b'\x03'])
        port.write = mock.Mock(side_effect=FakeSerialError('unplugged'))
        fake = types.SimpleNamespace(SerialException=FakeSerialError, Serial=mock.Mock(return_value=port))
        with mock.patch.object(minipush, 'serial', fake), \
             mock.patch('builtins.open', mock.mock_open(read_data=b'payload')), \
             contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()) as err:
            self.assertEqual(minipush.main(['COM1', 'image']), 1)
            self.assertIn('Connection lost', err.getvalue())


if __name__ == '__main__':
    unittest.main()
