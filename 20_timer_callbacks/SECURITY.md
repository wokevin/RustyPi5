# RustyPi5 security: initial threat model

This document is a starting point for the security, filesystem, updater and
on-device coding assistant roadmap. It describes the QEMU x86 demo separately
from future requirements. It is not a security certification or a claim that
these protections have been implemented on physical hardware.

## Assets and goals

Protect the kernel and boot files, user data and private source code, addon
binaries and their permissions, approval records, update credentials, and
availability of the device. An administrator should be able to review changes
and retain control over what is published or installed. A coding assistant and
its generated code must not be able to change the kernel, kernel build
configuration, boot code, or firmware.

## Trust boundaries

| Boundary | Inputs and threats | Required direction |
|---|---|---|
| User code to kernel | Invalid pointers, syscalls, resource exhaustion, attempts to access supervisor memory or devices | Hardware-enforced isolation, validated requests, bounded resources, and explicit failures. Do not rely on cooperative programs. |
| Disk and devices to filesystem | Corrupt or malicious metadata, I/O errors, interrupted writes | Validate untrusted data and bounds; fail closed on errors. Before enabling writes, define durable ordering and recovery. |
| Assistant and builds to system | Generated source, dependencies, build scripts, hooks, and tests can execute unintended actions | OS-enforced non-kernel workspace restrictions, isolated execution, and least privilege; a prompt is not a security boundary. |
| Review to installation | An artifact or its requested permissions may change after review | A privileged installation path must bind approval to the exact artifact and permissions and recheck them at installation. |
| Update source to boot | Forged, incomplete, incompatible, or replayed updates | Authenticate and verify before activation; define interruption recovery, compatibility, and rollback policy. |
| Code to physical devices | Generated software could operate hardware with physical effects | Deny hazardous device access by default; any future access needs independent enforcement and appropriate physical safety controls. |
| Device to external services | Source, data, or credentials may be exposed during publishing or remote builds | Require explicit approval and scoped credentials; treat remote content and returned artifacts as untrusted. |

A privileged filesystem or update service would itself be trusted for its
assigned operations; process separation limits its authority but does not make
it infallible. The administrator, kernel, boot chain, and hardware form part of
the trust base. Physical access, a compromised administrator or signing key,
malicious firmware, and hardware attacks need separate mitigations; this
initial model does not claim to defend against them.

## Current state and limits

- The QEMU x86 demo uses a ring-3 shell and supervisor-only kernel mappings;
  user text and stack permissions and guard pages are described in
  [CPU-MEMORY.md](CPU-MEMORY.md). The demo uses shared page tables, not a
  general per-process isolation framework. These are not proofs that arbitrary
  untrusted code is safe to run.
- The QEMU filesystem checks metadata and permissions for a single kernel-owned
  demo identity. Journal-enabled disks support directory and file creation and
  bounded 6 KiB copy-on-write content replacement and append with replay, plus `rm` and `rmdir` block/tombstone deletion, under the assumptions
  in [FILESYSTEM.md](FILESYSTEM.md). There is no login or general file-writing API,
  isolated storage service, or authenticated metadata.
  CRCs detect accidental corruption, not malicious modification.
- The shell interpreter runs in the existing user address space, not in a
  separate process or sandbox; see [SCRIPTING.md](SCRIPTING.md).
- The QEMU shell's agent prototype only collects and displays a temporary
  request. It has no model, compiler, approval, installer, or protected assistant
  workspace; it does not generate or execute code.
- There is no general scheduler or executable loader in this demo. Independent
  assistant, build, filesystem, security, and updater services are future work.
- Current boot-file replacement by the host launcher is not transactional. An
  authenticated updater, verified boot chain, approval records, and rollback
  mechanism are not established by this document.
- The documented memory and filesystem milestones are QEMU x86-specific; they
  do not establish Raspberry Pi 5 or Hyper-V runtime security.

## Design requirements for future milestones

1. Keep kernel and boot modification human-controlled. Restrict assistant
   writes to explicit non-kernel workspaces and verify those restrictions at
   the OS boundary, including through build tools and filesystem aliases.
   Future accounts and authenticated credentials must have one kernel-owned
   authority shared by architectures and services; subsystems consume trusted
   session identities rather than maintaining independent account stores. This
   authority and multi-user authentication are not implemented yet.
2. Separate proposals, publication, acceptance, and installation. Require
   explicit approval for each applicable action; tests or a merged change do
   not authorize installation or privileged execution. Record toolchain and
   dependency information alongside the artifact and its permissions.
3. Extend persistent filesystem writes only after allocation, access checks,
   power-loss ordering, and recovery are defined and tested for each operation
   and target device. A failed operation must report failure; a mount error must
   not be presented as an empty disk.
4. Design updates around verified artifacts, explicit approval, recoverable
   activation, and a known-good fallback. Decide key ownership, rollback and
   filesystem migration policy before implementation; old kernels may not
   understand a migrated filesystem.
5. Enforce capabilities at use as well as grant time. Define what revocation
   means for already-open handles and running processes; if policy enforcement
   is unavailable, deny protected operations rather than silently allowing them.
6. Bound CPU, memory, storage, and execution time for untrusted workloads.
   Report exhaustion and failures; an approval is not proof of safe behavior.
7. Treat repositories, hooks, tests, generated code, disk contents, network
   messages, and update packages as untrusted. Do not send source or device
   data externally without approval.

## First verification targets

The next implementation steps should be small and reviewed independently:

- Exercise the existing filesystem permission and malformed-metadata tests,
  including explicit denial of guessed paths and propagation of I/O errors.
- Add focused tests for any new syscall or filesystem boundary before exposing
  it to user code. Test invalid buffers, permission denial, and resource limits.
- Before persistent writes or an updater are enabled, add fault-injection tests
  for interrupted operations and verify that the last committed state is
  recoverable. Define the actual storage device and its flush guarantees first.
- Before running generated code, demonstrate isolation and resource limits on
  the target platform, and verify that approval applies to the installed
  artifact, not merely its source.

These targets are not a commitment to a specific service layout, disk format,
signing policy, or target device. Those decisions need separate review.

## User buffer validation tests

The shared x86 syscall range check rejects null addresses, overflowing ranges,
and ranges outside a single permitted user region. An empty range at the end of
an otherwise permitted region remains valid. From `20_timer_callbacks`, run:

```powershell
New-Item -ItemType Directory -Force .\target | Out-Null
rustc --edition=2021 --test .\tests\user_range_tests.rs -o .\target\user-range-tests.exe
.\target\user-range-tests.exe
```

These host tests exercise the range predicate, not page tables, syscall entry,
concurrent user memory changes, or a full process isolation boundary.
