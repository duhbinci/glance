//! Logs tab: the recent log lines (from `logbuf`), appended live.

use std::path::PathBuf;

use windows::Win32::Foundation::HWND;

use super::controls::{Builder, show_all};
use super::theme::Theme;
use super::win::{self, Font, Rect};
use crate::logbuf;

/// The text area (gets the monospace font).
pub const ID_TEXT: u16 = 600;
const ID_COPY: u16 = 601;
const ID_CLEAR: u16 = 602;
const ID_FOLDER: u16 = 603;

/// Reload from the ring buffer after this many appended lines, so the box stays bounded.
const RELOAD_AFTER: usize = logbuf::CAPACITY / 2;

pub struct LogsPage {
    pub controls: Vec<HWND>,
    owner: HWND,
    text: HWND,
    copy: HWND,
    clear: HWND,
    folder: HWND,
    info: HWND,
    appended: usize,
    log_folder: PathBuf,
}

impl LogsPage {
    pub fn create(owner: HWND, theme: Theme, log_folder: PathBuf) -> Self {
        let mut controls = Vec::new();
        let mut b = Builder::new(owner, theme, &mut controls, 980);
        let text = b.text_area(ID_TEXT);
        let copy = b.button("Copy all", ID_COPY);
        let clear = b.button("Clear", ID_CLEAR);
        let folder = b.button("Open log folder", ID_FOLDER);
        let info = b.hint("");
        // No length limit beyond memory: the ring buffer keeps it bounded.
        win::send(text, win::EM_SETLIMITTEXT, 0, 0);
        let page = Self {
            controls,
            owner,
            text,
            copy,
            clear,
            folder,
            info,
            appended: 0,
            log_folder,
        };
        win::set_text(
            page.info,
            &format!("Keeps the last {} lines in memory.", logbuf::CAPACITY),
        );
        page
    }

    pub fn show(&self, visible: bool) {
        show_all(&self.controls, visible);
    }

    pub fn layout(&self, area: Rect, dpi: u32) {
        let s = |v| win::scale(v, dpi);
        let button_h = s(28);
        let buttons_y = area.bottom() - button_h;
        win::place(
            self.text,
            Rect::new(area.x, area.y, area.w, buttons_y - s(10) - area.y),
        );
        let mut x = area.x;
        for (button, width) in [(self.copy, 96), (self.clear, 96), (self.folder, 130)] {
            win::place(button, Rect::new(x, buttons_y, s(width), button_h));
            x += s(width) + s(8);
        }
        win::place(
            self.info,
            Rect::new(x + s(8), buttons_y + s(6), area.right() - x - s(8), s(20)),
        );
    }

    /// Replaces the text with the ring buffer's lines.
    pub fn reload(&mut self) {
        let lines = logbuf::global().lines();
        let mut text = lines.join("\r\n");
        if !text.is_empty() {
            text.push_str("\r\n");
        }
        win::set_text(self.text, &text);
        win::edit_append(self.text, "");
        self.appended = 0;
    }

    pub fn append(&mut self, line: &str) {
        self.appended += 1;
        if self.appended > RELOAD_AFTER {
            self.reload();
            return;
        }
        win::edit_append(self.text, &format!("{}\r\n", line.trim_end()));
    }

    pub fn on_command(&mut self, id: u16, status: &mut Option<String>) -> bool {
        match id {
            ID_COPY => {
                let text = logbuf::global().lines().join("\r\n");
                *status = Some(if win::copy_to_clipboard(self.owner, &text) {
                    "Copied the log to the clipboard.".to_string()
                } else {
                    "The clipboard is busy \u{2013} try again.".to_string()
                });
            }
            ID_CLEAR => {
                logbuf::global().clear();
                self.reload();
            }
            ID_FOLDER => win::open_path(&self.log_folder),
            ID_TEXT => {}
            _ => return false,
        }
        true
    }

    pub fn set_font(&self, font: &Font) {
        win::set_font(self.text, font);
    }
}
