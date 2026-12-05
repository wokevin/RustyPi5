# Xtra 1 - JTAG boot

This is an inherited tutorial extra retained from the repository's upstream lineage; it is not part
of the active QEMU x86 filesystem or AI work. The binary waits for a `JTAG` debugger to connect.

Run `make -f JtagMakefile` from this directory to build the boot image, or use
`python3 utils/devtool.py make_xtra` from the repository root. See the [main README](../README.md)
for current RustyPi5 status and fork attribution.
