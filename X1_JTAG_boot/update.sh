#!/usr/bin/env bash

# Build both board variants and refresh the checked-in JTAG boot images.
BSP=rpi4 make -f JtagMakefile
cp kernel8.img jtag_boot_rpi4.img
make -f JtagMakefile
cp kernel8.img jtag_boot_rpi3.img
rm kernel8.img
