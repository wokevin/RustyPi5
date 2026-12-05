# SPDX-License-Identifier: MIT OR Apache-2.0

"""Test protected auto-merge requests without contacting GitHub."""

import copy
import importlib.util
import json
from pathlib import Path
import subprocess
import unittest
from unittest import mock


ROOT = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location(
    "request_auto_merge", ROOT / ".github" / "scripts" / "request_auto_merge.py"
)
controller = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(controller)


def protection():
    return {
        "required_status_checks": {
            "strict": True,
            "checks": [
                {"context": name, "app_id": controller.GITHUB_ACTIONS_APP_ID}
                for name in controller.REQUIRED_CHECKS
            ],
        },
        "enforce_admins": {"enabled": True},
        "required_pull_request_reviews": {},
    }


class AutoMergeWorkflowTests(unittest.TestCase):
    def test_valid_protection_does_not_require_regression(self):
        controller.validate_protection(protection())
        self.assertFalse(any("regression" in name.lower() for name in controller.REQUIRED_CHECKS))

    def test_regression_is_not_permitted_as_a_required_classic_check(self):
        settings = protection()
        settings["required_status_checks"]["contexts"] = ["Portable regression (windows-latest)"]
        with self.assertRaisesRegex(ValueError, "Regression checks must not be required"):
            controller.validate_protection(settings)

    def test_required_jobs_match_the_workflows_and_run_on_pull_requests(self):
        workflows = ROOT / ".github" / "workflows"
        checks = {
            "build_rpi3.yml": "RPi3 kernel build",
            "build_rpi4.yml": "RPi4 kernel build",
            "codeQuality.yml": "Code Quality Checks",
            "test_unit.yml": "Unit required",
            "test_integration.yml": "Integration required",
        }
        self.assertEqual(set(checks.values()), controller.REQUIRED_CHECKS)
        for filename, name in checks.items():
            with self.subTest(filename=filename):
                content = (workflows / filename).read_text(encoding="utf-8")
                self.assertIn(f"        name: {name}\n", content)
                self.assertIn("    pull_request:\n", content)
                self.assertNotIn("paths-ignore:", content)
                if filename in ("test_unit.yml", "test_integration.yml"):
                    self.assertIn("        if: ${{ always() }}", content)
                    self.assertIn('test "$ARM_RESULT" = success', content)
                    self.assertIn('test "$PORTABLE_RESULT" = success', content)

    def test_each_required_check_must_be_bound_to_actions(self):
        for name in controller.REQUIRED_CHECKS:
            with self.subTest(name=name):
                settings = protection()
                for check in settings["required_status_checks"]["checks"]:
                    if check["context"] == name:
                        check["app_id"] = -1
                with self.assertRaisesRegex(ValueError, "Missing GitHub Actions required checks"):
                    controller.validate_protection(settings)

    def test_unsafe_protection_is_rejected(self):
        settings = protection()
        cases = []
        for section, key, value in [
            ("required_status_checks", "strict", False),
            ("enforce_admins", "enabled", False),
        ]:
            candidate = copy.deepcopy(settings)
            candidate[section][key] = value
            cases.append(candidate)
        candidate = copy.deepcopy(settings)
        candidate["required_pull_request_reviews"] = None
        cases.append(candidate)
        candidate = copy.deepcopy(settings)
        candidate["required_pull_request_reviews"]["bypass_pull_request_allowances"] = {
            "users": [{"login": "bypass"}]
        }
        cases.append(candidate)
        candidate = copy.deepcopy(settings)
        candidate["allow_force_pushes"] = {"enabled": True}
        cases.append(candidate)
        for candidate in cases:
            with self.subTest(candidate=candidate), self.assertRaises(ValueError):
                controller.validate_protection(candidate)

    def test_invalid_protection_never_requests_a_merge(self):
        with mock.patch.object(controller, "gh", return_value=json.dumps({})) as gh:
            with self.assertRaises(ValueError):
                controller.request_auto_merge("owner/repo", "feature/test")
            self.assertEqual(gh.call_count, 1)

    def pull(self, auto_merge=None, repository="owner/repo"):
        return json.dumps([{
            "number": 42, "headRepository": {"nameWithOwner": repository},
            "autoMergeRequest": auto_merge,
        }])

    def test_existing_pull_request_requests_github_auto_merge(self):
        with mock.patch.object(controller, "gh", side_effect=[
            json.dumps(protection()), self.pull(), ""
        ]) as gh:
            controller.request_auto_merge("owner/repo", "feature/test")
            self.assertEqual(gh.call_args.args, (
                "pr", "merge", "42", "--repo", "owner/repo", "--auto", "--merge"
            ))

    def test_existing_auto_merge_is_idempotent(self):
        with mock.patch.object(controller, "gh", side_effect=[
            json.dumps(protection()), self.pull(auto_merge={"enabledAt": "now"})
        ]) as gh:
            controller.request_auto_merge("owner/repo", "feature/test")
            self.assertEqual(gh.call_count, 2)

    def test_new_pull_request_is_created_before_requesting_auto_merge(self):
        with mock.patch.object(controller, "gh", side_effect=[
            json.dumps(protection()), self.pull(repository="other/fork"), "", self.pull(), ""
        ]) as gh:
            controller.request_auto_merge("owner/repo", "feature/test")
            self.assertEqual(gh.call_args_list[2].args[:2], ("pr", "create"))
            self.assertEqual(gh.call_args_list[4].args[:2], ("pr", "merge"))

    def test_api_failure_is_not_treated_as_success(self):
        with mock.patch.object(controller, "gh", side_effect=subprocess.CalledProcessError(1, "gh")):
            with self.assertRaises(subprocess.CalledProcessError):
                controller.request_auto_merge("owner/repo", "feature/test")

    def test_missing_token_is_rejected(self):
        with mock.patch.dict("os.environ", {}, clear=True):
            with self.assertRaisesRegex(ValueError, "AUTO_PR_TOKEN"):
                controller.main()


if __name__ == "__main__":
    unittest.main()
