//! Devices tab: paired phones in a list, details on the right, Rename / Revoke / Refresh.

use windows::Win32::Foundation::HWND;

use super::controls::{Builder, show_all};
use super::listview;
use super::theme::Theme;
use super::win::{self, Rect};
use super::{Runtime, defer, with_app};
use crate::runtime::{DeviceInfo, Permissions, RuntimeCommand};

pub const ID_LIST: u16 = 200;
const ID_RENAME: u16 = 201;
const ID_REVOKE: u16 = 202;
const ID_REFRESH: u16 = 203;

pub struct DevicesPage {
    pub controls: Vec<HWND>,
    owner: HWND,
    list: HWND,
    details: HWND,
    rename: HWND,
    revoke: HWND,
    refresh: HWND,
    hint: HWND,
    devices: Vec<DeviceInfo>,
}

/// "view, music controls, actions".
pub fn permissions_text(permissions: &Permissions) -> String {
    let mut parts = Vec::new();
    if permissions.view {
        parts.push("view");
    }
    if permissions.media {
        parts.push("music controls");
    }
    if permissions.actions {
        parts.push("actions");
    }
    if parts.is_empty() {
        "none".to_string()
    } else {
        parts.join(", ")
    }
}

fn yes_no(value: bool) -> &'static str {
    if value { "yes" } else { "no" }
}

fn status_text(connected: bool) -> &'static str {
    if connected { "connected" } else { "offline" }
}

impl DevicesPage {
    pub fn create(owner: HWND, theme: Theme) -> Self {
        let mut controls = Vec::new();
        let mut b = Builder::new(owner, theme, &mut controls, 900);
        let list = b.list(ID_LIST, win::LVS_SINGLESEL | win::LVS_EDITLABELS);
        let details = b.label("");
        let rename = b.button("Rename", ID_RENAME);
        let revoke = b.button("Revoke\u{2026}", ID_REVOKE);
        let refresh = b.button("Refresh", ID_REFRESH);
        let hint = b.hint(
            "Rename gives the phone a name on this PC only. Revoke unpairs it; pair again to \
             bring it back.",
        );
        listview::add_column(list, 0, "Name", 200);
        listview::add_column(list, 1, "Status", 90);
        listview::add_column(list, 2, "Permissions", 170);
        listview::add_column(list, 3, "Secrets", 70);
        let page = Self {
            controls,
            owner,
            list,
            details,
            rename,
            revoke,
            refresh,
            hint,
            devices: Vec::new(),
        };
        page.update_details();
        page
    }

    pub fn show(&self, visible: bool) {
        show_all(&self.controls, visible);
    }

    pub fn layout(&self, area: Rect, dpi: u32) {
        let s = |v| win::scale(v, dpi);
        let left_w = (area.w * 3 / 5).max(s(300));
        let gap = s(12);
        let button_h = s(28);
        win::place(self.list, Rect::new(area.x, area.y, left_w, area.h));
        let cols = [0.40, 0.17, 0.30, 0.13];
        let inner = left_w - s(24);
        for (index, part) in cols.iter().enumerate() {
            listview::set_column_width(self.list, index, (inner as f32 * part) as i32);
        }
        let right_x = area.x + left_w + gap;
        let right_w = area.right() - right_x;
        let buttons_y = area.bottom() - button_h;
        let hint_h = s(48);
        win::place(
            self.details,
            Rect::new(right_x, area.y, right_w, buttons_y - hint_h - gap - area.y),
        );
        win::place(
            self.hint,
            Rect::new(right_x, buttons_y - hint_h - s(6), right_w, hint_h),
        );
        let mut x = right_x;
        for button in [self.rename, self.revoke, self.refresh] {
            win::place(button, Rect::new(x, buttons_y, s(96), button_h));
            x += s(96) + s(8);
        }
    }

    fn selected(&self) -> Option<&DeviceInfo> {
        listview::selected(self.list).and_then(|index| self.devices.get(index))
    }

    /// Replaces the list, keeping the selection on the same phone.
    pub fn set_devices(&mut self, devices: &[DeviceInfo]) {
        let keep = self.selected().map(|device| device.id.clone());
        self.devices = devices.to_vec();
        self.refill(keep);
    }

    fn refill(&self, keep: Option<crate::runtime::Ident>) {
        listview::clear(self.list);
        for device in &self.devices {
            listview::add_row(
                self.list,
                &[
                    device.name.clone(),
                    status_text(device.connected).to_string(),
                    permissions_text(&device.permissions),
                    yes_no(device.provision).to_string(),
                ],
            );
        }
        let index = keep
            .and_then(|id| self.devices.iter().position(|device| device.id == id))
            .or((!self.devices.is_empty()).then_some(0));
        if let Some(index) = index {
            listview::select(self.list, index);
        }
        self.update_details();
    }

    pub fn update_details(&self) {
        let selected = self.selected();
        for button in [self.rename, self.revoke] {
            win::enable(button, selected.is_some());
        }
        let text = match selected {
            Some(device) => format!(
                "{}\r\n\r\nStatus: {}\r\nPermissions: {}\r\nCan receive secrets: {}\r\nId: {}",
                device.name,
                status_text(device.connected),
                permissions_text(&device.permissions),
                yes_no(device.provision),
                device.id.as_str(),
            ),
            None if self.devices.is_empty() => {
                "No phones are paired yet.\r\n\r\nOpen the Pair tab, show a pairing code and scan \
                 it with Glance on the phone (connected over USB)."
                    .to_string()
            }
            None => "Select a phone to see its details.".to_string(),
        };
        win::set_text(self.details, &text);
    }

    pub fn on_command(&mut self, id: u16) -> bool {
        match id {
            ID_RENAME => {
                if let Some(index) = listview::selected(self.list) {
                    let list = self.list;
                    // Starting the edit sends notifications back to the window: run it after the
                    // current handler has released the app state.
                    defer(move || listview::edit_label(list, index));
                }
            }
            ID_REVOKE => {
                if let Some(device) = self.selected() {
                    let id = device.id.clone();
                    let text = format!(
                        "Revoke \u{201C}{}\u{201D}?\n\nThe phone is unpaired and disconnected. Pair it \
                         again to bring it back.",
                        device.name
                    );
                    let owner = self.owner;
                    defer(move || {
                        if win::confirm(Some(owner), &text, "Revoke phone") {
                            with_app(|app| app.send(RuntimeCommand::Revoke(id)));
                        }
                    });
                }
            }
            ID_REFRESH => {
                let keep = self.selected().map(|device| device.id.clone());
                self.refill(keep);
            }
            _ => return false,
        }
        true
    }

    /// Handles WM_NOTIFY from the list. Returns Some(result) when handled.
    pub fn on_notify(&mut self, code: i32, lparam: isize, runtime: &Runtime) -> Option<isize> {
        match code {
            listview::LVN_ITEMCHANGED => {
                self.update_details();
                Some(0)
            }
            listview::NM_DBLCLK => {
                if let Some(index) = listview::selected(self.list) {
                    let list = self.list;
                    defer(move || listview::edit_label(list, index));
                }
                Some(0)
            }
            listview::LVN_ENDLABELEDITW => {
                if let Some((index, text)) = listview::end_label_text(lparam)
                    && let Some(device) = self.devices.get(index)
                {
                    let name = text.trim().to_string();
                    if name != device.name {
                        runtime.send(RuntimeCommand::Rename(device.id.clone(), name));
                    }
                }
                // Keep the old text; the Devices event that follows shows the new name.
                Some(0)
            }
            _ => None,
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn permissions_are_listed() {
        let all = Permissions {
            view: true,
            media: true,
            actions: true,
        };
        assert_eq!(permissions_text(&all), "view, music controls, actions");
        let none = Permissions {
            view: false,
            media: false,
            actions: false,
        };
        assert_eq!(permissions_text(&none), "none");
    }
}
