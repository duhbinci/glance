//! Pair tab: choose the grants, show a one-time code as a QR and text, count down to expiry.
//!
//! The code is shown on screen only: it is never logged.

use std::cell::{Cell, RefCell};

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::HDC;

use super::Runtime;
use super::controls::{Builder, show_all};
use super::qr::QrImage;
use super::theme::Theme;
use super::win::{self, Font, Rect};
use crate::runtime::RuntimeCommand;

const ID_MEDIA: u16 = 300;
const ID_ACTIONS: u16 = 301;
const ID_PROVISION: u16 = 302;
const ID_SHOW: u16 = 303;
const ID_CANCEL: u16 = 304;
/// The big code label (gets the large font).
pub const ID_CODE: u16 = 305;

/// Timer id for the countdown (on the main window).
pub const TIMER_COUNTDOWN: usize = 31;

thread_local! {
    /// What WM_PAINT draws: the QR and where, plus whether the Pair tab is showing.
    static QR: RefCell<Option<(QrImage, Rect)>> = const { RefCell::new(None) };
    static VISIBLE: Cell<bool> = const { Cell::new(false) };
}

/// Paints the QR if the Pair tab shows one. Called from the main window's WM_PAINT.
pub fn paint(hdc: HDC) {
    if !VISIBLE.with(Cell::get) {
        return;
    }
    QR.with(|qr| {
        if let Some((image, rect)) = qr.borrow().as_ref() {
            image.paint(hdc, *rect);
        }
    });
}

/// "Expires in 4:59", or "Expired".
pub fn countdown_text(remaining_ms: u64) -> String {
    if remaining_ms == 0 {
        return "Expired".to_string();
    }
    let seconds = remaining_ms.div_ceil(1000);
    format!("Expires in {}:{:02}", seconds / 60, seconds % 60)
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

pub struct PairPage {
    pub controls: Vec<HWND>,
    owner: HWND,
    media: HWND,
    actions: HWND,
    provision: HWND,
    show_code: HWND,
    intro: HWND,
    code: HWND,
    address: HWND,
    countdown: HWND,
    cancel: HWND,
    status: HWND,
    provision_hint: HWND,
    qr_area: Rect,
    expires_at: Option<u64>,
    waiting: bool,
}

impl PairPage {
    pub fn create(owner: HWND, theme: Theme) -> Self {
        let mut controls = Vec::new();
        let mut b = Builder::new(owner, theme, &mut controls, 920);
        let intro = b.label(
            "Connect the phone with a USB cable, choose what it may do, then show a pairing code \
             and scan it in Glance (or type the code and address).",
        );
        let media = b.check("Allow music controls", ID_MEDIA);
        let actions = b.check("Allow actions", ID_ACTIONS);
        let provision = b.check("Can receive secrets", ID_PROVISION);
        let provision_hint = b.hint(
            "Lets this PC send API keys, tokens and calendar links to the phone (it asks before \
             storing). To change it later, revoke and pair again.",
        );
        let show_code = b.button("Show pairing code", ID_SHOW);
        let code = b.label_with("", win::SS_LEFT, ID_CODE);
        let address = b.label("");
        let countdown = b.label("");
        let cancel = b.button("Cancel", ID_CANCEL);
        let status = b.label("");
        win::set_checked(media, true);
        Self {
            controls,
            owner,
            media,
            actions,
            provision,
            show_code,
            intro,
            code,
            address,
            countdown,
            cancel,
            status,
            provision_hint,
            qr_area: Rect::default(),
            expires_at: None,
            waiting: false,
        }
    }

    pub fn show(&self, visible: bool) {
        VISIBLE.with(|cell| cell.set(visible));
        show_all(&self.controls, visible);
        self.show_code_controls(self.expires_at.is_some());
        win::invalidate(self.owner, None);
    }

    /// The code, address, countdown and Cancel show only while a code is open.
    fn show_code_controls(&self, open: bool) {
        let visible = open && VISIBLE.with(Cell::get);
        for control in [self.code, self.address, self.countdown, self.cancel] {
            win::show(control, visible);
        }
    }

    pub fn layout(&mut self, area: Rect, dpi: u32) {
        let s = |v| win::scale(v, dpi);
        let left_w = (area.w * 2 / 5).max(s(300));
        let mut y = area.y;
        win::place(self.intro, Rect::new(area.x, y, left_w, s(54)));
        y += s(62);
        for check in [self.media, self.actions, self.provision] {
            win::place(check, Rect::new(area.x, y, left_w, s(24)));
            y += s(28);
        }
        win::place(
            self.provision_hint,
            Rect::new(area.x + s(18), y - s(2), left_w - s(18), s(48)),
        );
        y += s(54);
        win::place(self.show_code, Rect::new(area.x, y, s(160), s(30)));
        y += s(44);
        win::place(self.code, Rect::new(area.x, y, left_w, s(48)));
        y += s(52);
        win::place(self.address, Rect::new(area.x, y, left_w, s(22)));
        y += s(24);
        win::place(self.countdown, Rect::new(area.x, y, left_w, s(22)));
        y += s(30);
        win::place(self.cancel, Rect::new(area.x, y, s(96), s(28)));
        y += s(40);
        win::place(
            self.status,
            Rect::new(area.x, y, left_w, (area.bottom() - y).max(s(22))),
        );
        let gap = s(16);
        self.qr_area = Rect::new(area.x + left_w + gap, area.y, area.w - left_w - gap, area.h);
        self.place_qr();
    }

    fn place_qr(&self) {
        QR.with(|qr| {
            if let Some((image, rect)) = qr.borrow_mut().as_mut() {
                *rect = image.fit(self.qr_area);
            }
        });
        win::invalidate(self.owner, None);
    }

    fn set_status(&self, text: &str) {
        win::set_text(self.status, text);
    }

    /// Asks for a code with the chosen grants.
    pub fn open(&mut self, runtime: &Runtime) {
        let sent = runtime.send(RuntimeCommand::OpenPairing {
            allow_media: win::is_checked(self.media),
            allow_actions: win::is_checked(self.actions),
            allow_provision: win::is_checked(self.provision),
        });
        if sent {
            self.waiting = true;
            self.set_status("Opening a pairing code\u{2026}");
        } else {
            self.set_status("The helper is not running. Check the Settings tab.");
        }
    }

    pub fn on_command(&mut self, id: u16, runtime: &Runtime) -> bool {
        match id {
            ID_SHOW => self.open(runtime),
            ID_CANCEL => {
                runtime.send(RuntimeCommand::CancelPairing);
            }
            ID_MEDIA | ID_ACTIONS | ID_PROVISION => {}
            _ => return false,
        }
        true
    }

    /// A code is open: show it.
    pub fn on_pairing(&mut self, code: &str, address: &str, expires_at: u64, qr_payload: &str) {
        self.waiting = false;
        self.expires_at = Some(expires_at);
        win::set_text(self.code, code);
        win::set_text(self.address, &format!("Address: {address}"));
        let image = QrImage::encode(qr_payload);
        let has_qr = image.is_some();
        QR.with(|qr| *qr.borrow_mut() = image.map(|image| (image, Rect::default())));
        self.place_qr();
        self.tick();
        win::set_timer(self.owner, TIMER_COUNTDOWN, 1000);
        self.show_code_controls(true);
        self.set_status(if has_qr {
            "Scan the QR code with Glance on the phone, or type the code and address."
        } else {
            "Type the code and address on the phone."
        });
    }

    /// Closes the code display.
    fn reset(&mut self, status: &str) {
        self.waiting = false;
        self.expires_at = None;
        win::kill_timer(self.owner, TIMER_COUNTDOWN);
        QR.with(|qr| *qr.borrow_mut() = None);
        win::set_text(self.code, "");
        win::set_text(self.address, "");
        win::set_text(self.countdown, "");
        self.show_code_controls(false);
        self.set_status(status);
        win::invalidate(self.owner, None);
    }

    pub fn on_done(&mut self, name: &str) {
        self.reset(&format!("Paired with {name}."));
    }

    pub fn on_cancelled(&mut self) {
        if self.expires_at.is_some() || self.waiting {
            self.reset("The pairing code was closed.");
        }
    }

    pub fn on_error(&mut self, message: &str) {
        if self.waiting {
            self.waiting = false;
            self.set_status(message);
        }
    }

    /// Countdown timer tick.
    pub fn tick(&mut self) {
        let Some(expires_at) = self.expires_at else {
            win::kill_timer(self.owner, TIMER_COUNTDOWN);
            return;
        };
        let remaining = expires_at.saturating_sub(now_ms());
        if remaining == 0 {
            self.reset("The pairing code expired. Show a new one to try again.");
        } else {
            win::set_text(self.countdown, &countdown_text(remaining));
        }
    }

    /// Gives the code label its large font.
    pub fn set_code_font(&self, font: &Font) {
        win::set_font(self.code, font);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn countdown_formats_minutes_and_seconds() {
        assert_eq!(countdown_text(0), "Expired");
        assert_eq!(countdown_text(1), "Expires in 0:01");
        assert_eq!(countdown_text(299_001), "Expires in 5:00");
        assert_eq!(countdown_text(65_000), "Expires in 1:05");
    }
}
