// SPDX-License-Identifier: MIT OR Apache-2.0

//! In-memory installer tests; no image files or physical devices are used.

#[path = "../../kernel/src/filesystem.rs"]
mod filesystem;

use rustypi5_installer::{
    BlockDevice, DeviceIdentity, InstallIds, InstallPlan, InstallProgress, PreparedInstall,
};
use std::collections::BTreeMap;

const SECTORS: u64 = 133120 + 262144 + 2048;
const DTB: &[u8] = &[0xa5; 1300];

fn kernel_payload(len: usize) -> Vec<u8> {
    let mut kernel: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
    kernel[..64].fill(0);
    kernel[..4].copy_from_slice(&0x1400_0010u32.to_le_bytes());
    kernel[8..16].copy_from_slice(&0x80000u64.to_le_bytes());
    let image_size = ((len as u64 + 0xffff) & !0xffff).max(0x10000);
    kernel[16..24].copy_from_slice(&image_size.to_le_bytes());
    kernel[24..32].copy_from_slice(&6u64.to_le_bytes());
    kernel[56..60].copy_from_slice(&0x644d_5241u32.to_le_bytes());
    kernel
}

struct MemoryDevice {
    sectors: u64,
    data: BTreeMap<u64, [u8; 512]>,
    writes: usize,
    flushes: usize,
    fail_write: Option<usize>,
    fail_flush: Option<usize>,
    fail_read: Option<u64>,
    corrupt_read: Option<u64>,
    corrupt_read_after_writes: Option<(u64, usize)>,
    drop_write: Option<u64>,
    identity: DeviceIdentity,
    identity_reads: usize,
    change_identity: bool,
    change_geometry: bool,
    fail_identity: bool,
}

impl MemoryDevice {
    fn new() -> Self {
        Self {
            sectors: SECTORS,
            data: BTreeMap::new(),
            writes: 0,
            flushes: 0,
            fail_write: None,
            fail_flush: None,
            fail_read: None,
            corrupt_read: None,
            corrupt_read_after_writes: None,
            drop_write: None,
            identity: DeviceIdentity {
                serial: *b"SERIAL-123\0\0\0\0\0\0\0\0\0\0",
                namespace: 1,
            },
            identity_reads: 0,
            change_identity: false,
            change_geometry: false,
            fail_identity: false,
        }
    }
}

impl BlockDevice for MemoryDevice {
    fn identity(&mut self) -> Result<DeviceIdentity, &'static str> {
        self.identity_reads += 1;
        if self.fail_identity {
            return Err("injected identity failure");
        }
        if self.change_identity && self.identity_reads > 1 {
            return Ok(DeviceIdentity {
                namespace: 2,
                ..self.identity
            });
        }
        Ok(self.identity)
    }
    fn sectors(&self) -> u64 {
        if self.change_geometry && self.identity_reads > 1 {
            self.sectors - 1
        } else {
            self.sectors
        }
    }
    fn read_sector(&mut self, sector: u64, output: &mut [u8; 512]) -> Result<(), &'static str> {
        if sector >= self.sectors {
            return Err("read out of bounds");
        }
        if self.fail_read == Some(sector) {
            return Err("injected read failure");
        }
        *output = *self.data.get(&sector).unwrap_or(&[0; 512]);
        if self.corrupt_read == Some(sector)
            || self
                .corrupt_read_after_writes
                .map_or(false, |(lba, writes)| {
                    sector == lba && self.writes >= writes
                })
        {
            output[0] ^= 1;
        }
        Ok(())
    }
    fn write_sector(&mut self, sector: u64, data: &[u8; 512]) -> Result<(), &'static str> {
        if sector >= self.sectors {
            return Err("write out of bounds");
        }
        if self.fail_write == Some(self.writes) {
            return Err("injected write failure");
        }
        self.writes += 1;
        if self.drop_write != Some(sector) {
            self.data.insert(sector, *data);
        }
        Ok(())
    }
    fn flush(&mut self) -> Result<(), &'static str> {
        self.flushes += 1;
        if self.fail_flush == Some(self.flushes) {
            return Err("injected flush failure");
        }
        Ok(())
    }
}

impl filesystem::SectorRead for MemoryDevice {
    fn sectors(&self) -> u64 {
        self.sectors
    }
    fn read_sector(&mut self, sector: u64, output: &mut [u8; 512]) -> Result<(), &'static str> {
        BlockDevice::read_sector(self, sector, output)
    }
}

impl filesystem::pi5_root_session::RootDevice for MemoryDevice {
    fn sectors(&self) -> u64 {
        self.sectors
    }
    fn read_sector(&mut self, sector: u64, output: &mut [u8; 512]) -> Result<(), &'static str> {
        BlockDevice::read_sector(self, sector, output)
    }
    fn write_sector(&mut self, sector: u64, data: &[u8; 512]) -> Result<(), &'static str> {
        BlockDevice::write_sector(self, sector, data)
    }
    fn flush(&mut self) -> Result<(), &'static str> {
        BlockDevice::flush(self)
    }
}

fn ids() -> InstallIds {
    InstallIds {
        disk: [1; 16],
        boot: [2; 16],
        root: [3; 16],
    }
}

fn install(device: &mut MemoryDevice, kernel: &[u8]) -> Result<(), &'static str> {
    PreparedInstall::new(device, kernel, DTB, ids())?.confirm_and_install("OVERWRITE SERIAL-123 1")
}

fn u32_at(data: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(data[offset..offset + 4].try_into().unwrap())
}

fn crc(data: &[u8]) -> u32 {
    let mut value = !0u32;
    for &byte in data {
        value ^= byte as u32;
        for _ in 0..8 {
            value = (value >> 1) ^ (0xedb8_8320 & 0u32.wrapping_sub(value & 1));
        }
    }
    !value
}

#[test]
fn install_produces_mountable_populated_root_and_boot_files() {
    let kernel = kernel_payload(1300);
    let plan = InstallPlan::new(SECTORS, &kernel, DTB, ids()).unwrap();
    assert_eq!(plan.root_end(), 133120 + 262144);
    let mut device = MemoryDevice::new();
    device.data.insert(133120 + 2, [0xff; 512]);
    device.data.insert(133120 + 25, [0xff; 512]);
    install(&mut device, &kernel).unwrap();
    assert_eq!(device.flushes, 3);
    assert_eq!(&device.data[&0][510..], &[0x55, 0xaa]);
    assert_eq!(device.data[&(133120 + 2)], [0; 512]);
    assert_eq!(u32_at(&device.data[&(133120 + 25)], 0), 1);
    let mut table = Vec::new();
    for index in 0..32 {
        assert_eq!(
            device.data[&(2 + index)],
            device.data[&(SECTORS - 33 + index)]
        );
        table.extend_from_slice(&device.data[&(2 + index)]);
    }
    for lba in [1, SECTORS - 1] {
        let mut header = device.data[&lba];
        assert_eq!(&header[..8], b"EFI PART");
        assert_eq!(u32_at(&header, 88), crc(&table));
        let checksum = u32_at(&header, 16);
        header[16..20].fill(0);
        assert_eq!(checksum, crc(&header[..92]));
    }
    let fat = &device.data[&(2048 + 32)];
    assert_eq!(*fat, device.data[&(2048 + 32 + 1024)]);
    assert_eq!(u32_at(fat, 4 * 3), 0x0fff_ffff);
    assert_eq!(u32_at(fat, 4 * 4), 5);
    assert_eq!(u32_at(fat, 4 * 5), 6);
    assert_eq!(u32_at(fat, 4 * 6), 0x0fff_ffff);
    assert_eq!(u32_at(fat, 4 * 7), 8);
    assert_eq!(u32_at(fat, 4 * 8), 9);
    assert_eq!(u32_at(fat, 4 * 9), 0x0fff_ffff);
    let config =
        b"arm_64bit=1\nos_check=0\nkernel=kernel8.img\ndevice_tree=rpi5.dtb\nenable_uart=1\n";
    assert_eq!(
        &device.data[&(2048 + 32 + 2048 + 1)][..config.len()],
        config
    );
    let root_dir = &device.data[&(2048 + 32 + 2048)];
    assert_eq!(&root_dir[..11], b"CONFIG  TXT");
    assert_eq!(&root_dir[32..43], b"KERNEL8 IMG");
    assert_eq!(&root_dir[64..75], b"RPI5    DTB");
    assert_eq!(u16::from_le_bytes(root_dir[90..92].try_into().unwrap()), 7);
    assert_eq!(u32_at(root_dir, 92), DTB.len() as u32);
    for (i, chunk) in DTB.chunks(512).enumerate() {
        let sector = &device.data[&(2048 + 32 + 2048 + 5 + i as u64)];
        assert_eq!(&sector[..chunk.len()], chunk);
        assert!(sector[chunk.len()..].iter().all(|&byte| byte == 0));
    }
    for (i, chunk) in kernel.chunks(512).enumerate() {
        assert_eq!(
            &device.data[&(2048 + 32 + 2048 + 2 + i as u64)][..chunk.len()],
            chunk
        );
    }
    let filesystem = filesystem::Filesystem::mount(&mut device).unwrap();
    let user = filesystem::Identity {
        uid: 1000,
        gid: 1000,
    };
    let home = filesystem
        .lookup(&mut device, 0, b"/home/usera", user)
        .unwrap();
    let welcome = filesystem
        .lookup(&mut device, home, b"welcome.txt", user)
        .unwrap();
    let mut contents = [0; 128];
    let length = filesystem
        .read_file(&mut device, welcome, user, &mut contents)
        .unwrap();
    assert_eq!(
        &contents[..length],
        b"Welcome, User A. This is your private home directory.\n"
    );
    let release = filesystem
        .lookup(&mut device, 0, b"/etc/os-release", user)
        .unwrap();
    let length = filesystem
        .read_file(&mut device, release, user, &mut contents)
        .unwrap();
    assert_eq!(
        &contents[..length],
        b"NAME=RustyPi5\nFILESYSTEM=RustyPi5FS\n"
    );
}

#[test]
fn writable_root_confirmation_is_specific_and_exact() {
    use filesystem::pi5_root_session::confirms_root_target;
    assert!(confirms_root_target(
        b"SERIAL-123",
        1,
        b"MOUNT SERIAL-123 1"
    ));
    for response in [
        b"MOUNT SERIAL-123 2".as_slice(),
        b"MOUNT SERIAL-123 1 ",
        b"MOUNT OTHER 1",
        b"mount SERIAL-123 1",
        b"MOUNT ",
    ] {
        assert!(!confirms_root_target(b"SERIAL-123", 1, response));
    }
    assert!(!confirms_root_target(
        b"SERIAL-123",
        2,
        b"MOUNT SERIAL-123 1"
    ));
    assert!(!confirms_root_target(b"", 1, b"MOUNT  1"));
}

#[test]
fn installed_root_session_persists_file_operations_across_remounts() {
    use filesystem::pi5_root_session::RootSession;
    let mut device = MemoryDevice::new();
    install(&mut device, &kernel_payload(64)).unwrap();
    {
        let mut session = RootSession::mount(&mut device).unwrap();
        for command in [b"mkdir".as_slice(), b"mkfile"] {
            assert_eq!(
                session.execute(command, b"two words", |_| {}),
                Err("Shell paths cannot contain spaces")
            );
        }
        session.execute(b"mkdir", b"projects", |_| {}).unwrap();
        session
            .execute(b"mv", b"/system projects/system", |_| {})
            .unwrap_err();
        session
            .execute(b"recycle-dir", b"/system", |_| {})
            .unwrap_err();
        session.execute(b"cd", b"projects", |_| {}).unwrap();
        session.execute(b"mkfile", b"note", |_| {}).unwrap();
        session.execute(b"mkdir", b"later", |_| {}).unwrap();
        session.execute(b"mv", b"note later/note", |_| {}).unwrap();
        session.execute(b"mv", b"later/note note", |_| {}).unwrap();
        session.execute(b"removedir", b"later", |_| {}).unwrap();
        session
            .execute(b"writefile", b"note hello", |_| {})
            .unwrap();
        session.execute(b"append", b"note world", |_| {}).unwrap();
    }
    {
        let mut session = RootSession::mount(&mut device).unwrap();
        let mut output = Vec::new();
        session
            .execute(b"cat", b"projects/note", |bytes| {
                output.extend_from_slice(bytes)
            })
            .unwrap();
        assert_eq!(output, b"helloworld");
        session.execute(b"rm", b"projects/note", |_| {}).unwrap();
        output.clear();
        session
            .execute(b"bin", b"", |bytes| output.extend_from_slice(bytes))
            .unwrap();
        let id = output.split(|byte| *byte == b' ').next().unwrap().to_vec();
        session.execute(b"restore", &id, |_| {}).unwrap();
        session
            .execute(b"truncate", b"projects/note", |_| {})
            .unwrap();
        output.clear();
        session
            .execute(b"cat", b"projects/note", |bytes| {
                output.extend_from_slice(bytes)
            })
            .unwrap();
        assert!(output.is_empty());
        session
            .execute(b"writefile", b"projects/note again", |_| {})
            .unwrap();
        session
            .execute(b"unlink", b"projects/note", |_| {})
            .unwrap();
        session.execute(b"removedir", b"projects", |_| {}).unwrap();
    }
    let mut session = RootSession::mount(&mut device).unwrap();
    assert_eq!(
        session.execute(b"cat", b"projects/note", |_| {}),
        Err("Path unavailable")
    );
}

#[test]
fn root_shutdown_flush_reports_failure_and_invalidates_the_session() {
    use filesystem::pi5_root_session::RootSession;
    let mut device = MemoryDevice::new();
    install(&mut device, &kernel_payload(64)).unwrap();
    {
        let mut session = RootSession::mount(&mut device).unwrap();
        session
            .execute(b"mkfile", b"shutdown-note", |_| {})
            .unwrap();
        session
            .execute(b"writefile", b"shutdown-note saved", |_| {})
            .unwrap();
        session.flush_for_shutdown().unwrap();
    }
    device.fail_flush = Some(device.flushes + 2);
    {
        let mut session = RootSession::mount(&mut device).unwrap();
        assert_eq!(session.flush_for_shutdown(), Err("injected flush failure"));
        assert!(session.failed());
        assert_eq!(
            session.flush_for_shutdown(),
            Err("Filesystem device requires reboot and recovery")
        );
    }
    device.fail_flush = None;
    let mut session = RootSession::mount(&mut device).unwrap();
    let mut output = Vec::new();
    session
        .execute(b"cat", b"shutdown-note", |bytes| {
            output.extend_from_slice(bytes)
        })
        .unwrap();
    assert_eq!(output, b"saved");
}

#[test]
fn root_session_recovers_committed_journal_after_io_failure() {
    use filesystem::pi5_root_session::RootSession;
    let mut device = MemoryDevice::new();
    install(&mut device, &kernel_payload(64)).unwrap();
    // Three journal payload sectors and its committed header succeed; replay fails.
    device.fail_write = Some(device.writes + 4);
    {
        let mut session = RootSession::mount(&mut device).unwrap();
        assert_eq!(
            session.execute(b"mkfile", b"recovered", |_| {}),
            Err("injected write failure")
        );
        assert_eq!(
            session.execute(b"ls", b"", |_| {}),
            Err("Filesystem device requires reboot and recovery")
        );
    }
    device.fail_write = None;
    let mut session = RootSession::mount(&mut device).unwrap();
    session.execute(b"cat", b"recovered", |_| {}).unwrap();
}

#[test]
fn root_session_recovers_each_interrupted_creation_write() {
    use filesystem::pi5_root_session::RootSession;
    for failure in 0..8 {
        let mut device = MemoryDevice::new();
        install(&mut device, &kernel_payload(64)).unwrap();
        device.fail_write = Some(device.writes + failure);
        {
            let mut session = RootSession::mount(&mut device).unwrap();
            assert_eq!(
                session.execute(b"mkfile", b"note", |_| {}),
                Err("injected write failure")
            );
            assert!(session.failed());
        }
        device.fail_write = None;
        let mut session = RootSession::mount(&mut device).unwrap();
        let result = session.execute(b"cat", b"note", |_| {});
        if failure <= 3 {
            assert_eq!(result, Err("Path unavailable"));
        } else {
            assert_eq!(result, Ok(()));
        }
    }
}

#[test]
fn root_session_stops_after_read_or_flush_failure() {
    use filesystem::pi5_root_session::RootSession;
    let mut device = MemoryDevice::new();
    install(&mut device, &kernel_payload(64)).unwrap();
    device.fail_read = Some(133120 + 88);
    {
        let mut session = RootSession::mount(&mut device).unwrap();
        assert_eq!(
            session.execute(b"cat", b"/README.txt", |_| {}),
            Err("injected read failure")
        );
        assert!(session.failed());
        assert_eq!(
            session.execute(b"pwd", b"", |_| {}),
            Err("Filesystem device requires reboot and recovery")
        );
    }
    device.fail_read = None;
    device.fail_flush = Some(device.flushes + 3);
    {
        let mut session = RootSession::mount(&mut device).unwrap();
        assert_eq!(
            session.execute(b"mkfile", b"failed", |_| {}),
            Err("injected flush failure")
        );
        assert!(session.failed());
    }
    device.fail_flush = None;
    let mut session = RootSession::mount(&mut device).unwrap();
    assert_eq!(
        session.execute(b"cat", b"failed", |_| {}),
        Err("Path unavailable")
    );
}

#[test]
fn root_session_rejects_bad_metadata_and_missing_journal() {
    use filesystem::pi5_root_session::RootSession;
    let mut device = MemoryDevice::new();
    install(&mut device, &kernel_payload(64)).unwrap();
    device.data.insert(133120 + 1, [0; 512]);
    assert!(matches!(
        RootSession::mount(&mut device),
        Err("Filesystem journal is not enabled")
    ));
    device.data.insert(133120 + 1, {
        let mut marker = [0; 512];
        marker[..8].copy_from_slice(b"RPI5JNL1");
        marker
    });
    device.data.get_mut(&133120).unwrap()[0] ^= 1;
    assert!(matches!(
        RootSession::mount(&mut device),
        Err("Unsupported or corrupt RustyPi5FS superblock")
    ));
}

#[test]
fn invalid_inputs_and_changed_geometry_do_not_write() {
    let kernel = kernel_payload(64);
    assert!(InstallPlan::new(133120 + 262144 + 32, &kernel, DTB, ids()).is_err());
    assert!(InstallPlan::new(SECTORS, &[], DTB, ids()).is_err());
    assert!(InstallPlan::new(SECTORS, &kernel, &[], ids()).is_err());
    assert!(InstallPlan::new(
        SECTORS,
        &kernel,
        DTB,
        InstallIds {
            disk: [1; 16],
            boot: [1; 16],
            root: [3; 16]
        }
    )
    .is_err());
    assert!(InstallPlan::new(
        SECTORS,
        &kernel,
        DTB,
        InstallIds {
            disk: [0; 16],
            boot: [2; 16],
            root: [3; 16]
        }
    )
    .is_err());
    let mut device = MemoryDevice::new();
    device.sectors = 133120 + 262144 + 32;
    assert!(install(&mut device, &kernel).is_err());
    assert_eq!(device.writes, 0);
}

#[test]
fn invalid_boot_payloads_never_write() {
    let mut device = MemoryDevice::new();
    let kernel = kernel_payload(64);
    assert!(PreparedInstall::new(&mut device, &[1; 64], DTB, ids()).is_err());
    assert_eq!(device.writes, 0);
    assert!(PreparedInstall::new(&mut device, &kernel, &[], ids()).is_err());
    assert_eq!(device.writes, 0);
    let too_large_tree = vec![0; 2 * 1024 * 1024 + 1];
    assert!(PreparedInstall::new(&mut device, &kernel, &too_large_tree, ids()).is_err());
    assert_eq!(device.writes, 0);
}

#[test]
fn write_flush_and_readback_failures_stop_installation() {
    let kernel = kernel_payload(600);
    let mut device = MemoryDevice::new();
    device.fail_write = Some(10);
    assert_eq!(install(&mut device, &kernel), Err("injected write failure"));
    assert_eq!(device.data[&1], [0; 512]);
    let mut device = MemoryDevice::new();
    device.fail_flush = Some(2);
    assert_eq!(install(&mut device, &kernel), Err("injected flush failure"));
    assert_eq!(device.data[&1], [0; 512]);
    let mut device = MemoryDevice::new();
    device.corrupt_read = Some(2048);
    assert_eq!(
        install(&mut device, &kernel),
        Err("Installation readback mismatch")
    );
    assert_eq!(device.data[&1], [0; 512]);
    let mut device = MemoryDevice::new();
    device.corrupt_read = Some(2048 + 32 + 2048 + 4);
    assert_eq!(
        install(&mut device, &kernel),
        Err("Installation readback mismatch")
    );
    assert_eq!(device.data[&1], [0; 512]);
}

#[test]
fn invalidation_readback_stops_before_writing_contents() {
    let kernel = kernel_payload(600);
    for lba in [0, 1, SECTORS - 1] {
        let mut device = MemoryDevice::new();
        device.data.insert(lba, [0xa5; 512]);
        device.drop_write = Some(lba);
        let mut events = Vec::new();
        let result = PreparedInstall::new(&mut device, &kernel, DTB, ids())
            .unwrap()
            .confirm_and_install_with_progress("OVERWRITE SERIAL-123 1", |event| {
                events.push(event)
            });
        assert_eq!(
            result,
            Err("Partition header invalidation readback mismatch")
        );
        assert_eq!(events, [InstallProgress::InvalidatingPartitionHeaders]);
        assert_eq!(device.writes, 3);
        assert_eq!(device.flushes, 1);
        assert_eq!(device.data[&lba], [0xa5; 512]);
    }
    for lba in [0, 1, SECTORS - 1] {
        let mut device = MemoryDevice::new();
        device.fail_read = Some(lba);
        assert_eq!(install(&mut device, &kernel), Err("injected read failure"));
        assert_eq!(device.writes, 3);
    }
}

#[test]
fn final_partition_publication_failures_never_report_success() {
    let kernel = kernel_payload(600);
    let mut baseline = MemoryDevice::new();
    install(&mut baseline, &kernel).unwrap();
    let total_writes = baseline.writes;
    for lba in [0, 1, SECTORS - 1] {
        let mut device = MemoryDevice::new();
        device.corrupt_read_after_writes = Some((lba, total_writes));
        assert_eq!(
            install(&mut device, &kernel),
            Err("Installation GPT readback mismatch")
        );
        assert_eq!(device.flushes, 3);
    }
    for write in total_writes - 3..total_writes {
        let mut device = MemoryDevice::new();
        device.fail_write = Some(write);
        assert_eq!(install(&mut device, &kernel), Err("injected write failure"));
    }
    let mut device = MemoryDevice::new();
    device.fail_flush = Some(3);
    assert_eq!(install(&mut device, &kernel), Err("injected flush failure"));
}

#[test]
fn progress_tracks_completed_operations_and_stops_on_errors() {
    use InstallProgress::*;
    let kernel = kernel_payload(600);
    let mut device = MemoryDevice::new();
    let mut events = Vec::new();
    PreparedInstall::new(&mut device, &kernel, DTB, ids())
        .unwrap()
        .confirm_and_install_with_progress("OVERWRITE SERIAL-123 1", |event| events.push(event))
        .unwrap();
    assert_eq!(
        events[0..2],
        [InvalidatingPartitionHeaders, WritingContents]
    );
    let verifying = events
        .iter()
        .position(|event| *event == VerifyingContents)
        .unwrap();
    let publishing = events
        .iter()
        .position(|event| *event == PublishingPartitionHeaders)
        .unwrap();
    assert!(verifying > 2 && publishing > verifying + 1);
    for (i, event) in events[2..verifying].iter().enumerate() {
        assert_eq!(*event, ContentsWritten((i as u64 + 1) * 256));
    }
    for (i, event) in events[verifying + 1..publishing].iter().enumerate() {
        assert_eq!(*event, ContentsVerified((i as u64 + 1) * 256));
    }
    assert_eq!(events.last(), Some(&VerifyingPartitionHeaders));

    for (failure, expected, last) in [
        (0, "injected write failure", InvalidatingPartitionHeaders),
        (3 + 256, "injected write failure", ContentsWritten(256)),
    ] {
        let mut device = MemoryDevice::new();
        device.fail_write = Some(failure);
        let mut events = Vec::new();
        assert_eq!(
            PreparedInstall::new(&mut device, &kernel, DTB, ids())
                .unwrap()
                .confirm_and_install_with_progress("OVERWRITE SERIAL-123 1", |event| events
                    .push(event)),
            Err(expected)
        );
        assert_eq!(events.last(), Some(&last));
    }
    let mut device = MemoryDevice::new();
    device.corrupt_read = Some(2048);
    let mut events = Vec::new();
    assert_eq!(
        PreparedInstall::new(&mut device, &kernel, DTB, ids())
            .unwrap()
            .confirm_and_install_with_progress("OVERWRITE SERIAL-123 1", |event| events
                .push(event)),
        Err("Installation readback mismatch")
    );
    assert!(!events.contains(&PublishingPartitionHeaders));
    assert!(events.contains(&VerifyingContents));

    let mut device = MemoryDevice::new();
    let mut events = Vec::new();
    assert!(PreparedInstall::new(&mut device, &kernel, DTB, ids())
        .unwrap()
        .confirm_and_install_with_progress("cancel", |event| events.push(event))
        .is_err());
    assert!(events.is_empty());
    assert_eq!(device.writes, 0);
}

#[test]
fn target_confirmation_is_exact_and_checked_before_writes() {
    let kernel = kernel_payload(64);
    let mut device = MemoryDevice::new();
    let prepared = PreparedInstall::new(&mut device, &kernel, DTB, ids()).unwrap();
    assert_eq!(prepared.target().serial_number().unwrap(), "SERIAL-123");
    assert_eq!(prepared.target().namespace, 1);
    assert_eq!(prepared.sectors(), SECTORS);
    assert_eq!(prepared.boot_range(), (2048, 133120));
    assert_eq!(prepared.root_range(), (133120, 395264));
    assert!(prepared.confirmation_text(&mut [0; 3]).is_err());
    let mut buffer = [0; 48];
    assert_eq!(
        prepared.confirmation_text(&mut buffer).unwrap(),
        "OVERWRITE SERIAL-123 1"
    );
    assert_eq!(
        prepared.confirm_and_install("OVERWRITE SERIAL-123 2"),
        Err("Installation confirmation does not match target")
    );
    assert_eq!(device.writes, 0);
}

#[test]
fn invalid_missing_or_changed_identity_prevents_writes() {
    let kernel = kernel_payload(64);
    let mut device = MemoryDevice::new();
    device.change_identity = true;
    assert_eq!(
        install(&mut device, &kernel),
        Err("Installation target identity changed after review")
    );
    assert_eq!(device.writes, 0);
    let mut device = MemoryDevice::new();
    device.change_geometry = true;
    assert_eq!(
        install(&mut device, &kernel),
        Err("Installation target geometry changed after planning")
    );
    assert_eq!(device.writes, 0);
    let mut device = MemoryDevice::new();
    device.fail_identity = true;
    assert_eq!(
        install(&mut device, &kernel),
        Err("injected identity failure")
    );
    assert_eq!(device.writes, 0);
    for serial in [
        *b"                    ",
        [0; 20],
        *b"BAD\0SERIAL\0\0\0\0\0\0\0\0\0\0",
    ] {
        let mut device = MemoryDevice::new();
        device.identity.serial = serial;
        assert_eq!(
            install(&mut device, &kernel),
            Err("Invalid NVMe target identity")
        );
        assert_eq!(device.writes, 0);
    }
    let mut device = MemoryDevice::new();
    device.identity.namespace = 0;
    assert_eq!(
        install(&mut device, &kernel),
        Err("Invalid NVMe target identity")
    );
    assert_eq!(device.writes, 0);
}

#[test]
fn boot_partition_capacity_accounts_for_both_payloads() {
    let available = (131072 - 32 - 2048 - 2) * 512;
    let kernel = kernel_payload(available - 3 * 512);
    assert!(InstallPlan::new(SECTORS, &kernel, DTB, ids()).is_ok());
    let larger_tree = [0u8; 1537];
    assert!(InstallPlan::new(SECTORS, &kernel, &larger_tree, ids()).is_err());
    let kernel = kernel_payload(available + 1);
    assert!(InstallPlan::new(SECTORS, &kernel, DTB, ids()).is_err());
}
