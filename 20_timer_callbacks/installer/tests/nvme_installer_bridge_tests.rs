// SPDX-License-Identifier: MIT OR Apache-2.0

//! Tests the installer bridge using only an in-memory session.

use rustypi5_installer::{
    nvme_installer_bridge::{NvmeSession, SessionDevice},
    BlockDevice, InstallIds, PreparedInstall,
};
use std::collections::BTreeMap;

const SECTORS: u64 = 133120 + 262144 + 2048;
const DTB: &[u8] = &[1];

fn kernel() -> [u8; 700] {
    let mut kernel = [42; 700];
    kernel[..64].fill(0);
    kernel[..4].copy_from_slice(&0x1400_0010u32.to_le_bytes());
    kernel[8..16].copy_from_slice(&0x80000u64.to_le_bytes());
    kernel[16..24].copy_from_slice(&0x10000u64.to_le_bytes());
    kernel[24..32].copy_from_slice(&6u64.to_le_bytes());
    kernel[56..60].copy_from_slice(&0x644d_5241u32.to_le_bytes());
    kernel
}

struct MockSession {
    identities: usize,
    writes: usize,
    data: BTreeMap<u64, [u8; 512]>,
    failure: Option<&'static str>,
}

impl NvmeSession for MockSession {
    fn refresh_identity(&mut self) -> Result<([u8; 20], u32), &'static str> {
        self.identities += 1;
        if self.failure == Some("identity") {
            return Err("identity failure");
        }
        if self.failure == Some("changed") && self.identities > 1 {
            return Err("namespace changed");
        }
        Ok((*b"SERIAL-123\0\0\0\0\0\0\0\0\0\0", 1))
    }
    fn sectors(&self) -> u64 {
        SECTORS
    }
    fn read_sector(&mut self, sector: u64, output: &mut [u8; 512]) -> Result<(), &'static str> {
        if self.failure == Some("read") {
            return Err("read failure");
        }
        *output = *self.data.get(&sector).unwrap_or(&[0; 512]);
        Ok(())
    }
    fn write_sector(&mut self, sector: u64, data: &[u8; 512]) -> Result<(), &'static str> {
        if self.failure == Some("write") {
            return Err("write failure");
        }
        self.writes += 1;
        self.data.insert(sector, *data);
        Ok(())
    }
    fn flush(&mut self) -> Result<(), &'static str> {
        if self.failure == Some("flush") {
            return Err("flush failure");
        }
        Ok(())
    }
}

fn ids() -> InstallIds {
    InstallIds {
        disk: [1; 16],
        boot: [2; 16],
        root: [3; 16],
    }
}
fn session(failure: Option<&'static str>) -> MockSession {
    MockSession {
        identities: 0,
        writes: 0,
        data: BTreeMap::new(),
        failure,
    }
}

#[test]
fn bridge_forwards_io_and_propagates_errors() {
    let mut mock = session(None);
    let mut device = SessionDevice::new(&mut mock);
    assert_eq!(device.sectors(), SECTORS);
    assert_eq!(device.identity().unwrap().namespace, 1);
    let mut data = [0; 512];
    device.write_sector(8, &[7; 512]).unwrap();
    device.read_sector(8, &mut data).unwrap();
    assert_eq!(data, [7; 512]);
    device.flush().unwrap();
    assert_eq!(mock.writes, 1);
    for (failure, expected) in [
        ("identity", "identity failure"),
        ("read", "read failure"),
        ("write", "write failure"),
        ("flush", "flush failure"),
    ] {
        let mut mock = session(Some(failure));
        let mut device = SessionDevice::new(&mut mock);
        let result = match failure {
            "identity" => device.identity().map(|_| ()),
            "read" => device.read_sector(8, &mut data),
            "write" => device.write_sector(8, &data),
            _ => device.flush(),
        };
        assert_eq!(result, Err(expected));
    }
}

#[test]
fn confirmed_install_runs_through_bridge_and_verifies_readback() {
    let mut mock = session(None);
    let mut device = SessionDevice::new(&mut mock);
    let kernel = kernel();
    let prepared = PreparedInstall::new(&mut device, &kernel, DTB, ids()).unwrap();
    prepared
        .confirm_and_install("OVERWRITE SERIAL-123 1")
        .unwrap();
    assert_eq!(mock.identities, 2);
    assert!(mock.writes > 2000);
    assert_eq!(&mock.data[&1][..8], b"EFI PART");
    assert_eq!(mock.data[&(2048 + 32 + 2048 + 2)][64], 42);
}

#[test]
fn confirmation_and_identity_recheck_gate_writes_through_bridge() {
    let kernel = kernel();
    let mut mock = session(None);
    let mut device = SessionDevice::new(&mut mock);
    let prepared = PreparedInstall::new(&mut device, &kernel, DTB, ids()).unwrap();
    assert_eq!(
        prepared.confirm_and_install("not confirmed"),
        Err("Installation confirmation does not match target")
    );
    assert_eq!((mock.identities, mock.writes), (1, 0));

    let mut mock = session(Some("changed"));
    let mut device = SessionDevice::new(&mut mock);
    let prepared = PreparedInstall::new(&mut device, &kernel, DTB, ids()).unwrap();
    assert_eq!(
        prepared.confirm_and_install("OVERWRITE SERIAL-123 1"),
        Err("namespace changed")
    );
    assert_eq!((mock.identities, mock.writes), (2, 0));
}
