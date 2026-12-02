# SPDX-License-Identifier: MIT OR Apache-2.0

"""Verify test suite dispatch and failure propagation."""

import importlib.util
from pathlib import Path
import subprocess
import sys
import unittest
from unittest import mock

PATH = Path(__file__).resolve().parents[1] / "tools" / "run_test_suite.py"
SPEC = importlib.util.spec_from_file_location("rustypi5_test_suite", PATH)
suite = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(suite)


class TestSuiteRunnerTests(unittest.TestCase):
    def test_dispatches_the_requested_suite(self):
        with mock.patch.object(sys, "argv", ["runner", "integration"]), \
                mock.patch.object(suite, "integration") as integration:
            self.assertEqual(suite.main(), 0)
        integration.assert_called_once()

    def test_failed_test_returns_nonzero(self):
        with mock.patch.object(sys, "argv", ["runner", "integration"]), \
                mock.patch.object(suite, "integration", side_effect=subprocess.CalledProcessError(1, "test")), \
                mock.patch("builtins.print"):
            self.assertEqual(suite.main(), 1)

    def test_missing_tool_returns_nonzero(self):
        with mock.patch.object(sys, "argv", ["runner", "unit"]), \
                mock.patch.object(suite, "unit", side_effect=FileNotFoundError("rustc")), \
                mock.patch("builtins.print"):
            self.assertEqual(suite.main(), 1)

    def test_subprocess_failure_is_not_ignored(self):
        with mock.patch.object(suite.subprocess, "run", side_effect=subprocess.CalledProcessError(7, "test")):
            with self.assertRaises(subprocess.CalledProcessError):
                suite.run(["test"])


if __name__ == "__main__":
    unittest.main()
