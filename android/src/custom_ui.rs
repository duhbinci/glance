//! State, persistence and Slint bindings for custom pages and their editor.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use glance_core::Timestamp;
use glance_core::custom::{
    self as core_custom, CustomContext, CustomPageModel, CustomPageStore, CustomPages,
    CustomShapeKind, CustomTone, FeedValue, GridSize, Insets, TextAlign, Widget, WidgetKind,
    import_page_text, layout_page, system_timezone, widget_summary,
};
use serde_json::Value;
use slint::{ModelRc, SharedString, VecModel};

use crate::GlanceApp;
use crate::cli::Options;
use crate::ui::{CustomShape, CustomText, EditorPageRow, EditorWidgetRow};

/// Fallback logical window width used before the UI reports a real size.
const FALLBACK_WIDTH: f32 = 800.0;
/// Fallback logical window height used before the UI reports a real size.
const FALLBACK_HEIGHT: f32 = 360.0;

/// Mutable custom-page editor state held by the app runtime.
pub struct CustomState {
    pages: CustomPages,
    store: Option<CustomPageStore>,
    values: BTreeMap<String, FeedValue>,
    selected_page: usize,
    selected_widget: usize,
    editing: bool,
    import_text: String,
    status: String,
    fixed_instant: Option<Timestamp>,
    twelve_hour: bool,
    timezone: String,
}

impl CustomState {
    /// Loads persisted pages and optional demo values from the app data folder.
    pub fn load(options: &Options) -> Self {
        let data_dir = options.data_dir.clone();
        let store = data_dir.as_deref().map(CustomPageStore::new);
        let mut status = String::new();
        let pages = match &store {
            Some(store) => match store.load() {
                Ok(pages) => pages,
                Err(error) => {
                    status = format!("Could not load custom pages: {error}");
                    CustomPages::new()
                }
            },
            None => CustomPages::new(),
        };
        let values = data_dir
            .as_deref()
            .map(load_values_file)
            .unwrap_or_default();
        Self {
            pages,
            store,
            values,
            selected_page: 0,
            selected_widget: 0,
            editing: false,
            import_text: String::new(),
            status,
            fixed_instant: options.at,
            twelve_hour: options.twelve_hour,
            timezone: system_timezone(),
        }
    }

    /// Creates an in-memory state for tests and previews.
    pub fn in_memory(pages: CustomPages) -> Self {
        Self {
            pages,
            store: None,
            values: BTreeMap::new(),
            selected_page: 0,
            selected_widget: 0,
            editing: false,
            import_text: String::new(),
            status: String::new(),
            fixed_instant: None,
            twelve_hour: false,
            timezone: "UTC".to_string(),
        }
    }

    /// Opens a file-backed store for tests, keeping pages in memory if saving fails.
    pub fn with_store(store: CustomPageStore, pages: CustomPages) -> Self {
        let mut state = Self::in_memory(pages);
        state.store = Some(store);
        state
    }

    /// Inserts feed values used to resolve widget sources.
    pub fn set_values(&mut self, values: BTreeMap<String, FeedValue>) {
        self.values = values;
    }

    /// Fixes the clock instant used by clock widgets.
    pub fn set_fixed_instant(&mut self, instant: Timestamp) {
        self.fixed_instant = Some(instant);
    }

    /// Returns all custom pages currently loaded.
    pub fn pages(&self) -> &CustomPages {
        &self.pages
    }

    /// Returns whether the editor is open.
    pub fn editing(&self) -> bool {
        self.editing
    }

    /// Returns the current status/error text.
    pub fn status_text(&self) -> &str {
        &self.status
    }

    /// Selects a page and clears the widget selection.
    pub fn select_page(&mut self, index: usize) {
        if index < self.pages.len() {
            self.selected_page = index;
            self.selected_widget = 0;
        }
    }

    /// Opens or closes the editor; closing repairs an empty page name.
    pub fn set_editing(&mut self, editing: bool) {
        if !editing
            && self
                .pages
                .pages
                .get(self.selected_page)
                .is_some_and(|page| page.name.trim().is_empty())
        {
            if let Some(page) = self.pages.pages.get_mut(self.selected_page) {
                page.name = format!("Page {}", self.selected_page + 1);
            }
            self.persist();
        }
        self.editing = editing;
    }

    fn persist(&mut self) {
        let Some(store) = &self.store else {
            return;
        };
        if let Err(error) = store.save(&self.pages) {
            self.status = format!("Could not save custom pages: {error}");
        }
    }

    fn persist_if_valid(&mut self) {
        if self.pages.validate().is_ok() {
            self.persist();
        }
    }

    /// Handles an editor or view-mode action from Slint.
    pub fn handle_action(&mut self, action: &str, index: i32, value: &str) {
        match action {
            "add-page" => {
                let name = next_page_name(&self.pages);
                match self.pages.add_page(name) {
                    Ok(new_index) => {
                        self.selected_page = new_index;
                        self.selected_widget = 0;
                        self.editing = true;
                        self.status = format!("Added \"{}\"", self.pages.pages[new_index].name);
                        self.persist();
                    }
                    Err(error) => self.status = error.0,
                }
            }
            "select-page" => {
                if let Ok(selected) = usize::try_from(index)
                    && selected < self.pages.len()
                {
                    self.selected_page = selected;
                    self.selected_widget = 0;
                }
            }
            "prev-page" => {
                let count = self.pages.len();
                if count > 0 {
                    self.selected_page = (self.selected_page + count - 1) % count;
                    self.selected_widget = 0;
                }
            }
            "next-page" => {
                let count = self.pages.len();
                if count > 0 {
                    self.selected_page = (self.selected_page + 1) % count;
                    self.selected_widget = 0;
                }
            }
            "move-page-up" => self.move_page(index, -1),
            "move-page-down" => self.move_page(index, 1),
            "delete-page" => {
                let target = usize::try_from(index).unwrap_or(self.selected_page);
                if self.pages.remove_page(target).is_some() {
                    self.selected_page = self.selected_page.min(self.pages.len().saturating_sub(1));
                    self.selected_widget = 0;
                    self.status = "Page deleted".to_string();
                    self.persist();
                }
            }
            "add-widget" => {
                let kind = WidgetKind::from_type_name(value).unwrap_or(WidgetKind::Text);
                if let Some(new_index) = self.pages.add_widget(self.selected_page, kind) {
                    self.selected_widget = new_index;
                    self.status = format!("Added {} widget", kind.type_name());
                    self.persist();
                } else {
                    self.status = "Could not add widget".to_string();
                }
            }
            "select-widget" => {
                if let Ok(selected) = usize::try_from(index)
                    && self.widget_count() > selected
                {
                    self.selected_widget = selected;
                }
            }
            "move-widget-up" => self.move_widget(index, -1),
            "move-widget-down" => self.move_widget(index, 1),
            "delete-widget" => {
                let target = usize::try_from(index).unwrap_or(self.selected_widget);
                if self
                    .pages
                    .remove_widget(self.selected_page, target)
                    .is_some()
                {
                    let count = self.widget_count();
                    self.selected_widget = self.selected_widget.min(count.saturating_sub(1));
                    self.status = "Widget deleted".to_string();
                    self.persist();
                }
            }
            "cycle-widget-kind" => {
                if let Some(widget) = self.selected_widget_mut() {
                    let next = next_kind(widget.kind);
                    widget.kind = next;
                    widget.raw_type = None;
                    apply_kind_defaults(widget);
                    self.status = format!("Widget type: {}", next.type_name());
                    self.persist();
                }
            }
            "export" => {
                if let Some(toml) = self.pages.export_toml(self.selected_page) {
                    self.import_text = toml;
                    let name = self.pages.pages[self.selected_page].name.clone();
                    self.status = format!("Exported \"{name}\" as TOML");
                } else {
                    self.status = "No page to export".to_string();
                }
            }
            "import" => match import_page_text(&mut self.pages, &self.import_text) {
                Ok(new_index) => {
                    self.selected_page = new_index;
                    self.selected_widget = 0;
                    let name = self.pages.pages[new_index].name.clone();
                    self.status = format!("Imported \"{name}\"");
                    self.persist();
                }
                Err(error) => self.status = format!("Import failed: {}", error.0),
            },
            // Navigation actions are handled by the runtime.
            "go-home" => {}
            other => self.status = format!("Unknown action: {other}"),
        }
    }

    fn move_page(&mut self, index: i32, delta: i32) {
        let Some(target) = usize::try_from(index).ok() else {
            return;
        };
        if self.pages.move_page(target, delta) {
            let moved = (target as i32 + delta.signum()).max(0) as usize;
            self.selected_page = moved.min(self.pages.len().saturating_sub(1));
            self.selected_widget = 0;
            self.persist();
        }
    }

    fn move_widget(&mut self, index: i32, delta: i32) {
        let Some(target) = usize::try_from(index).ok() else {
            return;
        };
        if self.pages.move_widget(self.selected_page, target, delta) {
            let moved = (target as i32 + delta.signum()).max(0) as usize;
            let count = self.widget_count();
            self.selected_widget = moved.min(count.saturating_sub(1));
            self.persist();
        }
    }

    fn widget_count(&self) -> usize {
        self.pages
            .pages
            .get(self.selected_page)
            .map_or(0, |page| page.widgets.len())
    }

    fn selected_widget_mut(&mut self) -> Option<&mut Widget> {
        let page = self.pages.pages.get_mut(self.selected_page)?;
        if self.selected_widget >= page.widgets.len() {
            return None;
        }
        page.widgets.get_mut(self.selected_widget)
    }

    /// Applies one text field edit from the editor.
    pub fn handle_field(&mut self, field: &str, value: &str) {
        if field == "import-text" {
            self.import_text = value.to_string();
            return;
        }
        if field == "page-name" {
            let cleaned = clean_text(value, 48);
            if let Some(page) = self.pages.pages.get_mut(self.selected_page) {
                page.name = cleaned;
                self.persist_if_valid();
            }
            return;
        }
        let Some(grid) = self
            .pages
            .pages
            .get(self.selected_page)
            .map(|page| page.grid)
        else {
            return;
        };
        let Some(widget) = self.selected_widget_mut() else {
            return;
        };
        let changed = match field {
            "widget-label" => {
                widget.label = clean_text(value, 256);
                true
            }
            "widget-text" => {
                widget.text = Some(clean_text(value, 256));
                true
            }
            "widget-value" => {
                widget.value = Some(Widget::sanitize_value_path(value));
                true
            }
            "widget-unit" => {
                let cleaned = clean_text(value, 32);
                widget.unit = (!cleaned.is_empty()).then_some(cleaned);
                true
            }
            "widget-timezone" => {
                let cleaned = clean_text(value, 128);
                widget.timezone = (!cleaned.is_empty()).then_some(cleaned);
                true
            }
            "widget-min" => apply_number_field(&mut widget.min, value),
            "widget-max" => apply_number_field(&mut widget.max, value),
            "widget-warn" => apply_number_field(&mut widget.warn_above, value),
            "widget-x" | "widget-y" | "widget-w" | "widget-h" => {
                apply_rect_field(&mut widget.at, grid, field, value)
            }
            _ => false,
        };
        if changed {
            self.persist_if_valid();
        }
    }

    /// Applies the full custom-page model and editor state to Slint properties.
    pub fn refresh(&self, ui: &GlanceApp) {
        let width = ui.get_layout_page_width();
        let height = ui.get_layout_page_height();
        let (width, height) = if width > 1.0 && height > 1.0 {
            (width, height)
        } else {
            (FALLBACK_WIDTH, FALLBACK_HEIGHT)
        };
        let insets = Insets {
            left: ui.get_layout_safe_left().max(0.0),
            right: ui.get_layout_safe_right().max(0.0),
            top: ui.get_layout_safe_top().max(0.0),
            bottom: ui.get_layout_safe_bottom().max(0.0),
        };

        let has_pages = !self.pages.is_empty();
        let selected_page = if self.selected_page < self.pages.len() {
            self.selected_page
        } else {
            0
        };
        ui.set_custom_editing(self.editing);
        ui.set_custom_has_pages(has_pages);
        ui.set_custom_page_count(i32::try_from(self.pages.len()).unwrap_or(i32::MAX));
        ui.set_custom_page_index(i32::try_from(selected_page).unwrap_or(0));
        ui.set_custom_import_text(SharedString::from(self.import_text.as_str()));
        ui.set_custom_status(SharedString::from(self.status.as_str()));

        let page = self.pages.pages.get(selected_page);
        let widget_count = page.map_or(0, |page| page.widgets.len());
        ui.set_custom_widget_count(i32::try_from(widget_count).unwrap_or(i32::MAX));
        ui.set_custom_page_name(SharedString::from(
            page.map_or("Custom pages", |page| page.name.as_str()),
        ));
        ui.set_custom_page_counter(SharedString::from(format!(
            "{} / {}",
            if has_pages { selected_page + 1 } else { 0 },
            self.pages.len()
        )));

        let page_rows: Vec<EditorPageRow> = self
            .pages
            .pages
            .iter()
            .enumerate()
            .map(|(index, page)| EditorPageRow {
                name: SharedString::from(page.name.as_str()),
                selected: index == selected_page,
                index: i32::try_from(index).unwrap_or(i32::MAX),
            })
            .collect();
        ui.set_custom_page_rows(ModelRc::new(VecModel::from(page_rows)));

        let widget_rows: Vec<EditorWidgetRow> = page
            .map(|page| {
                page.widgets
                    .iter()
                    .enumerate()
                    .map(|(index, widget)| {
                        let summary = if widget.label.trim().is_empty() {
                            widget_summary(widget)
                        } else {
                            format!("{} · {}", widget.type_name(), widget.label)
                        };
                        EditorWidgetRow {
                            kind: SharedString::from(widget.type_name()),
                            label: SharedString::from(widget.label.as_str()),
                            summary: SharedString::from(summary),
                            selected: index == self.selected_widget,
                            index: i32::try_from(index).unwrap_or(i32::MAX),
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        ui.set_custom_widget_rows(ModelRc::new(VecModel::from(widget_rows)));

        let selected_widget = page.and_then(|page| page.widgets.get(self.selected_widget));
        ui.set_custom_has_widget(selected_widget.is_some());
        if let Some(widget) = selected_widget {
            ui.set_custom_widget_kind(SharedString::from(widget.type_name()));
            ui.set_custom_widget_type_label(SharedString::from(format!(
                "Type: {} (tap to change)",
                widget.type_name()
            )));
            ui.set_custom_widget_label(SharedString::from(widget.label.as_str()));
            ui.set_custom_widget_text(SharedString::from(widget.text.as_deref().unwrap_or("")));
            ui.set_custom_widget_value(SharedString::from(widget.value.as_deref().unwrap_or("")));
            ui.set_custom_widget_unit(SharedString::from(widget.unit.as_deref().unwrap_or("")));
            ui.set_custom_widget_timezone(SharedString::from(
                widget.timezone.as_deref().unwrap_or(""),
            ));
            ui.set_custom_widget_min(SharedString::from(format_optional_number(widget.min)));
            ui.set_custom_widget_max(SharedString::from(format_optional_number(widget.max)));
            ui.set_custom_widget_warn(SharedString::from(format_optional_number(
                widget.warn_above,
            )));
            ui.set_custom_widget_x(SharedString::from(widget.at.x.to_string()));
            ui.set_custom_widget_y(SharedString::from(widget.at.y.to_string()));
            ui.set_custom_widget_w(SharedString::from(widget.at.w.to_string()));
            ui.set_custom_widget_h(SharedString::from(widget.at.h.to_string()));
        } else {
            ui.set_custom_widget_kind(SharedString::from(""));
            ui.set_custom_widget_type_label(SharedString::from("Type: –"));
            ui.set_custom_widget_label(SharedString::from(""));
            ui.set_custom_widget_text(SharedString::from(""));
            ui.set_custom_widget_value(SharedString::from(""));
            ui.set_custom_widget_unit(SharedString::from(""));
            ui.set_custom_widget_timezone(SharedString::from(""));
            ui.set_custom_widget_min(SharedString::from(""));
            ui.set_custom_widget_max(SharedString::from(""));
            ui.set_custom_widget_warn(SharedString::from(""));
            ui.set_custom_widget_x(SharedString::from("0"));
            ui.set_custom_widget_y(SharedString::from("0"));
            ui.set_custom_widget_w(SharedString::from("4"));
            ui.set_custom_widget_h(SharedString::from("3"));
        }

        let model = page.map(|page| {
            let context = CustomContext {
                width,
                height,
                insets,
                instant: self.fixed_instant.unwrap_or_else(Timestamp::now),
                twelve_hour: self.twelve_hour,
                timezone: self.timezone.clone(),
                values: self.values.clone(),
            };
            layout_page(page, &context)
        });
        let (shapes, texts) = match &model {
            Some(model) => (convert_shapes(model), convert_texts(model)),
            None => (Vec::new(), Vec::new()),
        };
        ui.set_custom_shapes(ModelRc::new(VecModel::from(shapes)));
        ui.set_custom_texts(ModelRc::new(VecModel::from(texts)));
    }
}

fn next_page_name(pages: &CustomPages) -> String {
    let base = pages.len() + 1;
    let mut number = base;
    loop {
        let candidate = format!("Page {number}");
        if !pages.pages.iter().any(|page| page.name == candidate) {
            return candidate;
        }
        number += 1;
    }
}

fn next_kind(kind: WidgetKind) -> WidgetKind {
    let current = WidgetKind::KNOWN
        .iter()
        .position(|item| *item == kind)
        .unwrap_or(usize::MAX);
    if current == usize::MAX {
        WidgetKind::Text
    } else {
        WidgetKind::KNOWN[(current + 1) % WidgetKind::KNOWN.len()]
    }
}

fn apply_kind_defaults(widget: &mut Widget) {
    match widget.kind {
        WidgetKind::Text => {
            if widget.text.is_none() {
                widget.text = Some(widget.label.clone());
            }
        }
        WidgetKind::Value | WidgetKind::List => {
            if widget.value.is_none() {
                widget.value = Some("helper/custom.value".to_string());
            }
        }
        WidgetKind::Gauge => {
            if widget.value.is_none() {
                widget.value = Some("helper/custom.value".to_string());
            }
            if widget.min.is_none() {
                widget.min = Some(0.0);
            }
            if widget.max.is_none() {
                widget.max = Some(100.0);
            }
            if widget.warn_above.is_none() {
                widget.warn_above = Some(85.0);
            }
            if widget.unit.is_none() {
                widget.unit = Some("%".to_string());
            }
        }
        WidgetKind::Clock | WidgetKind::Unknown => {}
    }
}

fn apply_number_field(slot: &mut Option<f64>, value: &str) -> bool {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        if slot.is_some() {
            *slot = None;
            return true;
        }
        return false;
    }
    match trimmed.parse::<f64>() {
        Ok(number) if number.is_finite() => {
            *slot = Some(number);
            true
        }
        _ => false,
    }
}

fn apply_rect_field(
    at: &mut core_custom::GridRect,
    grid: GridSize,
    field: &str,
    value: &str,
) -> bool {
    let Ok(number) = value.trim().parse::<u8>() else {
        return false;
    };
    let mut next = *at;
    match field {
        "widget-x" => next.x = number,
        "widget-y" => next.y = number,
        "widget-w" => next.w = number,
        "widget-h" => next.h = number,
        _ => return false,
    }
    next.w = next.w.clamp(1, grid.columns);
    next.h = next.h.clamp(1, grid.rows);
    next.x = next.x.min(grid.columns.saturating_sub(next.w));
    next.y = next.y.min(grid.rows.saturating_sub(next.h));
    if next != *at {
        *at = next;
        true
    } else {
        false
    }
}

fn clean_text(text: &str, max_chars: usize) -> String {
    text.chars()
        .filter(|ch| !ch.is_control())
        .take(max_chars)
        .collect()
}

fn format_optional_number(number: Option<f64>) -> String {
    match number {
        None => String::new(),
        Some(value) if value.fract() == 0.0 && value.abs() < 1e15 => format!("{}", value as i64),
        Some(value) => format!("{value}"),
    }
}

fn load_values_file(data_dir: &Path) -> BTreeMap<String, FeedValue> {
    let path = data_dir.join("custom_values.json");
    let Ok(text) = fs::read_to_string(path) else {
        return BTreeMap::new();
    };
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&text) else {
        return BTreeMap::new();
    };
    map.into_iter()
        .map(|(key, value)| (key, FeedValue::fresh(value)))
        .collect()
}

fn convert_shapes(model: &CustomPageModel) -> Vec<CustomShape> {
    model
        .shapes
        .iter()
        .map(|shape| CustomShape {
            kind: match shape.kind {
                CustomShapeKind::Card => 0,
                CustomShapeKind::Track => 1,
                CustomShapeKind::Fill => 2,
                CustomShapeKind::Dot => 3,
                CustomShapeKind::Divider => 4,
            },
            x: shape.rect.x,
            y: shape.rect.y,
            w: shape.rect.w,
            h: shape.rect.h,
            tone: tone_code(shape.tone),
            radius: shape.radius,
            progress: shape.progress,
        })
        .collect()
}

fn convert_texts(model: &CustomPageModel) -> Vec<CustomText> {
    model
        .texts
        .iter()
        .map(|text| CustomText {
            x: text.rect.x,
            y: text.rect.y,
            w: text.rect.w,
            h: text.rect.h,
            text: SharedString::from(text.text.as_str()),
            size: text.font_size,
            weight: i32::from(text.weight),
            tone: tone_code(text.tone),
            align: match text.align {
                TextAlign::Left => 0,
                TextAlign::Center => 1,
                TextAlign::Right => 2,
            },
            mono: text.mono,
        })
        .collect()
}

fn tone_code(tone: CustomTone) -> i32 {
    match tone {
        CustomTone::Ink => 0,
        CustomTone::Soft => 1,
        CustomTone::Tile => 2,
        CustomTone::Track => 3,
        CustomTone::Red => 4,
        CustomTone::Ok => 5,
        CustomTone::Warn => 6,
        CustomTone::OnInk => 7,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use glance_core::custom::{Severity, parse_page_toml};

    const RACK: &str = r#"
name = "Rack"
grid = { columns = 12, rows = 6 }
[[widget]]
type = "gauge"
at = [0, 0, 4, 3]
label = "CPU"
value = "legion/system.cpu"
unit = "%"
warn_above = 85
"#;

    fn state_with_rack() -> CustomState {
        let page = parse_page_toml(RACK).unwrap();
        let mut pages = CustomPages::new();
        pages.import_page(page).unwrap();
        let mut state = CustomState::in_memory(pages);
        state.set_fixed_instant("2026-12-16T12:09:00Z".parse().unwrap());
        let mut values = BTreeMap::new();
        values.insert(
            "legion/system".to_string(),
            FeedValue::fresh(serde_json::json!({"cpu": 92})),
        );
        state.set_values(values);
        state
    }

    #[test]
    fn editor_adds_reorders_edits_and_removes_pages_and_widgets() {
        let mut state = CustomState::in_memory(CustomPages::new());
        state.handle_action("add-page", 0, "");
        assert_eq!(state.pages().len(), 1);
        assert!(state.editing());
        assert_eq!(state.pages().pages[0].name, "Page 1");

        state.handle_action("add-widget", 0, "gauge");
        state.handle_action("add-widget", 0, "text");
        assert_eq!(state.pages().pages[0].widgets.len(), 2);
        assert_eq!(state.pages().pages[0].widgets[1].kind, WidgetKind::Text);

        state.handle_action("move-widget-up", 1, "");
        assert_eq!(state.pages().pages[0].widgets[0].kind, WidgetKind::Text);

        state.handle_field("widget-text", "Updated text");
        assert_eq!(
            state.pages().pages[0].widgets[0].text.as_deref(),
            Some("Updated text")
        );

        state.handle_field("widget-x", "11");
        let at = state.pages().pages[0].widgets[0].at;
        assert!(u16::from(at.x) + u16::from(at.w) <= 12);

        state.handle_action("cycle-widget-kind", 0, "");
        assert_eq!(state.pages().pages[0].widgets[0].kind, WidgetKind::Value);

        state.handle_action("delete-widget", 0, "");
        assert_eq!(state.pages().pages[0].widgets.len(), 1);

        state.handle_action("delete-page", 0, "");
        assert!(state.pages().is_empty());
    }

    #[test]
    fn export_import_and_persistence_round_trip() {
        let dir = std::env::temp_dir().join(format!(
            "glance-custom-ui-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |value| value.as_nanos())
        ));
        let store = CustomPageStore::new(&dir);
        let mut state = CustomState::with_store(store.clone(), CustomPages::new());
        state.handle_action("add-page", 0, "");
        state.handle_field("page-name", "Rack");
        state.handle_action("add-widget", 0, "gauge");
        state.handle_field("widget-label", "CPU");
        state.handle_field("widget-value", "legion/system.cpu");
        state.handle_field("widget-warn", "85");
        assert_eq!(store.load().unwrap().pages[0].name, "Rack");

        state.handle_action("export", 0, "");
        assert!(state.import_text.contains("name = \"Rack\""));
        state.handle_action("import", 0, "");
        assert!(state.status_text().starts_with("Imported"));

        state.handle_field("import-text", "not valid = [");
        state.handle_action("import", 0, "");
        assert!(state.status_text().starts_with("Import failed"));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn values_resolve_through_layout_model() {
        let state = state_with_rack();
        let page = &state.pages().pages[0];
        let context = CustomContext {
            width: 800.0,
            height: 360.0,
            insets: Insets::default(),
            instant: state.fixed_instant.unwrap(),
            twelve_hour: false,
            timezone: "UTC".to_string(),
            values: state.values.clone(),
        };
        let model = layout_page(page, &context);
        assert_eq!(model.widgets[0].value_text, "92%");
        assert_eq!(model.widgets[0].severity, Severity::Warn);
        assert!(!convert_shapes(&model).is_empty());
        assert!(!convert_texts(&model).is_empty());
    }

    #[test]
    fn closing_the_editor_repairs_an_empty_page_name() {
        let mut state = CustomState::in_memory(CustomPages::new());
        state.handle_action("add-page", 0, "");
        state.set_editing(true);
        state.handle_field("page-name", "");
        assert_eq!(state.pages().pages[0].name, "");
        state.set_editing(false);
        assert_eq!(state.pages().pages[0].name, "Page 1");
    }

    #[test]
    fn grid_fields_clamp_and_edits_stop_at_the_edges() {
        let mut state = CustomState::in_memory(CustomPages::new());
        state.handle_action("add-page", 0, "");
        state.handle_action("add-widget", 0, "value");
        state.handle_field("widget-w", "24");
        assert_eq!(state.pages().pages[0].widgets[0].at.w, 12);
        state.handle_field("widget-x", "23");
        assert_eq!(state.pages().pages[0].widgets[0].at.x, 0);
        let before = state.pages().pages[0].widgets[0].at;
        state.handle_field("widget-h", "not a number");
        assert_eq!(state.pages().pages[0].widgets[0].at, before);
        state.handle_field("widget-y", "99");
        let at = state.pages().pages[0].widgets[0].at;
        assert!(u16::from(at.y) + u16::from(at.h) <= 6);

        // A single widget cannot move and deleting it clears the selection.
        state.handle_action("move-widget-up", 0, "");
        assert_eq!(state.pages().pages[0].widgets.len(), 1);
        state.handle_action("delete-widget", 0, "");
        assert!(state.pages().pages[0].widgets.is_empty());
        state.handle_action("move-widget-down", 0, "");
        assert!(state.pages().pages[0].widgets.is_empty());
    }

    #[test]
    fn imports_json_page_text_and_reports_failures() {
        let mut state = CustomState::in_memory(CustomPages::new());
        state.handle_field(
            "import-text",
            r#"{"name":"Json","grid":{"columns":6,"rows":4},"widgets":[{"kind":"text","at":{"x":0,"y":0,"w":2,"h":1},"label":"","text":"Hi"}]}"#,
        );
        state.handle_action("import", 0, "");
        assert_eq!(state.pages().pages[0].name, "Json");
        assert_eq!(state.status_text(), "Imported \"Json\"");

        state.handle_field("import-text", "name = [");
        state.handle_action("import", 0, "");
        assert!(state.status_text().starts_with("Import failed"));
        assert_eq!(state.pages().len(), 1);
    }

    #[test]
    fn refresh_copies_page_and_widget_state_to_the_ui() {
        use slint::Model;

        let ui = crate::test_platform::test_ui();
        let mut state = state_with_rack();
        state.set_editing(true);
        state.refresh(&ui);
        assert!(ui.get_custom_editing());
        assert!(ui.get_custom_has_pages());
        assert_eq!(ui.get_custom_page_count(), 1);
        assert_eq!(ui.get_custom_page_index(), 0);
        assert_eq!(ui.get_custom_page_name().as_str(), "Rack");
        assert_eq!(ui.get_custom_page_counter().as_str(), "1 / 1");
        assert_eq!(ui.get_custom_widget_count(), 1);
        assert!(ui.get_custom_has_widget());
        assert_eq!(ui.get_custom_widget_label().as_str(), "CPU");
        assert_eq!(ui.get_custom_widget_value().as_str(), "legion/system.cpu");
        assert_eq!(ui.get_custom_widget_unit().as_str(), "%");
        assert_eq!(ui.get_custom_widget_warn().as_str(), "85");
        assert_eq!(ui.get_custom_widget_x().as_str(), "0");
        assert_eq!(ui.get_custom_widget_w().as_str(), "4");
        let page_rows = ui.get_custom_page_rows();
        assert_eq!(page_rows.row_count(), 1);
        assert!(page_rows.row_data(0).unwrap().selected);
        let widget_rows = ui.get_custom_widget_rows();
        assert_eq!(widget_rows.row_count(), 1);
        assert!(widget_rows.row_data(0).unwrap().selected);
        assert!(ui.get_custom_shapes().row_count() > 0);
        assert!(ui.get_custom_texts().row_count() > 0);

        // Deleting the only widget clears the editor fields.
        state.handle_action("delete-widget", 0, "");
        state.refresh(&ui);
        assert!(!ui.get_custom_has_widget());
        assert_eq!(ui.get_custom_widget_kind().as_str(), "");
        assert_eq!(ui.get_custom_widget_x().as_str(), "0");
        assert_eq!(ui.get_custom_widget_w().as_str(), "4");

        // No pages at all.
        let empty = CustomState::in_memory(CustomPages::new());
        empty.refresh(&ui);
        assert!(!ui.get_custom_has_pages());
        assert_eq!(ui.get_custom_page_name().as_str(), "Custom pages");
        assert_eq!(ui.get_custom_page_counter().as_str(), "0 / 0");
        assert_eq!(ui.get_custom_page_rows().row_count(), 0);
        assert_eq!(ui.get_custom_widget_rows().row_count(), 0);
        assert_eq!(ui.get_custom_shapes().row_count(), 0);
        assert_eq!(ui.get_custom_texts().row_count(), 0);
    }
}
