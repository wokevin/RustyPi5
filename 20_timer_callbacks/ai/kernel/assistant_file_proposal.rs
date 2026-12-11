// SPDX-License-Identifier: MIT OR Apache-2.0

//! Bounded, explicitly selected user-workspace file proposals. No tool execution.

pub(crate) const MAX_SOURCE: usize = 192;
pub(crate) const MAX_REQUEST: usize = 512;

pub(crate) fn check_path(path: &[u8]) -> Result<(), &'static str> {
    let relative = path
        .strip_prefix(b"/home/usera/workspace/")
        .ok_or("Select a file under /home/usera/workspace")?;
    if relative.split(|&byte| byte == b'/').any(|part| {
        part.is_empty()
            || part == b"."
            || part == b".."
            || part.eq_ignore_ascii_case(b"kernel")
            || part.eq_ignore_ascii_case(b"boot")
            || part.eq_ignore_ascii_case(b"shims")
            || part.eq_ignore_ascii_case(b".git")
    }) || !path
        .iter()
        .all(|byte| matches!(byte, b' '..=b'~') && *byte != b'\\')
    {
        return Err("Protected or invalid workspace path");
    }
    Ok(())
}

pub(crate) fn request<'a>(
    task: &[u8],
    source: &[u8],
    output: &'a mut [u8],
) -> Result<&'a str, &'static str> {
    if source.is_empty() || source.len() > MAX_SOURCE {
        return Err("Editing currently requires a file of 1 to 192 bytes");
    }
    if !source
        .iter()
        .all(|byte| matches!(byte, b'\n' | b'\t' | b'\r' | b' '..=b'~'))
    {
        return Err("Editing currently requires an ASCII text file");
    }
    if task.is_empty() || !task.iter().all(|byte| matches!(byte, b' '..=b'~')) {
        return Err("Enter a printable editing instruction");
    }
    let separator = b" Show the complete corrected file in a code block: ";
    let size = task.len() + separator.len() + source.len();
    if size > output.len() || size > MAX_REQUEST {
        return Err("File and instruction exceed the editing request limit");
    }
    output[..task.len()].copy_from_slice(task);
    output[task.len()..task.len() + separator.len()].copy_from_slice(separator);
    output[task.len() + separator.len()..size].copy_from_slice(source);
    core::str::from_utf8(&output[..size]).map_err(|_| "Editing request is not UTF-8")
}

/// Select the first complete fenced block for explicit review, never a partial block.
pub(crate) fn replacement(reply: &[u8]) -> Result<&[u8], &'static str> {
    let start = reply
        .windows(3)
        .position(|bytes| bytes == b"```")
        .ok_or("No fenced file proposal; nothing can be saved")?
        + 3;
    let header = reply[start..]
        .iter()
        .position(|&byte| byte == b'\n')
        .ok_or("Incomplete file proposal; nothing can be saved")?
        + start
        + 1;
    let end = reply[header..]
        .windows(3)
        .position(|bytes| bytes == b"```")
        .ok_or("Incomplete file proposal; nothing can be saved")?
        + header;
    if end == header || reply[end - 1] != b'\n' {
        return Err("Incomplete file proposal; nothing can be saved");
    }
    let contents = &reply[header..end];
    if contents.len() > 6144
        || !contents
            .iter()
            .all(|byte| matches!(byte, b'\n' | b'\r' | b'\t' | b' '..=b'~'))
    {
        return Err("Proposal is not bounded ASCII text; nothing can be saved");
    }
    Ok(contents)
}
