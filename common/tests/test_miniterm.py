# SPDX-License-Identifier: MIT OR Apache-2.0

import importlib.util
import io
from pathlib import Path
import threading
import types
import unittest
from unittest import mock

PATH = Path(__file__).resolve().parents[1] / 'serial' / 'miniterm.py'
spec = importlib.util.spec_from_file_location('miniterm', PATH)
miniterm = importlib.util.module_from_spec(spec)
spec.loader.exec_module(miniterm)


class FakeSerialError(Exception):
    pass


class TerminalTests(unittest.TestCase):
    def test_terminal_forwards_bytes_and_restores_console(self):
        received = threading.Event()
        exited = []
        writes = []
        output = io.BytesIO()

        class Port:
            in_waiting = 0

            def read(self, size):
                if not received.is_set():
                    received.set()
                    return b'hello\n'
                threading.Event().wait(0.01)
                return b''

            def write(self, data):
                writes.append(data[:1])
                return 1

        class Console:
            count = 0

            def __enter__(self):
                return self

            def __exit__(self, *args):
                exited.append(True)

            def read(self):
                received.wait(1)
                self.count += 1
                return b'AB' if self.count == 1 else b'\x03'

        with mock.patch.object(miniterm, 'serial', types.SimpleNamespace(SerialException=FakeSerialError)), \
             mock.patch.object(miniterm, 'HostConsole', Console), \
             mock.patch.object(miniterm.sys, 'stdout', types.SimpleNamespace(buffer=output)):
            miniterm.terminal(Port())
        self.assertEqual(writes, [b'A', b'B'])
        self.assertEqual(output.getvalue(), b'hello\r\n')
        self.assertEqual(exited, [True])

    def test_serial_error_restores_console(self):
        exited = []

        class Port:
            def read(self, size):
                return b''

            @property
            def in_waiting(self):
                raise FakeSerialError('disconnected')

        class Console:
            def __enter__(self):
                return self

            def __exit__(self, *args):
                exited.append(True)

            def read(self):
                threading.Event().wait(0.01)
                return b''

        with mock.patch.object(miniterm, 'serial', types.SimpleNamespace(SerialException=FakeSerialError)), \
             mock.patch.object(miniterm, 'HostConsole', Console):
            with self.assertRaisesRegex(FakeSerialError, 'disconnected'):
                miniterm.terminal(Port())
        self.assertEqual(exited, [True])


if __name__ == '__main__':
    unittest.main()
