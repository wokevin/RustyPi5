# SPDX-License-Identifier: MIT OR Apache-2.0

"""Exercise the automatic merge workflow's shell step without contacting GitHub."""

import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import textwrap
import unittest


ROOT = Path(__file__).resolve().parents[1]
WORKFLOW = ROOT / ".github" / "workflows" / "merge_branch_to_master.yml"


@unittest.skipUnless(os.name == "posix" and shutil.which("bash"), "requires POSIX bash")
class AutoMergeWorkflowTests(unittest.TestCase):
    def run_merge(self, token, failures=0):
        workflow = WORKFLOW.read_text(encoding="utf-8")
        script = textwrap.dedent(workflow.split("              run: |\n", 1)[1])
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory)
            gh = path / "gh"
            gh.write_text(
                "#!/bin/sh\n"
                "echo invocation >> \"$CALLS\"\n"
                "printf '%s\\n' \"$@\" > \"$ARGS\"\n"
                "count=$(wc -l < \"$CALLS\")\n"
                "[ \"$count\" -gt \"$FAILURES\" ]\n",
                encoding="utf-8",
            )
            gh.chmod(0o755)
            sleep = path / "sleep"
            sleep.write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
            sleep.chmod(0o755)
            calls, args = path / "calls", path / "args"
            env = dict(os.environ, PATH=str(path) + os.pathsep + os.environ["PATH"],
                       GH_TOKEN=token, REPOSITORY="owner/repo", SOURCE_SHA="123abc",
                       SOURCE_BRANCH="feature/test", CALLS=str(calls), ARGS=str(args),
                       FAILURES=str(failures))
            result = subprocess.run(["bash", "-c", script], env=env, text=True,
                                    capture_output=True, check=False)
            call_count = len(calls.read_text().splitlines()) if calls.exists() else 0
            arguments = args.read_text().splitlines() if args.exists() else []
            return result, call_count, arguments

    def test_missing_token_fails_without_calling_github(self):
        result, calls, _ = self.run_merge("")
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(calls, 0)
        self.assertIn("AUTO_MERGE_TOKEN is not configured", result.stderr)

    def test_merges_exact_pushed_commit_and_retries_transient_failures(self):
        result, calls, args = self.run_merge("test-token", failures=2)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(calls, 3)
        self.assertEqual(args, ["api", "--method", "POST", "repos/owner/repo/merges",
                                "-f", "base=master", "-f", "head=123abc", "-f",
                                "commit_message=Merge branch feature/test into master"])

    def test_persistent_merge_failure_is_reported(self):
        result, calls, _ = self.run_merge("test-token", failures=3)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(calls, 3)
        self.assertIn("Failed to merge 123abc into master", result.stderr)


if __name__ == "__main__":
    unittest.main()
