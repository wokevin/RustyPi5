# RustyPi5 — Rust OS Development Playground

[![RPi 3 build](https://github.com/wokevin/RustyPi5/actions/workflows/build_rpi3.yml/badge.svg)](https://github.com/wokevin/RustyPi5/actions/workflows/build_rpi3.yml) [![RPi 4 build](https://github.com/wokevin/RustyPi5/actions/workflows/build_rpi4.yml/badge.svg)](https://github.com/wokevin/RustyPi5/actions/workflows/build_rpi4.yml) [![Unit tests](https://github.com/wokevin/RustyPi5/actions/workflows/test_unit.yml/badge.svg)](https://github.com/wokevin/RustyPi5/actions/workflows/test_unit.yml) [![Integration tests](https://github.com/wokevin/RustyPi5/actions/workflows/test_integration.yml/badge.svg)](https://github.com/wokevin/RustyPi5/actions/workflows/test_integration.yml) ![](https://img.shields.io/badge/License-MIT%20OR%20Apache--2.0-blue)

## About RustyPi5

RustyPi5 is a personal operating-system development playground written primarily in Rust. It
retains an extensive Raspberry Pi tutorial codebase, but active work has moved beyond the original
tutorial scope. The current focus is a QEMU x86 demo, experimental Raspberry Pi 5 storage/boot
work, and an on-device AI foundation. This is a work in progress, not a general-purpose OS or a
complete coding assistant.

The repository's **direct fork source** is the [Rust Embedded Raspberry Pi OS tutorials]
repository. That tutorial lineage itself acknowledges its earlier starting point in Zoltan
Baldaszti's [bare-metal RPi3 C tutorials]. The inherited tutorial material and its credits remain
part of this repository; the status below describes RustyPi5 changes, not claims about the upstream
project.

## Current project status — 2026-12-05

- **QEMU x86 demo:** boots a custom kernel and shell, supports ring-3 execution on an eligible
  secondary CPU, and provides a journaled demo filesystem on a disposable GPT disk. Filesystem
  operations, CPU/memory behavior, and the test workflow are documented under
  [`20_timer_callbacks`](20_timer_callbacks/FILESYSTEM.md).
- **AI foundation:** bounded GGUF v3 metadata and tensor parsing, streamed tokenizer arrays,
  caller-buffered vocabulary loading, experimental SentencePiece-style tokenization, scalar Q4_0
  and Q8_0 compute primitives, and a Llama metadata/tensor-inventory compatibility gate exist.
  This is not yet a model-backed inference runtime: `agent ask` cannot answer, and generation,
  code compilation, approval-bound installation, and enforced assistant workspace restrictions
  are not implemented. See [AI and shell status](20_timer_callbacks/SCRIPTING.md).
- **Raspberry Pi 5:** experimental NVMe probing, a read-only model-partition path, and an opt-in
  installer code path exist. They do not amount to a validated general Pi 5 installation/update
  workflow. See [filesystem and installer details](20_timer_callbacks/FILESYSTEM.md).
- **Not implemented:** general process isolation/scheduling, a general executable loader, secure
  updates, artifact-bound approvals, and the complete OS-enforced protections required for running
  generated add-ons. The detailed [security roadmap](20_timer_callbacks/SECURITY.md) distinguishes
  existing demo behavior from future requirements.

The QEMU demo, Raspberry Pi builds, and experimental installer are separate target configurations;
a passing build for one is not evidence that another target has the same runtime capabilities.

## Repository map

- [`20_timer_callbacks`](20_timer_callbacks/TIMER_CALLBACKS.md) is the repository's only numbered
  top-level directory; it contains the active RustyPi5 demo, kernel, AI crates, host tools, and
  detailed status/testing documentation.
- [`X1_JTAG_boot`](X1_JTAG_boot/README.md) is a separate inherited tutorial extra.
- [`docker`](docker/DOCKER_CONTAINERS.md) documents the container tooling used by the legacy
  tutorial workflow.
- Use [Visual Studio Code](https://code.visualstudio.com) with [Rust Analyzer](https://rust-analyzer.github.io)
  if desired; the repository also includes command-line build and test tooling.

## 🛠 System requirements and quick start

For the active QEMU demo, use a supported Rust toolchain, Python 3, and QEMU. The host test suite
supports Windows and Linux. Docker is optional and is only relevant to the inherited tutorial
toolchain workflows.

### 🚀 Run the QEMU demo and host tests

Install Rust using the repository's [rust-toolchain.toml](rust-toolchain.toml), Python 3 and QEMU.
Install the host Python dependencies from the repository root (a virtual environment is recommended):

```powershell
python -m pip install -r requirements.txt
```

From `20_timer_callbacks`, launch the demo:

```powershell
.\run-qemu.ps1
```

The launcher creates or reuses its dedicated disposable test disk by default. See
[`FILESYSTEM.md`](20_timer_callbacks/FILESYSTEM.md) before selecting any non-default disk.

Run host test groups from `20_timer_callbacks`:

```powershell
python -B tools\run_test_suite.py unit
python -B tools\run_test_suite.py integration
python -B tools\run_test_suite.py regression
```

The host test dispatcher supports Windows and Linux. Some target-specific builds have additional
requirements; see their detailed documentation.

### Branches and automatic merges

Branch pushes request a pull request and GitHub auto-merge into `master`. GitHub must require the
RPi3 and RPi4 builds, code quality, unit tests and integration tests to pass before merging.
Regression tests still run but do not block merging. Failed, cancelled, or missing required checks
block the merge; a later push or rerun can supply passing results. The unit and integration gates
also fail if a constituent job is skipped. GitHub treats a directly skipped required job as passing,
so keep the required gate jobs unconditional. Conflicts, reviews, out-of-date branches, disabled
Actions, and other protection rules can also block merging.

Before enabling this workflow:

1. Remove the old repository secret `AUTO_MERGE_TOKEN`; older branches may contain the old direct
   merge workflow. Do not store the replacement token as a repository or organization secret.
2. Protect `master` with a classic branch protection rule requiring pull requests, up-to-date
   branches, and these GitHub Actions checks: `RPi3 kernel build`, `RPi4 kernel build`,
   `Code Quality Checks`, `Unit required`, and `Integration required`. Bind each required check
   to GitHub Actions. Apply the rule to administrators, disallow bypass and force pushes, and do
   not require regression. Enable GitHub auto-merge and merge commits in repository settings.
   Repository rulesets must not permit bypass either.
3. Create an Actions environment named `auto-merge` and restrict its deployment branches to
   `master` only. Put `AUTO_PR_TOKEN` in that environment, not in repository secrets. Use a
   fine-grained token limited to this repository with Contents and Pull requests read/write and
   Administration read permissions. Its account must be able to create and auto-merge pull
   requests but must not be able to bypass branch protection. Never share or commit the token.
4. Install both merge workflows on `master`. Branches must contain the credential-free
   `Branch merge request signal` workflow; update older branches from `master` before pushing.
   Verify the setup with a test branch, including a failed required check, before relying on it.

The controller checks classic branch protection before requesting auto-merge. It does not configure
GitHub settings, and cannot compensate for a misconfigured environment, bypass, or other rules.
Enable GitHub's automatic branch updates or update an out-of-date branch manually. For local
tracking of `master` while pushing to the branch of the same name, set `push.default` to `current`
in this repository and set the branch's upstream to `origin/master`.

[docker group]: https://docs.docker.com/engine/install/linux-postinstall/
[Rust Analyzer extension]: https://marketplace.visualstudio.com/items?itemName=matklad.rust-analyzer

The original tutorial material, JTAG extra, and Docker setup are inherited content, not the active
RustyPi5 quick-start path. The current top-level numbered directory is `20_timer_callbacks`;
`X1_JTAG_boot` is a separate legacy extra. See the [Rust Embedded Raspberry Pi OS tutorials]
repository for its original hardware and toolchain instructions.

## 🙌 Lineage and acknowledgements

This RustyPi5 repository is a fork of the [Rust Embedded Raspberry Pi OS tutorials]. That tutorial
project credits
[Andre Richter](https://github.com/andre-richter) and notes that its own original starting point
was [Zoltan Baldaszti's bare-metal RPi3 tutorials in C](https://github.com/bztsrc/raspi3-tutorial).
These links preserve both the direct fork source and the tutorial lineage that preceded it.

[Rust Embedded Raspberry Pi OS tutorials]: https://github.com/rust-embedded/rust-raspberrypi-OS-tutorials
[bare-metal RPi3 C tutorials]: https://github.com/bztsrc/raspi3-tutorial

### Inherited tutorial translations

The Chinese and Spanish files preserve translations of the original tutorial README. Their notices
at the top point readers to this English README for current RustyPi5 status.

 - **Chinese**
   - [@colachg] and [@readlnh].
 - **Spanish**
   - [@zanezhub].

[@colachg]: https://github.com/colachg
[@readlnh]: https://github.com/readlnh
[@zanezhub]: https://github.com/zanezhub

## License

Licensed under either of

- Apache License, Version 2.0, ([LICENSE-APACHE](LICENSE-APACHE) or <https://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or <https://opensource.org/licenses/MIT>)

at your option.

The copyright check accepts an existing dated copyright notice or an
`SPDX-License-Identifier: MIT OR Apache-2.0` notice in checked source files.
Existing copyright years do not need to be updated annually.

### Contribution

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in the
work by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any
additional terms or conditions.
