# RustyPi5FS v1: QEMU filesystem

The QEMU PC guest now uses one dedicated **194 MiB raw GPT disk**:

| Partition | Starting LBA | Length (512-byte sectors) | Purpose |
|---|---:|---:|---|
| EFI system partition | 2048 | 131072 | FAT32; UEFI shim and kernel ELF |
| RustyPi5 root | 133120 | 262144 | Custom RustyPi5FS; programs, configuration, user data |

The custom GPT partition type is `57a01418-268e-4cb0-9e97-783acd856305`.
The disk has primary and backup GPT headers/partition arrays and a protective MBR.
The EFI boot files are `EFI\BOOT\BOOTX64.EFI` and `EFI\BOOT\KERNEL.ELF`.
The existing UEFI shim and linker are still shared with the Hyper-V work; that
platform separation is not part of this filesystem milestone.

## Creating and running the disk

From `20_timer_callbacks`, with Python 3, Rust, and QEMU installed:

```powershell
.\run-qemu.ps1
```

The launcher creates and reuses a disposable test disk at
`target\qemu-test-default\rustypi5-test.img`, with separate firmware variables,
build outputs and logs. Guest writes to this test image persist across restarts;
it is disposable and must not hold data you need to keep. The existing
`rustypi5.img` is not used by default. To use it explicitly with snapshot
protection, run `.\run-qemu.ps1 -UseExistingDisk`. Graphical boots open the
desktop; choose Terminal or press Esc for the filesystem shell. Use `-Terminal`
to start at the shell, or `-Headless` for a serial-only launch.

The launcher defaults to four virtual CPUs. CPU 0 is reserved for the kernel;
user execution requires an online secondary CPU. See [CPU and memory policy](CPU-MEMORY.md).

A missing test image is created automatically. `-CreateDisk` refuses an existing
image and is required to create the legacy image with `-UseExistingDisk`. Each
launch validates the disk layout and updates only its EFI partition with newly
built artifacts. The root is never reformatted by a normal launch. Boot-file
replacement is not transactional: interruption may require rerunning the
launcher. Do not update an image while a VM has it open.

The formatter operates on a regular image file, not a physical disk. Formatting
and image updates fail explicitly on invalid metadata or insufficient ESP space.
A mount failure is a boot error, not an empty or fabricated filesystem.

To preview the fixed QEMU x86 image layout without writing an image, from
`20_timer_callbacks` run:

```powershell
python -B .\tools\disk_image.py plan .\target\planned-test.img
```

The preview requires a nonexistent `.img` path in an existing directory and
shows sector counts and partition offsets; it does not reserve the path or
validate boot artifacts. Creation still uses exclusive creation and requires
both x86 UEFI artifacts. This is not a Pi 5 installer or a physical-drive
formatter, and its layout must not be assumed suitable for Pi firmware. A usable
Pi 5 installation workflow remains future work; physical-drive writes require
explicit approval for the specific target.

The shared kernel GPT reader can inspect occupied entries without writing and
is compiled for ARM as well as x86. It accepts the existing 512-byte-sector,
128-entry GPT format and validates the primary header, partition checksum,
bounds and overlap. It keeps up to 128 LBA pairs for overlap checks instead of
holding the full decoded table on the stack. Each index or type query scans and
validates the entire table before returning a result. Callers must prevent disk
changes across inspection and use; multiple queries are not an atomic snapshot.
It does not check the backup GPT, protective MBR, unique GUIDs or partition
contents. Other GPT layouts fail explicitly; a successful read is not proof
that a drive is safe to format. Pi 5 has an experimental, opt-in NVMe probe,
write session and untested serial installer entry point described below, but no
validated hardware installation workflow or selection among multiple NVMe drives.

`-TestName storage` selects a separate disposable test disk under
`target\qemu-test-storage`; it is created if missing and reused on later runs.
The launcher enables the reserved journal on an older test image only when its
reserved sectors are all zero. The legacy disk selected by `-UseExistingDisk`
uses snapshot mode and is not automatically upgraded. An unmarked legacy disk
mounts read-only; `mkdir`, `mkfile`, `writefile`, `append`, `rm` and `rmdir`
report that the journal is not enabled.

## Shell

```text
pwd
mkdir folder1
mkfile folder1/example.txt
writefile folder1/example.txt Hello world
cat folder1/example.txt
ls
mkdir folder1/nested
ls folder1
removedir folder1/nested
unlink folder1/example.txt
removedir folder1
ls /etc
cat /etc/os-release
cd programs
pwd
cd ..
```

The shell starts in `/home/usera`. Paths can be absolute or relative; repeated
`/`, `.` and `..` are supported. `cd` with no argument goes to `/home/usera`;
`ls` defaults to the current directory. `mkdir` creates one directory and
`mkfile` creates one empty file. Both creation commands require read, write and
search access to the parent and refuse existing names. `rm` recycles an owned
regular file and `rmdir` recycles an owned empty directory, except the current
directory. `unlink` and `removedir` permanently remove a live file or empty
directory. Deletion requires read, write and search access to the parent, and
honors its sticky bit. Files spanning more than two block-bitmap
sectors cannot be deleted in a single transaction. `mkfile` does not overwrite files or
update timestamps. `writefile <path> <text>` replaces the entire contents of an
existing writable regular file, without a trailing newline. `append <path>
<text>` appends to one. Neither creates files or supports empty text.
`truncate <path>` empties an existing writable regular file and releases its
current blocks in the same journal transaction; it does not securely erase data.
Truncation is subject to the 6 KiB existing-file write limit. The shell
trims trailing spaces and has no quoting. A command line may contain up to 8191
printable bytes; longer input is discarded instead of partially executed. A
write or final appended file can be up to 6144 bytes; larger content is rejected.
Writes stage data into newly allocated blocks and journal the inode and allocation
bitmap. Staging failures leave the old file referenced; a committed transaction may
appear after recovery even if the operation reported an error. Replacement and
truncation release the previously referenced extent in the same transaction.
Space leaked by earlier versions is not automatically recovered. An empty
file may require a free block in its inode's ordered extent range; if none exists
the write fails explicitly, even when other space is free.

`recycle <path>` and `recycle-dir <path>` are aliases for `rm` and `rmdir`.
`bin` lists numeric IDs, original parent inode IDs,
and names; `restore <id>` restores the original entry if its parent is still
accessible and no live entry has that name. `purge <id>` permanently removes a
recycled item and releases its current blocks. These operations are journaled.
Recycled items retain their parent reference, preventing its deletion until the
item is restored or purged. Only owned items can be recycled. Data is not securely
erased by purge. There are no deletion times, capacity warnings, configurable
cleanup, automatic cleanup, or space reserve yet. The listing stores the parent
inode rather than a full original path; moving that parent also changes where a
restored item appears.

`mv <source> <destination>` moves a file or directory without replacing an
existing entry. Its metadata change is journaled; errors after commit may replay
on mount. Source and destination parents require read, write and search access,
and sticky-directory ownership applies to the source. It rejects directory
cycles. Shell paths passed to `mv` cannot contain spaces because there is no quoting.

The filesystem supports spaces in names, but the shell has no quoting and its
creation commands reject spaces: `mkdir new folder` does not create two folders.
Paths are limited to 127 printable ASCII bytes and components to 63 bytes.
No globbing, pipelines, links, or executable loader is implemented yet. The QEMU shell can
interpret readable script files with `run`, using a separate session-local
script PATH; see [SCRIPTING.md](SCRIPTING.md). File loading uses the same
identity and access checks as browsing. `cat` displays text, replacing non-text/control bytes
with `.` rather than allowing a file to send arbitrary terminal escape sequences.

The initial layout is:

```text
/
  programs/                root-owned, 0750
  etc/                     root-owned, 0755
    os-release             0644
  home/                    root-owned, 0755
    usera/                 UID/GID 1000, 0700
      programs/            UID/GID 1000, 0700
      welcome.txt          UID/GID 1000, 0600
  tmp/                     root-owned, 01777
  system/                  root-owned, 0700
    private.txt            root-owned, 0600
  README.txt               root-owned, 0644
```

### Authorization

The demo session's UID/GID (1000/1000) and current directory are kernel-owned;
user syscalls cannot supply or change an identity. This is still one demo
session, **not login/account management or proof of complete kernel isolation**.

Directory access requires **both read and search** permission. File browsing
requires read permission. Owner, group, then other bits are selected without
falling back to more permissive bits. Root has no special bypass in this reader.
Listings omit inaccessible entries. Path resolution checks each directory
before traversal, including before `..`; guessed names do not bypass checks.
Direct inode-based reads, listings, and working-directory operations also check
every ancestor through the root; an accessible child cannot bypass a hidden
parent. This reader does not expose persistent file handles, so it does not yet
define handle revocation semantics. Nonexistent and unauthorized paths both
report `Path unavailable`.
`/programs` and `/system` are therefore absent from User A's root listing.
User A's private `programs` directory is visible to that user, but is initially
empty. Program grants and links are deferred; when implemented, links must
check both the link and target authorization rather than grant access themselves.

Syscalls 3/4/5/6/11/12/13/14/15/16 are provisional demo operations for
`ls`/`pwd`/`cd`/`cat`/`mkdir`/`mkfile`/`writefile`/`append`/`rm`/`rmdir`. They take a validated
user buffer and length, copied into kernel storage;
output is emitted through the kernel console and errors are reported explicitly.
These are not a finalized POSIX ABI or a file-descriptor interface.

The internal reader also supports bounded reads at a byte offset. It rechecks
inode and ancestor access even for an empty read or an offset at or beyond EOF;
reads at EOF return zero bytes. An I/O error is returned explicitly and the
output buffer may contain a partially copied prefix, which callers must discard
on error. This is a kernel-internal API, not yet a user syscall or file handle.
The existing whole-file reader still rejects an undersized buffer.

## On-disk format

All integers are little-endian. Filesystem block size is 4096 bytes; block
numbers are relative to the custom partition. CRCs use IEEE CRC-32 (as in
Python `zlib.crc32`). CRCs detect accidental corruption, not malicious tampering.

| Block(s) | Contents |
|---|---|
| 0 | Superblock in sector 0; optional journal marker in sector 1; journal in sectors 2-6 |
| 1 | Inode allocation bitmap, least significant bit first |
| 2 | Block allocation bitmap, least significant bit first |
| 3-10 | 256 inode slots of 128 bytes each |
| 11 onward | Contiguous file data extents |

The single block bitmap limits v1 to 32768 blocks (128 MiB). Directory entries
are represented by each inode's parent and name, not separate directory data
blocks. Inode IDs below `inode_count` are live entries, recycled entries, or
deleted tombstones. Parents may have higher inode IDs after a move; mount checks
that parent chains are valid and acyclic. Deleted inode slots are not reused,
so creation can still exhaust the 256 slots. This deliberately small first format
is bounded and does not require the kernel's currently tiny heap. Extents appear
in nonoverlapping inode order, including extents held by recycled files.

Superblock offsets:

| Offset | Type | Field |
|---:|---|---|
| 0 | 8 bytes | `RPI5FS01` |
| 8 | u32 | Version = 1 |
| 12 | u32 | Block size = 4096 |
| 16 | u64 | Total filesystem blocks |
| 24 | u32 | Inode high-water mark, 1-256 (includes tombstones) |
| 28 | u32 | Inode table block = 3 |
| 32 | u32 | First data block = 11 |
| 36 | u32 | Root inode = 0 |
| 40 | u32 | CRC-32 of bytes 0-39 |

Inode offsets:

| Offset | Type | Field |
|---:|---|---|
| 0 | u32 | Kind: 0 deleted tombstone, 1 directory, 2 regular file, 3 recycled file, 4 recycled directory |
| 4, 8 | u32 each | UID, GID |
| 12 | u32 | Mode bits (07777 mask) |
| 16 | u32 | Parent inode |
| 20 | u32 | Name length, 1-63 (root alone has an empty name) |
| 24 | u64 | First data block; zero for directories/empty files |
| 32 | u64 | File byte length; zero for directories |
| 40 | 64 bytes | Printable ASCII name; no `/`, `.` or `..` names |
| 104 | 20 bytes | Reserved |
| 124 | u32 | CRC-32 of bytes 0-123 |

The guest validates primary GPT checksums, every used partition's bounds and
non-overlap, version, filesystem bounds, inode CRCs, allocated metadata/data,
inode types, parent chains, names, duplicate live siblings, and file extent
overflow/overlap before mounting. GPT checksums are not authentication and this
mount validation is not yet a storage-service capability or write permission.
Inode reads check parent bounds and extent bounds; authorized ancestor traversal
is bounded and reports cycles. This
is not authentication: CRCs can be recomputed, and allocation, overlap, names,
and permissions are not fully revalidated against a changing disk after mount.
The disk must not be modified while mounted. Unknown versions/types fail rather
than being interpreted as defaults. The initial reader uses bounded, polled
primary-master IDE PIO (LBA28) for this QEMU PC configuration, with disk-error
and timeout reporting. It is not a general SATA, NVMe, virtio, Raspberry Pi, or
Hyper-V storage driver.

Pi 5 NVMe support is not yet operational. An opt-in `pi5_pcie_probe` build
feature adds a serial diagnostic for a **firmware-initialized** external PCIe
host. It checks the link and existing bus assignment, then walks the
firmware-assigned bus tree and reports discovered devices. For a directly
attached NVMe-class endpoint with firmware-enabled memory decoding, bus
mastering off, and an assigned BAR covered by the bridge and reference
non-prefetchable host window, it also reads and reports the NVMe version,
capabilities, configuration and status registers. It also reports the external
host's 64-bit DMA translation window only when the live firmware DTB identifies
the expected BCM2712 host and range. The parser accepts the prefetchable flag on
that 64-bit memory range. The DTB is mapped read-only with normal RAM attributes.
This does not verify that firmware programmed the reported DMA window. The
diagnostic supports 32-bit or
64-bit BARs below 4 GiB; other layouts are rejected. It does not initialize PCIe,
size or assign BARs, or read NVMe registers for endpoints behind bridges because
downstream BAR routing is not yet validated. It writes the host configuration
selector. With `pi5_pcie_probe` alone it issues no NVMe commands and does not
intentionally write the SSD.

This diagnostic has not been run on Pi 5 hardware. It requires the caller to
establish beforehand that the host is powered, initialized and exclusively
owned, its window matches the reference layout, configuration errors are handled,
and all endpoint DMA is quiesced before kernel entry. Finding bus mastering off
does not prove earlier DMA is complete. Register access can fault or hang even
with an active link. Enabling
the feature alone does not establish these conditions; the existing warning not
to boot this kernel on Pi 5 still applies. Build it by adding
`--features bsp_rpi5,pi5_pcie_probe` to the Pi 5 Cargo build.

An additional `pi5_nvme_identify` feature opts into polled Identify Controller
and Identify Namespace commands for namespace 1. Before issuing commands it
requires the controller to be disabled and ready-low, the firmware DMA window to
match the BCM2712 inbound BAR/remap registers, and three contiguous 4 KiB kernel
pages to translate through that window. It cleans/invalidates DMA buffers, uses
bounded timer-based waits, then disables the controller and PCI bus mastering.
The match currently requires the programmed inbound window to equal the selected
DTB range, not merely cover the DMA buffers. Raspberry Pi's
[2026-10-22 EEPROM release notes](https://github.com/raspberrypi/rpi-eeprom/blob/master/firmware-2712/release-notes.md)
report replacing the all-memory PCIe inbound window with smaller windows. Whether
that firmware leaves a window accepted by this driver is unverified; if not, the
driver rejects NVMe access before issuing commands. Do not bypass this check
without validating the actual programmed translation and each DMA buffer.
Build it explicitly with `--features pi5_nvme_identify`; this also enables the
PCIe diagnostic. This feature does not read namespace sectors.

A separate `pi5_nvme_read_sector` feature implies Identify and creates a polled
I/O queue pair for bounded, read-only sector requests. It reads namespace 1 LBA 0,
checks its MBR signature, and runs the existing primary-GPT validator across the
header and complete 128-entry table (up to 34 sector reads total). The reader
uses six contiguous 4 KiB DMA pages and bounded timer-based waits, then stops the
controller and clears bus mastering. Enable it explicitly with
`--features pi5_nvme_read_sector` only when these media reads are intended.

The opt-in `pi5_nvme_write_sector` feature adds single-sector namespace write
and flush commands to the internal filesystem adapter. Writes are restricted to
the filesystem data region passed by the caller; this is not a raw-disk
installer, is not invoked by startup, and does not keep the controller running.
The existing startup probe still stops the controller and clears bus mastering.
When this feature is enabled, it reports a validated controller serial from the
Identify response or warns if the serial cannot be used; it does not supply that
identity to the separate installer. The write path has only been cross-compiled;
it has not been exercised on an NVMe device or validated for power-loss durability.

The additional `pi5_nvme_device_access` feature exposes an explicitly invoked,
scoped namespace-1 session with raw writes; startup does not invoke it. The session
requires a controller serial and a nonzero namespace NGUID or EUI-64, rechecks
those values and capacity, and becomes unusable after an I/O failure. It refuses
access if more than one NVMe controller is found in the bounded PCI scan. An installer-
side bridge is available with the installer's `pi5-nvme` feature; the kernel does
not depend on the installer. Controller shutdown is attempted after the callback;
if it fails, subsequent NVMe access is disabled for that boot. The identifiers
are not authenticated, and exclusive ownership and quiescent DMA remain caller
requirements. This connection has not been exercised on hardware.

The separate experimental `rustypi5-installer` crate contains a generic
sector-device installation core. It formats a FAT32 boot partition containing a
caller-supplied kernel, device tree and configuration, and a 128 MiB RustyPi5FS
root seeded with the initial directories, `/etc/os-release`, `README.txt`, and
`/home/usera/welcome.txt` used by the QEMU filesystem. Its in-memory installer
test mounts the resulting root and reads the user welcome file and OS release
through the normal filesystem APIs. A separate experimental Pi root session is
described below. Neither formatting tests nor the root session's in-memory tests
prove successful boot or persistence on Pi hardware. The files are `kernel8.img`,
`rpi5.dtb`, and `config.txt`, which explicitly selects both filenames. The config
sets `os_check=0` to bypass the Pi 5 firmware's default compatible-device-tree
file check for bare-metal boot ([firmware documentation](https://www.raspberrypi.com/documentation/computers/config_txt.html#os_check)).
This shifts responsibility for selecting the correct device tree for the actual
board revision to the operator; the installer's broad model check does not verify
that revision. The core checks the project's AArch64 Image header and boot capacity, but generic callers
must validate the device tree themselves. It invalidates, flushes and reads back
both old GPT headers and the MBR before writing new contents, then flushes and
checks written sectors before publishing the new GPT. Readback does not establish
media durability. Installation destroys existing partition metadata but does
not securely erase old data; errors or power loss can leave the destination
unusable. The core requires a device-reported controller serial and namespace,
exposes the target and layout for review, and requires exact `OVERWRITE <serial>
<namespace>` confirmation before rechecking identity and geometry and writing.
The caller must hold exclusive access, display the destructive warning, and get
confirmation from a trusted operator; serial numbers and this prompt are not
administrator authentication or proof of identity. The crate now has an
experimental standalone Pi entry point, built only with `pi5-nvme`. It embeds
files specified at compile time by `RUSTYPI5_INSTALL_KERNEL` and
`RUSTYPI5_INSTALL_DTB`. The former must be the intended, prepatched Pi kernel
binary, not the installer; the latter must be an appropriate Pi 5 Model B device
tree. The entry point checks the kernel Image header and parses the device tree,
including its root compatible property, before accessing PCIe. These checks do
not prove provenance, correct translation tables, firmware compatibility, or
bootability. On serial it requires an ownership attestation, three externally
generated unique version-4 UUIDs, the probe's `READ NVME` approval, and then
shows the sole detected controller's PCI address, serial, namespace identifiers
and layout before asking for exact target-specific overwrite confirmation. It
refuses multiple detected controllers and does not provide authenticated
administrator approval. Inputs are discarded
between prompts; oversized, nonprintable or malformed received inputs cancel
installation. PL011 receive errors and software-buffer overflow also cancel
confirmation. This error handling has not been validated on Pi hardware and is
not an authentication boundary.

To build the Pi 5 kernel on Windows without Gnu Make, from `20_timer_callbacks`:

```powershell
python -B tools\build_pi5_kernel.py
```

This selects `bsp_rpi5`, compiles and patches the kernel translation tables, and
produces `target\pi5-kernel-build\rustypi5-pi5-kernel.bin`. It does not create
or modify a disk image. It needs the repository's Rust toolchain, an available
`rust-objcopy` or `llvm-objcopy`, and the translation-tool Python dependencies
(`python -m pip install -r tools\translation_tools\translation_requirements.txt`).
The build uses offline Cargo dependencies. The generic Visual Studio workspace
build does not select a BSP or bare-metal target and is not equivalent. This
kernel build does not enable the experimental NVMe probe and is not proof that
the Pi kernel boots or mounts NVMe storage.

### SD-card-free USB boot: diagnostic status

A desktop connected to the Pi 5 USB-C port is the intended installation path; it is
not implemented by the RustyPi5 installer yet. For an initial non-destructive hardware
check without an SD card, Raspberry Pi's official [USB boot tool][rpiboot] can load
its [read-only self-test][pi-self-test] into RAM. The self-test is a separate Linux-based
image, not RustyPi5. It does not write storage, EEPROM, or OTP according to its
maintainers. It displays the report on HDMI, or on a separate debug UART; it does not
provide a USB console. Its Internet test sends device metadata to Raspberry Pi; leave
Ethernet disconnected if this is not desired.

On Windows, install and build `rpiboot` and its USB driver using the official
Windows/Cygwin instructions, including their symlink requirements. The project can
prepare a separate, unsigned self-test package using the pinned [self-test release ZIP]
([upstream checksum script][self-test-download]) and [usbboot firmware archive].
From `20_timer_callbacks`, after downloading both to known local paths, run:

```powershell
python -B tools\prepare_pi5_usb_selftest.py --self-test-zip C:\path\rpi-self-test-2026-11-27.zip --bootfiles C:\path\bootfiles.bin --output target\pi5-usb-selftest
```

The builder verifies the pinned SHA-256 digests, requires a new output directory under
`target`, and does not access the Pi or any disk device. A failed extraction can leave
an explicitly reported incomplete directory; remove that specific directory before
retrying. Hash pins detect mismatches but do not authenticate the provenance of the
inputs. The package is not signed for a secure-boot-enabled Pi. From the Cygwin
environment, run `rpiboot -d` with the Cygwin path to the output directory, for example
using `cygpath` to convert the absolute Windows path. Always specify the directory:
the default mass-storage gadget exposes devices and is not this read-only test.

With Pi power disconnected, hold the Pi 5 power button while connecting a data-capable
USB-C cable from the host, as described in the upstream instructions. Use a suitable
powered USB arrangement; a desktop USB port may not supply enough power for the Pi
and NVMe. This is a hardware pre-check only, not a RustyPi5 installation or validation
of its PCIe/DMA handoff. No USB boot or hardware test has yet been performed here.

To build RustyPi5's separate, non-writing PCIe diagnostic from `20_timer_callbacks`:

```powershell
python -B tools\build_pi5_kernel.py --pcie-probe
```

The output is `target\pi5-pcie-probe-build\rustypi5-pi5-pcie-probe.bin`. It is not
yet packaged for USB boot and its output is debug UART only. Its hardware ownership,
firmware initialization and DMA prerequisites above still apply; do not boot it on
physical hardware until those prerequisites and boot memory ownership are resolved.
USB delivery, a RustyPi5 USB console, and safe NVMe installation remain future work.

[rpiboot]: https://github.com/raspberrypi/usbboot
[pi-self-test]: https://github.com/raspberrypi/usbboot/tree/master/rpi-self-test
[self-test release ZIP]: https://github.com/raspberrypi/buildroot/releases/download/rpi-self-test-2026-11-27/rpi-self-test-2026-11-27.zip
[self-test-download]: https://github.com/raspberrypi/usbboot/blob/2a2d584a5d9c292ce9f82add97a7af4a561574d3/rpi-self-test/download.sh
[usbboot firmware archive]: https://github.com/raspberrypi/usbboot/raw/2a2d584a5d9c292ce9f82add97a7af4a561574d3/firmware/bootfiles.bin

To build the experimental Pi 5 writable-root kernel instead, run:

```powershell
python -B tools\build_pi5_kernel.py --nvme-root
```

This produces `target\pi5-root-build\rustypi5-pi5-root.bin` separately from the
default kernel. Use this binary as the installer kernel payload; the default
kernel and the older read-only probe do not start a persistent filesystem session.
The installer checks the payload header but cannot tell whether this feature was
compiled in. Cross-compilation does not establish that the Pi can boot it.

With `pi5_nvme_root`, startup retains exclusive ownership of the controller and
namespace inside the scoped NVMe callback for the entire serial session. After
the existing `READ NVME` prompt, it displays the controller serial, namespace,
capacity and identifiers and requires exact `MOUNT <serial> 1` confirmation before
mounting. Mount can replay a pending journal and therefore can write to the disk.
This is local confirmation, not authentication or proof of ownership. The operator
must independently verify the target and that firmware and other agents have
stopped using the controller and its DMA. The driver rejects an enabled or
non-quiescent controller, multiple detected NVMe controllers, and unsupported
firmware PCIe configuration; it does not initialize PCIe or provide general NVMe
boot handoff.

The console provides `pwd`, `ls`, `cd`, `cat`, `mkdir`, `mkfile`, `writefile`,
`append`, `truncate`, `mv`, `rm`, `rmdir`, `recycle`, `recycle-dir`, `bin`,
`restore`, `purge`, `unlink`, and `removedir`, plus `help` and `exit`. It uses
the demo UID/GID 1000/1000, with no login or privilege isolation. Commands and their filesystem
limits are as described in the Shell section above. Input is printable ASCII up
to 8191 bytes; malformed input is rejected. On a device or journal error the
session stops, reports the error and attempts controller shutdown; a completed
journal record may be replayed on the next mount. `exit` shuts down the controller
and parks the kernel. This is a single-core serial filesystem console, not an
executable loader or general-purpose userspace, and it runs in early kernel init.
The host tests install into memory, run file operations across remounts, and
inject read, write, and flush failures. Device atomicity and flush ordering are
assumptions, not verified guarantees. No Pi boot, NVMe I/O, recovery, or reboot
persistence has been demonstrated. Do not install on a physical SSD until the
hardware path has been validated and the particular target explicitly approved.

Installer readiness still requires resolving boot memory ownership and the
firmware PCIe/NVMe handoff described above. Once those are addressed, validate a
non-destructive boot and probe before installing to a specifically identified,
disposable SSD. A successful installation must then be followed by booting the
installed system, creating and writing a file, rebooting, and reading it back;
host remount tests alone do not demonstrate hardware persistence. A controller
left enabled, bus mastering, or without the expected host configuration is
currently rejected rather than taken over.

From `20_timer_callbacks`, use the direct installer builder. It is more reliable
on this Windows checkout than the Gnu Make wrapper:

```powershell
python -B tools\build_pi5_installer.py --kernel target\pi5-root-build\rustypi5-pi5-root.bin --dtb C:\path\bcm2712-rpi-5-b.dtb --output target\rustypi5-root-installer.bin --boot-directory target\pi5-installer-boot
```

`--boot-directory` creates a new directory containing `kernel8.img` (the installer
boot binary), `rpi5.dtb` and `config.txt` for an installer boot medium. It refuses
an existing directory and writes only under `target`, not to an SD card or SSD.
The parent directory must exist; a file-write error can leave an incomplete new
boot directory, which the tool reports. The selected DTB must match the specific
board revision, and neither this directory nor its creation establishes safe boot
or firmware-initialized PCIe. The installer and installed system use the BCM2712
three-pin debug UART at 115200 baud, 8N1. Booting an installed NVMe also requires
an EEPROM boot order that includes NVMe; see the [official NVMe boot documentation](https://www.raspberrypi.com/documentation/computers/raspberry-pi.html#nvme-ssd-boot).

### Serial install and first-boot checklist

1. Prepare a separate FAT boot medium with the packaged `kernel8.img`,
   `rpi5.dtb`, and `config.txt` at its root. Choose a DTB for the actual board
   revision. Use the three-pin debug UART (not the GPIO UART), connected to a
   compatible 3.3 V serial adapter with ground shared; use 115200 baud, 8N1.
   Do not connect adapter power to the Pi. Confirm the disposable NVMe target
   independently before starting.
2. Generate three different version-4 UUIDs in advance, for example by running
   `[guid]::NewGuid()` three times in PowerShell. Enter responses one at a time
   after each prompt: `I OWN PCIE`, the disk, boot and root UUIDs, and `READ NVME`
   within its 15-second window. The ownership response is an attestation, not a
   way to make the hardware quiescent. Input is discarded between prompts.
3. Review the displayed controller, serial, namespace and partition ranges. If
   anything is unexpected, cancel instead of confirming. Only for the approved
   disposable target, enter the displayed `OVERWRITE <serial> <namespace>`
   challenge exactly. The installer reports its current stage and a count for
   every 256 content sectors written or verified; these counts do not indicate
   a completed flush. Any error after writing begins may leave the SSD unusable;
   do not interpret a stopped installer as a successful installation.
4. After the completion message, power down, remove the installer boot medium,
   and select NVMe boot using the Pi's existing EEPROM configuration. On the
   installed system, respond to `READ NVME`, review the target again, then enter
   the displayed `MOUNT <serial> 1` challenge. Mount may replay a journal and
   write to the SSD.
5. At `rustypi5>`, run `pwd`, `ls`, `mkfile install-check`,
   `writefile install-check persistence-check`, and `cat install-check`. After
   `exit`, power-cycle, repeat the read and mount confirmations, then run
   `cat install-check`; it should print `persistence-check`. `exit` shuts down
   the NVMe controller and parks the kernel; it does not power off the Pi.
   The experimental `shutdown` command flushes the root session, stops its NVMe
   controller, and requests PSCI system-off only if the live Pi 5 firmware tree
   and PSCI interface pass validation. Failure is reported instead of requesting
   power-off. This path has not yet been tested on Pi hardware and does not prove
   storage durability or full board power removal.

The command requires both existing files. It validates the AArch64 Image header,
DTB header and size, and combined boot-partition capacity before building, and
prints SHA-256 digests. The running installer additionally parses the complete
DTB and checks its root compatibility. Optional exact pins can be supplied as
`--kernel-sha256` and `--dtb-sha256`. These checks do not authenticate the
payloads or establish board-revision compatibility. Host checks are in
`tools/test_build_pi5_installer.py`. The output is a raw boot binary, not a disk
image. `--output` must name a `.bin` file under the project's existing `target`
directory; without it the builder retains its historical output name,
`target/rustypi5-nvme-installer.img`. The builder does not modify either input
payload or any physical drive.
On 2026-11-29, the installer was cross-built with the repository's Pi 5 kernel
compiled using `bsp_rpi5,pi5_nvme_filesystem_probe` and the official
`bcm2712-rpi-5-b.dtb` from
[raspberrypi/firmware@46c2fa4](https://github.com/raspberrypi/firmware/commit/46c2fa49622d28b4d48f2c536f9693831b824f8f).
The kernel parser accepted that DTB and resolved bus `0x1000000000` to physical
address `0` over `0x1000000000` bytes. Payload SHA-256: kernel
`b78f97cc229ed6b53470026bc049f2f80a7c9541b60644efe4fb4f1438f5b958`, DTB
`6c868770e2674957f1e0757c3d442c32388139c576e3eab7dd39ddc8767f1ef5`. The
resulting raw installer binary is
`target/rustypi5-nvme-installer.img` (SHA-256
`ddb1f7ee8ce421998d204493fdafdfc2bc94e98043c8bcf33adfa638923f9631`); it is
a boot payload, not a disk image. No disk image or physical drive was created or
modified. This proves cross-compilation and payload compatibility checks only:
the installer has not booted on a Pi, the live firmware DTB and PCIe/DMA behavior
remain unverified on hardware, and NVMe write/flush durability and resulting
system boot are unverified. That older kernel was only a read-only probe, not the
new experimental root kernel described above. Do not use this experimental
installer on a physical SSD until the hardware blockers are addressed. To run
the in-memory tests without disk images, from
`20_timer_callbacks`:

```powershell
cargo test --offline -p rustypi5-installer
```

The further opt-in `pi5_nvme_filesystem_probe` implies the GPT probe and runs the
existing `Filesystem::mount` validator over the same read-only sector interface.
It checks the RustyPi5FS metadata and journal state without recovery, lists root
entries visible to the demo identity (UID/GID 1000), and reads at most 256 bytes
from `/etc/os-release` using that identity's normal permission checks. It does not
expose a persistent mount or permit writes. Mount validation, listing, and file
access can read additional sectors bounded by the validated GPT and filesystem
limits. Enable it with `--features pi5_nvme_filesystem_probe` only when those
reads are intended.

The additional `pi5_nvme_model_probe` feature performs all of the above and,
using UID/GID 1000, reads GGUF v3 metadata and the bounded tensor directory from
the fixed path `/home/usera/model.gguf`. It reports model name, architecture,
declared counts, and the tensor-data start offset; a directory read error or a
data offset beyond the file length fails the probe. Metadata and directory parsing
share the reader's 64 MiB budget. This establishes only that these structures are
parseable: tensor types, byte sizes, offsets into actual tensor data, overlap,
weights and model compatibility are not validated. It does not run inference or
expose an ongoing mount. The source also supports random-access tensor reads for
future callers; this probe does not exercise that interface on the Pi. Enable this
feature only when the additional model-file reads are intended.

These features have not been run on Pi 5 hardware; they remain experimental and
must not be enabled where firmware or another agent owns the controller.
If a firmware-enumerated NVMe controller passes the DMA prerequisites, startup
asks for the exact serial-console input `READ NVME` followed by Enter; without it,
NVMe commands are skipped after a 15-second timeout. Systems without a usable
NVMe controller do not wait for confirmation. This is only a local confirmation,
not authenticated administrator approval or a deployment boundary. The separate
`pi5_pcie_probe` diagnostic still runs without that confirmation and does not
issue NVMe commands on its own. The write and device-access features include
namespace-write commands; the `pi5_nvme_root` feature invokes them only after
the target-specific root confirmation described above. Do not format or write a
physical SSD based on this groundwork. The parser's host tests can be run from

`20_timer_callbacks`:

```powershell
rustc --edition=2021 --test .\tests\nvme_namespace_tests.rs -o .\target\nvme-namespace-tests.exe
.\target\nvme-namespace-tests.exe
```

Data-content checksums, inode-slot reuse, links, per-process filesystem state,
login, and executable loading remain future work. `writefile` and `append` support
files up to 6 KiB and allocate new blocks on each replacement. Replacement frees
the formerly referenced blocks in the same metadata transaction. Blocks leaked
by older replacements are not automatically recovered.

## Write journal and recovery

A journal-enabled image has `RPI5JNL1` followed by zeros in sector 1 of block 0.
Sector 2 holds the commit header and sectors 3-6 hold up to four replacement
sectors. `mkdir` and `mkfile` log the inode bitmap, inode table sector, and
superblock, flush the log before committing it, apply the metadata, and flush before
clearing the header. The kernel replays a valid committed record before mount
validation. An I/O error invalidates the session until reboot; invalid records
stop the mount. A failed operation may appear after recovery if it was committed.
`writefile` and `append` write new data blocks and flush them before journaling
the inode and allocation bitmap metadata. Data staging failures leave the old file
referenced; an operation whose journal commit began may appear after recovery.
Deletion journals a tombstone, inode bitmap, and up to two block-bitmap sectors.
Replacement and truncation journal release of the previously referenced blocks.
A replacement fails if its old and new extents together require more than three
bitmap sectors. Released data is not securely erased. The QEMU ATA
backend permits journal writes only within the validated root partition; it is not
a storage capability.

This implementation assumes atomic 512-byte sectors and a cache flush that
reliably orders and persists previous writes. QEMU testing and fault injection
do not establish those guarantees on physical hardware. Older kernels do not
understand the journal and must not mount an image with pending recovery. CRCs
are not cryptographic authentication; this is not an isolated filesystem
service or a hardware-enforced storage capability. Do not treat it as protection
against a malicious disk, kernel, firmware, or administrator.

Run the filesystem integration suite from `20_timer_callbacks`:

```powershell
.\tests\integration\test-filesystem-integration.ps1
```

It clean-builds the guest, creates a fresh uniquely named disposable disk, runs
the disk-image and filesystem host tests, and boots QEMU for guest integration
tests. It removes its test directory afterward and never uses the default or
legacy disk. Python, Rust, QEMU, and the QEMU EDK2 firmware are required; if QEMU
is not in the default location or PATH, pass `-QemuPath <full-executable-path>`.
A failed stage terminates the suite with an error.

The guest test checks creation and deletion, multi-block writes and append,
permissions, size limits, input overflow, reboot persistence, and boot-area
preservation. On an offline copy, it simulates a staged but uncommitted
multi-block copy-on-write replacement and checks that the original file and
allocation bitmap remain unchanged. It also simulates a committed replacement
with partially applied metadata, checks replay and a second reboot, and verifies
replay and allocation bitmap cleanup for an interrupted multi-block deletion.
These are specific on-disk crash states, not tests of physical power loss or
hardware flush guarantees.

To run only the guest test on an existing prepared image, use:

```powershell
python .\tests\integration\mkdir_qemu_tests.py --qemu 'C:\Program Files\qemu\qemu-system-x86_64.exe' --image .\target\qemu-test-mkdir-validation\rustypi5-test.img
```

The guest test copies the fixture; do not use an image currently open by a VM.

The host persistence prototype uses a different, unreserved fixture journal
location; never use that fixture layout on an actual disk. To test the shared
journal's fault-injection cases:


```powershell
New-Item -ItemType Directory -Force .\target\journal-tests | Out-Null
rustc --edition=2021 --test .\tests\write_journal_tests.rs -o .\target\journal-tests\journal-tests.exe
.\target\journal-tests\journal-tests.exe
```

## Bounded storage foundation

`kernel/src/storage.rs` defines an internal sector-relative storage view. It
checks range construction, bounds every read and write, forwards flush errors,
and keeps the underlying device borrowed while the view is in use. The host
integration test uses this view with the experimental journal and verifies
that out-of-range requests do not reach the simulated device:

```powershell
New-Item -ItemType Directory -Force .\target\storage-tests | Out-Null
rustc --edition=2021 --test .\tests\integration\storage_range_tests.rs -o .\target\storage-tests\storage-tests.exe
.\target\storage-tests\storage-tests.exe
```

This view is not yet connected to a driver, filesystem, syscall, or isolated
service. Its constructor accepts bounds from trusted kernel code; it does not
select or verify a user partition and cannot protect boot data if misconfigured.
It is not a hardware isolation or process capability. A future kernel-managed
service must enforce access to the view, deny direct device access, validate
partition ownership and overlap, and define revocation and concurrent access.

## In-memory block allocation foundation

`kernel/src/filesystem/allocator.rs` provides bounded first-fit allocation and
release on a caller-owned bitmap. It rejects invalid ranges, missing reserved
blocks, double frees and fragmented allocation failures without modifying the
bitmap. This is not a persistent allocator or a file API; it does not verify
that a caller owns a block. Callers must serialize allocation, validate extent
ownership, and commit bitmap and metadata updates together with recovery.
The current v1 reader requires extents ordered by inode, so arbitrary first-fit
allocation cannot be used with v1 unchanged. The allocator does not issue TRIM:
discard requires durable deallocation and coordination against block reuse.

```powershell
New-Item -ItemType Directory -Force .\target\allocator-tests | Out-Null
rustc --edition=2021 --test .\tests\block_allocator_tests.rs -o .\target\allocator-tests\allocator-tests.exe
.\target\allocator-tests\allocator-tests.exe
```

## Tests

Host format tests (standard library only):

```powershell
python -m unittest discover -s .\tests\integration -p test_disk_image.py -v
```

The standalone Rust tests compile the **same reader source** without the kernel
harness. Point `RUSTYPI5_TEST_IMAGE` at a formatter-created image (read-only tests
use in-memory sector overlays for corruptions). Clean the test output before
each build, per the project's clean-build requirement:

```powershell
New-Item -ItemType Directory -Force .\target\filesystem-tests | Out-Null
Remove-Item .\target\filesystem-tests\filesystem-tests.exe -ErrorAction SilentlyContinue
Remove-Item .\target\filesystem-tests\filesystem-tests.pdb -ErrorAction SilentlyContinue
rustc --edition=2021 --test .\tests\integration\filesystem_tests.rs -o .\target\filesystem-tests\filesystem-tests.exe
$env:RUSTYPI5_TEST_IMAGE = (Resolve-Path .\rustypi5.img).Path
.\target\filesystem-tests\filesystem-tests.exe
```

Tests cover both GPT copies and FAT chains, exact boot-file contents, existing
image refusal, byte-for-byte root preservation during boot updates, real
filesystem output, hidden/direct-path denial, identity bit selection, malformed
metadata, extent overflow/overlap, and injected disk I/O errors.
