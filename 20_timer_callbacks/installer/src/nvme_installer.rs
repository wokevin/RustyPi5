// SPDX-License-Identifier: MIT OR Apache-2.0

//! Sector-by-sector Pi 5 NVMe installation layout and formatter.
//!
//! This core does not discover devices, authenticate an administrator, validate
//! the supplied device tree, or prove that the resulting system boots. Its caller
//! must validate boot payloads, obtain exclusive access, and display the target
//! and layout before confirmation.

#![no_std]

#[path = "nvme_installer_bridge.rs"]
pub mod nvme_installer_bridge;
#[path = "nvme_installer_input.rs"]
pub mod nvme_installer_input;

/// Exclusive access to a 512-byte-sector device selected for installation.
///
/// Implementations must propagate I/O and flush failures, identify the actual
/// selected namespace, and ensure the device remains exclusively owned and does
/// not change throughout an installation. Identity is not authentication.
pub trait BlockDevice {
    /// Return current device identity; report unavailable or unreliable identity.
    fn identity(&mut self) -> Result<DeviceIdentity, &'static str>;
    /// Return the number of 512-byte sectors.
    fn sectors(&self) -> u64;
    /// Read a complete sector or report an error.
    fn read_sector(&mut self, sector: u64, output: &mut [u8; 512]) -> Result<(), &'static str>;
    /// Write a complete sector or report an error.
    fn write_sector(&mut self, sector: u64, data: &[u8; 512]) -> Result<(), &'static str>;
    /// Request durable completion of preceding writes.
    fn flush(&mut self) -> Result<(), &'static str>;
}

/// Device-reported controller serial and namespace number.
///
/// Serial must be the trimmed, nonempty printable ASCII NVMe serial number.
/// These fields identify a target for review, not a cryptographic identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeviceIdentity {
    /// Controller serial number, padded with zero bytes after its content.
    pub serial: [u8; 20],
    /// Active namespace identifier.
    pub namespace: u32,
}

impl DeviceIdentity {
    fn serial(&self) -> Result<&str, &'static str> {
        let len = self
            .serial
            .iter()
            .position(|&b| b == 0)
            .unwrap_or(self.serial.len());
        let serial = &self.serial[..len];
        if serial.is_empty()
            || self.namespace == 0
            || self.namespace == u32::MAX
            || serial[0] == b' '
            || serial[len - 1] == b' '
            || !serial.iter().all(|b| (b' '..=b'~').contains(b))
            || self.serial[len..].iter().any(|&b| b != 0)
        {
            return Err("Invalid NVMe target identity");
        }
        core::str::from_utf8(serial).map_err(|_| "Invalid NVMe target identity")
    }

    /// Validated serial number to display to the operator.
    pub fn serial_number(&self) -> Result<&str, &'static str> {
        self.serial()
    }
}

const SECTOR: u64 = 512;
const BOOT_START: u64 = 2048;
const BOOT_SECTORS: u64 = 131072;
const ROOT_START: u64 = BOOT_START + BOOT_SECTORS;
const ROOT_BLOCKS: u64 = 32768;
const ROOT_SECTORS: u64 = ROOT_BLOCKS * 8;
const RESERVED: u64 = 32;
const FAT_SECTORS: u64 = 1024;
const DATA_START: u64 = RESERVED + 2 * FAT_SECTORS;
const ROOT_TYPE: [u8; 16] = [
    0x18, 0x14, 0xa0, 0x57, 0x8e, 0x26, 0xb0, 0x4c, 0x9e, 0x97, 0x78, 0x3a, 0xcd, 0x85, 0x63, 0x05,
];
const BOOT_TYPE: [u8; 16] = [
    0x28, 0x73, 0x2a, 0xc1, 0x1f, 0xf8, 0xd2, 0x11, 0xba, 0x4b, 0x00, 0xa0, 0xc9, 0x3e, 0xc9, 0x3b,
];
const CONFIG: &[u8] =
    b"arm_64bit=1\nos_check=0\nkernel=kernel8.img\ndevice_tree=rpi5.dtb\nenable_uart=1\n";

#[derive(Clone, Copy)]
struct RootEntry {
    name: &'static [u8],
    parent: u32,
    kind: u32,
    uid: u32,
    gid: u32,
    mode: u32,
    content: &'static [u8],
}

const ROOT_ENTRIES: [RootEntry; 12] = [
    RootEntry {
        name: b"",
        parent: 0,
        kind: 1,
        uid: 0,
        gid: 0,
        mode: 0o755,
        content: b"",
    },
    RootEntry {
        name: b"programs",
        parent: 0,
        kind: 1,
        uid: 0,
        gid: 0,
        mode: 0o750,
        content: b"",
    },
    RootEntry {
        name: b"etc",
        parent: 0,
        kind: 1,
        uid: 0,
        gid: 0,
        mode: 0o755,
        content: b"",
    },
    RootEntry {
        name: b"home",
        parent: 0,
        kind: 1,
        uid: 0,
        gid: 0,
        mode: 0o755,
        content: b"",
    },
    RootEntry {
        name: b"usera",
        parent: 3,
        kind: 1,
        uid: 1000,
        gid: 1000,
        mode: 0o700,
        content: b"",
    },
    RootEntry {
        name: b"programs",
        parent: 4,
        kind: 1,
        uid: 1000,
        gid: 1000,
        mode: 0o700,
        content: b"",
    },
    RootEntry {
        name: b"tmp",
        parent: 0,
        kind: 1,
        uid: 0,
        gid: 0,
        mode: 0o1777,
        content: b"",
    },
    RootEntry {
        name: b"system",
        parent: 0,
        kind: 1,
        uid: 0,
        gid: 0,
        mode: 0o700,
        content: b"",
    },
    RootEntry {
        name: b"README.txt",
        parent: 0,
        kind: 2,
        uid: 0,
        gid: 0,
        mode: 0o644,
        content: b"RustyPi5 filesystem v1. Try ls, pwd, cd /home/usera, and cat welcome.txt.\n",
    },
    RootEntry {
        name: b"os-release",
        parent: 2,
        kind: 2,
        uid: 0,
        gid: 0,
        mode: 0o644,
        content: b"NAME=RustyPi5\nFILESYSTEM=RustyPi5FS\n",
    },
    RootEntry {
        name: b"welcome.txt",
        parent: 4,
        kind: 2,
        uid: 1000,
        gid: 1000,
        mode: 0o600,
        content: b"Welcome, User A. This is your private home directory.\n",
    },
    RootEntry {
        name: b"private.txt",
        parent: 7,
        kind: 2,
        uid: 0,
        gid: 0,
        mode: 0o600,
        content: b"Kernel-owned system storage.\n",
    },
];

/// Stable identifiers for the new GPT; all three must be distinct and nonzero.
/// Values are GPT on-disk bytes, including UUID little-endian fields.
pub struct InstallIds {
    /// Disk GUID.
    pub disk: [u8; 16],
    /// Boot partition GUID.
    pub boot: [u8; 16],
    /// Root partition GUID.
    pub root: [u8; 16],
}

/// Validated installation geometry; no device operations happen during planning.
pub struct InstallPlan<'a> {
    sectors: u64,
    kernel: &'a [u8],
    device_tree: &'a [u8],
    ids: InstallIds,
    kernel_clusters: u64,
    device_tree_clusters: u64,
}

impl<'a> InstallPlan<'a> {
    /// Validate geometry, GPT IDs, kernel header and device-tree size.
    /// Callers must also validate the device tree and payload provenance.
    pub fn new(
        sectors: u64,
        kernel: &'a [u8],
        device_tree: &'a [u8],
        ids: InstallIds,
    ) -> Result<Self, &'static str> {
        if sectors < ROOT_START + ROOT_SECTORS + 33 {
            return Err("NVMe namespace is too small for the installation layout");
        }
        if ids.disk == [0; 16]
            || ids.boot == [0; 16]
            || ids.root == [0; 16]
            || ids.disk == ids.boot
            || ids.disk == ids.root
            || ids.boot == ids.root
        {
            return Err("Installation GPT identifiers must be distinct and nonzero");
        }
        if kernel.len() > u32::MAX as usize
            || device_tree.is_empty()
            || device_tree.len() > 2 * 1024 * 1024
        {
            return Err("Invalid Pi 5 boot payload size");
        }
        nvme_installer_input::validate_pi5_kernel(kernel)?;
        let kernel_clusters = (kernel.len() as u64 + SECTOR - 1) / SECTOR;
        let device_tree_clusters = (device_tree.len() as u64 + SECTOR - 1) / SECTOR;
        if kernel_clusters + device_tree_clusters > BOOT_SECTORS - DATA_START - 2 {
            return Err("Pi 5 boot payloads exceed boot partition capacity");
        }
        Ok(Self {
            sectors,
            kernel,
            device_tree,
            ids,
            kernel_clusters,
            device_tree_clusters,
        })
    }

    /// First sector after the bounded RustyPi5FS root partition.
    pub fn root_end(&self) -> u64 {
        ROOT_START + ROOT_SECTORS
    }

    fn partition_table(&self) -> [u8; 16384] {
        let mut table = [0; 16384];
        partition(
            &mut table[0..128],
            &BOOT_TYPE,
            &self.ids.boot,
            BOOT_START,
            BOOT_SECTORS,
            b"RustyPi5 boot",
        );
        partition(
            &mut table[128..256],
            &ROOT_TYPE,
            &self.ids.root,
            ROOT_START,
            ROOT_SECTORS,
            b"RustyPi5 root",
        );
        table
    }

    fn gpt_header(&self, backup: bool, table_crc: u32) -> [u8; 512] {
        let mut header = [0; 512];
        header[..8].copy_from_slice(b"EFI PART");
        put32(&mut header, 8, 0x10000);
        put32(&mut header, 12, 92);
        put64(&mut header, 24, if backup { self.sectors - 1 } else { 1 });
        put64(&mut header, 32, if backup { 1 } else { self.sectors - 1 });
        put64(&mut header, 40, 34);
        put64(&mut header, 48, self.sectors - 34);
        header[56..72].copy_from_slice(&self.ids.disk);
        put64(&mut header, 72, if backup { self.sectors - 33 } else { 2 });
        put32(&mut header, 80, 128);
        put32(&mut header, 84, 128);
        put32(&mut header, 88, table_crc);
        let checksum = crc(&header[..92]);
        put32(&mut header, 16, checksum);
        header
    }

    fn boot_sector(&self) -> [u8; 512] {
        let mut boot = [0; 512];
        boot[..11].copy_from_slice(b"\xeb\x58\x90RUSTYPI5");
        put16(&mut boot, 11, 512);
        boot[13] = 1;
        put16(&mut boot, 14, RESERVED as u16);
        boot[16] = 2;
        boot[21] = 0xf8;
        put16(&mut boot, 24, 63);
        put16(&mut boot, 26, 255);
        put32(&mut boot, 28, BOOT_START as u32);
        put32(&mut boot, 32, BOOT_SECTORS as u32);
        put32(&mut boot, 36, FAT_SECTORS as u32);
        put32(&mut boot, 44, 2);
        put16(&mut boot, 48, 1);
        put16(&mut boot, 50, 6);
        boot[64] = 0x80;
        boot[66] = 0x29;
        put32(&mut boot, 67, 0x52504935);
        boot[71..82].copy_from_slice(b"RUSTYPI5ESP");
        boot[82..90].copy_from_slice(b"FAT32   ");
        boot[510..].copy_from_slice(&[0x55, 0xaa]);
        boot
    }

    fn fat_sector(&self, sector: u64) -> [u8; 512] {
        let mut fat = [0; 512];
        for i in 0..128u64 {
            let cluster = sector * 128 + i;
            let value = match cluster {
                0 => 0x0fff_fff8,
                1 => 0xffff_ffff,
                2 | 3 => 0x0fff_ffff,
                c if c >= 4 && c < 4 + self.kernel_clusters + self.device_tree_clusters => {
                    if c + 1 == 4 + self.kernel_clusters
                        || c + 1 == 4 + self.kernel_clusters + self.device_tree_clusters
                    {
                        0x0fff_ffff
                    } else {
                        (c + 1) as u32
                    }
                }
                _ => 0,
            };
            put32(&mut fat, i as usize * 4, value);
        }
        fat
    }

    fn visit(
        &self,
        mut emit: impl FnMut(u64, &[u8; 512]) -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        let table = self.partition_table();
        for (index, chunk) in table.chunks_exact(512).enumerate() {
            let mut sector = [0; 512];
            sector.copy_from_slice(chunk);
            emit(2 + index as u64, &sector)?;
            emit(self.sectors - 33 + index as u64, &sector)?;
        }
        let boot = self.boot_sector();
        emit(BOOT_START, &boot)?;
        emit(BOOT_START + 6, &boot)?;
        let mut info = [0; 512];
        put32(&mut info, 0, 0x4161_5252);
        put32(&mut info, 484, 0x6141_7272);
        put32(&mut info, 488, u32::MAX);
        put32(&mut info, 492, u32::MAX);
        put32(&mut info, 508, 0xaa55_0000);
        emit(BOOT_START + 1, &info)?;
        emit(BOOT_START + 7, &info)?;
        let empty = [0; 512];
        for sector in 2..RESERVED {
            if sector != 6 && sector != 7 {
                emit(BOOT_START + sector, &empty)?;
            }
        }
        for i in 0..FAT_SECTORS {
            let fat = self.fat_sector(i);
            emit(BOOT_START + RESERVED + i, &fat)?;
            emit(BOOT_START + RESERVED + FAT_SECTORS + i, &fat)?;
        }
        let mut directory = [0; 512];
        fat_entry(&mut directory[..32], b"CONFIG  TXT", 3, CONFIG.len() as u32);
        fat_entry(
            &mut directory[32..64],
            b"KERNEL8 IMG",
            4,
            self.kernel.len() as u32,
        );
        fat_entry(
            &mut directory[64..96],
            b"RPI5    DTB",
            (4 + self.kernel_clusters) as u32,
            self.device_tree.len() as u32,
        );
        emit(BOOT_START + DATA_START, &directory)?;
        let mut config = [0; 512];
        config[..CONFIG.len()].copy_from_slice(CONFIG);
        emit(BOOT_START + DATA_START + 1, &config)?;
        for (i, chunk) in self.kernel.chunks(512).enumerate() {
            let mut data = [0; 512];
            data[..chunk.len()].copy_from_slice(chunk);
            emit(BOOT_START + DATA_START + 2 + i as u64, &data)?;
        }
        for (i, chunk) in self.device_tree.chunks(512).enumerate() {
            let mut data = [0; 512];
            data[..chunk.len()].copy_from_slice(chunk);
            emit(
                BOOT_START + DATA_START + 2 + self.kernel_clusters + i as u64,
                &data,
            )?;
        }
        let data_blocks = ROOT_ENTRIES
            .iter()
            .map(|entry| (entry.content.len() as u64 + 4095) / 4096)
            .sum::<u64>();
        for offset in 0..88 {
            let mut sector = [0; 512];
            match offset {
                0 => {
                    sector[..8].copy_from_slice(b"RPI5FS01");
                    put32(&mut sector, 8, 1);
                    put32(&mut sector, 12, 4096);
                    put64(&mut sector, 16, ROOT_BLOCKS);
                    put32(&mut sector, 24, ROOT_ENTRIES.len() as u32);
                    put32(&mut sector, 28, 3);
                    put32(&mut sector, 32, 11);
                    let checksum = crc(&sector[..40]);
                    put32(&mut sector, 40, checksum);
                }
                1 => sector[..8].copy_from_slice(b"RPI5JNL1"),
                8..=15 => {
                    let first_inode = (offset - 8) * 4096;
                    for inode in 0..ROOT_ENTRIES.len() {
                        if inode >= first_inode && inode < first_inode + 4096 {
                            let relative = inode - first_inode;
                            sector[relative / 8] |= 1 << (relative % 8);
                        }
                    }
                }
                16..=23 => {
                    let first_block = (offset - 16) * 4096;
                    for block in 0..(11 + data_blocks as usize) {
                        if block >= first_block && block < first_block + 4096 {
                            let relative = block - first_block;
                            sector[relative / 8] |= 1 << (relative % 8);
                        }
                    }
                }
                24..=26 => {
                    let first_inode = (offset - 24) * 4;
                    let mut first_data_block = 11u64;
                    for (index, entry) in ROOT_ENTRIES.iter().enumerate() {
                        let blocks = (entry.content.len() as u64 + 4095) / 4096;
                        if index >= first_inode && index < first_inode + 4 {
                            let inode = &mut sector[(index - first_inode) * 128..][..128];
                            put32(inode, 0, entry.kind);
                            put32(inode, 4, entry.uid);
                            put32(inode, 8, entry.gid);
                            put32(inode, 12, entry.mode);
                            put32(inode, 16, entry.parent);
                            put32(inode, 20, entry.name.len() as u32);
                            if blocks != 0 {
                                put64(inode, 24, first_data_block);
                            }
                            put64(inode, 32, entry.content.len() as u64);
                            inode[40..40 + entry.name.len()].copy_from_slice(entry.name);
                            let checksum = crc(&inode[..124]);
                            put32(inode, 124, checksum);
                        }
                        first_data_block += blocks;
                    }
                }
                _ => {}
            }
            emit(ROOT_START + offset as u64, &sector)?;
        }
        let mut first_data_block = 11u64;
        for entry in &ROOT_ENTRIES {
            if !entry.content.is_empty() {
                for (index, chunk) in entry.content.chunks(512).enumerate() {
                    let mut sector = [0; 512];
                    sector[..chunk.len()].copy_from_slice(chunk);
                    emit(ROOT_START + first_data_block * 8 + index as u64, &sector)?;
                }
                first_data_block += (entry.content.len() as u64 + 4095) / 4096;
            }
        }
        Ok(())
    }
}

/// Installation progress reported after confirmation and device revalidation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstallProgress {
    /// Existing partition headers are about to be invalidated.
    InvalidatingPartitionHeaders,
    /// Boot, root and partition-table sectors are being written.
    WritingContents,
    /// The reported number of content sectors have been written successfully.
    ContentsWritten(u64),
    /// Written content is being read back and checked.
    VerifyingContents,
    /// The reported number of content sectors have been verified successfully.
    ContentsVerified(u64),
    /// GPT headers and the protective MBR are being published.
    PublishingPartitionHeaders,
    /// Published GPT headers and the protective MBR are being verified.
    VerifyingPartitionHeaders,
}

/// Prepared destructive installation holding an exclusive device borrow.
///
/// Present the identity, sector count, boot and root ranges, unused capacity,
/// and the destructive warning to the operator before requesting confirmation.
pub struct PreparedInstall<'device, 'kernel, D: BlockDevice> {
    device: &'device mut D,
    target: DeviceIdentity,
    plan: InstallPlan<'kernel>,
}

impl<'device, 'kernel, D: BlockDevice> PreparedInstall<'device, 'kernel, D> {
    /// Capture target identity and geometry and validate the installation layout.
    /// The caller must validate the supplied device tree and payload provenance.
    /// This does not write to the device.
    pub fn new(
        device: &'device mut D,
        kernel: &'kernel [u8],
        device_tree: &'kernel [u8],
        ids: InstallIds,
    ) -> Result<Self, &'static str> {
        let target = device.identity()?;
        target.serial()?;
        let plan = InstallPlan::new(device.sectors(), kernel, device_tree, ids)?;
        Ok(Self {
            device,
            target,
            plan,
        })
    }

    /// Identity of the selected target.
    pub fn target(&self) -> DeviceIdentity {
        self.target
    }
    /// Total number of sectors on the selected target.
    pub fn sectors(&self) -> u64 {
        self.plan.sectors
    }
    /// Boot partition sector range, end exclusive.
    pub fn boot_range(&self) -> (u64, u64) {
        (BOOT_START, BOOT_START + BOOT_SECTORS)
    }
    /// Root partition sector range, end exclusive.
    pub fn root_range(&self) -> (u64, u64) {
        (ROOT_START, self.plan.root_end())
    }

    /// Write `OVERWRITE <serial> <namespace>` into a caller-provided buffer.
    /// Display this challenge verbatim and obtain a fresh response from the operator.
    pub fn confirmation_text<'a>(&self, buffer: &'a mut [u8]) -> Result<&'a str, &'static str> {
        use core::fmt::Write;
        struct Buffer<'a> {
            bytes: &'a mut [u8],
            len: usize,
        }
        impl core::fmt::Write for Buffer<'_> {
            fn write_str(&mut self, value: &str) -> core::fmt::Result {
                let end = self.len.checked_add(value.len()).ok_or(core::fmt::Error)?;
                if end > self.bytes.len() {
                    return Err(core::fmt::Error);
                }
                self.bytes[self.len..end].copy_from_slice(value.as_bytes());
                self.len = end;
                Ok(())
            }
        }
        let mut output = Buffer {
            bytes: buffer,
            len: 0,
        };
        write!(
            &mut output,
            "OVERWRITE {} {}",
            self.target.serial()?,
            self.target.namespace
        )
        .map_err(|_| "Confirmation buffer too small")?;
        core::str::from_utf8(&output.bytes[..output.len]).map_err(|_| "Invalid confirmation text")
    }

    /// Confirm and destructively install; the confirmation must exactly match the challenge.
    ///
    /// This is not administrator authentication. The caller must display the
    /// target and overwrite warning and acquire the response from a trusted
    /// operator. Errors or power loss may leave the device unusable. Readback
    /// is not proof of durable media or a working Pi boot.
    pub fn confirm_and_install(self, confirmation: &str) -> Result<(), &'static str> {
        self.confirm_and_install_with_progress(confirmation, |_| {})
    }

    /// Install with progress notifications; callbacks must not access the device.
    ///
    /// Stage notifications precede their operations. Sector counts are emitted
    /// after every 256 successful content operations, not after the final flush.
    /// No notification indicates success; only a successful return does so.
    pub fn confirm_and_install_with_progress(
        self,
        confirmation: &str,
        mut progress: impl FnMut(InstallProgress),
    ) -> Result<(), &'static str> {
        let mut challenge = [0; 48];
        if confirmation != self.confirmation_text(&mut challenge)? {
            return Err("Installation confirmation does not match target");
        }
        if self.device.identity()? != self.target {
            return Err("Installation target identity changed after review");
        }
        install(self.device, &self.plan, &mut progress)
    }
}

fn install<D: BlockDevice>(
    device: &mut D,
    plan: &InstallPlan<'_>,
    progress: &mut impl FnMut(InstallProgress),
) -> Result<(), &'static str> {
    if device.sectors() != plan.sectors {
        return Err("Installation target geometry changed after planning");
    }
    progress(InstallProgress::InvalidatingPartitionHeaders);
    let empty = [0; 512];
    device.write_sector(1, &empty)?;
    device.write_sector(plan.sectors - 1, &empty)?;
    device.write_sector(0, &empty)?;
    device.flush()?;
    for lba in [1, plan.sectors - 1, 0] {
        let mut actual = [0; 512];
        device.read_sector(lba, &mut actual)?;
        if actual != empty {
            return Err("Partition header invalidation readback mismatch");
        }
    }
    progress(InstallProgress::WritingContents);
    let mut written = 0u64;
    plan.visit(|lba, sector| {
        device.write_sector(lba, sector)?;
        written += 1;
        if written % 256 == 0 {
            progress(InstallProgress::ContentsWritten(written));
        }
        Ok(())
    })?;
    device.flush()?;
    progress(InstallProgress::VerifyingContents);
    let mut verified = 0u64;
    plan.visit(|lba, expected| {
        let mut actual = [0; 512];
        device.read_sector(lba, &mut actual)?;
        if &actual != expected {
            return Err("Installation readback mismatch");
        }
        verified += 1;
        if verified % 256 == 0 {
            progress(InstallProgress::ContentsVerified(verified));
        }
        Ok(())
    })?;
    progress(InstallProgress::PublishingPartitionHeaders);
    let table_crc = crc(&plan.partition_table());
    let backup = plan.gpt_header(true, table_crc);
    let primary = plan.gpt_header(false, table_crc);
    device.write_sector(plan.sectors - 1, &backup)?;
    device.write_sector(1, &primary)?;
    let mut mbr = [0; 512];
    mbr[450] = 0xee;
    put32(&mut mbr, 454, 1);
    put32(
        &mut mbr,
        458,
        core::cmp::min(plan.sectors - 1, u32::MAX as u64) as u32,
    );
    mbr[510..].copy_from_slice(&[0x55, 0xaa]);
    device.write_sector(0, &mbr)?;
    device.flush()?;
    progress(InstallProgress::VerifyingPartitionHeaders);
    for (lba, expected) in [(0, &mbr), (1, &primary), (plan.sectors - 1, &backup)] {
        let mut actual = [0; 512];
        device.read_sector(lba, &mut actual)?;
        if actual != *expected {
            return Err("Installation GPT readback mismatch");
        }
    }
    Ok(())
}

fn put16(bytes: &mut [u8], offset: usize, value: u16) {
    bytes[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
}
fn put32(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}
fn put64(bytes: &mut [u8], offset: usize, value: u64) {
    bytes[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
}

fn crc(bytes: &[u8]) -> u32 {
    let mut state = !0u32;
    for byte in bytes {
        state ^= u32::from(*byte);
        for _ in 0..8 {
            state = (state >> 1) ^ (0xedb8_8320 & 0u32.wrapping_sub(state & 1));
        }
    }
    !state
}

fn partition(
    entry: &mut [u8],
    kind: &[u8; 16],
    id: &[u8; 16],
    start: u64,
    length: u64,
    name: &[u8],
) {
    entry[..16].copy_from_slice(kind);
    entry[16..32].copy_from_slice(id);
    put64(entry, 32, start);
    put64(entry, 40, start + length - 1);
    for (i, byte) in name.iter().enumerate() {
        entry[56 + 2 * i] = *byte;
    }
}

fn fat_entry(entry: &mut [u8], name: &[u8; 11], cluster: u32, length: u32) {
    entry[..11].copy_from_slice(name);
    entry[11] = 0x20;
    put16(entry, 20, (cluster >> 16) as u16);
    put16(entry, 26, cluster as u16);
    put32(entry, 28, length);
}
