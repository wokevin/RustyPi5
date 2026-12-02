// SPDX-License-Identifier: MIT OR Apache-2.0

//! Experimental single-user serial interface for the Pi 5 NVMe root.

use libkernel::{
    bsp, console,
    filesystem::pi5_root_session::{confirms_root_target, RootSession},
};

fn read_line<'a>(buffer: &'a mut [u8]) -> Result<&'a [u8], &'static str> {
    let console = console::console();
    let mut length = 0;
    let mut invalid = false;
    loop {
        let c = console.read_char();
        if c == '\n' {
            console.write_char('\n');
            console.check_rx()?;
            if invalid {
                return Err("Input contains invalid characters or is too long");
            }
            return Ok(&buffer[..length]);
        }
        if !c.is_ascii() || !((' '..='~').contains(&c)) || length == buffer.len() {
            invalid = true;
        } else if !invalid {
            buffer[length] = c as u8;
            length += 1;
            console.write_char(c);
        }
    }
}

fn emit(bytes: &[u8]) {
    let console = console::console();
    for &byte in bytes {
        if byte == b'\n' {
            console.write_char('\r');
        }
        console.write_char(match byte {
            b'\n' | b'\t' | b' '..=b'~' => byte as char,
            _ => '.',
        });
    }
}

/// The session borrows the namespace until the operator stops it or an I/O fails.
pub fn run(session: &mut bsp::driver::NvmeDeviceSession<'_>) -> Result<(), &'static str> {
    let (serial, namespace) = session.refresh_identity()?;
    let serial_len = serial
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(serial.len());
    let serial = core::str::from_utf8(&serial[..serial_len]).map_err(|_| "Invalid NVMe serial")?;
    let (nguid, eui64) = session.namespace_identifiers();
    libkernel::warn!(
        "EXPERIMENTAL writable root: recovery and commands can modify the selected NVMe namespace."
    );
    libkernel::warn!(
        "Target serial '{}', namespace {}, {} sectors; NGUID {:02x?}, EUI-64 {:02x?}.",
        serial,
        namespace,
        session.sectors(),
        nguid,
        eui64
    );
    libkernel::warn!("Verify the target and exclusive ownership independently. Device identifiers are not authenticated.");
    libkernel::info!("To authorize root recovery and filesystem writes for this boot, enter exactly: MOUNT {} {}", serial, namespace);
    let console = console::console();
    console.clear_rx();
    console.flush();
    let mut confirmation = [0; 48];
    let response = read_line(&mut confirmation)?;
    if !confirms_root_target(serial.as_bytes(), namespace, response) {
        return Err("Writable root authorization was not confirmed");
    }
    session.refresh_identity()?;
    let mut root = RootSession::mount(session)?;
    libkernel::info!("NVMe root mounted; single demo user, not an authenticated login.");
    libkernel::info!(
        "Commands: pwd, ls, cd, cat, mkdir, mkfile, writefile, append, rm, rmdir, help, exit"
    );
    let mut input = [0; 8191];
    loop {
        console.clear_rx();
        emit(b"rustypi5> ");
        console.flush();
        let line = match read_line(&mut input) {
            Ok(line) => line,
            Err(error) => {
                libkernel::warn!("Console input rejected: {}", error);
                continue;
            }
        };
        let line = line.strip_suffix(b" ").map_or(line, |_| {
            let end = line
                .iter()
                .rposition(|byte| *byte != b' ')
                .map_or(0, |index| index + 1);
            &line[..end]
        });
        let line = match line.iter().position(|byte| *byte != b' ') {
            Some(start) => &line[start..],
            None => continue,
        };
        let split = line
            .iter()
            .position(|byte| *byte == b' ')
            .unwrap_or(line.len());
        let command = &line[..split];
        let args = if split == line.len() {
            &line[split..]
        } else {
            &line[split + 1..]
        };
        match (command, args.is_empty()) {
            (b"help", true) => {
                emit(b"pwd ls cd cat mkdir mkfile writefile append rm rmdir help exit\n")
            }
            (b"exit", true) => return Ok(()),
            _ => {
                if let Err(error) = root.execute(command, args, emit) {
                    libkernel::warn!("Filesystem: {}", error);
                    if root.failed() {
                        return Err("Filesystem stopped after device or journal failure");
                    }
                }
            }
        }
    }
}
