// SPDX-License-Identifier: MIT OR Apache-2.0

//! Read-only access to the QEMU secondary-master IDE model disk.

use crate::{
    filesystem::{partition_model_source::PartitionModelSource, SectorRead},
    synchronization::{interface::Mutex, SpinLock},
};
use core::{
    arch::asm,
    sync::atomic::{fence, AtomicBool, AtomicU16, AtomicUsize, Ordering},
};

static MODEL_LOCK: SpinLock<()> = SpinLock::new(());
static MERGES: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../ai/models/tinyllama-1.1b-chat-v1.0.merges.bin"
));

const CACHE_SECTORS: usize = 128;
const MODEL_CAPACITY: usize = 640 * 1024 * 1024;
static DMA_PORT: AtomicU16 = AtomicU16::new(0);
static MODEL_LOAD_STARTED: AtomicBool = AtomicBool::new(false);
static MODEL_LENGTH: AtomicUsize = AtomicUsize::new(0);

#[link_section = ".bss.qemu_model_cache"]
static mut MODEL_BYTES: core::mem::MaybeUninit<[u8; MODEL_CAPACITY]> =
    core::mem::MaybeUninit::uninit();

struct ResidentModel {
    bytes: &'static [u8],
    position: usize,
}

impl model_compute::ModelSource for ResidentModel {
    type Error = &'static str;

    fn len(&self) -> u64 {
        self.bytes.len() as u64
    }

    fn read_exact_at(&mut self, offset: u64, out: &mut [u8]) -> Result<(), Self::Error> {
        let start = usize::try_from(offset).map_err(|_| "Resident model offset overflow")?;
        let end = start
            .checked_add(out.len())
            .ok_or("Resident model offset overflow")?;
        let bytes = self
            .bytes
            .get(start..end)
            .ok_or("Resident model read past end")?;
        out.copy_from_slice(bytes);
        Ok(())
    }
}

impl model_format::Source for ResidentModel {
    type Error = &'static str;

    fn read_exact(&mut self, out: &mut [u8]) -> Result<(), Self::Error> {
        model_compute::ModelSource::read_exact_at(self, self.position as u64, out)?;
        self.position += out.len();
        Ok(())
    }
}

#[repr(C)]
struct DmaDescriptor {
    address: u32,
    bytes: u16,
    flags: u16,
}

// A PIIX DMA region cannot cross a 64 KiB boundary. Both it and the
// descriptor remain resident in supervisor-only, identity-mapped kernel RAM.
#[repr(C, align(65536))]
struct DmaStorage {
    data: [u8; CACHE_SECTORS * 512],
    descriptor: DmaDescriptor,
}

static mut DMA_STORAGE: DmaStorage = DmaStorage {
    data: [0; CACHE_SECTORS * 512],
    descriptor: DmaDescriptor {
        address: 0,
        bytes: 0,
        flags: 0x8000,
    },
};

struct ModelDisk {
    sectors: u64,
    dma_port: u16,
    cached_lba: u64,
    cached_sectors: usize,
}

unsafe fn out(port: u16, value: u8) {
    asm!("out dx, al", in("dx") port, in("al") value, options(nomem, nostack, preserves_flags));
}

unsafe fn input(port: u16) -> u8 {
    let value;
    asm!("in al, dx", in("dx") port, out("al") value, options(nomem, nostack, preserves_flags));
    value
}

fn delay() {
    for _ in 0..4 {
        unsafe {
            input(0x376);
        }
    }
}

fn wait(data: bool) -> Result<(), &'static str> {
    for _ in 0..1_000_000 {
        let status = unsafe { input(0x177) };
        if status == 0 || status == 0xff {
            return Err("QEMU model disk absent");
        }
        if status & 0x80 == 0 {
            if status & 0x21 != 0 {
                return Err("QEMU model disk command failed");
            }
            if !data || status & 8 != 0 {
                return Ok(());
            }
        }
        core::hint::spin_loop();
    }
    Err("QEMU model disk timed out")
}

fn read_words(output: &mut [u8]) {
    debug_assert_eq!(output.len(), 512);
    unsafe {
        asm!("cld", "rep insw", in("dx") 0x170u16,
            inout("rdi") output.as_mut_ptr() => _, inout("rcx") 256usize => _,
            options(nostack));
    }
    delay();
}

// Boot CPU only, before secondary CPUs start or PCI configuration can be shared.
fn init_dma() -> Result<(), &'static str> {
    unsafe fn pci_read(offset: u8) -> u32 {
        asm!("out dx, eax", in("dx") 0xcf8u16, in("eax") 0x8000_0900u32 | offset as u32,
            options(nomem, nostack, preserves_flags));
        let value;
        asm!("in eax, dx", in("dx") 0xcfcu16, out("eax") value,
            options(nomem, nostack, preserves_flags));
        value
    }
    unsafe {
        if pci_read(0) != 0x7010_8086 {
            return Err("QEMU model DMA requires the PIIX3 IDE controller");
        }
        let bar = pci_read(0x20);
        let base = bar & !15;
        if bar & 1 == 0 || base < 0x1000 || base > 0xfff0 {
            return Err("QEMU model IDE bus-master BAR is not assigned");
        }
        let data = core::ptr::addr_of!(DMA_STORAGE.data) as usize;
        let descriptor = core::ptr::addr_of!(DMA_STORAGE.descriptor) as usize;
        if data > u32::MAX as usize - core::mem::size_of::<DmaStorage>()
            || descriptor > u32::MAX as usize - core::mem::size_of::<DmaDescriptor>()
        {
            return Err("QEMU model DMA storage is above 32-bit physical memory");
        }
        let command = (pci_read(4) & 0xffff) | 5;
        asm!("out dx, eax", in("dx") 0xcf8u16, in("eax") 0x8000_0904u32,
            options(nomem, nostack, preserves_flags));
        asm!("out dx, eax", in("dx") 0xcfcu16, in("eax") command,
            options(nomem, nostack, preserves_flags));
        if pci_read(4) & 5 != 5 {
            return Err("QEMU model IDE bus mastering did not enable");
        }
        DMA_PORT.store(base as u16 + 8, Ordering::Release);
    }
    Ok(())
}

// Exclusive model-channel ownership also protects the static DMA storage.
fn read_dma(port: u16, lba: u64, count: usize) -> Result<(), &'static str> {
    if count == 0 || count > CACHE_SECTORS {
        return Err("Invalid QEMU model DMA transfer length");
    }
    let bytes = count * 512;
    wait(false)?;
    unsafe {
        out(0x176, 0xe0 | ((lba >> 24) as u8 & 15));
    }
    delay();
    wait(false)?;
    unsafe {
        out(port, 8);
        out(port + 2, input(port + 2) | 6);
        core::ptr::write_volatile(
            core::ptr::addr_of_mut!(DMA_STORAGE.descriptor),
            DmaDescriptor {
                address: core::ptr::addr_of!(DMA_STORAGE.data) as u32,
                // PIIX encodes a full 64 KiB region with a zero byte count.
                bytes: if bytes == 65536 { 0 } else { bytes as u16 },
                flags: 0x8000,
            },
        );
        fence(Ordering::SeqCst);
        asm!("out dx, eax", in("dx") port + 4,
            in("eax") core::ptr::addr_of!(DMA_STORAGE.descriptor) as u32,
            options(nostack, preserves_flags));
        out(0x172, count as u8);
        out(0x173, lba as u8);
        out(0x174, (lba >> 8) as u8);
        out(0x175, (lba >> 16) as u8);
        out(0x177, 0xc8);
        out(port, 9);
    }
    let mut result = Err("QEMU model DMA timed out");
    for _ in 0..1_000_000 {
        let status = unsafe { input(port + 2) };
        if status & 2 != 0 {
            result = Err("QEMU model DMA transfer failed");
            break;
        }
        // ATA interrupts are masked, so the bus-master interrupt bit is not
        // guaranteed to be raised. The active bit clears when DMA finishes.
        if status & 1 == 0 {
            result = Ok(());
            break;
        }
        core::hint::spin_loop();
    }
    unsafe {
        out(port, 8);
        out(port + 2, input(port + 2) | 6);
    }
    result?;
    wait(false)?;
    if unsafe { input(0x177) } & 8 != 0 {
        return Err("QEMU model DMA stopped before completing the ATA transfer");
    }
    fence(Ordering::SeqCst);
    Ok(())
}

impl ModelDisk {
    fn open() -> Result<Self, &'static str> {
        let dma_port = DMA_PORT.load(Ordering::Acquire);
        if dma_port == 0 {
            return Err("QEMU model DMA was not initialized");
        }
        unsafe {
            out(0x376, 2);
            out(0x176, 0xa0);
        }
        delay();
        wait(false)?;
        unsafe {
            out(0x172, 0);
            out(0x173, 0);
            out(0x174, 0);
            out(0x175, 0);
            out(0x177, 0xec);
        }
        delay();
        wait(true)?;
        if unsafe { input(0x174) } != 0 || unsafe { input(0x175) } != 0 {
            return Err("QEMU model device is not an ATA disk");
        }
        let mut identify = [0; 512];
        read_words(&mut identify);
        if identify[99] & 2 == 0 {
            return Err("QEMU model disk does not support LBA");
        }
        if identify[99] & 1 == 0 {
            return Err("QEMU model disk does not support DMA");
        }
        let sectors =
            u32::from_le_bytes([identify[120], identify[121], identify[122], identify[123]]) as u64;
        if sectors == 0 || sectors > 0x1000_0000 {
            return Err("Unsupported QEMU model disk capacity");
        }
        Ok(Self {
            sectors,
            dma_port,
            cached_lba: 0,
            cached_sectors: 0,
        })
    }
}

impl SectorRead for ModelDisk {
    fn sectors(&self) -> u64 {
        self.sectors
    }

    fn read_sector(&mut self, lba: u64, output: &mut [u8; 512]) -> Result<(), &'static str> {
        if lba >= self.sectors {
            return Err("QEMU model read outside disk");
        }
        if lba < self.cached_lba || lba - self.cached_lba >= self.cached_sectors as u64 {
            self.cached_sectors = 0;
            let count = core::cmp::min(CACHE_SECTORS as u64, self.sectors - lba) as usize;
            read_dma(self.dma_port, lba, count)?;
            self.cached_lba = lba;
            self.cached_sectors = count;
        }
        let start = (lba - self.cached_lba) as usize * 512;
        unsafe {
            core::ptr::copy_nonoverlapping(
                (core::ptr::addr_of!(DMA_STORAGE.data) as *const u8).add(start),
                output.as_mut_ptr(),
                512,
            );
        }
        Ok(())
    }
}

/// Generate chat text or a complete first code block using the resident model.
/// Proposal generation stops at the closing fence; no returned bytes are applied here.
pub(crate) fn answer<F>(
    prompt: &str,
    proposal: bool,
    output: &mut [u8],
    mut observe: F,
) -> Result<model_compute::tinyllama_runtime::Reply, &'static str>
where
    F: FnMut(usize, usize, &[u8]) -> bool,
{
    MODEL_LOCK.lock(|_| {
        let length = MODEL_LENGTH.load(Ordering::Acquire);
        if length == 0 {
            return Err("Model is not loaded; see serial log");
        }
        // Published only after a complete load; this storage is never written again.
        let bytes = unsafe {
            core::slice::from_raw_parts(core::ptr::addr_of!(MODEL_BYTES) as *const u8, length)
        };
        let mut source = ResidentModel { bytes, position: 0 };
        let mut completed = None;
        let result = if proposal {
            model_compute::tinyllama_runtime::answer_observed(
                &mut source,
                MERGES,
                prompt,
                64,
                output,
                |processed, total, reply| {
                    if !observe(processed, total, reply) {
                        return false;
                    }
                    if super::assistant_file_proposal::replacement(reply).is_ok() {
                        completed = Some(reply.len());
                        return false;
                    }
                    true
                },
            )
            .map(|bytes| model_compute::tinyllama_runtime::Reply {
                bytes,
                token_limit_reached: false,
            })
        } else {
            model_compute::tinyllama_runtime::answer_coding_observed(
                &mut source,
                MERGES,
                prompt,
                256,
                output,
                observe,
            )
        };
        // Only our own complete-block stop is successful; cancellation remains an error.
        match (result, completed) {
            (Err(model_compute::tinyllama_runtime::Error::Cancelled), Some(bytes)) => {
                Ok(model_compute::tinyllama_runtime::Reply {
                    bytes,
                    token_limit_reached: false,
                })
            }
            (result, _) => result,
        }
        .map_err(|error| {
            if error == model_compute::tinyllama_runtime::Error::Cancelled {
                return "Cancelled; partial reply shown";
            }
            if error == model_compute::tinyllama_runtime::Error::ContextTooLong {
                return "Request needs too many tokens; shorten it";
            }
            crate::warn!("Assistant inference failed: {:?}", error);
            "Assistant inference failed; see serial log"
        })
    })
}

/// Inspect and retain the model once on the boot CPU before shell startup.
pub(crate) fn probe() -> Result<(), &'static str> {
    if MODEL_LOAD_STARTED.swap(true, Ordering::AcqRel) {
        return Err("Model loading already attempted");
    }
    init_dma()?;
    let mut disk = ModelDisk::open()?;
    let mut source = PartitionModelSource::open(&mut disk)?;
    let metadata = model_format::inspect(&mut source).map_err(|error| {
        crate::warn!("QEMU model metadata inspection failed: {:?}", error);
        "QEMU model metadata inspection failed"
    })?;
    let offset =
        model_format::inspect_tensors(&mut source, &metadata, |_| {}).map_err(|error| {
            crate::warn!("QEMU model tensor inspection failed: {:?}", error);
            "QEMU model tensor inspection failed"
        })?;
    let length = model_compute::ModelSource::len(&source);
    if offset > length {
        return Err("QEMU model tensor data exceeds payload");
    }
    crate::info!("QEMU model disk: name={:?}, architecture={:?}, tensors={}, bytes={}, tensor data={}; no inference performed", metadata.name(), metadata.architecture(), metadata.tensor_count, length, offset);
    let length = usize::try_from(length).map_err(|_| "Model is too large for resident memory")?;
    if length > MODEL_CAPACITY {
        return Err("Model exceeds the 640 MiB resident memory limit");
    }
    crate::info!(
        "Loading model into RAM once; subsequent questions do not read model weights from disk."
    );
    let mut loaded = 0;
    while loaded < length {
        let count = core::cmp::min(64 * 1024, length - loaded);
        let target = unsafe {
            core::slice::from_raw_parts_mut(
                (core::ptr::addr_of_mut!(MODEL_BYTES) as *mut u8).add(loaded),
                count,
            )
        };
        model_compute::ModelSource::read_exact_at(&mut source, loaded as u64, target)?;
        loaded += count;
        if loaded % (64 * 1024 * 1024) == 0 {
            crate::info!("Model loaded: {} MiB", loaded / (1024 * 1024));
        }
    }
    MODEL_LENGTH.store(length, Ordering::Release);
    crate::info!("Model ready in RAM: {} bytes", length);
    Ok(())
}
