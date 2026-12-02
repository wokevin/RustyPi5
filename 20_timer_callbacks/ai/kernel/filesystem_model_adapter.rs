// SPDX-License-Identifier: MIT OR Apache-2.0

//! Adapter from the OS filesystem API to the AI model readers.
//!
//! This is not a filesystem implementation: it delegates lookup, authorization,
//! and reads to `Filesystem` so GGUF parsing and tensor computation can consume
//! model bytes through the existing filesystem permissions and sector reader.

use super::{Filesystem, Identity, SectorRead};

/// The disk and filesystem contents must remain stable for the source's lifetime.
/// Reads recheck the supplied identity; this is not an isolation boundary.
pub(crate) struct FileModelSource<'a, D: SectorRead> {
    filesystem: &'a Filesystem,
    disk: &'a mut D,
    inode: u32,
    user: Identity,
    length: u64,
    position: u64,
}

impl<'a, D: SectorRead> FileModelSource<'a, D> {
    pub(crate) fn open(
        filesystem: &'a Filesystem,
        disk: &'a mut D,
        cwd: u32,
        path: &[u8],
        user: Identity,
    ) -> Result<Self, &'static str> {
        let inode = filesystem.lookup(disk, cwd, path, user)?;
        let length = filesystem.file_size(disk, inode, user)?;
        Ok(Self {
            filesystem,
            disk,
            inode,
            user,
            length,
            position: 0,
        })
    }

    fn read_at(&mut self, offset: u64, out: &mut [u8]) -> Result<(), &'static str> {
        let end = offset
            .checked_add(out.len() as u64)
            .ok_or("Model read offset overflow")?;
        if end > self.length {
            return Err("Model read past end of file");
        }
        let count = self
            .filesystem
            .read_file_at(self.disk, self.inode, self.user, offset, out)?;
        if count != out.len() {
            return Err("Model file changed or short read");
        }
        Ok(())
    }
}

impl<D: SectorRead> model_format::Source for FileModelSource<'_, D> {
    type Error = &'static str;

    fn read_exact(&mut self, out: &mut [u8]) -> Result<(), Self::Error> {
        self.read_at(self.position, out)?;
        self.position += out.len() as u64;
        Ok(())
    }
}

impl<D: SectorRead> model_compute::ModelSource for FileModelSource<'_, D> {
    type Error = &'static str;

    fn len(&self) -> u64 {
        self.length
    }

    fn read_exact_at(&mut self, offset: u64, out: &mut [u8]) -> Result<(), Self::Error> {
        self.read_at(offset, out)
    }
}
