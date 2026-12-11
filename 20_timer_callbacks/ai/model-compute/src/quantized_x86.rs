// SPDX-License-Identifier: MIT OR Apache-2.0

//! Quantized dot products using SSE2 while preserving the caller's floating-point state.

use crate::WeightFormat;
use core::arch::asm;

#[repr(C, align(16))]
struct SavedState([u8; 512]);

fn available() -> bool {
    let features = unsafe { core::arch::x86_64::__cpuid(1) }.edx;
    if features & ((1 << 24) | (1 << 25) | (1 << 26)) != (1 << 24) | (1 << 25) | (1 << 26) {
        return false;
    }
    #[cfg(target_os = "none")]
    unsafe {
        let flags: u64;
        let cr0: u64;
        let cr4: u64;
        asm!("pushfq", "pop {}", out(reg) flags, options(preserves_flags));
        asm!("mov {}, cr0", out(reg) cr0, options(nomem, nostack, preserves_flags));
        asm!("mov {}, cr4", out(reg) cr4, options(nomem, nostack, preserves_flags));
        if flags & (1 << 9) != 0 || cr0 & ((1 << 2) | (1 << 3)) != 0 || cr4 & (1 << 9) == 0 {
            return false;
        }
    }
    true
}

/// The row must contain complete validated blocks and a corresponding finite input.
pub(crate) fn row(format: WeightFormat, weights: &[u8], input: &[f32]) -> Option<f32> {
    let (kind, block_elements) = match format {
        WeightFormat::Q4_0 => (0u32, 32),
        WeightFormat::Q6_K => (1u32, 256),
        WeightFormat::Q8_0 => return None,
    };
    if !available() {
        return None;
    }
    let mut state = core::mem::MaybeUninit::<SavedState>::uninit();
    let mxcsr: u32 = 0x1f80;
    let weights = weights.as_ptr();
    let input_ptr = input.as_ptr();
    let blocks = input.len() / block_elements;
    let result: u32;
    // The entire SSE region is one asm block. The saved state is restored before
    // control returns to Rust; bare-metal callers must have local IRQs masked.
    unsafe {
        asm!(
            "fxsave64 [{state}]",
            "ldmxcsr [{mxcsr}]",
            "xorps xmm0, xmm0",
            "pxor xmm5, xmm5",
            "mov eax, 15",
            "movd xmm7, eax",
            "pshufd xmm7, xmm7, 0",
            "mov eax, 8",
            "test {kind:e}, {kind:e}",
            "jz 3f",
            "mov eax, 3",
            "3:",
            "movd xmm6, eax",
            "pshufd xmm6, xmm6, 0",
            "2:",
            "test {kind:e}, {kind:e}",
            "jnz 7f",
            "movzx eax, word ptr [{weights}]",
            "jmp 9f",
            "7:",
            "movzx eax, word ptr [{weights} + 208]",
            "9:",
            "mov edx, eax",
            "and edx, 0x8000",
            "shl edx, 16",
            "mov ecx, eax",
            "shr ecx, 10",
            "and ecx, 31",
            "and eax, 1023",
            "test ecx, ecx",
            "jnz 4f",
            "test eax, eax",
            "jz 5f",
            "bsr ecx, eax",
            "mov r9d, 1",
            "shl r9d, cl",
            "xor eax, r9d",
            "lea r9d, [rcx + 103]",
            "shl r9d, 23",
            "or edx, r9d",
            "neg ecx",
            "add ecx, 23",
            "shl eax, cl",
            "or edx, eax",
            "jmp 5f",
            "4:",
            "add ecx, 112",
            "shl ecx, 23",
            "shl eax, 13",
            "or edx, ecx",
            "or edx, eax",
            "5:",
            "movd xmm1, edx",
            "shufps xmm1, xmm1, 0",
            "xor r8d, r8d",
            "test {kind:e}, {kind:e}",
            "jnz 8f",
            "6:",
            "movd xmm2, dword ptr [{weights} + r8 + 2]",
            "punpcklbw xmm2, xmm5",
            "punpcklwd xmm2, xmm5",
            "movdqa xmm3, xmm2",
            "pand xmm2, xmm7",
            "psrld xmm3, 4",
            "psubd xmm2, xmm6",
            "psubd xmm3, xmm6",
            "cvtdq2ps xmm2, xmm2",
            "cvtdq2ps xmm3, xmm3",
            "mulps xmm2, xmm1",
            "mulps xmm3, xmm1",
            "movups xmm4, [{input} + r8 * 4]",
            "mulps xmm2, xmm4",
            "movups xmm4, [{input} + r8 * 4 + 64]",
            "mulps xmm3, xmm4",
            "addps xmm0, xmm2",
            "addps xmm0, xmm3",
            "add r8, 4",
            "cmp r8, 16",
            "jb 6b",
            "add {weights}, 18",
            "add {input}, 128",
            "jmp 12f",
            "8:",
            "mov r9d, r8d",
            "shr r9d, 7",
            "shl r9d, 6",
            "mov eax, r8d",
            "and eax, 32",
            "add r9d, eax",
            "mov edx, r8d",
            "and edx, 31",
            "add r9d, edx",
            "movd xmm2, dword ptr [{weights} + r9]",
            "punpcklbw xmm2, xmm5",
            "punpcklwd xmm2, xmm5",
            "test r8d, 64",
            "jz 10f",
            "psrld xmm2, 4",
            "10:",
            "pand xmm2, xmm7",
            "mov r9d, r8d",
            "shr r9d, 7",
            "shl r9d, 5",
            "add r9d, edx",
            "movd xmm3, dword ptr [{weights} + r9 + 128]",
            "punpcklbw xmm3, xmm5",
            "punpcklwd xmm3, xmm5",
            "mov ecx, r8d",
            "shr ecx, 5",
            "and ecx, 3",
            "shl ecx, 1",
            "movd xmm4, ecx",
            "psrld xmm3, xmm4",
            "pand xmm3, xmm6",
            "pslld xmm3, 4",
            "por xmm2, xmm3",
            "mov eax, 32",
            "movd xmm4, eax",
            "pshufd xmm4, xmm4, 0",
            "psubd xmm2, xmm4",
            "mov r9d, r8d",
            "shr r9d, 4",
            "movsx eax, byte ptr [{weights} + r9 + 192]",
            "cvtsi2ss xmm4, eax",
            "mulss xmm4, xmm1",
            "shufps xmm4, xmm4, 0",
            "cvtdq2ps xmm2, xmm2",
            "mulps xmm2, xmm4",
            "movups xmm3, [{input} + r8 * 4]",
            "mulps xmm2, xmm3",
            "addps xmm0, xmm2",
            "add r8, 4",
            "cmp r8, 256",
            "jb 8b",
            "add {weights}, 210",
            "add {input}, 1024",
            "12:",
            "dec {blocks}",
            "jnz 2b",
            "movhlps xmm1, xmm0",
            "addps xmm0, xmm1",
            "pshufd xmm1, xmm0, 0x55",
            "addss xmm0, xmm1",
            "movd {result:e}, xmm0",
            "fxrstor64 [{state}]",
            state = in(reg) state.as_mut_ptr(),
            mxcsr = in(reg) &mxcsr,
            kind = in(reg) kind,
            weights = inout(reg) weights => _,
            input = inout(reg) input_ptr => _,
            blocks = inout(reg) blocks => _,
            result = out(reg) result,
            out("rax") _, out("rcx") _, out("rdx") _, out("r8") _, out("r9") _,
            options(nostack),
        );
    }
    Some(f32::from_bits(result))
}
