from __future__ import annotations

import importlib.machinery
import importlib.util
import os
import shutil
import subprocess
import sys
import tempfile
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

    def test_check_accepts_existing_notice_or_project_spdx(self):
        for text in ("// Copyright (c) 2018-2023 Author\n", "// SPDX-License-Identifier: MIT OR Apache-2.0\n"):
            with self.subTest(text=text):
                self.assertTrue(copyright.has_license_notice(text))

    def test_check_rejects_missing_or_incomplete_notices(self):
        for text in ("fn main() {}\n", "// Copyright Author\n", "// SPDX-License-Identifier:\n",
                     "// SPDX-License-Identifier: MIT\n"):
            with self.subTest(text=text):
                self.assertFalse(copyright.has_license_notice(text))
        with tempfile.TemporaryDirectory() as directory, patch("builtins.print"):
            path = Path(directory) / "missing-header.rs"
            path.write_text("fn main() {}\n", encoding="utf-8")
            self.assertFalse(copyright.copyright_check_files([path]))
            path.write_text("// SPDX-License-Identifier: MIT OR Apache-2.0\n", encoding="utf-8")
            self.assertTrue(copyright.copyright_check_files([path]))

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

    def test_diff_pair_invokes_powershell_on_windows(self):
        tool = devtool.DevTool([])
        with patch.object(devtool.os, "name", "nt"), \
             patch.object(devtool.shutil, "which", return_value="powershell"), \
             patch.object(devtool, "run_checked") as run:
            tool.diff_pair("19_old", "20_new", 6)
        run.assert_called_once_with(["powershell", "-NoProfile", "-File",
                                     "utils/diff_tut_folders.ps1", "19_old", "20_new"])

    def test_diff_pair_preserves_bash_on_non_windows(self):
        tool = devtool.DevTool([])
        with patch.object(devtool.os, "name", "posix"), patch.object(devtool, "run_checked") as run:
            tool.diff_pair("19_old", "20_new", 6)
        run.assert_called_once_with(["bash", "utils/diff_tut_folders.bash", "19_old", "20_new"])

    def test_diff_pair_reports_missing_powershell(self):
        tool = devtool.DevTool([])
        with patch.object(devtool.os, "name", "nt"), patch.object(devtool.shutil, "which", return_value=None):
            with self.assertRaisesRegex(devtool.CommandFailed, "PowerShell is required"):
                tool.diff_pair("19_old", "20_new", 6)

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


class DocumentationDiffTests(unittest.TestCase):
    def setUp(self):
        self.shell = shutil.which("pwsh") or shutil.which("powershell")
        if not self.shell:
            self.skipTest("PowerShell is unavailable")
        self.temp = tempfile.TemporaryDirectory(prefix="rustypi5 diff test ")
        self.addCleanup(self.temp.cleanup)
        self.old = Path(self.temp.name) / "old folder"
        self.new = Path(self.temp.name) / "new folder"
        self.old.mkdir()
        self.new.mkdir()
        self.script = ROOT / "utils" / "diff_tut_folders.ps1"

    def run_generator(self):
        return subprocess.run([self.shell, "-NoProfile", "-File", str(self.script),
                               str(self.old), str(self.new)], capture_output=True, text=True)

    def test_both_document_names_and_diff_contents(self):
        (self.old / "sample.txt").write_text("old 10%\n", encoding="utf-8")
        (self.new / "sample.txt").write_text("new 20%\n", encoding="utf-8")
        (self.new / "added.txt").write_text("added\n", encoding="utf-8")
        (self.old / "removed.txt").write_text("removed\n", encoding="utf-8")
        (self.old / "Cargo.lock").write_text("old lock\n", encoding="utf-8")
        (self.new / "Cargo.lock").write_text("new lock\n", encoding="utf-8")
        for name in ("README.md", "TIMER_CALLBACKS.md"):
            with self.subTest(name=name):
                document = self.new / name
                document.write_bytes(b"# Heading\r\n\r\n## Diff to previous\r\nold diff\r\n")
                result = self.run_generator()
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                content = document.read_bytes()
                self.assertIn(b"# Heading\r\n\r\n## Diff to previous\r\n```diff\r\n", content)
                self.assertIn(b"-old 10modulo", content)
                self.assertIn(b"+new 20modulo", content)
                self.assertIn(b"+added", content)
                self.assertIn(b"-removed", content)
                self.assertEqual(content.count(b"\r\n\r\ndiff -uNr "), 3)
                self.assertNotIn(b"Cargo.lock", content)
                self.assertNotIn(b"old diff", content)
                document.unlink()

    def test_identical_directories_produce_empty_diff(self):
        document = self.new / "README.md"
        document.write_text("# Heading\n", encoding="utf-8")
        result = self.run_generator()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(document.read_text(encoding="utf-8"),
                         "# Heading\n\n## Diff to previous\n```diff\n\n\n```\n")

    def test_missing_document_and_directory_fail_without_modification(self):
        result = self.run_generator()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("Missing tutorial documentation", result.stderr)
        document = self.new / "README.md"
        document.write_text("unchanged\n", encoding="utf-8")
        self.old.rmdir()
        result = self.run_generator()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("Tutorial directory does not exist", result.stderr)
        self.assertEqual(document.read_text(encoding="utf-8"), "unchanged\n")

    def test_utf8_diff_and_document_are_preserved(self):
        (self.old / "sample.txt").write_text("caf\u00e9\n", encoding="utf-8")
        (self.new / "sample.txt").write_text("na\u00efve\n", encoding="utf-8")
        document = self.new / "README.md"
        for bom in (b"", b"\xef\xbb\xbf"):
            with self.subTest(bom=bool(bom)):
                document.write_bytes(bom + "# R\u00e9sum\u00e9\n".encode("utf-8"))
                result = self.run_generator()
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                content = document.read_bytes()
                self.assertEqual(content.startswith(b"\xef\xbb\xbf"), bool(bom))
                self.assertIn("# R\u00e9sum\u00e9".encode("utf-8"), content)
                self.assertIn("-caf\u00e9".encode("utf-8"), content)
                self.assertIn("+na\u00efve".encode("utf-8"), content)

    def test_missing_diff_does_not_change_document(self):
        document = self.new / "README.md"
        document.write_text("unchanged\n", encoding="utf-8")
        env = os.environ.copy()
        env["PATH"] = str(Path(self.temp.name))
        result = subprocess.run([self.shell, "-NoProfile", "-File", str(self.script),
                                 str(self.old), str(self.new)], capture_output=True, text=True, env=env)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("GNU diff is required", result.stderr)
        self.assertEqual(document.read_text(encoding="utf-8"), "unchanged\n")

    @unittest.skipUnless(os.name == "nt", "Windows process exit codes")
    def test_crashed_diff_does_not_change_document(self):
        document = self.new / "README.md"
        document.write_text("unchanged\n", encoding="utf-8")
        (Path(self.temp.name) / "diff.cmd").write_text("@exit /b -1073741502\n", encoding="ascii")
        env = os.environ.copy()
        env["PATH"] = self.temp.name
        result = subprocess.run([self.shell, "-NoProfile", "-File", str(self.script),
                                 str(self.old), str(self.new)], capture_output=True, text=True, env=env)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("diff failed with exit code -1073741502", result.stderr)
        self.assertEqual(document.read_text(encoding="utf-8"), "unchanged\n")


class PreCommitTests(unittest.TestCase):
    def test_git_dispatches_hook_and_blocks_invalid_staged_content(self):
        with tempfile.TemporaryDirectory(prefix="rustypi5-hook-") as directory:
            repo = Path(directory)
            subprocess.run(["git", "init", "-q", str(repo)], check=True)
            source = repo / "bad.rs"
            source.write_text("fn main() {}\n", encoding="utf-8")
            subprocess.run(["git", "add", "bad.rs"], cwd=repo, check=True)
            commit = ["git", "-c", f"core.hooksPath={ROOT / '.githooks'}",
                      "-c", "user.name=Hook Test", "-c", "user.email=hook-test@example.invalid",
                      "-c", "commit.gpgsign=false", "commit", "-m", "test"]
            result = subprocess.run(commit, cwd=repo, capture_output=True, text=True)
            self.assertEqual(result.returncode, 1, result.stderr)
            self.assertIn("Missing dated copyright notice", result.stderr)
            source.write_text("// SPDX-License-Identifier: MIT OR Apache-2.0\nfn main() {}\n",
                              encoding="utf-8")
            subprocess.run(["git", "add", "bad.rs"], cwd=repo, check=True)
            result = subprocess.run(commit, cwd=repo, capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_git_dispatches_pre_push_and_blocks_invalid_input(self):
        with tempfile.TemporaryDirectory(prefix="rustypi5-hook-") as directory:
            input_file = Path(directory) / "push-input"
            input_file.write_text("invalid ref update\n", encoding="utf-8")
            result = subprocess.run(
                ["git", "-c", f"core.hooksPath={ROOT / '.githooks'}", "hook", "run",
                 f"--to-stdin={input_file}", "pre-push"],
                cwd=ROOT, capture_output=True, text=True,
            )
            self.assertEqual(result.returncode, 1, result.stderr)
            self.assertIn("pre-push: push blocked: Invalid pre-push ref update", result.stderr)

    def test_hook_checks_staged_content_without_writing_or_staging(self):
        path = "space in name.rs"
        staged_content = b"// Copyright (c) 2020-2023 Author\nfn main() {}\n"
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

    def test_hook_accepts_project_spdx(self):
        content = b"// SPDX-License-Identifier: MIT OR Apache-2.0\nfn main() {}\n"
        result = hook.run_hook(ROOT, paths=["example.rs"], blob_reader=lambda *_: content,
                               formatter=lambda _root, _path, value, _kind: value)
        self.assertEqual(result, 0)

    def test_hook_rejects_unformatted_staged_blob_without_mutating_it(self):
        path = "example.rs"
        staged_content = b"// SPDX-License-Identifier: MIT OR Apache-2.0\nfn main() {}\n"
        with patch("builtins.print"):
            result = hook.run_hook(
                ROOT,
                paths=[path],
                blob_reader=lambda *_: staged_content,
                formatter=lambda _root, _path, content, _kind: content + b"// formatted output\n",
            )
        self.assertEqual(result, 1)
        self.assertEqual(staged_content, b"// SPDX-License-Identifier: MIT OR Apache-2.0\nfn main() {}\n")

    def test_hook_rejects_missing_notice(self):
        with patch("builtins.print"):
            result = hook.run_hook(ROOT, paths=["example.rs"], blob_reader=lambda *_: b"fn main() {}\n")
        self.assertEqual(result, 1)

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
