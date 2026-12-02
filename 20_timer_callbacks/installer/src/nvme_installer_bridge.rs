// SPDX-License-Identifier: MIT OR Apache-2.0

//! Connect a scoped NVMe session to the installer without making the kernel
//! depend on the installer. This bridge does not authorize destructive writes.

use crate::{BlockDevice, DeviceIdentity};

/// Operations supplied by an exclusively owned, scoped NVMe session.
/// Implementations must re-identify the actual namespace and reject a changed
/// or unreliable identity or geometry before returning from `refresh_identity`.
pub trait NvmeSession {
    /// Re-identify the controller and namespace.
    fn refresh_identity(&mut self) -> Result<([u8; 20], u32), &'static str>;
    /// Number of 512-byte sectors.
    fn sectors(&self) -> u64;
    /// Read one sector.
    fn read_sector(&mut self, sector: u64, output: &mut [u8; 512]) -> Result<(), &'static str>;
    /// Write one sector.
    fn write_sector(&mut self, sector: u64, data: &[u8; 512]) -> Result<(), &'static str>;
    /// Flush completed writes.
    fn flush(&mut self) -> Result<(), &'static str>;
}

/// Installer-facing exclusive borrow of a session; it cannot outlive that session.
pub struct SessionDevice<'a, S: NvmeSession> {
    session: &'a mut S,
}

impl<'a, S: NvmeSession> SessionDevice<'a, S> {
    /// Wrap an already selected session without issuing any device commands.
    pub fn new(session: &'a mut S) -> Self {
        Self { session }
    }
}

impl<S: NvmeSession> BlockDevice for SessionDevice<'_, S> {
    fn identity(&mut self) -> Result<DeviceIdentity, &'static str> {
        let (serial, namespace) = self.session.refresh_identity()?;
        Ok(DeviceIdentity { serial, namespace })
    }

    fn sectors(&self) -> u64 {
        self.session.sectors()
    }

    fn read_sector(&mut self, sector: u64, output: &mut [u8; 512]) -> Result<(), &'static str> {
        self.session.read_sector(sector, output)
    }

    fn write_sector(&mut self, sector: u64, data: &[u8; 512]) -> Result<(), &'static str> {
        self.session.write_sector(sector, data)
    }

    fn flush(&mut self) -> Result<(), &'static str> {
        self.session.flush()
    }
}

#[cfg(all(feature = "pi5-nvme", target_arch = "aarch64"))]
impl NvmeSession for libkernel::bsp::driver::NvmeDeviceSession<'_> {
    fn refresh_identity(&mut self) -> Result<([u8; 20], u32), &'static str> {
        libkernel::bsp::driver::NvmeDeviceSession::refresh_identity(self)
    }

    fn sectors(&self) -> u64 {
        libkernel::bsp::driver::NvmeDeviceSession::sectors(self)
    }

    fn read_sector(&mut self, sector: u64, output: &mut [u8; 512]) -> Result<(), &'static str> {
        libkernel::bsp::driver::NvmeDeviceSession::read_sector(self, sector, output)
    }

    fn write_sector(&mut self, sector: u64, data: &[u8; 512]) -> Result<(), &'static str> {
        libkernel::bsp::driver::NvmeDeviceSession::write_sector(self, sector, data)
    }

    fn flush(&mut self) -> Result<(), &'static str> {
        libkernel::bsp::driver::NvmeDeviceSession::flush(self)
    }
}
