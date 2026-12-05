# RustyPi5 — Rust OS Development Playground

[![RPi 3 build](https://github.com/wokevin/RustyPi5/actions/workflows/build_rpi3.yml/badge.svg)](https://github.com/wokevin/RustyPi5/actions/workflows/build_rpi3.yml) [![RPi 4 build](https://github.com/wokevin/RustyPi5/actions/workflows/build_rpi4.yml/badge.svg)](https://github.com/wokevin/RustyPi5/actions/workflows/build_rpi4.yml) [![Unit tests](https://github.com/wokevin/RustyPi5/actions/workflows/test_unit.yml/badge.svg)](https://github.com/wokevin/RustyPi5/actions/workflows/test_unit.yml) [![Integration tests](https://github.com/wokevin/RustyPi5/actions/workflows/test_integration.yml/badge.svg)](https://github.com/wokevin/RustyPi5/actions/workflows/test_integration.yml) ![](https://img.shields.io/badge/License-MIT%20OR%20Apache--2.0-blue)

<br/>

<img src="doc/header.jpg" height="372"> <img src="doc/minipush_demo_frontpage.gif" height="372">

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

- [`20_timer_callbacks`](20_timer_callbacks/TIMER_CALLBACKS.md) contains the active RustyPi5 demo,
  kernel, AI crates, host tools, and detailed status/testing documentation.
- The numbered tutorial directories and [`X1_JTAG_boot`](X1_JTAG_boot/README.md) preserve the
  inherited tutorial series and its examples.
- [`docker`](docker/DOCKER_CONTAINERS.md) documents the container tooling used by the legacy
  tutorial workflow.
- Use [Visual Studio Code](https://code.visualstudio.com) with [Rust Analyzer](https://rust-analyzer.github.io)
  if desired; the repository also includes command-line build and test tooling.

## 🛠 System requirements and quick start

For the active QEMU demo, use a supported Rust toolchain, Python 3, and QEMU. The host test suite
supports Windows and Linux. Docker and the original toolchain described below apply to the inherited
tutorial workflows; they are not required to launch the default QEMU demo.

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

The host test dispatcher supports Windows and Linux. Some target-specific builds and legacy tutorial
tools have additional requirements; see their detailed documentation. The `python utils/devtool.py
diff` documentation generator uses PowerShell on Windows and Bash elsewhere, and requires GNU `diff`
on PATH.

[docker group]: https://docs.docker.com/engine/install/linux-postinstall/
[Rust Analyzer extension]: https://marketplace.visualstudio.com/items?itemName=matklad.rust-analyzer

### 🧰 Legacy tutorial toolchain

The original tutorial series uses Rust cross-compilation together with tools such as QEMU,
Minipush, OpenOCD and GDB. Docker containers for that inherited workflow are documented in the
[`docker`](docker/DOCKER_CONTAINERS.md) directory. These instructions describe the tutorial lineage;
they are not prerequisites for the QEMU demo quick start above.

[install_docker]: https://docs.docker.com/engine/install/#server

## 📟 Inherited tutorial: USB serial output

The following wiring and boot notes belong to the inherited Raspberry Pi 3/4 tutorial path. They do
not describe the separate experimental Pi 5 installer workflow documented in
[`FILESYSTEM.md`](20_timer_callbacks/FILESYSTEM.md).

- You can find USB-to-serial cables that should work right away at [\[1\]] [\[2\]], but many others
  will work too. Ideally, your cable is based on the `CP2102` chip.
- You connect it to `GND` and GPIO pins `14/15` as shown below.
- [Tutorial 5](05_drivers_gpio_uart) is the first where you can use it. Check it out for
  instructions on how to prepare the SD card to boot your self-made kernel from it.
- Starting with [tutorial 6](06_uart_chainloader), booting kernels on your Raspberry is getting
  _really_ comfortable. In this tutorial, a so-called `chainloader` is developed, which will be the
  last file you need to manually copy on the SD card for a while. It will enable you to load the
  tutorial kernels during boot on demand over `UART`.

![UART wiring diagram](doc/wiring.png)

[\[1\]]: https://www.amazon.de/dp/B0757FQ5CX/ref=cm_sw_r_tw_dp_U_x_ozGRDbVTJAG4Q
[\[2\]]: https://www.adafruit.com/product/954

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
