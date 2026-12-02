/* SPDX-License-Identifier: MIT OR Apache-2.0
 *
 * Copyright (c) 2018-2022 Andre Richter <andre.o.richter@gmail.com>
 */

INCLUDE kernel_virt_addr_space_size.ld;

PAGE_SIZE = 64K;
PAGE_MASK = PAGE_SIZE - 1;

/* Size reserved per secondary core's stack. Must stay in sync with
 * `bsp::raspberrypi::memory::SECONDARY_CORE_STACK_SIZE`. */
SECONDARY_CORE_STACK_SIZE = 128K;

/* Compile-time ceiling on the number of cores this board's static structures are sized for. This
 * is not an assumption about how many cores actually exist or respond at boot — it only reserves
 * stack memory for up to this many secondary cores. Must stay in sync with
 * `bsp::raspberrypi::cpu::MAX_SUPPORTED_CORES`. */
MAX_SUPPORTED_CORES = 8;
NUM_SECONDARY_CORES = MAX_SUPPORTED_CORES - 1;

/* The kernel's virtual address range will be:
 *
 * [END_ADDRESS_INCLUSIVE, START_ADDRESS]
 * [u64::MAX             , (u64::MAX - __kernel_virt_addr_space_size) + 1]
 */
__kernel_virt_start_addr = ((0xffffffffffffffff - __kernel_virt_addr_space_size) + 1);

/* The physical address at which the the kernel binary will be loaded by the Raspberry's firmware */
__rpi_phys_binary_load_addr = 0x80000;
BOOT_CORE_STACK_SIZE = 512K;


ENTRY(__rpi_phys_binary_load_addr)

/* Flags:
 *     4 == R
 *     5 == RX
 *     6 == RW
 *
 * Segments are marked PT_LOAD below so that the ELF file provides virtual and physical addresses.
 * It doesn't mean all of them need actually be loaded.
 */
PHDRS
{
    segment_code                  PT_LOAD FLAGS(5);
    segment_data                  PT_LOAD FLAGS(6);
    segment_heap                  PT_LOAD FLAGS(6);
    segment_secondary_core_stacks PT_LOAD FLAGS(6);
    segment_boot_core_stack       PT_LOAD FLAGS(6);
}

SECTIONS
{
    . =  __kernel_virt_start_addr;

    ASSERT((. & PAGE_MASK) == 0, "Start of address space is not page aligned")

    /***********************************************************************************************
    * Code + RO Data + Global Offset Table
    ***********************************************************************************************/
    __code_start = .;
    .text : AT(__rpi_phys_binary_load_addr)
    {
        KEEP(*(.text._start))
        *(.text._start_arguments) /* Constants (or statics in Rust speak) read by _start(). */
        *(.text._start_rust)      /* The Rust entry point */
        *(.text*)                 /* Everything else */
    } :segment_code

    .rodata         : ALIGN(8) { *(.rodata*) } :segment_code
    .kernel_symbols : ALIGN(8) {
        __kernel_symbols_start = .;
        . += 32 * 1024;
    } :segment_code

    . = ALIGN(PAGE_SIZE);
    __code_end_exclusive = .;

    /***********************************************************************************************
    * Data + BSS
    ***********************************************************************************************/
    __data_start = .;
    .data : { *(.data*) } :segment_data

    /* Section is zeroed in pairs of u64. Align start and end to 16 bytes */
    .bss (NOLOAD) : ALIGN(16)
    {
        __bss_start = .;
        *(.bss*);
        . = ALIGN(16);
        __bss_end_exclusive = .;
    } :segment_data

    . = ALIGN(PAGE_SIZE);
    __data_end_exclusive = .;

    /***********************************************************************************************
    * Heap
    ***********************************************************************************************/
    __heap_start = .;
    .heap (NOLOAD) :
    {
        . += 16 * 1024 * 1024;
    } :segment_heap
    __heap_end_exclusive = .;

    ASSERT((. & PAGE_MASK) == 0, "Heap is not page aligned")

    /***********************************************************************************************
    * Secondary Core Stacks
    *
    * One reserved stack region per possible secondary core (up to MAX_SUPPORTED_CORES - 1). The
    * boot core (core 0) continues to use the separate `.boot_core_stack` region below. Like `.bss`
    * and `.heap` above, this section has no explicit `AT()`, so it inherits a valid, low physical
    * load address (continuing the delta established by `.text`'s `AT()`), making it accessible via
    * `ADR_REL` before the MMU is enabled, and via `ADR_ABS` (its virtual address) afterwards.
    ***********************************************************************************************/
    __secondary_core_stacks_start = .;
    .secondary_core_stacks (NOLOAD) :
    {
        . += SECONDARY_CORE_STACK_SIZE * NUM_SECONDARY_CORES;
    } :segment_secondary_core_stacks
    __secondary_core_stacks_end_exclusive = .;

    ASSERT((. & PAGE_MASK) == 0, "Secondary core stacks region is not page aligned")

    /***********************************************************************************************
    * Boot Core Stack
    *
    * Keep the physical-to-virtual offset identical to the kernel image so that the early
    * PC-relative stack address and the post-MMU virtual address refer to the same storage.
    * The preceding page is deliberately absent from the translation tables.
    ***********************************************************************************************/
    . += PAGE_SIZE;
    .boot_core_stack (NOLOAD) : AT(__rpi_phys_binary_load_addr + (ADDR(.boot_core_stack) - __kernel_virt_start_addr))
    {
        __boot_core_stack_start = .;
        . += BOOT_CORE_STACK_SIZE;
        __boot_core_stack_end_exclusive = .;
    } :segment_boot_core_stack

    /* Image size includes NOLOAD storage and the guard, but excludes virtual-only MMIO space. */
    __kernel_image_size = __boot_core_stack_end_exclusive - __kernel_virt_start_addr;

    ASSERT((. & PAGE_MASK) == 0, "End of boot core stack is not page aligned")

    /***********************************************************************************************
    * MMIO Remap Reserved
    ***********************************************************************************************/
    __mmio_remap_start = .;
    . += 8 * 1024 * 1024;
    __mmio_remap_end_exclusive = .;

    ASSERT((. & PAGE_MASK) == 0, "MMIO remap reservation is not page aligned")

    /***********************************************************************************************
    * Misc
    ***********************************************************************************************/
    .got : { *(.got*) }
    ASSERT(SIZEOF(.got) == 0, "Relocation support not expected")

    /DISCARD/ : { *(.comment*) }
}
