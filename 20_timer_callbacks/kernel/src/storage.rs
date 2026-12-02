// SPDX-License-Identifier: MIT OR Apache-2.0

//! Bounded sector access for future storage services. Not a userspace capability.

#[cfg(feature = "pi5_nvme_write_sector")]
pub(crate) mod nvme_controller_identity;
#[cfg(feature = "bsp_rpi5")]
pub(crate) mod nvme_namespace;

/// Block device interface using 512-byte sector addresses.
pub(crate) trait BlockDevice {
    fn sectors(&self) -> u64;
    fn read_sector(&mut self, sector: u64, output: &mut [u8; 512]) -> Result<(), &'static str>;
    fn write_sector(&mut self, sector: u64, data: &[u8; 512]) -> Result<(), &'static str>;
    fn flush(&mut self) -> Result<(), &'static str>;
}

/// Exclusively borrowed, sector-relative view of a bounded device range.
///
/// This is an internal bounds check, not a userspace capability or ownership proof.
pub(crate) struct StorageRange<'a, D: BlockDevice> {
    device: &'a mut D,
    start: u64,
    length: u64,
}

impl<'a, D: BlockDevice> StorageRange<'a, D> {
    /// Borrow a nonempty range fully contained in the device.
    #[allow(dead_code)] // Reserved for future storage services; exercised by host tests.
    pub(crate) fn new(device: &'a mut D, start: u64, length: u64) -> Result<Self, &'static str> {
        let end = start.checked_add(length).ok_or("Storage range overflow")?;
        if length == 0 || end > device.sectors() {
            return Err("Invalid storage range");
        }
        Ok(Self {
            device,
            start,
            length,
        })
    }

    fn translate(&self, sector: u64) -> Result<u64, &'static str> {
        if sector >= self.length {
            return Err("Sector outside storage range");
        }
        self.start
            .checked_add(sector)
            .ok_or("Sector address overflow")
    }
}

impl<D: BlockDevice> BlockDevice for StorageRange<'_, D> {
    fn sectors(&self) -> u64 {
        self.length
    }

    fn read_sector(&mut self, sector: u64, output: &mut [u8; 512]) -> Result<(), &'static str> {
        let physical = self.translate(sector)?;
        self.device.read_sector(physical, output)
    }

    fn write_sector(&mut self, sector: u64, data: &[u8; 512]) -> Result<(), &'static str> {
        let physical = self.translate(sector)?;
        self.device.write_sector(physical, data)
    }

    fn flush(&mut self) -> Result<(), &'static str> {
        self.device.flush()
    }
}
