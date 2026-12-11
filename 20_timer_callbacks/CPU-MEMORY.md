# Dedicated kernel CPU and reserved memory

## Current QEMU x86 behavior

`run-qemu.ps1` defaults to **four virtual CPUs** and starts graphical sessions
at the desktop; select Terminal or press Esc to reach the shell, or use
`-Terminal` to start there. It still cleans both build targets before building
and never deletes or reformats `rustypi5.img`.

At boot the kernel:

1. Checks firmware ACPI checksums and table/entry lengths.
2. Reads the executing CPU's actual xAPIC identity and validates the supported
   APIC mode/mapping. It does not assume hardware ID zero.
3. Builds a bounded table from **enabled** MADT processor entries, rejecting
   duplicates, overflow, a missing boot CPU, and unsupported enabled x2APIC entries.
   Disabled/hotplug-only processors are not treated as currently available.
4. Places the boot CPU at logical index 0 regardless of firmware entry order.
5. Starts secondary CPUs with separate bootstrap stacks. Each loads its own
   GDT/TSS and the kernel IDT before publishing an online acknowledgement.
6. Selects an online secondary CPU for the ring-3 shell. User entry explicitly
   rejects logical CPU 0 and CPUs not acknowledged online.

Logical CPU numbers are kernel indices, not APIC IDs. Boot logs show both.
Discovered and online counts are distinct. Startup errors are explicit; QEMU
startup stops on an unacknowledged secondary rather than reusing shared bootstrap
scratch with a potentially late CPU still reading it.

The boot CPU stays in kernel mode and runs a dedicated interrupt-driven service
loop after the user handoff. The one shell runs on the first online secondary.
Additional secondaries remain idle and eligible for future user tasks; their
assignment loop still polls. There is **no general scheduler, Rust async executor,
USB/HID mouse driver, or general device interrupt routing yet**.

### Kernel worker and hardware wakeups

On QEMU, IRQ masking now reads and changes the executing CPU's hardware IF flag.
Initialization keeps IRQs disabled until the IDT and local APIC are ready. The
local APIC is supervisor-only and mapped uncached. Legacy PIC interrupts and
unrelated local APIC sources are masked; this is a dedicated fixed-IPI path, not
a general IRQ-controller implementation. Vector `0xF0` acknowledges the wakeup
and increments an atomic counter; spurious vector `0xFF` returns without EOI.
Neither handler prints, allocates, nor acquires the work-queue lock.

A supervisor-owned, allocation-free FIFO holds at most 64 typed work items.
Submission publishes work under a cross-core spinlock before sending an IPI to
the discovered boot APIC ID. Full queues reject explicitly and count rejections;
a notification failure after acceptance is fatal rather than pretending work
was rejected or safely delivered. CPU 0 drains the queue with interrupts enabled.
It disables interrupts for the empty check and uses one `sti; hlt` sequence to
avoid a lost-wakeup window. Console and heap access use cross-core spinlocks on
QEMU; the existing timer queue is not connected to this worker.

Before entering ring 3, CPU 1 verifies 16 sequential work completions, each
submitted after CPU 0 publishes its idle transition, and requires the hardware
wake counter to advance for every submission. Boot also checks masked, enabled,
and nested IRQ save/restore behavior on CPU 0. Current work is a diagnostic probe,
not USB processing or a task executor. This establishes the wake/defer mechanism
that later device work and useful async scheduling can build on.

The QEMU ring-3 shell is the only tracked process, PID 1. `ps` displays the
tracked process tree with PID, parent PID, filesystem-session UID, lifecycle
state, assigned CPU, and process name. Its parent is shown as `-` because no
parent is tracked; the kernel is not presented as a process. `RUNNING` means
started and not stopped, not a sampled CPU scheduling state. `kill 1` and `exit`
transition the shell to stopped and return the core to a ring-0 halt loop. Other
PIDs are rejected. This is not a general process table or multi-process tree,
scheduler, asynchronous kill facility, or process-reclamation mechanism; in
particular, the sole shell cannot issue a command while blocked waiting for input.

To test the process listing, rejected PIDs, and both termination commands on a
fresh disposable image:

```powershell
.\run-qemu.ps1 -Smp 2 -TestName process-management -PrepareOnly -Terminal -NoModel
python .\tests\integration\process_management_qemu.py
```

A single-CPU boot is deliberately refused with a diagnostic instead of silently
running users on the kernel CPU:

```powershell
.\run-qemu.ps1 -Smp 1
```

Use the default or `-Smp 2`/`-Smp 4` for a working shell. These are QEMU virtual
CPUs scheduled by Windows, not exclusive ownership of host physical cores.
QEMU tests cover one, two, and four CPUs. Physical x86 hardware/SMT topology is
not validated: a logical processor reservation must not be described as reserving
both SMT siblings of a physical core.

## Separate kernel memory

Stacks are separate memory regions, not a way to make memory unlimited:

| Resource | Current reservation |
|---|---|
| Boot CPU kernel stack | 128 KiB allocated by the UEFI shim |
| Secondary bootstrap/kernel stack | 128 KiB per supported secondary, page-aligned |
| Supervisor syscall-entry stack | 32 KiB per supported CPU, page-aligned, own TSS |
| Kernel heap | 1 MiB page-aligned static backing, replacing the dummy address range |
| Demo user stack | 16 KiB, user-readable/writable, non-executable |
| User stack guards | One unmapped 4 KiB page on each side |

The x86 capacity remains 64 CPUs, so static reservations include stacks for
currently absent CPUs. This costs about 8 MiB for secondary stacks plus 2 MiB for
supervisor-entry stacks. It is intentionally bounded; a future physical frame
allocator can reserve on demand without taking memory from users.

The image loader reserves kernel static storage as part of ELF load segments;
these regions are not borrowed from the user region. The AP bootstrap scratch
page at physical `0x7000` is now also represented in the ELF memory layout so the
loader reserves it before exiting firmware boot services. The trampoline lives
at `0x8000` as before.

Kernel heap, stacks, and descriptor tables remain supervisor-only in the shared
page tables. User text is read-only/executable; the user stack is writable/NX.
The page tables are prepared once by the boot CPU before secondary startup, not
rebuilt concurrently by user CPUs. Each CPU enables its own NX/write-protection
state before entering the user image.

There is currently **no user memory-allocation syscall**, so users cannot consume
this kernel heap through a user allocator. Future user allocation must use a
separate pool/budget and enforce limits before granting memory. This change does
not yet implement user quotas, an emergency reserve, reclamation, or out-of-memory
recovery. Kernel code can still exhaust its own fixed heap. Kernel stacks are
reserved and separate but do not yet have unmapped guards or dedicated double-fault
stacks; this is not a claim of comprehensive memory-exhaustion/overflow safety.

Syscalls and faults still run privileged code locally on the user CPU, using its
own supervisor entry stack. The reserved CPU is for independent kernel services,
not a claim that no kernel instruction ever executes elsewhere. Current filesystem
and console syscalls are still synchronous on the calling CPU.

## Hardware boundaries

This milestone is validated on **QEMU x86**, not physical Pi 5. The Pi BSP uses
fixed candidate CPU affinities rather than discovering the live firmware topology.
AArch64 boot now preserves the firmware's initial x0 argument, which may be a
physical device-tree address under the applicable boot protocol. The value is not
yet validated, mapped, reserved, or parsed at boot. The kernel now includes a
bounded, allocation-free flattened device-tree reader for an already accessible
slice. It checks the header, block boundaries and token structure. Its separate
compatible-node scan validates compatible string lists and status values across
the entire tree, excludes nodes with disabled ancestors, and returns a node name
and tree-local ordinal rather than a device address. It has been tested on
synthetic data and generated QEMU ARM `virt` data, not a Pi 5 tree. It does not
apply reservations, resolve overlays or dependencies, or interpret addresses,
interrupts and phandles. A match does not establish that device access is safe.
Real Pi 5 work still requires safely mapping and reserving the firmware blob,
interpreting its bus mappings and device properties, verifying CPU release, and
wiring its interrupt controller and RP1/USB platform support. Pi 5 hardware
support is not established. Hyper-V uses shared x86 code but has not been
runtime-tested here.

For Pi 5 diagnostics, the BSP now selects the BCM2712 debug UART on the
three-pin UART connector rather than RP1 UART0, and no longer writes RP1 using
the incompatible Pi 3/4 GPIO driver. It assumes firmware has configured the
pins and the 9.216 MHz UART clock described by the
[BCM2712 device tree](https://github.com/raspberrypi/linux/blob/rpi-6.12.y/arch/arm64/boot/dts/broadcom/bcm2712.dtsi);
the configured serial format is 115200 baud, 8N1. This path has not been tested
on a physical Pi. It does not initialize RP1, PCIe, NVMe or USB. An opt-in
firmware-initialized PCIe endpoint diagnostic exists; its assumptions and risks
are documented in `FILESYSTEM.md`. The boot stack is now placed after the
kernel's other reserved memory rather than in physical
0 through 0x7ffff, which the linked BCM2712 device tree reserves for firmware.
The Pi 5 image now starts with an AArch64 Image header declaring the entire
kernel footprint through the boot stack, including BSS, heap and stacks omitted
from the raw image. A bootloader following that protocol must leave this span
free, but the Pi firmware's handling of this image and its actual memory map
have not been verified. The kernel still requires loading at physical 0x80000;
it does not support relocation. Before clearing BSS, Pi 5 startup requires a
firmware-supplied, 8-byte-aligned DTB in the first GiB of RAM above the kernel,
checks its magic and bounded size, and rejects reservation-map entries that
intersect the kernel footprint. On failure it attempts a diagnostic on the
debug UART and parks. This assumes firmware supplied an accessible DTB address;
an inaccessible address can fault before a diagnostic. It does not validate
RAM ownership, the full DTB structure, `/reserved-memory` nodes, or other
firmware allocations, and cannot undo an overlap that occurred during image
loading. A valid DTB outside this conservative address range is rejected.
Before a hardware installer trial, establish that the actual firmware supplies
accessible memory for the entire loaded and reserved image, the DTB, and the
kernel's DMA buffers without overlapping firmware-owned regions. The installer
uses the same early boot path; successful cross-compilation or a header check does
not establish that handoff. The primary entry also parks unless it starts at EL2.
The linked Pi 5 image's stack was at physical 0x1210000 through 0x128ffff in
an earlier build; its address can change. An ARM QEMU Pi 3 test checks the
active stack mapping and unmapped guard, not Pi 5 firmware ownership.
The Pi 5 CPU table and SMC PSCI conduit now follow the reference BCM2712 tree;
ARM secondary release passes a physical entry address and each secondary derives
its own bounded stack slot from MPIDR. These choices have not been verified on Pi
5 hardware or against its live firmware tree. **Do not boot this kernel on Pi 5
yet:** boot memory ownership and firmware handoff, including the exception level
at secondary entry, remain unverified.

From `20_timer_callbacks`, run the parser's host tests and, separately, its
QEMU-generated tree test (the generated file is disposable):

```powershell
rustc --edition=2021 --test .\tests\device_tree_tests.rs -o .\target\device-tree-tests.exe
.\target\device-tree-tests.exe
& 'C:\Program Files\qemu\qemu-system-aarch64.exe' -M 'virt,dumpdtb=target\device-tree-test-qemu.dtb' -cpu cortex-a57 -m 256M -display none
$env:RUSTYPI5_TEST_DTB = (Resolve-Path .\target\device-tree-test-qemu.dtb).Path
.\target\device-tree-tests.exe --ignored
```

Pi 5 USB support is required alongside NVMe, but is not implemented. The
[Raspberry Pi 5 device tree](https://github.com/raspberrypi/linux/blob/rpi-6.12.y/arch/arm64/boot/dts/broadcom/bcm2712-rpi-5-b.dts)
enables two [RP1 DWC3 host controllers](https://github.com/raspberrypi/linux/blob/rpi-6.12.y/arch/arm64/boot/dts/broadcom/rp1.dtsi),
not the Pi 3's DWC2 controller. Supporting them needs verified RP1 access, DWC3
host setup, xHCI queues and DMA, USB enumeration and class drivers. Keyboard,
mouse and USB storage each need their own class support; USB storage also needs
the filesystem connected to a suitable block-device backend. None of those
paths are established on Pi 5, and the existing Pi 3 DWC2 code does not perform
USB transfers or device enumeration. Controller and DMA setup must be validated
before attaching it to real devices.

Only QEMU's reserved CPU enables hardware interrupts for the worker. The shell
CPU still enters ring 3 with IF clear, and its synchronous input syscall polls
PS/2 and serial input. The generic x86 IRQ manager and timer interrupt support
remain stubs. AArch64 reports the actual IRQ mask bit; its mask and nested
restore behavior was checked on QEMU Pi 3, not physical hardware. Non-QEMU x86
uses a simulated mask and does not provide hardware interrupt exclusion. Device
interrupt routing, DMA ownership, USB enumeration and an async executor must be
implemented and validated separately; this milestone does not make those paths
operational.

## Validation

From `20_timer_callbacks`, clean-build and prepare the disk first:

```powershell
.\run-qemu.ps1 -PrepareOnly
python .\tests\integration\cpu_boot_smoke.py
```

The boot test starts its own headless QEMU instances, checks monitor responsiveness,
confirms topology/CPU placement, checks live per-CPU TSS and entry-stack addresses,
walks guest page tables for kernel/user permissions, user-stack guards and uncached
APIC access, requires 16 cross-core hardware wakeups, checks that CPU 0 sleeps
privileged with IF enabled, types filesystem commands through the emulated PS/2
keyboard, then shuts down each VM.
It checks that the persistent disk image is unchanged. Logs are retained under
`target\cpu-boot-tests`; temporary firmware variable copies are removed.

Topology parser/policy tests compile the same source without the kernel harness:

```powershell
New-Item -ItemType Directory -Force .\target\topology-tests | Out-Null
Remove-Item .\target\topology-tests\topology-tests.exe -ErrorAction SilentlyContinue
Remove-Item .\target\topology-tests\topology-tests.pdb -ErrorAction SilentlyContinue
rustc --edition=2021 --test .\tests\topology_tests.rs -o .\target\topology-tests\topology-tests.exe
.\target\topology-tests\topology-tests.exe
```

Tests cover nonzero boot IDs, sparse/unordered IDs, disabled/hotplug-only entries,
duplicates, capacity overflow, malformed entries, unsupported x2APIC, offline CPUs,
and refusal to place users on the dedicated kernel CPU.

Queue tests compile the kernel's queue source directly:

```powershell
New-Item -ItemType Directory -Force .\target\interrupt-tests | Out-Null
Remove-Item .\target\interrupt-tests\interrupt-tests.exe -ErrorAction SilentlyContinue
Remove-Item .\target\interrupt-tests\interrupt-tests.pdb -ErrorAction SilentlyContinue
rustc --edition=2021 --test .\tests\interrupt_tests.rs -o .\target\interrupt-tests\interrupt-tests.exe
.\target\interrupt-tests\interrupt-tests.exe
```

These cover empty/FIFO behavior, repeated wraparound, full-queue rejection without
losing accepted work, rejection accounting, and zero-capacity safety. Host tests
do not execute privileged interrupt instructions; the live QEMU checks do.
