# SPDX-License-Identifier: MIT OR Apache-2.0

"""Exercise the dispatcher with a fake QEMU process, without QEMU or Rust."""

import contextlib
import importlib.util
import io
from pathlib import Path
import subprocess
import sys
import unittest
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
DISPATCH = ROOT / 'common' / 'tests' / 'dispatch.py'
spec = importlib.util.spec_from_file_location('dispatch', DISPATCH)
dispatch = importlib.util.module_from_spec(spec)
spec.loader.exec_module(dispatch)


def fake(script, image, *extra):
    return [sys.executable, '-u', '-c', script, '-kernel', image, *extra]


def cli(script, image, cwd, *extra):
    return subprocess.run([sys.executable, str(DISPATCH), *fake(script, image, *extra)],
                          cwd=cwd, capture_output=True, text=True, timeout=10)


class DispatcherTests(unittest.TestCase):
    def test_boot_for_both_projects_and_argument_forwarding(self):
        for project, expected in [('20_timer_callbacks', 'Once 5'),
                                  ('X1_JTAG_boot', 'Please connect over JTAG now')]:
            with self.subTest(project=project):
                script = ("import sys,time; assert sys.argv[-1] == 'argument with spaces'; "
                          f"print({expected!r}, flush=True); time.sleep(30)")
                result = cli(script, 'kernel8.img', ROOT / project, 'argument with spaces')
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                self.assertIn(expected, result.stdout)

    def test_console_handshake_and_buffered_order(self):
        script = ("import sys,time; sys.stdout.write('READY'); sys.stdout.flush(); "
                  "data=sys.stdin.buffer.read(3); assert data == b'ABC'; "
                  "sys.stdout.write('OK1234113'); sys.stdout.flush(); time.sleep(30)")
        result = cli(script, 'target/deps/00_console_sanity-a1b2.img', ROOT / '20_timer_callbacks')
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(result.stdout.count('[ok]'), 4)

    def test_regex_and_literal_backtrace_fixtures(self):
        cases = [
            ('03_exception_restore_sanity', 'Back from system call!'),
            ('05_backtrace_sanity', 'Kernel panic! Backtrace: | core::panicking::panic | _05_backtrace_sanity::nested | kernel_init'),
            ('06_backtrace_invalid_frame', 'Encountered invalid frame pointer (0x1234) during backtrace'),
            ('07_backtrace_invalid_link', 'Link address (0x5678) is not contained in kernel .text section'),
        ]
        for image, output in cases:
            with self.subTest(image=image):
                script = f'import time; print({output!r}, flush=True); time.sleep(30)'
                result = cli(script, f'target/deps/{image}-hash.img', ROOT / '20_timer_callbacks')
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_exit_status_for_unit_and_integration(self):
        for image in ['libkernel-123.img', '01_timer_sanity-123.img']:
            for code in (0, 7):
                with self.subTest(image=image, code=code):
                    result = cli(f'import sys; print("guest output"); sys.exit({code})',
                                 f'target/deps/{image}', ROOT / '20_timer_callbacks')
                    self.assertEqual(result.returncode, 0 if code == 0 else 1)
                    self.assertIn('guest output', result.stdout)
                    if code:
                        self.assertIn('status 7', result.stderr)

    def test_early_exit_and_missing_program_fail(self):
        result = cli('print("wrong output")', 'kernel8.img', ROOT / 'X1_JTAG_boot')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('quit before expected output', result.stderr)
        result = subprocess.run([sys.executable, str(DISPATCH), 'no-such-qemu', '-kernel', 'kernel8.img'],
                                cwd=ROOT / 'X1_JTAG_boot', capture_output=True, text=True)
        self.assertNotEqual(result.returncode, 0)

    def test_required_fixture_missing_fails(self):
        original = Path.is_file

        def is_file(path):
            if path.name == '00_console_sanity.py':
                return False
            return original(path)

        with mock.patch.object(Path, 'is_file', is_file):
            with self.assertRaisesRegex(dispatch.TestFailure, 'Required console fixture'):
                dispatch.identify_test(fake('', 'target/deps/00_console_sanity-123.img'),
                                       ROOT / '20_timer_callbacks')
        with mock.patch.object(dispatch, 'load_fixture', side_effect=FileNotFoundError('missing boot fixture')):
            with mock.patch.object(dispatch.Path, 'cwd', return_value=ROOT / 'X1_JTAG_boot'), \
                 contextlib.redirect_stderr(io.StringIO()):
                self.assertEqual(dispatch.main(fake('', 'kernel8.img')), 1)

    def test_timeouts_and_cleanup(self):
        old_expect, old_exit = dispatch.EXPECT_TIMEOUT, dispatch.EXIT_TIMEOUT
        dispatch.EXPECT_TIMEOUT = dispatch.EXIT_TIMEOUT = 0.2
        try:
            with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
                self.assertEqual(dispatch.run_console(fake('import time; time.sleep(30)', 'kernel8.img'),
                                                      'boot', [('missing', None, 'expected')]), 1)
                self.assertEqual(dispatch.run_exit_code(fake('import time; time.sleep(30)', 'test.img'),
                                                        'exit'), 1)
        finally:
            dispatch.EXPECT_TIMEOUT, dispatch.EXIT_TIMEOUT = old_expect, old_exit

    def test_literal_matching_and_sequence_are_strict(self):
        result = cli('print("Once X")', 'kernel8.img', ROOT / '20_timer_callbacks')
        self.assertNotEqual(result.returncode, 0)
        result = cli('print("3OK12346")', 'target/deps/00_console_sanity-hash.img', ROOT / '20_timer_callbacks')
        self.assertNotEqual(result.returncode, 0)


if __name__ == '__main__':
    unittest.main()
