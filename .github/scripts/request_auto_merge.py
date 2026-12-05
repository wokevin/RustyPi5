# SPDX-License-Identifier: MIT OR Apache-2.0

"""Request a pull request auto-merge only with the required branch protection."""

import json
import os
import subprocess
import sys


REQUIRED_CHECKS = {
    "RPi3 kernel build",
    "RPi4 kernel build",
    "Code Quality Checks",
    "Unit required",
    "Integration required",
}
GITHUB_ACTIONS_APP_ID = 15368
PR_BODY = """### Description

Automatically opened to merge the pushed branch into master after the required checks pass.

Related Issue: None specified.

### Pre-commit steps

 - [ ] Tested on QEMU and real HW Rasperry Pi.
     - Not needed if it is just a README change or similar.
 - [ ] Ran `./contributor_setup.sh` followed by `./devtool ready_for_publish`
     - You'll need Python 3 and NPM installed locally.
     - If no Rust-related files were changed, `./devtool ready_for_publish_no_rust` can be used instead (faster).
     - This step is optional, but much appreciated if done.

Automated CI results are reported on this pull request; the manual steps above have not been verified.
"""


def gh(*args):
    return subprocess.run(
        ["gh", *args], check=True, text=True, stdout=subprocess.PIPE
    ).stdout


def validate_protection(protection):
    checks = protection.get("required_status_checks") or {}
    required = {
        check["context"]
        for check in checks.get("checks", [])
        if check.get("app_id") == GITHUB_ACTIONS_APP_ID
    }
    missing = REQUIRED_CHECKS - required
    if missing:
        raise ValueError("Missing GitHub Actions required checks: " + ", ".join(sorted(missing)))
    contexts = set(checks.get("contexts", [])) | {
        check["context"] for check in checks.get("checks", [])
    }
    if any(name.startswith("Portable regression (") for name in contexts):
        raise ValueError("Regression checks must not be required")
    if not checks.get("strict"):
        raise ValueError("Required checks must require branches to be up to date")
    if not (protection.get("enforce_admins") or {}).get("enabled"):
        raise ValueError("Branch protection must apply to administrators")
    reviews = protection.get("required_pull_request_reviews")
    if reviews is None:
        raise ValueError("Branch protection must require pull requests")
    allowances = reviews.get("bypass_pull_request_allowances") or {}
    if any(allowances.get(kind) for kind in ("users", "teams", "apps")):
        raise ValueError("Pull request bypass allowances must be empty")
    if (protection.get("allow_force_pushes") or {}).get("enabled"):
        raise ValueError("Force pushes to master must be disabled")


def find_pulls(repository, branch):
    pulls = json.loads(gh(
        "pr", "list", "--repo", repository, "--base", "master", "--head", branch,
        "--state", "open", "--json", "number,headRepository,autoMergeRequest",
    ))
    return [pull for pull in pulls if pull["headRepository"]["nameWithOwner"] == repository]


def request_auto_merge(repository, branch):
    if not repository or not branch or branch == "master":
        raise ValueError("Expected a repository and a non-master branch")
    protection = json.loads(gh("api", f"repos/{repository}/branches/master/protection"))
    validate_protection(protection)
    pulls = find_pulls(repository, branch)
    if len(pulls) > 1:
        raise ValueError("More than one open pull request matches the branch")
    if not pulls:
        gh(
            "pr", "create", "--repo", repository, "--base", "master", "--head", branch,
            "--title", f"Merge {branch} into master", "--body", PR_BODY,
        )
        pulls = find_pulls(repository, branch)
        if len(pulls) != 1:
            raise ValueError("Could not find the newly created pull request")
    number = str(pulls[0]["number"])
    if pulls[0]["autoMergeRequest"]:
        print(f"Auto-merge is already enabled for pull request #{number}.")
        return
    gh("pr", "merge", number, "--repo", repository, "--auto", "--merge")
    print(f"Auto-merge requested for pull request #{number}; required checks must pass.")


def main():
    if not os.environ.get("GH_TOKEN"):
        raise ValueError("AUTO_PR_TOKEN is not configured in the auto-merge environment")
    request_auto_merge(os.environ.get("REPOSITORY"), os.environ.get("SOURCE_BRANCH"))


if __name__ == "__main__":
    try:
        main()
    except (ValueError, KeyError, json.JSONDecodeError, subprocess.CalledProcessError) as error:
        print(f"Auto-merge request failed: {error}", file=sys.stderr)
        sys.exit(1)
