# Local Git hooks

Enable this repository's hooks with:

```text
git config --local core.hooksPath .githooks
```

This enables both the existing staged-content `pre-commit` checks and the
`pre-push` hook. Python 3, Git, Rust and the existing host test dependencies must
be available locally.

For a non-deletion push targeting `refs/heads/master`, `pre-push` runs the existing
unit and integration suites in a temporary detached worktree at the exact commit
being pushed. Each suite must pass. Failures, unavailable tools, or cleanup
failures block the push. The original working tree and staged changes are not
used as test input or modified. The hook does not fetch model weights or run
model-dependent QEMU inference tests; the portable suites use synthetic fixtures.

Other destination branches and deletions do not run these tests. Remote branch
approval, CI builds, and deployment approval remain separate requirements. Local
hooks can be bypassed and are not an enforced remote approval boundary.

Run the same suites manually from the repository root:

```text
python -B 20_timer_callbacks\tools\run_test_suite.py unit
python -B 20_timer_callbacks\tools\run_test_suite.py integration
```
