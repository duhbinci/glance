//! Creates themed child controls on the main window and remembers them per page.

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    WS_BORDER, WS_CHILD, WS_CLIPSIBLINGS, WS_EX_CLIENTEDGE, WS_TABSTOP, WS_VSCROLL,
};

use super::theme::{self, Kind, Theme};
use super::win::{self, ControlId, Rect};

/// Ids at or above this are hint labels, drawn in the muted text colour.
pub const HINT_ID_BASE: ControlId = 900;

/// Builds the controls of one page. They start hidden; the page shows them when selected.
pub struct Builder<'a> {
    parent: HWND,
    theme: Theme,
    created: &'a mut Vec<HWND>,
    next_hint: ControlId,
}

impl<'a> Builder<'a> {
    pub fn new(
        parent: HWND,
        theme: Theme,
        created: &'a mut Vec<HWND>,
        hint_base: ControlId,
    ) -> Self {
        Self {
            parent,
            theme,
            created,
            next_hint: hint_base,
        }
    }

    fn make(
        &mut self,
        ex: u32,
        class: &str,
        text: &str,
        style: u32,
        id: ControlId,
        kind: Kind,
    ) -> HWND {
        let style = WS_CHILD.0 | WS_CLIPSIBLINGS.0 | style;
        let hwnd = win::create(
            ex,
            class,
            text,
            style,
            Rect::default(),
            Some(self.parent),
            id,
        );
        theme::apply_control(hwnd, kind, &self.theme);
        self.created.push(hwnd);
        hwnd
    }

    pub fn label(&mut self, text: &str) -> HWND {
        self.make(
            0,
            "STATIC",
            text,
            win::SS_LEFT | win::SS_NOPREFIX,
            0,
            Kind::Other,
        )
    }

    /// A label in the muted colour (for explanations).
    pub fn hint(&mut self, text: &str) -> HWND {
        let id = self.next_hint;
        self.next_hint += 1;
        self.make(
            0,
            "STATIC",
            text,
            win::SS_LEFT | win::SS_NOPREFIX,
            id,
            Kind::Other,
        )
    }

    /// A label with a custom id (so its colour or font can be special).
    pub fn label_with(&mut self, text: &str, style: u32, id: ControlId) -> HWND {
        self.make(0, "STATIC", text, win::SS_NOPREFIX | style, id, Kind::Other)
    }

    pub fn button(&mut self, text: &str, id: ControlId) -> HWND {
        self.make(
            0,
            "BUTTON",
            text,
            WS_TABSTOP.0 | win::BS_PUSHBUTTON,
            id,
            Kind::Button,
        )
    }

    pub fn check(&mut self, text: &str, id: ControlId) -> HWND {
        self.make(
            0,
            "BUTTON",
            text,
            WS_TABSTOP.0 | win::BS_AUTOCHECKBOX,
            id,
            Kind::Check,
        )
    }

    pub fn edit(&mut self, id: ControlId, style: u32) -> HWND {
        self.make(
            WS_EX_CLIENTEDGE.0,
            "EDIT",
            "",
            WS_TABSTOP.0 | win::ES_AUTOHSCROLL | style,
            id,
            Kind::Edit,
        )
    }

    /// A read-only multi-line text area with a vertical scroll bar.
    pub fn text_area(&mut self, id: ControlId) -> HWND {
        self.make(
            WS_EX_CLIENTEDGE.0,
            "EDIT",
            "",
            WS_TABSTOP.0
                | WS_VSCROLL.0
                | win::ES_MULTILINE
                | win::ES_AUTOVSCROLL
                | win::ES_READONLY,
            id,
            Kind::Edit,
        )
    }

    pub fn combo(&mut self, id: ControlId) -> HWND {
        self.make(
            0,
            "COMBOBOX",
            "",
            WS_TABSTOP.0 | WS_VSCROLL.0 | win::CBS_DROPDOWNLIST,
            id,
            Kind::Combo,
        )
    }

    pub fn list(&mut self, id: ControlId, style: u32) -> HWND {
        let hwnd = self.make(
            0,
            "SysListView32",
            "",
            WS_TABSTOP.0
                | WS_BORDER.0
                | win::LVS_REPORT
                | win::LVS_SHOWSELALWAYS
                | win::LVS_NOSORTHEADER
                | style,
            id,
            Kind::Other,
        );
        super::listview::init(hwnd);
        super::listview::apply_colors(hwnd, self.theme.dark, self.theme.field, self.theme.text);
        hwnd
    }
}

/// Shows or hides every control of a page.
pub fn show_all(controls: &[HWND], visible: bool) {
    for &hwnd in controls {
        win::show(hwnd, visible);
    }
}

/// Lays out rows top to bottom: a label column and a field column.
pub struct Form {
    pub x: i32,
    pub y: i32,
    pub label_w: i32,
    pub field_w: i32,
    pub row_h: i32,
    pub gap: i32,
    pub dpi: u32,
}

impl Form {
    pub fn s(&self, value: i32) -> i32 {
        win::scale(value, self.dpi)
    }

    /// A label and a field on one row.
    pub fn row(&mut self, label: HWND, field: HWND) {
        let label_y = self.y + (self.row_h - self.s(16)) / 2;
        win::place(label, Rect::new(self.x, label_y, self.label_w, self.s(18)));
        win::place(
            field,
            Rect::new(self.x + self.label_w, self.y, self.field_w, self.row_h),
        );
        self.y += self.row_h + self.gap;
    }

    /// A label, a field and a button (Browse…) on one row.
    pub fn row_with_button(&mut self, label: HWND, field: HWND, button: HWND) {
        let button_w = self.s(88);
        let label_y = self.y + (self.row_h - self.s(16)) / 2;
        win::place(label, Rect::new(self.x, label_y, self.label_w, self.s(18)));
        let field_w = self.field_w - button_w - self.s(6);
        win::place(
            field,
            Rect::new(self.x + self.label_w, self.y, field_w, self.row_h),
        );
        win::place(
            button,
            Rect::new(
                self.x + self.label_w + field_w + self.s(6),
                self.y,
                button_w,
                self.row_h,
            ),
        );
        self.y += self.row_h + self.gap;
    }

    /// A control spanning the field column only (a check box under the fields).
    pub fn field_only(&mut self, field: HWND, height: i32) {
        win::place(
            field,
            Rect::new(self.x + self.label_w, self.y, self.field_w, height),
        );
        self.y += height + self.gap;
    }

    /// A control spanning both columns.
    pub fn full(&mut self, control: HWND, height: i32) {
        win::place(
            control,
            Rect::new(self.x, self.y, self.label_w + self.field_w, height),
        );
        self.y += height + self.gap;
    }

    pub fn skip(&mut self, height: i32) {
        self.y += height;
    }
}
