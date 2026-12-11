// SPDX-License-Identifier: MIT OR Apache-2.0

//! Single-session QEMU desktop. Applications run in the shell's kernel syscall.

use super::{
    console::UART,
    video::{Color, TextConsole},
};
use crate::{
    filesystem::assistant_file_proposal,
    synchronization::{interface::Mutex, SpinLock},
};

const BG: Color = Color {
    r: 24,
    g: 54,
    b: 76,
};
const PANEL: Color = Color {
    r: 38,
    g: 42,
    b: 54,
};
const SELECTED: Color = Color {
    r: 40,
    g: 105,
    b: 150,
};
const WHITE: Color = Color {
    r: 235,
    g: 240,
    b: 245,
};
const MUTED: Color = Color {
    r: 185,
    g: 195,
    b: 205,
};
const ROW_HEIGHT: u32 = 24;
const LIST_TOP: u32 = 110;

#[derive(Clone, Copy, PartialEq)]
enum View {
    Launcher,
    Files,
    Preview,
    Assistant,
    Review,
}

struct Desktop {
    view: View,
    width: u32,
    height: u32,
    x: u32,
    y: u32,
    buttons: u8,
    selected: usize,
    scroll: usize,
    path: [u8; 512],
    path_len: usize,
    listing: [u8; 8192],
    listing_len: usize,
    file: [u8; 6144],
    file_len: usize,
    prompt: [u8; 192],
    prompt_len: usize,
    reply: [u8; 32768],
    reply_len: usize,
    busy: bool,
    shutting_down: bool,
    editing: bool,
    review_original: bool,
    prompt_processed: usize,
    prompt_total: usize,
    error: Option<&'static str>,
    mouse_error: Option<&'static str>,
}

static DESKTOP: SpinLock<Desktop> = SpinLock::new(Desktop::new());

impl Desktop {
    const fn new() -> Self {
        Self {
            view: View::Launcher,
            width: 0,
            height: 0,
            x: 0,
            y: 0,
            buttons: 0,
            selected: 0,
            scroll: 0,
            path: [0; 512],
            path_len: 0,
            listing: [0; 8192],
            listing_len: 0,
            file: [0; 6144],
            file_len: 0,
            prompt: [0; 192],
            prompt_len: 0,
            reply: [0; 32768],
            reply_len: 0,
            busy: false,
            shutting_down: false,
            editing: false,
            review_original: false,
            prompt_processed: 0,
            prompt_total: 0,
            error: None,
            mouse_error: None,
        }
    }

    fn reset(&mut self, width: u32, height: u32, mouse_error: Option<&'static str>) {
        self.view = View::Launcher;
        self.width = width;
        self.height = height;
        self.x = width / 2;
        self.y = height / 2;
        self.buttons = 0;
        self.selected = 0;
        self.scroll = 0;
        self.path[..11].copy_from_slice(b"/home/usera");
        self.path_len = 11;
        self.listing_len = 0;
        self.file_len = 0;
        self.prompt_len = 0;
        self.reply_len = 0;
        self.busy = false;
        self.shutting_down = false;
        self.editing = false;
        self.review_original = false;
        self.prompt_processed = 0;
        self.prompt_total = 0;
        self.error = None;
        self.mouse_error = mouse_error;
    }

    fn rows(&self) -> usize {
        ((self.height.saturating_sub(LIST_TOP + 50)) / ROW_HEIGHT).max(1) as usize
    }
    fn count(&self) -> usize {
        self.listing[..self.listing_len]
            .iter()
            .filter(|&&b| b == b'\n')
            .count()
    }
    fn entry(&self, index: usize) -> Option<&[u8]> {
        self.listing[..self.listing_len]
            .split(|&b| b == b'\n')
            .nth(index)
            .filter(|entry| !entry.is_empty())
    }
    fn load_directory(&mut self) {
        match crate::filesystem::shell::list_directory(
            &self.path[..self.path_len],
            &mut self.listing,
        ) {
            Ok(size) => {
                self.listing_len = size;
                self.error = None;
            }
            Err(error) => {
                self.listing_len = 0;
                self.error = Some(error);
            }
        }
        self.selected = 0;
        self.scroll = 0;
    }
    fn parent(&mut self) {
        if self.path_len > 1 {
            if let Some(pos) = self.path[..self.path_len].iter().rposition(|&b| b == b'/') {
                self.path_len = pos.max(1);
            }
        }
        self.load_directory();
    }
    fn open(&mut self) {
        let mut name = [0u8; 256];
        let (length, directory) = match self.entry(self.selected) {
            Some(entry) if entry.len() <= name.len() => {
                name[..entry.len()].copy_from_slice(entry);
                (entry.len(), entry.last() == Some(&b'/'))
            }
            Some(_) => {
                self.error = Some("Entry name exceeds desktop capacity");
                return;
            }
            None => return,
        };
        let name_len = length - usize::from(directory);
        let separator = usize::from(self.path_len != 1);
        if self.path_len + separator + name_len > self.path.len() {
            self.error = Some("Path exceeds desktop capacity");
            return;
        }
        let old_len = self.path_len;
        if separator != 0 {
            self.path[self.path_len] = b'/';
            self.path_len += 1;
        }
        self.path[self.path_len..self.path_len + name_len].copy_from_slice(&name[..name_len]);
        self.path_len += name_len;
        if directory {
            self.load_directory();
        } else {
            match crate::filesystem::shell::read_file(&self.path[..self.path_len], &mut self.file) {
                Ok(size) => {
                    self.file_len = size;
                    self.view = View::Preview;
                    self.scroll = 0;
                    self.error = None;
                }
                Err(error) => {
                    self.path_len = old_len;
                    self.error = Some(error);
                }
            }
        }
    }
    fn preview_back(&mut self) {
        self.view = View::Files;
        self.parent();
    }
    fn move_selection(&mut self, down: bool) {
        let count = if self.view == View::Launcher {
            4
        } else {
            self.count()
        };
        if count == 0 {
            return;
        }
        if down {
            self.selected = (self.selected + 1).min(count - 1);
        } else {
            self.selected = self.selected.saturating_sub(1);
        }
        let rows = self.rows();
        if self.selected < self.scroll {
            self.scroll = self.selected;
        }
        if self.selected >= self.scroll + rows {
            self.scroll = self.selected + 1 - rows;
        }
    }
    fn activate(&mut self) -> bool {
        match self.view {
            View::Launcher if self.selected == 0 => return true,
            View::Launcher if self.selected == 1 => {
                self.view = View::Files;
                self.load_directory();
            }
            View::Launcher if self.selected == 2 => {
                self.view = View::Assistant;
                self.editing = false;
                self.error = None;
            }
            View::Launcher => {
                match crate::filesystem::shell::flush_for_shutdown().and_then(|()| {
                    crate::cpu::kernel_worker::submit(crate::cpu::work_queue::Work::PowerOff)
                }) {
                    Ok(()) => {
                        self.shutting_down = true;
                        self.error = None;
                    }
                    Err(error) => self.error = Some(error),
                }
            }
            View::Files => self.open(),
            View::Preview => self.preview_back(),
            View::Assistant | View::Review => {}
        }
        false
    }
    fn key(&mut self, key: u8) -> bool {
        if self.view == View::Review {
            match key {
                0x1b => {
                    self.view = View::Preview;
                    self.editing = false;
                    self.reply_len = 0;
                    self.scroll = 0;
                    self.error = None;
                }
                b'\t' => {
                    self.review_original = !self.review_original;
                    self.scroll = 0;
                }
                0x11 => self.scroll = self.scroll.saturating_sub(1),
                0x12 => {
                    self.scroll = self
                        .scroll
                        .saturating_add(1)
                        .min(self.reply_len.max(self.file_len))
                }
                b'\n' | b'\r' if !self.review_original => {
                    match crate::filesystem::shell::approve_file_proposal(
                        &self.path[..self.path_len],
                        &self.file[..self.file_len],
                        &self.reply[..self.reply_len],
                    ) {
                        Ok(()) => {
                            self.file[..self.reply_len]
                                .copy_from_slice(&self.reply[..self.reply_len]);
                            self.file_len = self.reply_len;
                            self.view = View::Preview;
                            self.editing = false;
                            self.scroll = 0;
                            self.error =
                                Some("Approved replacement saved; not compiled or committed");
                        }
                        Err(error) => self.error = Some(error),
                    }
                }
                _ => {}
            }
            return false;
        }
        if self.view == View::Preview && key == b'a' {
            match assistant_file_proposal::check_path(&self.path[..self.path_len]) {
                Ok(())
                    if self.file_len != 0
                        && self.file_len <= assistant_file_proposal::MAX_SOURCE =>
                {
                    self.editing = true;
                    self.view = View::Assistant;
                    self.prompt_len = 0;
                    self.reply_len = 0;
                    self.scroll = 0;
                    self.error = None;
                }
                Ok(()) => self.error = Some("Editing currently requires a file of 1 to 192 bytes"),
                Err(error) => self.error = Some(error),
            }
            return false;
        }
        if self.view == View::Assistant {
            match key {
                0x1b => {
                    self.view = if self.editing {
                        View::Preview
                    } else {
                        View::Launcher
                    };
                    self.editing = false;
                    self.selected = 0;
                    self.scroll = 0;
                    self.error = None;
                }
                0x15 => {
                    self.prompt_len = 0;
                    self.error = None;
                }
                0x11 => self.scroll = self.scroll.saturating_sub(1),
                0x12 => self.scroll = self.scroll.saturating_add(1).min(self.reply_len),
                0x08 | 0x7f => {
                    self.prompt_len = self.prompt_len.saturating_sub(1);
                    self.error = None;
                }
                b'\n' | b'\r' if self.prompt_len != 0 => {
                    self.scroll = 0;
                    self.busy = true;
                }
                b' '..=b'~' if self.prompt_len < self.prompt.len() => {
                    self.prompt[self.prompt_len] = key;
                    self.prompt_len += 1;
                    self.error = None;
                }
                b' '..=b'~' => self.error = Some("Question exceeds 192 characters"),
                _ => {}
            }
            return false;
        }
        match key {
            0x11 | b'k' if self.view != View::Preview => self.move_selection(false),
            0x12 | b'j' | b'\t' if self.view != View::Preview => self.move_selection(true),
            0x11 | b'k' if self.view == View::Preview => {
                self.scroll = self.scroll.saturating_sub(1)
            }
            0x12 | b'j' if self.view == View::Preview => {
                self.scroll = self.scroll.saturating_add(1).min(self.file_len)
            }
            b'\n' | b'\r' => return self.activate(),
            0x1b | 0x08 | 0x7f => match self.view {
                View::Launcher => return true,
                View::Files => self.parent(),
                View::Preview => self.preview_back(),
                View::Assistant | View::Review => unreachable!(),
            },
            b'l' if self.view != View::Launcher => {
                self.view = View::Launcher;
                self.selected = 0;
                self.scroll = 0;
                self.error = None;
            }
            _ => {}
        }
        false
    }
    fn mouse(&mut self, dx: i32, dy: i32, buttons: u8, clicked: bool) -> bool {
        self.x = (self.x as i64 + dx as i64).clamp(0, self.width.saturating_sub(1) as i64) as u32;
        self.y = (self.y as i64 + dy as i64).clamp(0, self.height.saturating_sub(1) as i64) as u32;
        self.buttons = buttons;
        if !clicked {
            return false;
        }
        if self.view == View::Launcher && self.x >= 40 && self.x < 340 {
            if self.y >= 100 && self.y < 150 {
                self.selected = 0;
                return self.activate();
            }
            if self.y >= 165 && self.y < 215 {
                self.selected = 1;
                return self.activate();
            }
            if self.y >= 230 && self.y < 280 {
                self.selected = 2;
                return self.activate();
            }
            if self.y >= 295 && self.y < 345 {
                self.selected = 3;
                return self.activate();
            }
        } else if self.view == View::Files
            && self.x >= 30
            && self.x < self.width.saturating_sub(30)
            && self.y >= LIST_TOP
        {
            let row = ((self.y - LIST_TOP) / ROW_HEIGHT) as usize;
            if row < self.rows() && self.scroll + row < self.count() {
                self.selected = self.scroll + row;
                return self.activate();
            }
        }
        false
    }
    fn render(&self, screen: &mut TextConsole) {
        screen.rectangle(0, 0, self.width, self.height, BG);
        screen.rectangle(0, 0, self.width, 40, PANEL);
        screen.text(16, 10, b"RustyPi5 desktop - single session", WHITE);
        match self.view {
            View::Launcher => {
                screen.text(40, 65, b"Choose an application", WHITE);
                for (index, label) in [
                    &b"Terminal"[..],
                    &b"Files"[..],
                    &b"Assistant"[..],
                    &b"Shut down"[..],
                ]
                .iter()
                .enumerate()
                {
                    let y = 100 + index as u32 * 65;
                    screen.rectangle(
                        40,
                        y,
                        300,
                        50,
                        if self.selected == index {
                            SELECTED
                        } else {
                            PANEL
                        },
                    );
                    screen.text(55, y + 15, label, WHITE);
                }
                screen.text(
                    40,
                    360,
                    b"Click, or use arrows and Enter. Esc opens terminal.",
                    MUTED,
                );
                if self.shutting_down {
                    screen.text(40, 385, b"Shutting down...", WHITE);
                } else if let Some(error) = self.error {
                    screen.text(40, 385, error.as_bytes(), WHITE);
                }
                if let Some(error) = self.mouse_error {
                    screen.text(40, 415, b"Mouse unavailable; keyboard only:", WHITE);
                    screen.text(40, 435, error.as_bytes(), WHITE);
                } else {
                    screen.text(40, 415, b"QEMU: Ctrl+Alt+G toggles mouse capture.", MUTED);
                }
            }
            View::Files => {
                screen.text(
                    30,
                    55,
                    b"Files - Esc: parent  L: launcher  arrows/Enter",
                    WHITE,
                );
                screen.text(30, 80, &self.path[..self.path_len], MUTED);
                for row in 0..self.rows() {
                    let index = self.scroll + row;
                    let Some(entry) = self.entry(index) else { break; };
                    let y = LIST_TOP + row as u32 * ROW_HEIGHT;
                    if index == self.selected {
                        screen.rectangle(
                            30,
                            y,
                            self.width.saturating_sub(60),
                            ROW_HEIGHT,
                            SELECTED,
                        );
                    }
                    screen.text(38, y + 2, entry, WHITE);
                }
                if let Some(error) = self.error {
                    screen.text(30, self.height.saturating_sub(30), error.as_bytes(), WHITE);
                }
            }
            View::Assistant => {
                screen.text(30, 55, b"Assistant: Enter send, Esc back, F2 clear", WHITE);
                if self.editing {
                    screen.text(30, 80, &self.path[..self.path_len], MUTED);
                } else {
                    screen.text(
                        30,
                        80,
                        b"Single turn; arrows scroll. Limit: 256 reply tokens.",
                        MUTED,
                    );
                }
                let columns = (self.width.saturating_sub(60) / 12).max(1) as usize;
                let first_row = (self.prompt_len / columns).saturating_sub(2);
                for (index, &byte) in self.prompt[..self.prompt_len].iter().enumerate() {
                    let row = index / columns;
                    if row < first_row {
                        continue;
                    }
                    screen.text(
                        30 + (index % columns) as u32 * 12,
                        110 + (row - first_row) as u32 * ROW_HEIGHT,
                        &[byte],
                        WHITE,
                    );
                }
                if self.busy {
                    screen.text(30, 190, b"Generating - Esc cancels between layers", WHITE);
                    if self.prompt_total != 0 && self.prompt_processed < self.prompt_total {
                        let count = [
                            b'0' + (self.prompt_processed / 100) as u8,
                            b'0' + ((self.prompt_processed / 10) % 10) as u8,
                            b'0' + (self.prompt_processed % 10) as u8,
                            b'/',
                            b'0' + (self.prompt_total / 100) as u8,
                            b'0' + ((self.prompt_total / 10) % 10) as u8,
                            b'0' + (self.prompt_total % 10) as u8,
                        ];
                        screen.text(30, 214, b"Question tokens processed:", MUTED);
                        screen.text(342, 214, &count, MUTED);
                    }
                } else if let Some(error) = self.error {
                    screen.text(30, 190, error.as_bytes(), WHITE);
                }
                if self.reply_len != 0 && (!self.busy || self.prompt_processed == self.prompt_total)
                {
                    screen.text(
                        30,
                        214,
                        b"Response (unverified; APIs may not exist):",
                        MUTED,
                    );
                }
                {
                    let mut row = 0usize;
                    let mut col = 0usize;
                    for &byte in &self.reply[..self.reply_len] {
                        if byte == b'\n' {
                            row += 1;
                            col = 0;
                            continue;
                        }
                        if col >= columns {
                            row += 1;
                            col = 0;
                        }
                        if row >= self.scroll {
                            let visible_row = row - self.scroll;
                            if 238 + visible_row as u32 * ROW_HEIGHT
                                >= self.height.saturating_sub(20)
                            {
                                break;
                            }
                            let shown = if (b' '..=b'~').contains(&byte) {
                                byte
                            } else {
                                b'.'
                            };
                            screen.text(
                                30 + col as u32 * 12,
                                238 + visible_row as u32 * ROW_HEIGHT,
                                &[shown],
                                WHITE,
                            );
                        }
                        col += 1;
                    }
                }
            }
            View::Preview | View::Review => {
                let reviewing = self.view == View::Review;
                let header: &[u8] = if reviewing {
                    if self.review_original {
                        b"Original - Tab: proposal  Esc: discard"
                    } else {
                        b"First code block - Enter: SAVE  Tab: original  Esc: discard"
                    }
                } else {
                    b"Preview - A: ask AI to edit  Esc/Enter: back"
                };
                screen.text(30, 55, header, WHITE);
                screen.text(30, 80, &self.path[..self.path_len], MUTED);
                let columns = (self.width.saturating_sub(60) / 12).max(1) as usize;
                let mut row = 0usize;
                let mut col = 0usize;
                let contents = if reviewing && !self.review_original {
                    &self.reply[..self.reply_len]
                } else {
                    &self.file[..self.file_len]
                };
                for &byte in contents {
                    if byte == b'\n' {
                        row += 1;
                        col = 0;
                        continue;
                    }
                    if col >= columns {
                        row += 1;
                        col = 0;
                    }
                    if row >= self.scroll && row - self.scroll < self.rows() {
                        let shown = if (b' '..=b'~').contains(&byte) {
                            byte
                        } else {
                            b'.'
                        };
                        screen.text(
                            30 + col as u32 * 12,
                            LIST_TOP + (row - self.scroll) as u32 * ROW_HEIGHT,
                            &[shown],
                            WHITE,
                        );
                    }
                    col += 1;
                }
                if let Some(error) = self.error {
                    screen.text(30, self.height.saturating_sub(30), error.as_bytes(), WHITE);
                }
            }
        }
        screen.cursor(self.x, self.y, false);
    }
}

pub(super) fn run() -> Result<(), &'static str> {
    let mouse_error = UART.desktop_begin()?;
    DESKTOP.lock(|desktop| {
        let mut dimensions = (0, 0);
        UART.desktop_draw(|screen| dimensions = screen.dimensions());
        if dimensions.0 < 400 || dimensions.1 < 460 {
            UART.desktop_end();
            return Err("Framebuffer too small for desktop");
        }
        desktop.reset(dimensions.0, dimensions.1, mouse_error);
        UART.desktop_draw(|screen| desktop.render(screen));
        loop {
            if desktop.shutting_down {
                if crate::cpu::kernel_worker::power_off_failed() {
                    desktop.shutting_down = false;
                    desktop.error = Some("Power-off failed; networking stopped");
                    UART.desktop_draw(|screen| desktop.render(screen));
                }
                core::hint::spin_loop();
                continue;
            }
            let (key, mouse) = UART.desktop_input();
            let mut changed = false;
            let mut exit = false;
            if let Some(key) = key {
                exit = desktop.key(key);
                changed = true;
            }
            let mut pointer_moved = false;
            if let Some((dx, dy, buttons, clicked)) = mouse {
                let old_view = desktop.view;
                exit |= desktop.mouse(dx, dy, buttons, clicked);
                changed |= clicked || desktop.view != old_view;
                pointer_moved = dx != 0 || dy != 0;
            }
            if exit {
                break;
            }
            if changed {
                UART.desktop_draw(|screen| desktop.render(screen));
            } else if pointer_moved {
                UART.desktop_draw(|screen| screen.cursor(desktop.x, desktop.y, true));
            }
            if desktop.busy {
                desktop.reply_len = 0;
                desktop.prompt_processed = 0;
                desktop.prompt_total = 0;
                #[cfg(feature = "qemu_model_probe")]
                {
                    let mut question = [0u8; assistant_file_proposal::MAX_REQUEST];
                    let prompt = if desktop.editing {
                        assistant_file_proposal::request(
                            &desktop.prompt[..desktop.prompt_len],
                            &desktop.file[..desktop.file_len],
                            &mut question,
                        )
                    } else {
                        question[..desktop.prompt_len]
                            .copy_from_slice(&desktop.prompt[..desktop.prompt_len]);
                        Ok(core::str::from_utf8(&question[..desktop.prompt_len])
                            .expect("ASCII desktop input"))
                    };
                    let mut output = [0u8; 4096];
                    let editing = desktop.editing;
                    let result = prompt.and_then(|prompt| {
                        crate::filesystem::qemu_model_disk::answer(
                            prompt,
                            editing,
                            &mut output,
                            |processed, total, reply| {
                                let changed = desktop.prompt_processed != processed
                                    || desktop.prompt_total != total
                                    || &desktop.reply[..desktop.reply_len] != reply;
                                desktop.prompt_processed = processed;
                                desktop.prompt_total = total;
                                desktop.reply[..reply.len()].copy_from_slice(reply);
                                desktop.reply_len = reply.len();
                                let (key, mouse) = UART.desktop_input();
                                let mut scrolled = false;
                                if let Some(direction @ (0x11 | 0x12)) = key {
                                    desktop.key(direction);
                                    scrolled = true;
                                }
                                let mut pointer_moved = false;
                                if let Some((dx, dy, buttons, clicked)) = mouse {
                                    desktop.mouse(dx, dy, buttons, clicked);
                                    pointer_moved = dx != 0 || dy != 0;
                                }
                                if changed || scrolled {
                                    UART.desktop_draw(|screen| desktop.render(screen));
                                } else if pointer_moved {
                                    UART.desktop_draw(|screen| {
                                        screen.cursor(desktop.x, desktop.y, true)
                                    });
                                }
                                key != Some(0x1b)
                            },
                        )
                    });
                    match result {
                        Ok(reply) if desktop.editing => {
                            match assistant_file_proposal::replacement(&output[..reply.bytes]) {
                                Ok(contents) if contents != &desktop.file[..desktop.file_len] => {
                                    desktop.reply[..contents.len()].copy_from_slice(contents);
                                    desktop.reply_len = contents.len();
                                    desktop.view = View::Review;
                                    desktop.review_original = false;
                                    desktop.scroll = 0;
                                    desktop.error = None;
                                }
                                Ok(_) => {
                                    desktop.error = Some("Model proposed no change; nothing saved")
                                }
                                Err(error) => desktop.error = Some(error),
                            }
                        }
                        Ok(reply) => {
                            desktop.reply[..reply.bytes].copy_from_slice(&output[..reply.bytes]);
                            desktop.reply_len = reply.bytes;
                            desktop.error = if reply.token_limit_reached {
                                Some("Reply reached token limit; may be incomplete")
                            } else {
                                None
                            };
                        }
                        Err(error) => desktop.error = Some(error),
                    }
                }
                #[cfg(not(feature = "qemu_model_probe"))]
                {
                    desktop.error = Some("No model configured. Restart with -ModelImage.");
                }
                desktop.busy = false;
                UART.desktop_draw(|screen| desktop.render(screen));
            }
            core::hint::spin_loop();
        }
        UART.desktop_end();
        Ok(())
    })
}
