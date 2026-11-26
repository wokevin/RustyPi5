from __future__ import annotations

import importlib.machinery
import importlib.util
import os
import subprocess
import sys
import unittest
from pathlib import Path
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]


def load_module(name: str, path: Path):
    loader = importlib.machinery.SourceFileLoader(name, str(path))
    spec = importlib.util.spec_from_loader(name, loader)
    if spec is None:
        raise RuntimeError(f"Could not load {path}")
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    spec.loader.exec_module(module)
    return module


copyright = load_module("devtool_copyright_tests", ROOT / "utils" / "devtool" / "copyright.py")
devtool = load_module("devtool_entry_tests", ROOT / "utils" / "devtool.py")
hook = load_module("pre_commit_tests", ROOT / ".githooks" / "pre-commit")
update_copyright = load_module("update_copyright_tests", ROOT / "utils" / "update_copyright.py")


class CopyrightTests(unittest.TestCase):
    def test_extracts_years_only_from_copyright_lines(self):
        text = "Copyright (c) 2018-2024 Someone\nNot copyright 2025\n"
        self.assertEqual(copyright.copyright_years_from_text(text), [2018, 2024])

    def test_check_accepts_current_year_and_rejects_missing_year(self):
        self.assertTrue(copyright.copyright_check_files([], current_year=2026))
        with patch.object(copyright, "copyright_years", return_value=[]), patch("builtins.print"):
            self.assertFalse(copyright.copyright_check_files(["missing-header.rs"], current_year=2026))

    def test_update_copyright_preserves_unrelated_content(self):
        original = b"# Copyright (c) 2018-2025 Person\n# Copyright (c) 2025 Other\n"
        self.assertEqual(
            update_copyright.updated_content(original, 2026),
            b"# Copyright (c) 2018-2026 Person\n# Copyright (c) 2025-2026 Other\n",
        )


class DevtoolTests(unittest.TestCase):
    def test_supported_commands_include_publish_checks(self):
        self.assertIn("ready_for_publish_no_rust", devtool.COMMANDS)
        self.assertIn("fmt_check", devtool.COMMANDS)

    def test_subprocess_failure_is_reported(self):
        failed = subprocess.CompletedProcess(["fake-tool"], 7, b"", b"failure")
        with patch.object(devtool.subprocess, "run", return_value=failed):
            with self.assertRaises(devtool.CommandFailed) as error:
                devtool.run_checked(["fake-tool"])
        self.assertIn("exit code 7", str(error.exception))

    def test_crate_detection_matches_tutorial_prefix(self):
        self.assertTrue(devtool.TutorialCrate("20_timer_callbacks").tutorial())
        self.assertFalse(devtool.TutorialCrate("X1_JTAG_boot").tutorial())

    def test_makefile_selection_for_jtag_and_kernel(self):
        self.assertEqual(devtool.TutorialCrate("X1_JTAG_boot")._make_command(),
                         ["make", "-f", "JtagMakefile"])
        self.assertEqual(devtool.TutorialCrate("20_timer_callbacks")._make_command(), ["make"])

    def test_devtool_keeps_its_tracked_symlink_blob_and_mode(self):
        launcher = ROOT / "devtool"
        target = os.readlink(launcher) if launcher.is_symlink() else launcher.read_text(encoding="utf-8")
        self.assertEqual(target, "contributor_setup.sh")
        index_entry = subprocess.check_output(
            ["git", "ls-files", "-s", "--", "devtool"], cwd=ROOT, universal_newlines=True
        )
        self.assertTrue(index_entry.startswith("120000 "))
        setup_mode = subprocess.check_output(
            ["git", "ls-files", "-s", "--", "contributor_setup.sh"], cwd=ROOT, universal_newlines=True
        )
        self.assertTrue(setup_mode.startswith("100755 "))
        setup = (ROOT / "contributor_setup.sh").read_text(encoding="utf-8")
        self.assertIn('basename "$0"', setup)


class PreCommitTests(unittest.TestCase):
    def test_hook_checks_staged_content_without_writing_or_staging(self):
        path = "space in name.rs"
        year = hook.date.today().year
        staged_content = (f"// Copyright (c) 2020-{year} Author\nfn main() {{}}\n").encode("utf-8")
        calls = []

        def read_blob(root, staged_path):
            calls.append(staged_path)
            return staged_content

        def formatter(root, staged_path, content, kind):
            self.assertEqual(content, staged_content)
            self.assertEqual(kind, "rust")
            return content

        self.assertEqual(
            hook.run_hook(ROOT, paths=[path], blob_reader=read_blob, formatter=formatter),
            0,
        )
        self.assertEqual(calls, [path, path])

    def test_hook_rejects_unformatted_staged_blob_without_mutating_it(self):
        path = "example.rs"
        year = hook.date.today().year
        staged_content = (f"// Copyright (c) 2020-{year} Author\nfn main() {{}}\n").encode("utf-8")
        with patch("builtins.print"):
            result = hook.run_hook(
                ROOT,
                paths=[path],
                blob_reader=lambda *_: staged_content,
                formatter=lambda _root, _path, content, _kind: content + b"// formatted output\n",
            )
        self.assertEqual(result, 1)
        self.assertEqual(staged_content, (f"// Copyright (c) 2020-{year} Author\nfn main() {{}}\n").encode("utf-8"))

    def test_copyright_filter_excludes_build_script(self):
        self.assertFalse(hook.has_copyright_header("kernel/build.rs"))
        self.assertTrue(hook.has_copyright_header("src/main.rs"))

    def test_staged_path_parser_preserves_spaces_and_newlines(self):
        output = b"first file.rs\0line\nbreak.rs\0"
        completed = subprocess.CompletedProcess(["git"], 0, output, b"")
        with patch.object(hook, "run", return_value=completed) as git_run:
            self.assertEqual(hook.staged_paths(ROOT), ["first file.rs", "line\nbreak.rs"])
        self.assertIn("--diff-filter=d", git_run.call_args[0][0])

    def test_staged_blob_reads_index_not_worktree(self):
        result = subprocess.CompletedProcess(["git"], 0, b"staged version", b"")
        with patch.object(hook, "run", return_value=result) as run:
            self.assertEqual(hook.staged_blob(ROOT, "space in name.rs"), b"staged version")
        self.assertEqual(run.call_args.args[0], ["git", "show", ":space in name.rs"])

    def test_staged_mode_parser_detects_symlinks(self):
        output = (
            b"100644 aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa 0\tregular file.rs\0"
            b"120000 bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb 0\tlink file.rs\0"
        )
        completed = subprocess.CompletedProcess(["git"], 0, output, b"")
        with patch.object(hook, "run", return_value=completed):
            self.assertEqual(
                hook.staged_modes(ROOT),
                {"regular file.rs": b"100644", "link file.rs": b"120000"},
            )

    def test_hook_skips_symlink_blobs(self):
        blob_reader = unittest.mock.Mock(side_effect=AssertionError("symlink blob was read"))
        self.assertEqual(
            hook.run_hook(ROOT, paths=["link.rs"], modes={"link.rs": b"120000"}, blob_reader=blob_reader),
            0,
        )
        blob_reader.assert_not_called()


if __name__ == "__main__":
    unittest.main()
