//! Send secret tab: pick phones and a kind, type the value in a masked field, send, and see what
//! each phone answered.
//!
//! The value is read into a `Zeroizing<String>`, handed to the runtime and wiped; the field is
//! overwritten and cleared right after sending. It is never logged.

use windows::Win32::Foundation::HWND;

use super::Runtime;
use super::controls::{Builder, Form, show_all};
use super::listview;
use super::theme::Theme;
use super::win::{self, Rect};
use crate::runtime::{
    DeviceInfo, Ident, ProvisionKind, RuntimeCommand, SecretOutcome, SecretStatus,
};

const ID_DEVICE: u16 = 400;
const ID_KIND: u16 = 401;
const ID_NAME: u16 = 402;
const ID_VALUE: u16 = 403;
const ID_SHOW: u16 = 404;
const ID_SERVER: u16 = 405;
const ID_USERNAME: u16 = 406;
const ID_REPLACE: u16 = 407;
const ID_SEND: u16 = 408;
const ID_RESULTS: u16 = 409;

/// Kind combo entries, in order.
pub const KIND_LABELS: [&str; 6] = [
    "OpenCode Go API key",
    "GitHub token",
    "Calendar link (ICS)",
    "CalDAV account",
    "Claude key",
    "Other",
];
const KIND_CALDAV: usize = 3;
const KIND_OTHER: usize = 5;

/// Builds the provision kind and display name from the form.
pub fn build_kind(
    kind_index: usize,
    name: &str,
    server: &str,
    username: &str,
) -> Result<(ProvisionKind, Option<String>), String> {
    let name = name.trim();
    let label = (!name.is_empty()).then(|| name.to_string());
    if let Some(label) = &label
        && (label.chars().count() > 64 || label.chars().any(char::is_control))
    {
        return Err("The name can have at most 64 characters.".to_string());
    }
    let kind = match kind_index {
        0 => ProvisionKind::OpencodeApiKey,
        1 => ProvisionKind::GithubToken,
        2 => ProvisionKind::CalendarIcsUrl,
        KIND_CALDAV => {
            let server = server.trim();
            let username = username.trim();
            if server.is_empty() || username.is_empty() {
                return Err("A CalDAV account needs a server and a username.".to_string());
            }
            ProvisionKind::Caldav {
                server: server.to_string(),
                username: username.to_string(),
            }
        }
        4 => ProvisionKind::ClaudeApiKey,
        KIND_OTHER => {
            let Some(identifier) = label else {
                return Err(
                    "For Other, enter a name such as weather.api-key (letters, digits, . _ -)."
                        .to_string(),
                );
            };
            let kind = ProvisionKind::Generic { name: identifier };
            if !kind.is_valid() {
                return Err(
                    "For Other, the name must be an identifier such as weather.api-key."
                        .to_string(),
                );
            }
            return Ok((kind, None));
        }
        _ => return Err("Choose what kind of secret this is.".to_string()),
    };
    if !kind.is_valid() {
        return Err("The server or username is too long.".to_string());
    }
    Ok((kind, label))
}

/// What to show for one phone's answer.
pub fn status_label(status: &SecretStatus) -> String {
    match status {
        SecretStatus::Stored => "Stored".to_string(),
        SecretStatus::Rejected(reason) => {
            let reason = reason.trim();
            if reason.is_empty() || reason.eq_ignore_ascii_case("declined by user") {
                "Declined on phone".to_string()
            } else {
                format!("Declined on phone ({reason})")
            }
        }
        SecretStatus::NotPermitted => {
            "Phone can't receive secrets \u{2013} re-pair with 'Can receive secrets'".to_string()
        }
        SecretStatus::NotConnected => "Not connected".to_string(),
        SecretStatus::NoAnswer => "No answer".to_string(),
    }
}

pub struct SendSecretPage {
    pub controls: Vec<HWND>,
    device_label: HWND,
    device: HWND,
    kind_label: HWND,
    kind: HWND,
    name_label: HWND,
    name: HWND,
    value_label: HWND,
    value: HWND,
    show_value: HWND,
    server_label: HWND,
    server: HWND,
    username_label: HWND,
    username: HWND,
    replace: HWND,
    send: HWND,
    status: HWND,
    hint: HWND,
    results_label: HWND,
    results: HWND,
    targets: Vec<Ident>,
    in_flight: bool,
    visible: bool,
    area: Rect,
    dpi: u32,
}

impl SendSecretPage {
    pub fn create(owner: HWND, theme: Theme) -> Self {
        let mut controls = Vec::new();
        let mut b = Builder::new(owner, theme, &mut controls, 940);
        let device_label = b.label("Send to");
        let device = b.combo(ID_DEVICE);
        let kind_label = b.label("Kind");
        let kind = b.combo(ID_KIND);
        let name_label = b.label("Name");
        let name = b.edit(ID_NAME, 0);
        let value_label = b.label("Value");
        let value = b.edit(ID_VALUE, win::ES_PASSWORD);
        let show_value = b.check("Show", ID_SHOW);
        let server_label = b.label("Server");
        let server = b.edit(ID_SERVER, 0);
        let username_label = b.label("Username");
        let username = b.edit(ID_USERNAME, 0);
        let replace = b.check("Replace existing", ID_REPLACE);
        let send = b.button("Send", ID_SEND);
        let status = b.label("");
        let hint = b.hint(
            "Name is an optional label shown on the phone; for Other it is the secret's \
             identifier (e.g. weather.api-key). The phone asks before storing anything.",
        );
        let results_label = b.label("Results");
        let results = b.list(ID_RESULTS, win::LVS_SINGLESEL);
        listview::add_column(results, 0, "Phone", 160);
        listview::add_column(results, 1, "Result", 260);
        for label in KIND_LABELS {
            win::combo_add(kind, label);
        }
        win::combo_select(kind, 0);
        win::edit_set_masked(value, true);
        win::send(value, win::EM_SETLIMITTEXT, 8192, 0);
        win::send(name, win::EM_SETLIMITTEXT, 64, 0);
        let mut page = Self {
            controls,
            device_label,
            device,
            kind_label,
            kind,
            name_label,
            name,
            value_label,
            value,
            show_value,
            server_label,
            server,
            username_label,
            username,
            replace,
            send,
            status,
            hint,
            results_label,
            results,
            targets: Vec::new(),
            in_flight: false,
            visible: false,
            area: Rect::default(),
            dpi: 96,
        };
        page.set_devices(&[]);
        page
    }

    fn is_caldav(&self) -> bool {
        win::combo_selected(self.kind) == Some(KIND_CALDAV)
    }

    pub fn show(&mut self, visible: bool) {
        self.visible = visible;
        show_all(&self.controls, visible);
        self.show_caldav();
    }

    fn show_caldav(&self) {
        let on = self.visible && self.is_caldav();
        for control in [
            self.server_label,
            self.server,
            self.username_label,
            self.username,
        ] {
            win::show(control, on);
        }
    }

    pub fn layout(&mut self, area: Rect, dpi: u32) {
        self.area = area;
        self.dpi = dpi;
        let s = |v| win::scale(v, dpi);
        let left_w = (area.w * 11 / 20).max(s(360));
        let mut form = Form {
            x: area.x,
            y: area.y,
            label_w: s(90),
            field_w: left_w - s(90),
            row_h: s(26),
            gap: s(10),
            dpi,
        };
        form.row(self.device_label, self.device);
        // A drop-down list's height includes its open list.
        win::place(
            self.device,
            Rect::new(area.x + s(90), area.y, left_w - s(90), s(240)),
        );
        let kind_y = form.y;
        form.row(self.kind_label, self.kind);
        win::place(
            self.kind,
            Rect::new(area.x + s(90), kind_y, left_w - s(90), s(240)),
        );
        form.row(self.name_label, self.name);
        let value_y = form.y;
        form.row(self.value_label, self.value);
        let show_w = s(70);
        win::place(
            self.value,
            Rect::new(
                area.x + s(90),
                value_y,
                left_w - s(90) - show_w - s(6),
                s(26),
            ),
        );
        win::place(
            self.show_value,
            Rect::new(area.x + left_w - show_w, value_y + s(2), show_w, s(22)),
        );
        if self.is_caldav() {
            form.row(self.server_label, self.server);
            form.row(self.username_label, self.username);
        }
        form.field_only(self.replace, s(22));
        form.full(self.hint, s(48));
        let button_y = form.y;
        win::place(
            self.send,
            Rect::new(area.x + s(90), button_y, s(110), s(30)),
        );
        win::place(
            self.status,
            Rect::new(area.x, button_y + s(42), left_w, s(48)),
        );
        let right_x = area.x + left_w + s(16);
        let right_w = area.right() - right_x;
        win::place(
            self.results_label,
            Rect::new(right_x, area.y + s(4), right_w, s(18)),
        );
        win::place(
            self.results,
            Rect::new(right_x, area.y + s(26), right_w, area.h - s(26)),
        );
        let phone_w = right_w * 2 / 5;
        listview::set_column_width(self.results, 0, phone_w);
        listview::set_column_width(self.results, 1, right_w - phone_w - s(8));
    }

    /// Refills the device combo with phones that can receive secrets.
    pub fn set_devices(&mut self, devices: &[DeviceInfo]) {
        let previous = win::combo_selected(self.device)
            .and_then(|index| index.checked_sub(1))
            .and_then(|index| self.targets.get(index).cloned());
        self.targets.clear();
        win::combo_reset(self.device);
        win::combo_add(self.device, "All phones that can receive secrets");
        for device in devices.iter().filter(|device| device.provision) {
            let state = if device.connected { "" } else { " (offline)" };
            win::combo_add(self.device, &format!("{}{state}", device.name));
            self.targets.push(device.id.clone());
        }
        let index = previous
            .and_then(|id| self.targets.iter().position(|target| *target == id))
            .map_or(0, |index| index + 1);
        win::combo_select(self.device, index);
    }

    pub fn on_command(&mut self, id: u16, code: u32, runtime: &Runtime) -> bool {
        match id {
            ID_KIND if code == win::CBN_SELCHANGE => {
                self.show_caldav();
                self.layout(self.area, self.dpi);
            }
            ID_SHOW => win::edit_set_masked(self.value, !win::is_checked(self.show_value)),
            ID_SEND if code == win::BN_CLICKED => self.send_now(runtime),
            ID_DEVICE | ID_KIND | ID_NAME | ID_VALUE | ID_SERVER | ID_USERNAME | ID_REPLACE => {}
            _ => return false,
        }
        true
    }

    fn send_now(&mut self, runtime: &Runtime) {
        if self.in_flight {
            return;
        }
        let kind_index = win::combo_selected(self.kind).unwrap_or(0);
        let built = build_kind(
            kind_index,
            &win::get_text(self.name),
            &win::get_text(self.server),
            &win::get_text(self.username),
        );
        let (kind, name) = match built {
            Ok(built) => built,
            Err(message) => {
                win::set_text(self.status, &message);
                return;
            }
        };
        let value = win::get_secret_text(self.value);
        if value.is_empty() {
            win::set_text(self.status, "Type the value to send.");
            return;
        }
        if value.len() > 8192 {
            win::set_text(self.status, "The value is too long (at most 8192 bytes).");
            return;
        }
        let device = win::combo_selected(self.device)
            .and_then(|index| index.checked_sub(1))
            .and_then(|index| self.targets.get(index).cloned());
        let sent = runtime.send(RuntimeCommand::SendSecret {
            kind,
            name,
            value,
            replace: win::is_checked(self.replace),
            device,
        });
        win::clear_secret_field(self.value);
        if sent {
            self.in_flight = true;
            win::enable(self.send, false);
            listview::clear(self.results);
            win::set_text(
                self.status,
                "Sent. Waiting for the phone to confirm (up to two minutes)\u{2026}",
            );
        } else {
            win::set_text(
                self.status,
                "The helper is not running. Check the Settings tab.",
            );
        }
    }

    pub fn on_result(&mut self, results: &[SecretOutcome], error: Option<&str>) {
        self.in_flight = false;
        win::enable(self.send, true);
        listview::clear(self.results);
        for outcome in results {
            listview::add_row(
                self.results,
                &[outcome.device_name.clone(), status_label(&outcome.status)],
            );
        }
        let stored = results
            .iter()
            .filter(|outcome| outcome.status == SecretStatus::Stored)
            .count();
        let text = match error {
            Some(error) => format!("Nothing was sent: {error}"),
            None => format!("Stored on {stored} of {} phone(s).", results.len()),
        };
        win::set_text(self.status, &text);
    }

    /// Puts the cursor in the value field (used when opened from the tray).
    pub fn focus_value(&self) {
        win::focus(self.value);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn kinds_map_to_provision_kinds() {
        assert_eq!(
            build_kind(0, "", "", "").unwrap(),
            (ProvisionKind::OpencodeApiKey, None)
        );
        assert_eq!(
            build_kind(1, " Work ", "", "").unwrap(),
            (ProvisionKind::GithubToken, Some("Work".to_string()))
        );
        assert_eq!(
            build_kind(2, "", "", "").unwrap().0,
            ProvisionKind::CalendarIcsUrl
        );
        assert_eq!(
            build_kind(4, "", "", "").unwrap().0,
            ProvisionKind::ClaudeApiKey
        );
        assert_eq!(
            build_kind(3, "", "https://dav.example/", "me").unwrap().0,
            ProvisionKind::Caldav {
                server: "https://dav.example/".to_string(),
                username: "me".to_string()
            }
        );
        assert!(build_kind(3, "", "", "me").is_err());
        assert_eq!(
            build_kind(5, "weather.api-key", "", "").unwrap(),
            (
                ProvisionKind::Generic {
                    name: "weather.api-key".to_string()
                },
                None
            )
        );
        assert!(build_kind(5, "", "", "").is_err());
        assert!(build_kind(5, "has space", "", "").is_err());
    }

    #[test]
    fn statuses_have_labels() {
        assert_eq!(status_label(&SecretStatus::Stored), "Stored");
        assert_eq!(
            status_label(&SecretStatus::Rejected("declined by user".into())),
            "Declined on phone"
        );
        assert_eq!(status_label(&SecretStatus::NotConnected), "Not connected");
        assert_eq!(status_label(&SecretStatus::NoAnswer), "No answer");
        assert!(status_label(&SecretStatus::NotPermitted).contains("re-pair"));
    }
}
