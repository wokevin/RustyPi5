// SPDX-License-Identifier: MIT OR Apache-2.0
//
// Copyright (c) 2021-2023 Andre Richter <andre.o.richter@gmail.com>

//--------------------------------------------------------------------------------------------------
// Definitions
//--------------------------------------------------------------------------------------------------

// Load the address of a symbol into a register, PC-relative.
//
// The symbol must lie within +/- 4 GiB of the Program Counter.
//
// # Resources
//
// - https://sourceware.org/binutils/docs-2.36/as/AArch64_002dRelocations.html
.macro ADR_REL register, symbol
	adrp	\register, \symbol
	add	\register, \register, #:lo12:\symbol
.endm

// Load the address of a symbol into a register, absolute.
//
// # Resources
//
// - https://sourceware.org/binutils/docs-2.36/as/AArch64_002dRelocations.html
.macro ADR_ABS register, symbol
	movz	\register, #:abs_g3:\symbol
	movk	\register, #:abs_g2_nc:\symbol
	movk	\register, #:abs_g1_nc:\symbol
	movk	\register, #:abs_g0_nc:\symbol
.endm

//--------------------------------------------------------------------------------------------------
// Public Code
//--------------------------------------------------------------------------------------------------
.section .text._start

//------------------------------------------------------------------------------
// fn _start()
//------------------------------------------------------------------------------
_start:
.if {CONST_PI5_IMAGE_HEADER}
	// AArch64 Image header: include NOLOAD storage in the bootloader's reservation.
	b	.L_kernel_entry
	.long	0
	.quad	0x80000
	.quad	__kernel_image_size
	.quad	6
	.quad	0
	.quad	0
	.quad	0
	.long	0x644d5241
	.long	0
.L_kernel_entry:
.endif
	// Preserve the firmware argument before using x0 for early boot work.
	mov	x19, x0

	// Only proceed if the core executes in EL2. Park it otherwise.
	mrs	x0, CurrentEL
	cmp	x0, {CONST_CURRENTEL_EL2}
	b.ne	.L_parking_loop

	// Select the boot core using the full affinity identity.
	mrs	x1, MPIDR_EL1
	ubfx	x2, x1, #0, #24
	ubfx	x3, x1, #32, #8
	orr	x2, x2, x3, lsl #32
	ldr	x3, BOOT_CORE_ID
	cmp	x2, x3
	b.ne	_start_secondary

	// If execution reaches here, it is the boot core.
.if {CONST_PI5_IMAGE_HEADER}
	// The firmware must supply an accessible DTB in the first GiB of RAM.
	// Reject overlaps before writing BSS, while still running without a stack.
	ADR_REL x10, _start
	ADR_REL x11, __boot_core_stack_end_exclusive
	mov	x9, #0x80000
	cmp	x19, x9
	b.lo	.L_pi5_bad_firmware
	tst	x19, #7
	b.ne	.L_pi5_bad_firmware
	mov	x9, #0x40000000
	sub	x9, x9, #40
	cmp	x19, x9
	b.hi	.L_pi5_bad_firmware
	cmp	x19, x11
	b.lo	.L_pi5_bad_firmware

	ldr	w0, [x19]
	rev	w0, w0
	movz	w1, #0xfeed
	movk	w1, #0xd00d, lsl #16
	cmp	w0, w1
	b.ne	.L_pi5_bad_firmware
	ldr	w0, [x19, #4]
	rev	w0, w0
	cmp	w0, #40
	b.lo	.L_pi5_bad_firmware
	mov	w1, #0x200000
	cmp	w0, w1
	b.hi	.L_pi5_bad_firmware
	mov	x20, x0
	add	x13, x19, x0
	mov	x9, #0x40000000
	cmp	x13, x9
	b.hi	.L_pi5_bad_firmware

	// Reservation entries are big-endian address/size pairs terminated by zeros.
	ldr	w0, [x19, #16]
	rev	w0, w0
	cmp	w0, #40
	b.lo	.L_pi5_bad_firmware
	tst	w0, #7
	b.ne	.L_pi5_bad_firmware
	add	x12, x19, x0
	ldr	w1, [x19, #8]
	rev	w1, w1
	tst	w1, #3
	b.ne	.L_pi5_bad_firmware
	add	x14, x19, x1
	cmp	x14, x13
	b.hi	.L_pi5_bad_firmware
	cmp	x14, x12
	b.lo	.L_pi5_bad_firmware
.L_pi5_reservation_loop:
	adds	x9, x12, #16
	b.cs	.L_pi5_bad_firmware
	cmp	x9, x14
	b.hi	.L_pi5_bad_firmware
	ldp	x0, x1, [x12], #16
	rev	x0, x0
	rev	x1, x1
	orr	x2, x0, x1
	cbz	x2, .L_pi5_firmware_checked
	cbz	x1, .L_pi5_bad_firmware
	adds	x2, x0, x1
	b.cs	.L_pi5_bad_firmware
	cmp	x0, x11
	b.hs	.L_pi5_reservation_loop
	cmp	x2, x10
	b.hi	.L_pi5_bad_firmware
	b	.L_pi5_reservation_loop
.L_pi5_firmware_checked:
.else
	mov	x20, xzr
.endif

	// Initialize DRAM.
	ADR_REL	x0, __bss_start
	ADR_REL x1, __bss_end_exclusive

.L_bss_init_loop:
	cmp	x0, x1
	b.eq	.L_prepare_rust
	stp	xzr, xzr, [x0], #16
	b	.L_bss_init_loop

	// Prepare the jump to Rust code.
.L_prepare_rust:
	// Store after clearing BSS; the value remains an untrusted physical address.
	ADR_REL x4, ARM_BOOT_FIRMWARE_ARGUMENT
	str	x19, [x4]
	ADR_REL x4, ARM_BOOT_FIRMWARE_ARGUMENT_SIZE
	str	x20, [x4]

	// Load the base address of the kernel's translation tables.
	ldr	x0, PHYS_KERNEL_TABLES_BASE_ADDR // provided by bsp/__board_name__/memory/mmu.rs

	// Load the _absolute_ addresses of the following symbols. Since the kernel is linked at
	// the top of the 64 bit address space, these are effectively virtual addresses.
	ADR_ABS	x1, __boot_core_stack_end_exclusive
	ADR_ABS	x2, kernel_init

	// Load the PC-relative address of the stack and set the stack pointer.
	//
	// Since _start() is the first function that runs after the firmware has loaded the kernel
	// into memory, retrieving this symbol PC-relative returns the "physical" address.
	//
	// Setting the stack pointer to this value ensures that anything that still runs in EL2,
	// until the kernel returns to EL1 with the MMU enabled, works as well. After the return to
	// EL1, the virtual address of the stack retrieved above will be used.
	ADR_REL	x3, __boot_core_stack_end_exclusive
	mov	sp, x3

	// Read the CPU's timer counter frequency and store it in ARCH_TIMER_COUNTER_FREQUENCY.
	// Abort if the frequency read back as 0.
	ADR_REL	x4, ARCH_TIMER_COUNTER_FREQUENCY // provided by aarch64/time.rs
	mrs	x5, CNTFRQ_EL0
	cmp	x5, xzr
	b.eq	.L_parking_loop
	str	w5, [x4]

	// Jump to Rust code. x0, x1 and x2 hold the function arguments provided to _start_rust().
	b	_start_rust

.if {CONST_PI5_IMAGE_HEADER}
.L_pi5_bad_firmware:
	// Best-effort diagnostic on the firmware-configured BCM2712 debug UART.
	ldr	x0, =0x107d001000
	adr	x1, .L_pi5_bad_firmware_message
.L_pi5_message_loop:
	ldrb	w2, [x1], #1
	cbz	w2, .L_parking_loop
	mov	w3, #0x10000
.L_pi5_uart_wait:
	ldr	w4, [x0, #0x18]
	tbz	w4, #5, .L_pi5_uart_write
	subs	w3, w3, #1
	b.ne	.L_pi5_uart_wait
	b	.L_parking_loop
.L_pi5_uart_write:
	str	w2, [x0]
	b	.L_pi5_message_loop
.L_pi5_bad_firmware_message:
	.asciz "Pi5: invalid or overlapping firmware DTB/reservation\r\n"
	.balign 4
.endif

	// Infinitely wait for events (aka "park the core").
.L_parking_loop:
	wfe
	b	.L_parking_loop

.size	_start, . - _start
.type	_start, function
.global	_start

//------------------------------------------------------------------------------
// fn _start_secondary()
//
// Entry point for secondary cores, released via PSCI CPU_ON or the classic Raspberry Pi
// spin-table mechanism (see `cpu::smp`). At this point:
//
// - The MMU is disabled. Firmware may call this entry directly with arbitrary x1.
//------------------------------------------------------------------------------
_start_secondary:
	// Only proceed if the core executes in EL2. Park it otherwise.
	mrs	x0, CurrentEL
	cmp	x0, {CONST_CURRENTEL_EL2}
	b.ne	.L_parking_loop

	// BCM2712 numbers cores in Aff1; Pi 3/4 use Aff0. Reject unexpected
	// affinities before touching a stack, including the boot core's identity.
	mrs	x7, MPIDR_EL1
	ubfx	x1, x7, #{CONST_CORE_ID_SHIFT}, #8
	lsl	x2, x1, #{CONST_CORE_ID_SHIFT}
	eor	x7, x7, x2
	tst	x7, #0xffffff
	b.ne	.L_parking_loop
	ubfx	x7, x7, #32, #8
	cbnz	x7, .L_parking_loop
	cmp	x1, #1
	b.lo	.L_parking_loop
	cmp	x1, #3
	b.hi	.L_parking_loop

	// Each secondary owns one 128 KiB slot, indexed from zero.
	sub	x1, x1, #1
	ADR_REL	x2, __secondary_core_stacks_start
	mov	x3, {CONST_SECONDARY_CORE_STACK_SIZE}
	mul	x4, x1, x3
	add	x2, x2, x4
	add	x2, x2, x3
	mov	sp, x2

	// Load the base address of the kernel's translation tables (shared with the boot core).
	ldr	x0, PHYS_KERNEL_TABLES_BASE_ADDR

	// Load the _absolute_ (virtual) addresses for the post-MMU stack and Rust entry point.
	ADR_ABS	x5, __secondary_core_stacks_start
	mul	x6, x1, x3
	add	x5, x5, x6
	add	x5, x5, x3          // Virtual, exclusive-end stack address for this core.
	ADR_ABS	x6, kernel_init_secondary

	mov	x1, x5
	mov	x2, x6

	b	_start_rust_secondary

.size	_start_secondary, . - _start_secondary
.type	_start_secondary, function
.global	_start_secondary
