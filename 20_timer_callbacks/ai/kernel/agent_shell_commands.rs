// SPDX-License-Identifier: MIT OR Apache-2.0

//! Session-local request collection for the future on-device agent.

use super::{agent_request::Request, user};

macro_rules! text {
    ($name:ident, $value:expr) => {
        #[link_section = ".user_data"]
        static $name: [u8; $value.len()] = *$value;
    };
}

text!(
    USAGE,
    b"Usage: agent ask <text> | agent add <text> | agent review | agent clear\r\n"
);
text!(REVIEW, b"Request (session only):\r\n");
text!(EMPTY, b"Request is empty.\r\n");
text!(
    STATUS,
    b"No model connected. No code generated, built, approved, or installed.\r\n"
);
text!(
    UNAVAILABLE,
    b"I'm sorry Dave, I can't do that until I'm implemented.\r\nAgent unavailable: no model or inference runtime connected; question not saved.\r\n"
);
text!(CLEARED, b"Request cleared.\r\n");
text!(SAVED, b"Request line added; no model connected.\r\n");
text!(TOO_LONG, b"Agent request too long; request unchanged.\r\n");
text!(
    LOG_FAILED,
    b"Agent activity logging failed; see diagnostic above.\r\n"
);
text!(REVIEW_CMD, b"review");
text!(CLEAR_CMD, b"clear");
text!(ADD_CMD, b"add");
text!(ASK_CMD, b"ask");

#[link_section = ".user_data"]
static mut REQUEST: Request = Request::new();

#[link_section = ".user_text"]
unsafe fn emit(mut data: *const u8, mut length: usize) {
    while length != 0 {
        let count = if length > 1024 { 1024 } else { length };
        user::user_print(data, count);
        data = data.add(count);
        length -= count;
    }
}

#[link_section = ".user_text"]
unsafe fn equal(line: *const u8, length: usize, expected: *const u8, expected_len: usize) -> bool {
    if length != expected_len {
        return false;
    }
    let mut index = 0;
    while index < length {
        if line.add(index).read() != expected.add(index).read() {
            return false;
        }
        index += 1;
    }
    true
}

#[link_section = ".user_text"]
unsafe fn log(event: usize) {
    if user::user_syscall(crate::user::SYS_AGENT_LOG, event, 0) != 0 {
        emit(LOG_FAILED.as_ptr(), LOG_FAILED.len());
    }
}

/// Process one standard-shell agent command without executing any request.
///
/// # Safety
///
/// The caller must be the sole shell session. `input` must be readable for
/// `length` bytes and must not overlap the mutable request storage.
#[link_section = ".user_text"]
pub unsafe fn command(input: *const u8, length: usize) {
    let request = &mut *core::ptr::addr_of_mut!(REQUEST);
    if equal(input, length, CLEAR_CMD.as_ptr(), CLEAR_CMD.len()) {
        request.clear();
        emit(CLEARED.as_ptr(), CLEARED.len());
        log(crate::user::AGENT_CLEARED);
    } else if equal(input, length, REVIEW_CMD.as_ptr(), REVIEW_CMD.len()) {
        let (bytes, used) = request.contents();
        if used == 0 {
            emit(EMPTY.as_ptr(), EMPTY.len());
        } else {
            emit(REVIEW.as_ptr(), REVIEW.len());
            emit(bytes, used);
        }
        emit(STATUS.as_ptr(), STATUS.len());
        log(crate::user::AGENT_REVIEWED);
    } else if length > ASK_CMD.len()
        && input.add(ASK_CMD.len()).read() == b' '
        && equal(input, ASK_CMD.len(), ASK_CMD.as_ptr(), ASK_CMD.len())
    {
        let mut start = ASK_CMD.len() + 1;
        while start < length && input.add(start).read() == b' ' {
            start += 1;
        }
        if start == length {
            emit(USAGE.as_ptr(), USAGE.len());
        } else {
            emit(UNAVAILABLE.as_ptr(), UNAVAILABLE.len());
            log(crate::user::AGENT_ASK_UNAVAILABLE);
        }
    } else if length > ADD_CMD.len()
        && input.add(ADD_CMD.len()).read() == b' '
        && equal(input, ADD_CMD.len(), ADD_CMD.as_ptr(), ADD_CMD.len())
    {
        let mut start = ADD_CMD.len() + 1;
        while start < length && input.add(start).read() == b' ' {
            start += 1;
        }
        if start == length {
            emit(USAGE.as_ptr(), USAGE.len());
        } else if request.append(input.add(start), length - start) {
            emit(SAVED.as_ptr(), SAVED.len());
            log(crate::user::AGENT_ADDED);
        } else {
            emit(TOO_LONG.as_ptr(), TOO_LONG.len());
            log(crate::user::AGENT_ADD_REJECTED);
        }
    } else {
        emit(USAGE.as_ptr(), USAGE.len());
    }
}
