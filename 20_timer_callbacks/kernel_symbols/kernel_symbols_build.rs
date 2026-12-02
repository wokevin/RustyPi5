//! Enable generated symbol inclusion when the external demangled symbol source exists.

use std::{env, path::Path};

fn main() {
    println!("cargo:rerun-if-env-changed=KERNEL_SYMBOLS_DEMANGLED_RS");
    // Rebuild when linker-provided kernel symbol layout changes.
    if let Ok(path) = env::var("KERNEL_SYMBOLS_DEMANGLED_RS") {
        if Path::new(&path).exists() {
            println!("cargo:rustc-cfg=feature=\"generated_symbols_available\"")
        }
    }

    println!(
        "cargo:rerun-if-changed={}",
        Path::new("kernel_symbols.ld").display()
    );
}
