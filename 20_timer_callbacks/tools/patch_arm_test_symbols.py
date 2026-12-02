#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0

"""Populate the reserved debug-symbol section of a linked ARM test ELF."""

import argparse
import json
import os
from pathlib import Path
import struct
import subprocess
import tempfile

from elftools.elf.elffile import ELFFile

PROJECT = Path(__file__).resolve().parents[1]


def patch(image):
    with image.open("rb") as stream:
        elf = ELFFile(stream)
        if elf.elfclass != 64 or not elf.little_endian or elf.get_machine_arch() != "AArch64":
            raise ValueError("Expected a little-endian 64-bit AArch64 ELF")
        table = elf.get_section_by_name(".symtab")
        section = elf.get_section_by_name(".kernel_symbols")
        if table is None or section is None or section["sh_type"] != "SHT_PROGBITS":
            raise ValueError("ELF is missing the symbol table or reserved symbol section")
        count_symbols = table.get_symbol_by_name("NUM_KERNEL_SYMBOLS") or []
        if len(count_symbols) != 1 or count_symbols[0]["st_size"] != 8:
            raise ValueError("ELF has no unique 64-bit NUM_KERNEL_SYMBOLS")
        counter = count_symbols[0]
        counter_section = elf.get_section(counter["st_shndx"])
        counter_offset = counter_section["sh_offset"] + counter["st_value"] - counter_section["sh_addr"]
        if counter_offset < counter_section["sh_offset"] or counter_offset + 8 > counter_section["sh_offset"] + counter_section["sh_size"]:
            raise ValueError("NUM_KERNEL_SYMBOLS is outside its file-backed section")
        functions = sorted(
            (symbol["st_value"], symbol["st_size"], symbol.name)
            for symbol in table.iter_symbols()
            if symbol["st_info"]["type"] == "STT_FUNC" and symbol["st_size"] and symbol.name
        )
        section_address = section["sh_addr"]
        section_offset = section["sh_offset"]
        section_size = section["sh_size"]
    if not functions:
        raise ValueError("No function symbols found")
    demangled = subprocess.run(["rustfilt"], input="\n".join(name for _, _, name in functions) + "\n",
                               text=True, capture_output=True, check=True).stdout.splitlines()
    if len(demangled) != len(functions):
        raise ValueError("Demangler returned an unexpected number of symbol names")

    with tempfile.TemporaryDirectory(prefix="rustypi5-symbols-") as temporary:
        temporary = Path(temporary)
        source = temporary / "test_symbols.rs"
        entries = [f"    Symbol::new({address}, {size}, {json.dumps(name, ensure_ascii=False)}),"
                   for (address, size, _), name in zip(functions, demangled)]
        source.write_text("use debug_symbol_types::Symbol;\n"
                          "#[no_mangle]\n#[link_section = \".rodata.symbol_desc\"]\n"
                          f"static KERNEL_SYMBOLS: [Symbol; {len(entries)}] = [\n"
                          + "\n".join(entries) + "\n];\n", encoding="utf-8")
        env = os.environ.copy()
        env["KERNEL_SYMBOLS_DEMANGLED_RS"] = str(source)
        env["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join([
            "-C", f"link-arg=--script={PROJECT / 'kernel_symbols' / 'kernel_symbols.ld'}",
            "-C", f"link-arg=--section-start=.rodata={section_address:#x}",
        ])
        target = PROJECT / "target" / "test-symbols"
        subprocess.run(["cargo", "rustc", "--locked", "--manifest-path", str(PROJECT / "kernel_symbols" / "Cargo.toml"),
                        "--target", "aarch64-unknown-none-softfloat", "--target-dir", str(target), "--release"],
                       cwd=PROJECT, env=env, check=True)
        symbols_elf = target / "aarch64-unknown-none-softfloat" / "release" / "kernel_symbols"
        blob = temporary / "symbols.bin"
        objcopy = os.environ.get("RUSTYPI5_OBJCOPY", "rust-objcopy")
        subprocess.run([objcopy, "--strip-all", "-O", "binary", str(symbols_elf), str(blob)], check=True)
        data = blob.read_bytes()
    if len(data) > section_size:
        raise ValueError(f"Symbol data requires {len(data)} bytes; reserved section has {section_size}")
    with image.open("r+b") as stream:
        stream.seek(section_offset)
        stream.write(data)
        stream.seek(counter_offset)
        stream.write(struct.pack("<Q", len(functions)))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("image", type=Path)
    args = parser.parse_args()
    patch(args.image.resolve())
    print(f"Patched debug symbols: {args.image}")


if __name__ == "__main__":
    main()
