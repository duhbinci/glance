//! Custom page definition format, validation and editor operations.

use std::fmt::Write as _;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Maximum custom pages kept on the phone.
pub const MAX_PAGES: usize = 64;
/// Maximum widgets in one custom page.
pub const MAX_WIDGETS: usize = 64;
/// Maximum characters in a page name.
pub const MAX_NAME_CHARS: usize = 48;
/// Maximum characters in a label or static text field.
pub const MAX_TEXT_CHARS: usize = 256;
/// Default grid columns.
pub const DEFAULT_COLUMNS: u8 = 12;
/// Default grid rows.
pub const DEFAULT_ROWS: u8 = 6;
/// Format version written by the page store.
pub const PAGE_FORMAT: u32 = 1;

/// Errors from parsing, validating or editing a custom page.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
#[error("{0}")]
pub struct PageError(pub String);

impl PageError {
    /// Builds a readable error for a field.
    pub fn field(index: usize, field: &str, message: &str) -> Self {
        Self(format!("widget {}: {field} {message}", index + 1))
    }
}

/// Grid size in cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GridSize {
    /// Number of columns, 1 to 24.
    pub columns: u8,
    /// Number of rows, 1 to 24.
    pub rows: u8,
}

impl Default for GridSize {
    fn default() -> Self {
        Self {
            columns: DEFAULT_COLUMNS,
            rows: DEFAULT_ROWS,
        }
    }
}

impl GridSize {
    /// Creates a validated grid size.
    pub fn new(columns: u8, rows: u8) -> Result<Self, PageError> {
        if !(1..=24).contains(&columns) || !(1..=24).contains(&rows) {
            return Err(PageError(
                "grid columns and rows must be between 1 and 24".to_string(),
            ));
        }
        Ok(Self { columns, rows })
    }
}

/// Widget rectangle in grid cells: `[x, y, width, height]`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GridRect {
    /// Left column.
    pub x: u8,
    /// Top row.
    pub y: u8,
    /// Width in columns.
    pub w: u8,
    /// Height in rows.
    pub h: u8,
}

impl GridRect {
    /// Creates a grid rectangle.
    pub const fn new(x: u8, y: u8, w: u8, h: u8) -> Self {
        Self { x, y, w, h }
    }

    /// Returns true when two rectangles share at least one cell.
    pub fn intersects(self, other: Self) -> bool {
        let self_right = u16::from(self.x) + u16::from(self.w);
        let other_right = u16::from(other.x) + u16::from(other.w);
        let self_bottom = u16::from(self.y) + u16::from(self.h);
        let other_bottom = u16::from(other.y) + u16::from(other.h);
        u16::from(self.x) < other_right
            && u16::from(other.x) < self_right
            && u16::from(self.y) < other_bottom
            && u16::from(other.y) < self_bottom
    }
}

/// The built-in widget types a custom page can use.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WidgetKind {
    /// Static text with an optional heading.
    Text,
    /// A value from a helper or local source.
    Value,
    /// A clock, local or in a named IANA time zone.
    Clock,
    /// A value shown as a percentage bar with optional warning threshold.
    Gauge,
    /// A list from a JSON array or object.
    List,
    /// A widget type from a newer version; drawn as a placeholder.
    Unknown,
}

impl WidgetKind {
    /// Known editor widget types in picker order.
    pub const KNOWN: [Self; 5] = [
        Self::Text,
        Self::Value,
        Self::Clock,
        Self::Gauge,
        Self::List,
    ];

    /// Returns the type string used in the page format.
    pub fn type_name(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Value => "value",
            Self::Clock => "clock",
            Self::Gauge => "gauge",
            Self::List => "list",
            Self::Unknown => "unknown",
        }
    }

    /// Parses a known type name, returning `None` for unknown names.
    pub fn from_type_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "text" => Some(Self::Text),
            "value" => Some(Self::Value),
            "clock" => Some(Self::Clock),
            "gauge" => Some(Self::Gauge),
            "list" => Some(Self::List),
            _ => None,
        }
    }

    fn default_label(self) -> &'static str {
        match self {
            Self::Text => "Text",
            Self::Value => "Value",
            Self::Clock => "Clock",
            Self::Gauge => "Gauge",
            Self::List => "List",
            Self::Unknown => "Widget",
        }
    }
}

/// One widget on a custom page.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Widget {
    /// Built-in or unknown widget kind.
    pub kind: WidgetKind,
    /// Type string preserved when `kind` is `Unknown`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_type: Option<String>,
    /// Cell rectangle on the page grid.
    pub at: GridRect,
    /// Short heading or label.
    #[serde(default)]
    pub label: String,
    /// Static text for a text widget.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Value source path for value, gauge or list widgets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    /// Unit suffix such as `%`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    /// Gauge minimum.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    /// Gauge maximum.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    /// Gauge warning threshold.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warn_above: Option<f64>,
    /// Gauge danger threshold.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub danger_above: Option<f64>,
    /// Optional IANA time zone for a clock widget.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timezone: Option<String>,
}

impl Widget {
    /// Creates a new widget of a known kind with editor defaults.
    pub fn new(kind: WidgetKind, at: GridRect) -> Self {
        let mut widget = Self {
            kind,
            raw_type: None,
            at,
            label: kind.default_label().to_string(),
            text: None,
            value: None,
            unit: None,
            min: None,
            max: None,
            warn_above: None,
            danger_above: None,
            timezone: None,
        };
        match kind {
            WidgetKind::Text => {
                widget.label = String::new();
                widget.text = Some("Text".to_string());
            }
            WidgetKind::Value => {
                widget.value = Some("helper/custom.value".to_string());
            }
            WidgetKind::Clock => {
                widget.label = "Clock".to_string();
            }
            WidgetKind::Gauge => {
                widget.value = Some("helper/custom.value".to_string());
                widget.unit = Some("%".to_string());
                widget.min = Some(0.0);
                widget.max = Some(100.0);
                widget.warn_above = Some(85.0);
            }
            WidgetKind::List => {
                widget.value = Some("helper/custom.items".to_string());
            }
            WidgetKind::Unknown => {}
        }
        widget
    }

    /// Returns the type string written to pages.
    pub fn type_name(&self) -> String {
        match &self.raw_type {
            Some(raw) if self.kind == WidgetKind::Unknown => raw.clone(),
            _ => self.kind.type_name().to_string(),
        }
    }

    /// Checks text and grid limits for this widget.
    pub fn validate(&self, index: usize, grid: GridSize) -> Result<(), PageError> {
        if self.at.w == 0 || self.at.h == 0 {
            return Err(PageError::field(index, "at", "needs a non-zero size"));
        }
        let right = u16::from(self.at.x) + u16::from(self.at.w);
        let bottom = u16::from(self.at.y) + u16::from(self.at.h);
        if right > u16::from(grid.columns) || bottom > u16::from(grid.rows) {
            return Err(PageError::field(index, "at", "is outside the page grid"));
        }
        if self.label.chars().count() > MAX_TEXT_CHARS {
            return Err(PageError::field(index, "label", "is too long"));
        }
        for (name, value) in [
            ("text", self.text.as_deref()),
            ("value", self.value.as_deref()),
            ("unit", self.unit.as_deref()),
            ("timezone", self.timezone.as_deref()),
        ] {
            if value.is_some_and(|text| text.chars().count() > MAX_TEXT_CHARS) {
                return Err(PageError::field(index, name, "is too long"));
            }
        }
        for (name, value) in [
            ("min", self.min),
            ("max", self.max),
            ("warn_above", self.warn_above),
            ("danger_above", self.danger_above),
        ] {
            if value.is_some_and(|number| !number.is_finite()) {
                return Err(PageError::field(index, name, "must be a finite number"));
            }
        }
        Ok(())
    }

    /// Checks a value path looks like `helper/topic.field` or `topic.field`.
    pub fn sanitize_value_path(path: &str) -> String {
        path.trim()
            .chars()
            .filter(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '/' | '.' | '_' | '-'))
            .take(MAX_TEXT_CHARS)
            .collect()
    }
}

/// A custom page definition.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CustomPage {
    /// Page name.
    pub name: String,
    /// Grid dimensions.
    #[serde(default)]
    pub grid: GridSize,
    /// Widgets in back-to-front draw and editor order.
    #[serde(default)]
    pub widgets: Vec<Widget>,
}

impl CustomPage {
    /// Creates an empty page.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            grid: GridSize::default(),
            widgets: Vec::new(),
        }
    }

    /// Validates name, grid and widget bounds.
    pub fn validate(&self) -> Result<(), PageError> {
        let name = self.name.trim();
        let count = name.chars().count();
        if count == 0 {
            return Err(PageError("page name must not be empty".to_string()));
        }
        if count > MAX_NAME_CHARS {
            return Err(PageError(format!(
                "page name must be at most {MAX_NAME_CHARS} characters"
            )));
        }
        if name.chars().any(char::is_control) {
            return Err(PageError(
                "page name must not contain control characters".to_string(),
            ));
        }
        if !(1..=24).contains(&self.grid.columns) || !(1..=24).contains(&self.grid.rows) {
            return Err(PageError(
                "grid columns and rows must be between 1 and 24".to_string(),
            ));
        }
        if self.widgets.len() > MAX_WIDGETS {
            return Err(PageError(format!(
                "a page may have at most {MAX_WIDGETS} widgets"
            )));
        }
        for (index, widget) in self.widgets.iter().enumerate() {
            widget.validate(index, self.grid)?;
        }
        Ok(())
    }

    /// Finds a non-overlapping default rectangle for a new widget.
    pub fn next_free_rect(&self, width: u8, height: u8) -> GridRect {
        let width = width.min(self.grid.columns).max(1);
        let height = height.min(self.grid.rows).max(1);
        for y in 0..=self.grid.rows.saturating_sub(height) {
            for x in 0..=self.grid.columns.saturating_sub(width) {
                let candidate = GridRect::new(x, y, width, height);
                if !self
                    .widgets
                    .iter()
                    .any(|widget| widget.at.intersects(candidate))
                {
                    return candidate;
                }
            }
        }
        GridRect::new(0, 0, width, height)
    }
}

/// All custom pages on the phone, in page order.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CustomPages {
    /// Pages in order.
    #[serde(default)]
    pub pages: Vec<CustomPage>,
}

impl CustomPages {
    /// Creates an empty collection.
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the number of pages.
    pub fn len(&self) -> usize {
        self.pages.len()
    }

    /// Returns true when no custom pages exist.
    pub fn is_empty(&self) -> bool {
        self.pages.is_empty()
    }

    /// Validates all pages and limits.
    pub fn validate(&self) -> Result<(), PageError> {
        if self.pages.len() > MAX_PAGES {
            return Err(PageError(format!(
                "at most {MAX_PAGES} custom pages are supported"
            )));
        }
        for (index, page) in self.pages.iter().enumerate() {
            page.validate()
                .map_err(|error| PageError(format!("page {}: {}", index + 1, error.0)))?;
        }
        Ok(())
    }

    /// Appends a new page and returns its index.
    pub fn add_page(&mut self, name: impl Into<String>) -> Result<usize, PageError> {
        if self.pages.len() >= MAX_PAGES {
            return Err(PageError(format!(
                "at most {MAX_PAGES} custom pages are supported"
            )));
        }
        let page = CustomPage::new(name);
        page.validate()?;
        self.pages.push(page);
        Ok(self.pages.len() - 1)
    }

    /// Removes a page if the index exists.
    pub fn remove_page(&mut self, index: usize) -> Option<CustomPage> {
        if index < self.pages.len() {
            Some(self.pages.remove(index))
        } else {
            None
        }
    }

    /// Moves a page up (`delta < 0`) or down (`delta > 0`) by one place.
    pub fn move_page(&mut self, index: usize, delta: i32) -> bool {
        let target = match delta.signum() {
            -1 => index.checked_sub(1),
            1 => index
                .checked_add(1)
                .filter(|value| *value < self.pages.len()),
            _ => None,
        };
        let Some(target) = target else {
            return false;
        };
        self.pages.swap(index, target);
        true
    }

    /// Adds a widget with editor defaults to a page and returns its index.
    pub fn add_widget(&mut self, page_index: usize, kind: WidgetKind) -> Option<usize> {
        let page = self.pages.get_mut(page_index)?;
        if page.widgets.len() >= MAX_WIDGETS {
            return None;
        }
        let (width, height) = match kind {
            WidgetKind::Text | WidgetKind::Value | WidgetKind::Clock => (4, 2),
            WidgetKind::Gauge | WidgetKind::List => (4, 3),
            WidgetKind::Unknown => (4, 2),
        };
        let at = page.next_free_rect(width, height);
        let mut widget = Widget::new(kind, at);
        if let Some(used) = next_numbered_label(&page.widgets, kind) {
            if kind == WidgetKind::Text {
                widget.text = Some(format!("Text {used}"));
            } else {
                widget.label = format!("{} {used}", widget.label);
            }
        }
        page.widgets.push(widget);
        Some(page.widgets.len() - 1)
    }

    /// Removes a widget from a page.
    pub fn remove_widget(&mut self, page_index: usize, widget_index: usize) -> Option<Widget> {
        let page = self.pages.get_mut(page_index)?;
        if widget_index < page.widgets.len() {
            Some(page.widgets.remove(widget_index))
        } else {
            None
        }
    }

    /// Moves a widget earlier or later in the page order.
    pub fn move_widget(&mut self, page_index: usize, widget_index: usize, delta: i32) -> bool {
        let Some(page) = self.pages.get_mut(page_index) else {
            return false;
        };
        let target = match delta.signum() {
            -1 => widget_index.checked_sub(1),
            1 => widget_index
                .checked_add(1)
                .filter(|value| *value < page.widgets.len()),
            _ => None,
        };
        let Some(target) = target else {
            return false;
        };
        page.widgets.swap(widget_index, target);
        true
    }

    /// Imports a page, replacing the existing page with the same name or appending.
    pub fn import_page(&mut self, page: CustomPage) -> Result<usize, PageError> {
        page.validate()?;
        let name = page.name.trim().to_string();
        let mut page = page;
        page.name = name.clone();
        if let Some(index) = self.pages.iter().position(|item| item.name == name) {
            self.pages[index] = page;
            return Ok(index);
        }
        if self.pages.len() >= MAX_PAGES {
            return Err(PageError(format!(
                "at most {MAX_PAGES} custom pages are supported"
            )));
        }
        self.pages.push(page);
        Ok(self.pages.len() - 1)
    }

    /// Exports one page as TOML text.
    pub fn export_toml(&self, index: usize) -> Option<String> {
        self.pages.get(index).map(export_page_toml)
    }
}

fn next_numbered_label(widgets: &[Widget], kind: WidgetKind) -> Option<usize> {
    let existing = widgets.iter().filter(|widget| widget.kind == kind).count();
    if existing == 0 {
        None
    } else {
        Some(existing + 1)
    }
}

/// Two-widget helper used by editor tests: visible summary for a widget row.
pub fn widget_summary(widget: &Widget) -> String {
    let type_name = widget.type_name();
    let detail = match widget.kind {
        WidgetKind::Text => widget.text.clone().or_else(|| widget.value.clone()),
        WidgetKind::Value | WidgetKind::Gauge | WidgetKind::List => {
            widget.value.clone().or_else(|| widget.text.clone())
        }
        WidgetKind::Clock => widget.timezone.clone(),
        WidgetKind::Unknown => None,
    };
    match detail {
        Some(text) if !text.is_empty() => format!("{type_name} · {text}"),
        _ => type_name,
    }
}

/// Parses either TOML (canonical) or JSON page text.
pub fn parse_page_text(text: &str) -> Result<CustomPage, PageError> {
    let trimmed = text.trim_start();
    if trimmed.starts_with('{') {
        parse_page_json(text)
    } else {
        parse_page_toml(text)
    }
}

/// Parses one page from TOML.
pub fn parse_page_toml(text: &str) -> Result<CustomPage, PageError> {
    let value: toml::Value =
        toml::from_str(text).map_err(|error| PageError(format!("invalid page TOML: {error}")))?;
    let table = value
        .as_table()
        .ok_or_else(|| PageError("page must be a TOML table".to_string()))?;
    let name = table
        .get("name")
        .and_then(toml::Value::as_str)
        .ok_or_else(|| PageError("page is missing name".to_string()))?
        .trim()
        .to_string();
    let grid = match table.get("grid") {
        Some(grid) => parse_grid(grid)?,
        None => GridSize::default(),
    };
    let mut widgets = Vec::new();
    if let Some(raw) = table.get("widget") {
        let array = raw
            .as_array()
            .ok_or_else(|| PageError("widget must be an array of tables".to_string()))?;
        if array.len() > MAX_WIDGETS {
            return Err(PageError(format!(
                "a page may have at most {MAX_WIDGETS} widgets"
            )));
        }
        for (index, item) in array.iter().enumerate() {
            let widget_table = item
                .as_table()
                .ok_or_else(|| PageError::field(index, "type", "must be a table"))?;
            widgets.push(parse_widget(widget_table, index, grid)?);
        }
    }
    let page = CustomPage {
        name,
        grid,
        widgets,
    };
    page.validate()?;
    Ok(page)
}

fn parse_grid(value: &toml::Value) -> Result<GridSize, PageError> {
    let table = value
        .as_table()
        .ok_or_else(|| PageError("grid must be an inline table".to_string()))?;
    let columns = match table.get("columns") {
        Some(value) => read_u8(value)
            .ok_or_else(|| PageError("grid columns must be an integer from 1 to 24".to_string()))?,
        None => DEFAULT_COLUMNS,
    };
    let rows = match table.get("rows") {
        Some(value) => read_u8(value)
            .ok_or_else(|| PageError("grid rows must be an integer from 1 to 24".to_string()))?,
        None => DEFAULT_ROWS,
    };
    GridSize::new(columns, rows)
}

fn parse_widget(table: &toml::Table, index: usize, grid: GridSize) -> Result<Widget, PageError> {
    let raw_type = table
        .get("type")
        .and_then(toml::Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .ok_or_else(|| PageError::field(index, "type", "is missing"))?
        .to_ascii_lowercase();
    let kind = WidgetKind::from_type_name(&raw_type).unwrap_or(WidgetKind::Unknown);
    let at = match table.get("at") {
        Some(value) => parse_at(value, index)?,
        None => GridRect::new(0, 0, grid.columns.min(4), grid.rows.min(3)),
    };
    let label = read_string(table, "label", index)?;
    let text = read_optional_string(table, "text", index)?;
    let value = read_optional_string(table, "value", index)?;
    let unit = read_optional_string(table, "unit", index)?;
    let timezone = read_optional_string(table, "timezone", index)?;
    let min = read_optional_number(table, "min", index)?;
    let max = read_optional_number(table, "max", index)?;
    let warn_above = read_optional_number(table, "warn_above", index)?;
    let danger_above = read_optional_number(table, "danger_above", index)?;
    let mut widget = Widget {
        kind,
        raw_type: (kind == WidgetKind::Unknown).then(|| raw_type.clone()),
        at,
        label,
        text,
        value,
        unit,
        min,
        max,
        warn_above,
        danger_above,
        timezone,
    };
    if kind == WidgetKind::Unknown && widget.label.is_empty() {
        widget.label = raw_type;
    }
    widget.validate(index, grid)?;
    Ok(widget)
}

fn parse_at(value: &toml::Value, index: usize) -> Result<GridRect, PageError> {
    let array = value
        .as_array()
        .ok_or_else(|| PageError::field(index, "at", "must be [x, y, width, height]"))?;
    if array.len() != 4 {
        return Err(PageError::field(
            index,
            "at",
            "must be [x, y, width, height]",
        ));
    }
    let mut numbers = [0u8; 4];
    for (slot, item) in numbers.iter_mut().zip(array) {
        *slot = read_u8(item)
            .ok_or_else(|| PageError::field(index, "at", "values must be non-negative integers"))?;
    }
    Ok(GridRect::new(
        numbers[0], numbers[1], numbers[2], numbers[3],
    ))
}

fn read_u8(value: &toml::Value) -> Option<u8> {
    let integer = value.as_integer()?;
    u8::try_from(integer).ok()
}

fn read_string(table: &toml::Table, field: &str, index: usize) -> Result<String, PageError> {
    match table.get(field) {
        Some(value) => value
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| PageError::field(index, field, "must be a string")),
        None => Ok(String::new()),
    }
}

fn read_optional_string(
    table: &toml::Table,
    field: &str,
    index: usize,
) -> Result<Option<String>, PageError> {
    match table.get(field) {
        Some(value) => value
            .as_str()
            .map(|text| Some(text.to_string()))
            .ok_or_else(|| PageError::field(index, field, "must be a string")),
        None => Ok(None),
    }
}

fn read_optional_number(
    table: &toml::Table,
    field: &str,
    index: usize,
) -> Result<Option<f64>, PageError> {
    match table.get(field) {
        Some(value) => {
            let number = value
                .as_float()
                .or_else(|| value.as_integer().map(|integer| integer as f64))
                .ok_or_else(|| PageError::field(index, field, "must be a number"))?;
            if number.is_finite() {
                Ok(Some(number))
            } else {
                Err(PageError::field(index, field, "must be a finite number"))
            }
        }
        None => Ok(None),
    }
}

/// Parses one page from its JSON representation.
pub fn parse_page_json(text: &str) -> Result<CustomPage, PageError> {
    let page: CustomPage = serde_json::from_str(text)
        .map_err(|error| PageError(format!("invalid page JSON: {error}")))?;
    page.validate()?;
    Ok(page)
}

/// Exports one page in the canonical TOML format.
pub fn export_page_toml(page: &CustomPage) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "name = {}", quote(&page.name));
    let _ = writeln!(
        out,
        "grid = {{ columns = {}, rows = {} }}",
        page.grid.columns, page.grid.rows
    );
    for widget in &page.widgets {
        out.push('\n');
        out.push_str("[[widget]]\n");
        let _ = writeln!(out, "type = {}", quote(&widget.type_name()));
        let _ = writeln!(
            out,
            "at = [{}, {}, {}, {}]",
            widget.at.x, widget.at.y, widget.at.w, widget.at.h
        );
        if !widget.label.is_empty() {
            let _ = writeln!(out, "label = {}", quote(&widget.label));
        }
        if let Some(text) = &widget.text {
            let _ = writeln!(out, "text = {}", quote(text));
        }
        if let Some(value) = &widget.value {
            let _ = writeln!(out, "value = {}", quote(value));
        }
        if let Some(unit) = &widget.unit {
            let _ = writeln!(out, "unit = {}", quote(unit));
        }
        if let Some(timezone) = &widget.timezone {
            let _ = writeln!(out, "timezone = {}", quote(timezone));
        }
        for (name, value) in [
            ("min", widget.min),
            ("max", widget.max),
            ("warn_above", widget.warn_above),
            ("danger_above", widget.danger_above),
        ] {
            if let Some(number) = value {
                let _ = writeln!(out, "{name} = {}", format_number(number));
            }
        }
    }
    out
}

/// Exports one page in indented JSON.
pub fn export_page_json(page: &CustomPage) -> String {
    serde_json::to_string_pretty(page).unwrap_or_default()
}

/// Imports page text (TOML or JSON) into a collection.
pub fn import_page_text(pages: &mut CustomPages, text: &str) -> Result<usize, PageError> {
    let page = parse_page_text(text)?;
    pages.import_page(page)
}

fn format_number(number: f64) -> String {
    if number.fract() == 0.0 && number.abs() < 1e15 {
        format!("{}", number as i64)
    } else {
        let mut text = format!("{number}");
        if text.contains('.') {
            while text.ends_with('0') {
                text.pop();
            }
            if text.ends_with('.') {
                text.pop();
            }
        }
        text
    }
}

fn quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if ch.is_control() => {
                let _ = write!(out, "\\u{:04X}", u32::from(ch));
            }
            ch => out.push(ch),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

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

[[widget]]
type = "text"
at = [4, 0, 4, 2]
text = "Server"
"#;

    #[test]
    fn parses_the_documented_format_and_round_trips() {
        let page = parse_page_toml(RACK).unwrap();
        assert_eq!(page.name, "Rack");
        assert_eq!(
            page.grid,
            GridSize {
                columns: 12,
                rows: 6
            }
        );
        assert_eq!(page.widgets.len(), 2);
        assert_eq!(page.widgets[0].kind, WidgetKind::Gauge);
        assert_eq!(page.widgets[0].at, GridRect::new(0, 0, 4, 3));
        assert_eq!(page.widgets[0].label, "CPU");
        assert_eq!(page.widgets[0].value.as_deref(), Some("legion/system.cpu"));
        assert_eq!(page.widgets[0].warn_above, Some(85.0));

        let exported = export_page_toml(&page);
        let again = parse_page_toml(&exported).unwrap();
        assert_eq!(again, page);
        assert!(exported.contains("grid = { columns = 12, rows = 6 }"));
        assert!(exported.contains("[[widget]]"));
    }

    #[test]
    fn parses_json_export_and_import_text() {
        let page = parse_page_toml(RACK).unwrap();
        let json = export_page_json(&page);
        let parsed = parse_page_text(&json).unwrap();
        assert_eq!(parsed, page);

        let mut pages = CustomPages::new();
        let index = import_page_text(&mut pages, RACK).unwrap();
        assert_eq!(index, 0);
        let replaced = import_page_text(&mut pages, &export_page_toml(&parsed)).unwrap();
        assert_eq!(replaced, 0);
        assert_eq!(pages.len(), 1);
    }

    #[test]
    fn unknown_widget_type_parses_without_failing() {
        let page = parse_page_toml(
            r#"
name = "Future"
[[widget]]
type = "sparkline"
at = [0, 0, 4, 2]
label = "Load"
value = "helper/custom.load"
"#,
        )
        .unwrap();
        assert_eq!(page.widgets[0].kind, WidgetKind::Unknown);
        assert_eq!(page.widgets[0].type_name(), "sparkline");
        assert_eq!(page.widgets[0].label, "Load");
    }

    #[test]
    fn rejects_bad_pages_and_bounds() {
        assert!(parse_page_toml("name = \"\"").is_err());
        assert!(parse_page_toml("name = \"Bad\"\ngrid = { columns = 0, rows = 6 }").is_err());
        assert!(
            parse_page_toml(
                r#"
name = "Off"
[[widget]]
type = "text"
at = [11, 5, 4, 2]
text = "x"
"#
            )
            .is_err()
        );
        assert!(parse_page_toml("name = \"Bad\"\n[[widget]]\nat = [0,0,1,1]").is_err());
    }

    #[test]
    fn editor_adds_moves_edits_and_removes_pages_and_widgets() {
        let mut pages = CustomPages::new();
        let first = pages.add_page("Main").unwrap();
        let second = pages.add_page("Second").unwrap();
        assert_eq!((first, second), (0, 1));
        assert!(pages.move_page(1, -1));
        assert_eq!(pages.pages[0].name, "Second");
        assert!(!pages.move_page(0, -1));

        let widget = pages.add_widget(0, WidgetKind::Gauge).unwrap();
        let widget2 = pages.add_widget(0, WidgetKind::Text).unwrap();
        assert_eq!(widget, 0);
        assert_eq!(widget2, 1);
        assert!(
            !pages.pages[0].widgets[0]
                .at
                .intersects(pages.pages[0].widgets[1].at)
        );
        assert!(pages.move_widget(0, 1, -1));
        assert_eq!(pages.pages[0].widgets[0].kind, WidgetKind::Text);
        assert!(pages.remove_widget(0, 0).is_some());
        assert!(pages.pages[0].widgets.len() == 1);
        assert!(pages.remove_page(1).is_some());
        assert_eq!(pages.len(), 1);
        assert!(pages.export_toml(0).unwrap().contains("name = \"Second\""));
    }

    #[test]
    fn value_path_is_sanitized() {
        assert_eq!(
            Widget::sanitize_value_path(" legion/system.cpu! %> "),
            "legion/system.cpu"
        );
        assert_eq!(
            Widget::sanitize_value_path(&"a".repeat(MAX_TEXT_CHARS + 10)).len(),
            MAX_TEXT_CHARS
        );
    }

    #[test]
    fn widget_kinds_name_parse_and_default() {
        assert_eq!(WidgetKind::Unknown.type_name(), "unknown");
        for kind in WidgetKind::KNOWN {
            assert_eq!(WidgetKind::from_type_name(kind.type_name()), Some(kind));
        }
        assert_eq!(
            WidgetKind::from_type_name("  GAUGE "),
            Some(WidgetKind::Gauge)
        );
        assert_eq!(WidgetKind::from_type_name("sparkline"), None);

        let text = Widget::new(WidgetKind::Text, GridRect::new(0, 0, 1, 1));
        assert_eq!(text.label, "");
        assert_eq!(text.text.as_deref(), Some("Text"));
        let value = Widget::new(WidgetKind::Value, GridRect::new(0, 0, 1, 1));
        assert_eq!(value.label, "Value");
        assert_eq!(value.value.as_deref(), Some("helper/custom.value"));
        let clock = Widget::new(WidgetKind::Clock, GridRect::new(0, 0, 1, 1));
        assert_eq!(clock.label, "Clock");
        let gauge = Widget::new(WidgetKind::Gauge, GridRect::new(0, 0, 1, 1));
        assert_eq!(gauge.unit.as_deref(), Some("%"));
        assert_eq!(
            (gauge.min, gauge.max, gauge.warn_above),
            (Some(0.0), Some(100.0), Some(85.0))
        );
        let list = Widget::new(WidgetKind::List, GridRect::new(0, 0, 1, 1));
        assert_eq!(list.value.as_deref(), Some("helper/custom.items"));
        assert_eq!(list.label, "List");
        let unknown = Widget::new(WidgetKind::Unknown, GridRect::new(0, 0, 1, 1));
        assert_eq!(unknown.label, "Widget");
        assert!(unknown.text.is_none() && unknown.value.is_none());
    }

    #[test]
    fn widget_type_name_prefers_raw_type_only_for_unknown() {
        let mut gauge = Widget::new(WidgetKind::Gauge, GridRect::default());
        gauge.raw_type = Some("sparkline".to_string());
        assert_eq!(gauge.type_name(), "gauge");
        let mut unknown = Widget::new(WidgetKind::Unknown, GridRect::default());
        unknown.raw_type = Some("sparkline".to_string());
        assert_eq!(unknown.type_name(), "sparkline");
    }

    #[test]
    fn grid_sizes_validate_and_rects_intersect() {
        assert_eq!(
            GridSize::new(1, 24).unwrap(),
            GridSize {
                columns: 1,
                rows: 24
            }
        );
        assert!(GridSize::new(0, 6).is_err());
        assert!(GridSize::new(6, 25).is_err());
        let rect = GridRect::new(0, 0, 4, 2);
        assert!(rect.intersects(GridRect::new(3, 1, 2, 2)));
        assert!(rect.intersects(GridRect::new(1, 1, 1, 1)));
        assert!(!rect.intersects(GridRect::new(4, 0, 2, 2)));
        assert!(!rect.intersects(GridRect::new(0, 2, 2, 2)));
        assert!(!rect.intersects(GridRect::new(10, 10, 1, 1)));
    }

    #[test]
    fn widget_validation_rejects_bad_fields() {
        let grid = GridSize::default();
        let mut widget = Widget::new(WidgetKind::Text, GridRect::new(0, 0, 4, 2));
        assert!(widget.validate(0, grid).is_ok());

        widget.at = GridRect::new(0, 0, 0, 2);
        assert_eq!(
            widget.validate(0, grid).unwrap_err(),
            PageError("widget 1: at needs a non-zero size".to_string())
        );
        widget.at = GridRect::new(10, 0, 4, 2);
        assert_eq!(
            widget.validate(0, grid).unwrap_err(),
            PageError("widget 1: at is outside the page grid".to_string())
        );
        widget.at = GridRect::new(0, 0, 4, 2);

        let long = "x".repeat(MAX_TEXT_CHARS + 1);
        widget.label = long.clone();
        assert_eq!(
            widget.validate(2, grid).unwrap_err(),
            PageError("widget 3: label is too long".to_string())
        );
        widget.label.clear();

        widget.text = Some(long.clone());
        assert_eq!(
            widget.validate(0, grid).unwrap_err(),
            PageError("widget 1: text is too long".to_string())
        );
        widget.text = None;
        widget.value = Some(long.clone());
        assert_eq!(
            widget.validate(0, grid).unwrap_err(),
            PageError("widget 1: value is too long".to_string())
        );
        widget.value = None;
        widget.unit = Some(long.clone());
        assert_eq!(
            widget.validate(0, grid).unwrap_err(),
            PageError("widget 1: unit is too long".to_string())
        );
        widget.unit = None;
        widget.timezone = Some(long);
        assert_eq!(
            widget.validate(0, grid).unwrap_err(),
            PageError("widget 1: timezone is too long".to_string())
        );
        widget.timezone = None;

        for field in ["min", "max", "warn_above", "danger_above"] {
            for bad in [f64::NAN, f64::INFINITY] {
                let mut widget = Widget::new(WidgetKind::Gauge, GridRect::new(0, 0, 4, 2));
                match field {
                    "min" => widget.min = Some(bad),
                    "max" => widget.max = Some(bad),
                    "warn_above" => widget.warn_above = Some(bad),
                    _ => widget.danger_above = Some(bad),
                }
                assert_eq!(
                    widget.validate(0, grid).unwrap_err(),
                    PageError(format!("widget 1: {field} must be a finite number"))
                );
            }
        }
    }

    #[test]
    fn page_validation_rejects_names_grids_and_too_many_widgets() {
        assert_eq!(
            CustomPage::new("").validate().unwrap_err(),
            PageError("page name must not be empty".to_string())
        );
        assert_eq!(
            CustomPage::new("   ").validate().unwrap_err(),
            PageError("page name must not be empty".to_string())
        );
        assert_eq!(
            CustomPage::new("x".repeat(MAX_NAME_CHARS + 1))
                .validate()
                .unwrap_err(),
            PageError(format!(
                "page name must be at most {MAX_NAME_CHARS} characters"
            ))
        );
        assert!(
            CustomPage::new("bad\nname")
                .validate()
                .unwrap_err()
                .0
                .contains("control characters")
        );
        assert!(
            CustomPage::new("x".repeat(MAX_NAME_CHARS))
                .validate()
                .is_ok()
        );

        let mut page = CustomPage::new("Grid");
        page.grid = GridSize {
            columns: 0,
            rows: 6,
        };
        assert_eq!(
            page.validate().unwrap_err(),
            PageError("grid columns and rows must be between 1 and 24".to_string())
        );
        page.grid = GridSize {
            columns: 6,
            rows: 25,
        };
        assert!(page.validate().is_err());

        let mut full = CustomPage::new("Full");
        for index in 0..=MAX_WIDGETS {
            full.widgets.push(Widget::new(
                WidgetKind::Text,
                GridRect::new((index % 24) as u8, (index / 24) as u8, 1, 1),
            ));
        }
        assert_eq!(
            full.validate().unwrap_err(),
            PageError(format!("a page may have at most {MAX_WIDGETS} widgets"))
        );
    }

    #[test]
    fn collection_validation_wraps_page_errors_and_limits() {
        assert!(CustomPages::new().validate().is_ok());
        let mut pages = CustomPages::new();
        pages.pages.push(CustomPage::new(""));
        assert_eq!(
            pages.validate().unwrap_err(),
            PageError("page 1: page name must not be empty".to_string())
        );
        let mut many = CustomPages::new();
        for _ in 0..=MAX_PAGES {
            many.pages.push(CustomPage::new("Page"));
        }
        assert_eq!(
            many.validate().unwrap_err(),
            PageError(format!("at most {MAX_PAGES} custom pages are supported"))
        );
    }

    #[test]
    fn next_free_rect_skips_used_cells_and_clamps_to_grid() {
        let mut page = CustomPage::new("Free");
        assert_eq!(page.next_free_rect(4, 2), GridRect::new(0, 0, 4, 2));
        assert_eq!(page.next_free_rect(0, 0), GridRect::new(0, 0, 1, 1));
        page.widgets
            .push(Widget::new(WidgetKind::Text, GridRect::new(0, 0, 4, 2)));
        assert_eq!(page.next_free_rect(4, 2), GridRect::new(4, 0, 4, 2));
        // Wider or taller than the grid is clamped to the grid size.
        assert_eq!(page.next_free_rect(99, 99), GridRect::new(0, 0, 12, 6));
        // A full grid falls back to the top-left corner.
        let mut full = CustomPage::new("Full");
        full.widgets
            .push(Widget::new(WidgetKind::Text, GridRect::new(0, 0, 12, 6)));
        assert_eq!(full.next_free_rect(1, 1), GridRect::new(0, 0, 1, 1));
    }

    #[test]
    fn editor_limits_and_invalid_indices_are_handled() {
        let mut pages = CustomPages::new();
        assert!(pages.remove_page(0).is_none());
        assert!(!pages.move_page(0, 1));
        assert!(!pages.move_page(0, 0));
        assert!(pages.add_widget(0, WidgetKind::Text).is_none());
        assert!(pages.remove_widget(0, 0).is_none());
        assert!(!pages.move_widget(0, 0, 1));
        assert!(pages.export_toml(0).is_none());
        assert!(pages.add_page("").is_err());

        for index in 0..MAX_PAGES {
            assert_eq!(pages.add_page(format!("Page {index}")).unwrap(), index);
        }
        assert_eq!(
            pages.add_page("Overflow").unwrap_err(),
            PageError(format!("at most {MAX_PAGES} custom pages are supported"))
        );
        assert!(!pages.move_page(0, -1));
        assert!(pages.move_page(0, 1));
        assert_eq!(pages.pages[0].name, "Page 1");
        assert!(!pages.move_page(MAX_PAGES - 1, 1));
        assert!(!pages.move_page(0, 0));

        pages.pages[0].widgets.clear();
        for _ in 0..MAX_WIDGETS {
            pages.pages[0]
                .widgets
                .push(Widget::new(WidgetKind::Text, GridRect::new(0, 0, 1, 1)));
        }
        assert!(pages.add_widget(0, WidgetKind::Text).is_none());
    }

    #[test]
    fn widgets_move_and_remove_with_bounds() {
        let mut pages = CustomPages::new();
        pages.add_page("Main").unwrap();
        pages.add_widget(0, WidgetKind::Text).unwrap();
        pages.add_widget(0, WidgetKind::Value).unwrap();
        assert!(!pages.move_widget(0, 0, -1));
        assert!(!pages.move_widget(0, 1, 1));
        assert!(!pages.move_widget(0, 0, 0));
        assert!(!pages.move_widget(9, 0, 1));
        assert!(pages.move_widget(0, 1, -1));
        assert_eq!(pages.pages[0].widgets[0].kind, WidgetKind::Value);
        assert!(pages.remove_widget(0, 5).is_none());
        assert_eq!(pages.remove_widget(0, 0).unwrap().kind, WidgetKind::Value);
        assert!(pages.remove_page(0).is_some());
        assert!(pages.remove_page(0).is_none());
    }

    #[test]
    fn added_widgets_get_numbered_labels() {
        let mut pages = CustomPages::new();
        pages.add_page("Main").unwrap();
        pages.add_widget(0, WidgetKind::Text).unwrap();
        let second = pages.add_widget(0, WidgetKind::Text).unwrap();
        assert_eq!(
            pages.pages[0].widgets[second].text.as_deref(),
            Some("Text 2")
        );
        pages.add_widget(0, WidgetKind::Gauge).unwrap();
        let gauge = pages.add_widget(0, WidgetKind::Gauge).unwrap();
        assert_eq!(pages.pages[0].widgets[gauge].label, "Gauge 2");
        let unknown = pages.add_widget(0, WidgetKind::Unknown).unwrap();
        assert_eq!(pages.pages[0].widgets[unknown].kind, WidgetKind::Unknown);
    }

    #[test]
    fn import_replaces_by_name_and_respects_the_page_limit() {
        let mut pages = CustomPages::new();
        assert_eq!(pages.import_page(CustomPage::new("Same")).unwrap(), 0);
        let mut replacement = CustomPage::new(" Same ");
        replacement.grid = GridSize::new(6, 6).unwrap();
        assert_eq!(pages.import_page(replacement).unwrap(), 0);
        assert_eq!(pages.len(), 1);
        assert_eq!(pages.pages[0].name, "Same");
        assert_eq!(
            pages.pages[0].grid,
            GridSize {
                columns: 6,
                rows: 6
            }
        );
        assert!(pages.import_page(CustomPage::new("")).is_err());

        let mut full = CustomPages::new();
        for index in 0..MAX_PAGES {
            full.pages.push(CustomPage::new(format!("P{index}")));
        }
        assert_eq!(
            full.import_page(CustomPage::new("New")).unwrap_err(),
            PageError(format!("at most {MAX_PAGES} custom pages are supported"))
        );
    }

    #[test]
    fn widget_summaries_show_the_relevant_detail() {
        let mut text = Widget::new(WidgetKind::Text, GridRect::default());
        assert_eq!(widget_summary(&text), "text · Text");
        text.text = None;
        text.value = Some("helper/x".to_string());
        assert_eq!(widget_summary(&text), "text · helper/x");
        text.value = None;
        assert_eq!(widget_summary(&text), "text");

        let mut value = Widget::new(WidgetKind::Value, GridRect::default());
        assert_eq!(widget_summary(&value), "value · helper/custom.value");
        value.value = None;
        value.text = Some("plain".to_string());
        assert_eq!(widget_summary(&value), "value · plain");

        let mut clock = Widget::new(WidgetKind::Clock, GridRect::default());
        assert_eq!(widget_summary(&clock), "clock");
        clock.timezone = Some("Asia/Kathmandu".to_string());
        assert_eq!(widget_summary(&clock), "clock · Asia/Kathmandu");

        let unknown = Widget::new(WidgetKind::Unknown, GridRect::default());
        assert_eq!(widget_summary(&unknown), "unknown");

        // An empty detail is omitted.
        let mut empty = Widget::new(WidgetKind::List, GridRect::default());
        empty.value = Some(String::new());
        assert_eq!(widget_summary(&empty), "list");
    }

    #[test]
    fn page_parsing_reports_malformed_toml_and_json() {
        assert!(parse_page_text("{not json").is_err());
        assert!(parse_page_toml("name = ").is_err());
        assert_eq!(
            parse_page_toml("grid = { columns = 6, rows = 6 }").unwrap_err(),
            PageError("page is missing name".to_string())
        );
        assert!(
            parse_page_toml("name = 5")
                .unwrap_err()
                .0
                .contains("missing name")
        );
        assert_eq!(
            parse_page_toml("name = \"X\"\ngrid = 5").unwrap_err(),
            PageError("grid must be an inline table".to_string())
        );
        assert_eq!(
            parse_page_toml("name = \"X\"\ngrid = { columns = \"wide\" }").unwrap_err(),
            PageError("grid columns must be an integer from 1 to 24".to_string())
        );
        assert_eq!(
            parse_page_toml("name = \"X\"\ngrid = { rows = \"many\" }").unwrap_err(),
            PageError("grid rows must be an integer from 1 to 24".to_string())
        );
        assert_eq!(
            parse_page_toml("name = \"X\"\ngrid = { columns = 0 }").unwrap_err(),
            PageError("grid columns and rows must be between 1 and 24".to_string())
        );
        assert_eq!(
            parse_page_toml("name = \"X\"\nwidget = 5").unwrap_err(),
            PageError("widget must be an array of tables".to_string())
        );
        assert_eq!(
            parse_page_toml("name = \"X\"\nwidget = [5]").unwrap_err(),
            PageError("widget 1: type must be a table".to_string())
        );
    }

    #[test]
    fn widget_parsing_reports_field_errors() {
        let base = "name = \"X\"\n[[widget]]\n";
        assert_eq!(
            parse_page_toml(&format!("{base}at = [0,0,1,1]")).unwrap_err(),
            PageError("widget 1: type is missing".to_string())
        );
        assert_eq!(
            parse_page_toml(&format!("{base}type = \"text\"\nat = 5")).unwrap_err(),
            PageError("widget 1: at must be [x, y, width, height]".to_string())
        );
        assert_eq!(
            parse_page_toml(&format!("{base}type = \"text\"\nat = [0,0,1]")).unwrap_err(),
            PageError("widget 1: at must be [x, y, width, height]".to_string())
        );
        assert_eq!(
            parse_page_toml(&format!("{base}type = \"text\"\nat = [0,0,1.5,1]")).unwrap_err(),
            PageError("widget 1: at values must be non-negative integers".to_string())
        );
        assert_eq!(
            parse_page_toml(&format!("{base}type = \"text\"\nat = [0,0,-1,1]")).unwrap_err(),
            PageError("widget 1: at values must be non-negative integers".to_string())
        );
        assert_eq!(
            parse_page_toml(&format!("{base}type = \"text\"\nat = [0,0,1,300]")).unwrap_err(),
            PageError("widget 1: at values must be non-negative integers".to_string())
        );
        assert_eq!(
            parse_page_toml(&format!("{base}type = \"text\"\nat = [0,0,1,1]\nlabel = 5"))
                .unwrap_err(),
            PageError("widget 1: label must be a string".to_string())
        );
        assert_eq!(
            parse_page_toml(&format!("{base}type = \"text\"\nat = [0,0,1,1]\ntext = 5"))
                .unwrap_err(),
            PageError("widget 1: text must be a string".to_string())
        );
        assert_eq!(
            parse_page_toml(&format!(
                "{base}type = \"text\"\nat = [0,0,1,1]\nmin = \"x\""
            ))
            .unwrap_err(),
            PageError("widget 1: min must be a number".to_string())
        );
        assert_eq!(
            parse_page_toml(&format!("{base}type = \"text\"\nat = [0,0,1,1]\nmax = inf"))
                .unwrap_err(),
            PageError("widget 1: max must be a finite number".to_string())
        );
    }

    #[test]
    fn widgets_without_at_get_a_default_rectangle() {
        let page = parse_page_toml(
            "name = \"X\"\ngrid = { columns = 2, rows = 2 }\n[[widget]]\ntype = \"text\"\ntext = \"hi\"",
        )
        .unwrap();
        assert_eq!(page.widgets[0].at, GridRect::new(0, 0, 2, 2));
    }

    #[test]
    fn unknown_widget_without_label_keeps_its_type() {
        let page =
            parse_page_toml("name = \"X\"\n[[widget]]\ntype = \" Heat Map \"\nat = [0,0,1,1]")
                .unwrap();
        assert_eq!(page.widgets[0].kind, WidgetKind::Unknown);
        assert_eq!(page.widgets[0].raw_type.as_deref(), Some("heat map"));
        assert_eq!(page.widgets[0].label, "heat map");
        assert_eq!(page.widgets[0].type_name(), "heat map");
    }

    #[test]
    fn too_many_widgets_are_refused_before_parsing() {
        let widget = "{ type = \"text\", at = [0, 0, 1, 1] }";
        let array = vec![widget; MAX_WIDGETS + 1].join(", ");
        let text = format!("name = \"X\"\nwidget = [{array}]");
        assert_eq!(
            parse_page_toml(&text).unwrap_err(),
            PageError(format!("a page may have at most {MAX_WIDGETS} widgets"))
        );
    }

    #[test]
    fn json_pages_parse_with_defaults_and_report_errors() {
        let page = parse_page_text("  \n {\"name\": \"Json\"}").unwrap();
        assert_eq!(page.name, "Json");
        assert_eq!(page.grid, GridSize::default());
        assert!(page.widgets.is_empty());
        assert!(parse_page_text("{\"name\": \"\"}").is_err());
        assert!(parse_page_text("{\"name\": \"Bad\", \"grid\": {\"columns\": 0}}").is_err());
        assert!(parse_page_text("not json").is_err());
    }

    #[test]
    fn export_writes_timezone_numbers_and_escapes() {
        let mut page = CustomPage::new("A \"B\" \\ C");
        let mut widget = Widget::new(WidgetKind::Clock, GridRect::new(0, 0, 2, 2));
        widget.timezone = Some("Asia/Kathmandu".to_string());
        widget.min = Some(1.5);
        widget.max = Some(85.0);
        widget.text = Some("line\n\"quoted\"\t\\ \r\u{7}".to_string());
        page.widgets.push(widget);
        let text = export_page_toml(&page);
        assert!(text.contains("name = \"A \\\"B\\\" \\\\ C\""), "{text}");
        assert!(text.contains("timezone = \"Asia/Kathmandu\""));
        assert!(text.contains("min = 1.5"));
        assert!(text.contains("max = 85"));
        assert!(
            text.contains("text = \"line\\n\\\"quoted\\\"\\t\\\\ \\r\\u0007\""),
            "{text}"
        );
        // Text escapes survive a round trip.
        let again = parse_page_toml(&text).unwrap();
        assert_eq!(again, page);
    }
}
