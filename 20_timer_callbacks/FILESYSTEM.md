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
protection, run `.\run-qemu.ps1 -UseExistingDisk`.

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
formatter, and its layout must not be assumed suitable for Pi firmware. Pi 5
installation and explicit approval for any physical-drive writes remain future
work.

The shared kernel GPT reader can inspect occupied entries without writing and
is compiled for ARM as well as x86. It accepts the existing 512-byte-sector,
128-entry GPT format and validates the primary header, partition checksum,
bounds and overlap. It keeps up to 128 LBA pairs for overlap checks instead of
holding the full decoded table on the stack. Each index or type query scans and
validates the entire table before returning a result. Callers must prevent disk
changes across inspection and use; multiple queries are not an atomic snapshot.
It does not check the backup GPT, protective MBR, unique GUIDs or partition
contents. Other GPT layouts fail explicitly; a successful read is not proof
that a drive is safe to format. There is still no Pi 5 NVMe backend, installer
UI, physical-drive selection or write path.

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
rmdir folder1/nested
rm folder1/example.txt
rmdir folder1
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
search access to the parent and refuse existing names. `rm` removes a regular
file and releases its current blocks; `rmdir` removes an empty directory, except
the current directory. Deletion requires read, write and search access to the
parent, and honors its sticky bit. Files spanning more than two block-bitmap
sectors cannot be deleted in a single transaction. `mkfile` does not overwrite files or
update timestamps. `writefile <path> <text>` replaces the entire contents of an
existing writable regular file, without a trailing newline. `append <path>
<text>` appends to one. Neither creates files or supports empty text. The shell
trims trailing spaces and has no quoting. A command line may contain up to 8191
printable bytes; longer input is discarded instead of partially executed. A
write or final appended file can be up to 6144 bytes; larger content is rejected.
Writes stage data into newly allocated blocks and journal the inode and allocation
bitmap. Staging failures leave the old file referenced; a committed transaction may
appear after recovery even if the operation reported an error. Replacing files
consumes additional blocks because old extents are not reclaimed. An empty
file may require a free block in its inode's ordered extent range; if none exists
the write fails explicitly, even when other space is free.

Names cannot contain spaces: `mkdir new folder` is rejected rather than creating
two folders. Paths are limited to 127 printable ASCII bytes. No globbing,
pipelines, links, or executable loader is implemented yet. The QEMU shell can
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
blocks. Inode IDs below `inode_count` are either live or deleted tombstones;
parents precede children. Deleted inode slots are not reused, so creation can
still exhaust the 256 slots. Older kernels do not understand tombstones and
cannot mount a disk containing deletions. This deliberately small first format is bounded and does not require the
kernel's currently tiny heap. Extents appear in nonoverlapping inode order.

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
| 0 | u32 | Kind: 0 deleted tombstone, 1 directory, 2 regular file |
| 4, 8 | u32 each | UID, GID |
| 12 | u32 | Mode bits (07777 mask) |
| 16 | u32 | Parent inode |
| 20 | u32 | Name length, 1-63 (root alone has an empty name) |
| 24 | u64 | First data block; zero for directories/empty files |
| 32 | u64 | File byte length; zero for directories |
| 40 | 64 bytes | ASCII name, no `/`, whitespace, `.` or `..` names |
| 104 | 20 bytes | Reserved |
| 124 | u32 | CRC-32 of bytes 0-123 |

The guest validates primary GPT checksums, every used partition's bounds and
non-overlap, version, filesystem bounds, inode CRCs, allocated metadata/data,
inode types, parent order, names, duplicate siblings, and file extent
overflow/overlap before mounting. GPT checksums are not authentication and this
mount validation is not yet a storage-service capability or write permission.
Each inode read also checks parent ordering and extent bounds, so changed or damaged metadata
cannot direct a file read outside the filesystem or create a parent cycle. This
is not authentication: CRCs can be recomputed, and allocation, overlap, names,
and permissions are not fully revalidated against a changing disk after mount.
The disk must not be modified while mounted. Unknown versions/types fail rather
than being interpreted as defaults. The initial reader uses bounded, polled
primary-master IDE PIO (LBA28) for this QEMU PC configuration, with disk-error
and timeout reporting. It is not a general SATA, NVMe, virtio, Raspberry Pi, or
Hyper-V storage driver.

Pi 5 NVMe support is not yet operational. A standalone Identify Namespace
parser validates geometry for a future 512-byte, metadata-free block reader;
it does not communicate with a controller or access a disk. PCIe initialization,
DMA mapping and coherency, NVMe queues and commands, filesystem integration,
and hardware verification are still required. Do not format or write a physical
SSD based on this groundwork. The parser's host tests can be run from
`20_timer_callbacks`:

```powershell
rustc --edition=2021 --test .\tests\nvme_namespace_tests.rs -o .\target\nvme-namespace-tests.exe
.\target\nvme-namespace-tests.exe
```

Data-content checksums, inode-slot reuse, links, per-process filesystem state,
login, and executable loading remain future work. `writefile` and `append` support
files up to 6 KiB and allocate new blocks on each replacement. Deletion releases
only the currently referenced extent; old extents from replacements are not
reclaimed, so repeated replacements still consume filesystem space.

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
Deleted data is not securely erased, and replaced extents are not reclaimed. The QEMU ATA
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
