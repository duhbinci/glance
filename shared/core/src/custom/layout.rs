//! Native widget layout for custom pages in portrait and landscape.
//!
//! The core turns a page definition plus feed values into positioned shapes and
//! text lines. Text never drops below the 3.0 cqh floor and every widget stays
//! inside the safe area plus gutter.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::Timestamp;
use crate::clock::{ClockModel, ClockOptions};

use super::page::{CustomPage, Widget, WidgetKind};

/// Canonical text floor in cqh (percent of usable height).
pub const TEXT_FLOOR_CQH: f32 = 3.0;
/// Horizontal gutter in cqw (percent of window width).
pub const SAFE_GUTTER_CQW: f32 = 4.5;
/// Placeholder shown for missing values.
pub const MISSING_PLACEHOLDER: &str = "\u{2013}";

/// Screen orientation for layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Orientation {
    /// Wider than tall.
    Landscape,
    /// Taller than wide.
    Portrait,
}

impl Orientation {
    /// Chooses the orientation from logical window size.
    pub fn from_size(width: f32, height: f32) -> Self {
        if height > width {
            Self::Portrait
        } else {
            Self::Landscape
        }
    }

    /// Lowercase key used by the UI.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Landscape => "landscape",
            Self::Portrait => "portrait",
        }
    }
}

/// Logical-pixel screen insets from notches and system bars.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Insets {
    /// Left inset.
    pub left: f32,
    /// Right inset.
    pub right: f32,
    /// Top inset.
    pub top: f32,
    /// Bottom inset.
    pub bottom: f32,
}

/// Logical-pixel rectangle from the top-left of the window.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    /// Left edge.
    pub x: f32,
    /// Top edge.
    pub y: f32,
    /// Width.
    pub w: f32,
    /// Height.
    pub h: f32,
}

impl Rect {
    /// Creates a rectangle.
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    /// Right edge.
    pub fn right(self) -> f32 {
        self.x + self.w
    }

    /// Bottom edge.
    pub fn bottom(self) -> f32 {
        self.y + self.h
    }
}

/// Freshness of one feed value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FeedStatus {
    /// Recent value.
    Fresh,
    /// Last known value, older than its lifetime.
    Stale,
    /// No usable value.
    Missing,
}

/// One feed value as delivered by a helper or local source.
#[derive(Clone, Debug, PartialEq)]
pub struct FeedValue {
    /// JSON value.
    pub value: Value,
    /// Freshness state.
    pub status: FeedStatus,
}

impl FeedValue {
    /// A recent value.
    pub fn fresh(value: Value) -> Self {
        Self {
            value,
            status: FeedStatus::Fresh,
        }
    }

    /// A stale last-known value.
    pub fn stale(value: Value) -> Self {
        Self {
            value,
            status: FeedStatus::Stale,
        }
    }

    /// A missing value placeholder.
    pub fn missing() -> Self {
        Self {
            value: Value::Null,
            status: FeedStatus::Missing,
        }
    }
}

/// Everything needed to render one custom page.
#[derive(Clone, Debug, PartialEq)]
pub struct CustomContext {
    /// Logical window width.
    pub width: f32,
    /// Logical window height.
    pub height: f32,
    /// Safe-area insets.
    pub insets: Insets,
    /// Current instant used by clock widgets.
    pub instant: Timestamp,
    /// Show a 12-hour clock.
    pub twelve_hour: bool,
    /// Default IANA zone for clock widgets without their own zone.
    pub timezone: String,
    /// Feed values keyed by `helper/topic` (or `topic` for local).
    pub values: BTreeMap<String, FeedValue>,
}

impl CustomContext {
    /// Creates a context with default clock options.
    pub fn new(
        width: f32,
        height: f32,
        instant: Timestamp,
        values: BTreeMap<String, FeedValue>,
    ) -> Self {
        Self {
            width,
            height,
            insets: Insets::default(),
            instant,
            twelve_hour: false,
            timezone: "UTC".to_string(),
            values,
        }
    }
}

/// Text/colour tone for a native widget element.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CustomTone {
    /// Primary ink.
    Ink,
    /// Secondary soft ink.
    Soft,
    /// Translucent tile surface.
    Tile,
    /// Progress track.
    Track,
    /// Error or danger accent.
    Red,
    /// Healthy/ok accent.
    Ok,
    /// Warning accent.
    Warn,
    /// Text on a filled accent.
    OnInk,
}

/// Native shape kinds drawn by the platform UI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CustomShapeKind {
    /// Rounded widget card.
    Card,
    /// Progress bar track.
    Track,
    /// Progress bar fill.
    Fill,
    /// Small status dot.
    Dot,
    /// Thin divider.
    Divider,
}

/// One positioned native shape.
#[derive(Clone, Debug, PartialEq)]
pub struct CustomShape {
    /// Shape kind.
    pub kind: CustomShapeKind,
    /// Logical-pixel rectangle; fill uses `progress` of the width.
    pub rect: Rect,
    /// Colour tone.
    pub tone: CustomTone,
    /// Corner radius.
    pub radius: f32,
    /// Fill proportion from 0 to 1.
    pub progress: f32,
}

/// Text horizontal alignment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextAlign {
    /// Left aligned.
    Left,
    /// Centered.
    Center,
    /// Right aligned.
    Right,
}

/// One positioned native text line.
#[derive(Clone, Debug, PartialEq)]
pub struct CustomText {
    /// Logical-pixel rectangle.
    pub rect: Rect,
    /// Text content.
    pub text: String,
    /// Font size in logical pixels.
    pub font_size: f32,
    /// Font weight.
    pub weight: u16,
    /// Colour tone.
    pub tone: CustomTone,
    /// Horizontal alignment.
    pub align: TextAlign,
    /// Use monospace face.
    pub mono: bool,
}

/// Severity of a value widget.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    /// Normal value.
    Normal,
    /// Above warning threshold.
    Warn,
    /// Above danger threshold.
    Danger,
    /// Missing value or unknown widget.
    Missing,
}

/// One rendered list row.
#[derive(Clone, Debug, PartialEq)]
pub struct ListItem {
    /// Main line.
    pub text: String,
    /// Extra detail appended to the row.
    pub detail: String,
    /// Dot/row tone.
    pub tone: CustomTone,
}

/// Rendered metadata and content for one widget.
#[derive(Clone, Debug, PartialEq)]
pub struct WidgetModel {
    /// Widget index in the page.
    pub index: usize,
    /// Widget kind.
    pub kind: WidgetKind,
    /// Original type string.
    pub type_name: String,
    /// Logical-pixel rectangle.
    pub rect: Rect,
    /// Heading text.
    pub label: String,
    /// Primary formatted value or text.
    pub value_text: String,
    /// Secondary text such as stale age or date.
    pub detail_text: String,
    /// Gauge fill 0..=1.
    pub normalized: f32,
    /// Severity.
    pub severity: Severity,
    /// True when the value could not be resolved.
    pub missing: bool,
    /// True when the value is stale.
    pub stale: bool,
    /// True when the cell shows a placeholder.
    pub placeholder: bool,
    /// List rows, if any.
    pub items: Vec<ListItem>,
    /// Label font size in logical pixels.
    pub label_font: f32,
    /// Primary value font size in logical pixels.
    pub value_font: f32,
    /// Body/detail font size in logical pixels.
    pub text_font: f32,
}

/// Complete laid-out page handed to Slint or SwiftUI.
#[derive(Clone, Debug, PartialEq)]
pub struct CustomPageModel {
    /// Page name.
    pub name: String,
    /// Chosen orientation.
    pub orientation: Orientation,
    /// Safe content rectangle (safe area plus gutter).
    pub safe: Rect,
    /// Header strip inside the safe area.
    pub header: Rect,
    /// Widget grid rectangle.
    pub grid: Rect,
    /// Grid columns.
    pub columns: u8,
    /// Grid rows.
    pub rows: u8,
    /// Minimum text size in logical pixels.
    pub text_floor: f32,
    /// Widget models in page order.
    pub widgets: Vec<WidgetModel>,
    /// Native shapes in draw order.
    pub shapes: Vec<CustomShape>,
    /// Native text lines in draw order.
    pub texts: Vec<CustomText>,
}

/// Returns the system IANA time zone name, or `UTC` when unavailable.
pub fn system_timezone() -> String {
    jiff::tz::TimeZone::system()
        .iana_name()
        .map(str::to_string)
        .unwrap_or_else(|| "UTC".to_string())
}

/// Computes the safe content rectangle from window size and insets.
pub fn safe_content_rect(width: f32, height: f32, insets: Insets) -> Rect {
    let width = if width.is_finite() {
        width.max(1.0)
    } else {
        1.0
    };
    let height = if height.is_finite() {
        height.max(1.0)
    } else {
        1.0
    };
    let left_inset = sanitize_inset(insets.left, width);
    let right_inset = sanitize_inset(insets.right, width);
    let top_inset = sanitize_inset(insets.top, height);
    let bottom_inset = sanitize_inset(insets.bottom, height);
    let gutter_x = (width * SAFE_GUTTER_CQW / 100.0).clamp(12.0, 36.0);
    let gutter_y = (height * 0.03).clamp(8.0, 28.0);
    let x = left_inset + gutter_x;
    let y = top_inset + gutter_y;
    let w = (width - right_inset - gutter_x - x).max(0.0);
    let h = (height - bottom_inset - gutter_y - y).max(0.0);
    Rect::new(x, y, w, h)
}

fn sanitize_inset(value: f32, limit: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0.0, limit)
    } else {
        0.0
    }
}

/// Resolves a value path such as `helper/system.cpu` or `custom.items` against
/// feed values keyed by `helper/topic` or `topic`.
pub fn resolve_value<'a>(
    path: &str,
    values: &'a BTreeMap<String, FeedValue>,
) -> Option<(&'a Value, FeedStatus)> {
    let path = path.trim();
    if path.is_empty() {
        return None;
    }
    if let Some(feed) = values.get(path) {
        return usable_feed(feed, None);
    }
    let (helper, rest) = match path.split_once('/') {
        Some((helper, rest)) => (Some(helper), rest),
        None => (None, path),
    };
    let (topic, fields) = match rest.split_once('.') {
        Some((topic, fields)) => (topic, Some(fields)),
        None => (rest, None),
    };
    let found = if let Some(helper) = helper {
        let key = format!("{helper}/{topic}");
        values.get(&key)
    } else {
        values.get(topic).or_else(|| {
            let key = format!("/{topic}");
            values.get(&key)
        })
    };
    let feed = found?;
    if feed.status == FeedStatus::Missing || feed.value.is_null() {
        return None;
    }
    match fields {
        Some(fields) => select_fields(&feed.value, fields)
            .map(|value| (value, feed.status))
            .filter(|(value, _)| !value.is_null()),
        None if feed.value.is_null() => None,
        None => Some((&feed.value, feed.status)),
    }
}

fn usable_feed<'a>(feed: &'a FeedValue, fields: Option<&str>) -> Option<(&'a Value, FeedStatus)> {
    if feed.status == FeedStatus::Missing || feed.value.is_null() {
        return None;
    }
    match fields {
        Some(fields) => select_fields(&feed.value, fields)
            .filter(|value| !value.is_null())
            .map(|value| (value, feed.status)),
        None => Some((&feed.value, feed.status)),
    }
}

fn select_fields<'a>(value: &'a Value, fields: &str) -> Option<&'a Value> {
    let mut current = value;
    for field in fields.split('.').filter(|part| !part.is_empty()) {
        current = match current {
            Value::Object(map) => map.get(field)?,
            Value::Array(array) => {
                let index = field.parse::<usize>().ok()?;
                array.get(index)?
            }
            _ => return None,
        };
    }
    Some(current)
}

fn format_json_number(number: &serde_json::Number) -> String {
    if let Some(integer) = number.as_i64() {
        return integer.to_string();
    }
    if let Some(unsigned) = number.as_u64() {
        return unsigned.to_string();
    }
    match number.as_f64() {
        Some(value) if value.is_finite() => format_float(value),
        _ => number.to_string(),
    }
}

fn format_float(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < 1e15 {
        format!("{}", value as i64)
    } else {
        let rounded = (value * 100.0).round() / 100.0;
        let mut text = format!("{rounded}");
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

fn scalar_text(value: &Value, unit: Option<&str>) -> Option<String> {
    let suffix = unit.unwrap_or("").trim();
    let base = match value {
        Value::Number(number) => format_json_number(number),
        Value::String(text) => text.clone(),
        Value::Bool(flag) => {
            if *flag {
                "On".to_string()
            } else {
                "Off".to_string()
            }
        }
        _ => return None,
    };
    if suffix.is_empty() || base.ends_with(suffix) {
        Some(base)
    } else {
        Some(format!("{base}{suffix}"))
    }
}

fn scalar_number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64().filter(|number| number.is_finite()),
        Value::String(text) => text
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|number| number.is_finite()),
        _ => None,
    }
}

fn list_items(value: &Value) -> Vec<ListItem> {
    match value {
        Value::Array(array) => array.iter().map(list_item_from_value).collect(),
        Value::Object(map) => map
            .iter()
            .map(|(key, value)| {
                let detail = match value {
                    Value::Object(_) | Value::Array(_) => {
                        serde_json::to_string(value).unwrap_or_default()
                    }
                    _ => scalar_text(value, None).unwrap_or_default(),
                };
                let tone = status_tone(value);
                ListItem {
                    text: truncate(key, 80),
                    detail: truncate(&detail, 120),
                    tone,
                }
            })
            .collect(),
        _ => vec![ListItem {
            text: truncate(&scalar_text(value, None).unwrap_or_default(), 120),
            detail: String::new(),
            tone: CustomTone::Ok,
        }],
    }
}

fn list_item_from_value(value: &Value) -> ListItem {
    match value {
        Value::Object(map) => {
            let title = ["title", "name", "label", "key"]
                .iter()
                .find_map(|key| map.get(*key).and_then(Value::as_str))
                .map_or_else(
                    || {
                        map.iter()
                            .find_map(|(key, value)| match value {
                                Value::Object(_) | Value::Array(_) => None,
                                _ => Some(key.clone()),
                            })
                            .unwrap_or_default()
                    },
                    str::to_string,
                );
            let detail = ["detail", "value", "subtitle", "text", "state", "status"]
                .iter()
                .find_map(|key| map.get(*key).and_then(scalar_text_no_unit))
                .unwrap_or_default();
            let tone = map
                .get("status")
                .or_else(|| map.get("state"))
                .and_then(Value::as_str)
                .map_or(CustomTone::Ok, status_tone_str);
            ListItem {
                text: truncate(&title, 80),
                detail: truncate(&detail, 120),
                tone,
            }
        }
        other => ListItem {
            text: truncate(&scalar_text(other, None).unwrap_or_default(), 120),
            detail: String::new(),
            tone: CustomTone::Ok,
        },
    }
}

fn scalar_text_no_unit(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(format_json_number(number)),
        Value::Bool(flag) => Some(if *flag { "On" } else { "Off" }.to_string()),
        _ => None,
    }
}

fn status_tone(value: &Value) -> CustomTone {
    match value {
        Value::Object(map) => map
            .get("status")
            .or_else(|| map.get("state"))
            .and_then(Value::as_str)
            .map_or(CustomTone::Ok, status_tone_str),
        _ => CustomTone::Ok,
    }
}

fn status_tone_str(status: &str) -> CustomTone {
    match status.trim().to_ascii_lowercase().as_str() {
        "ok" | "up" | "done" | "pass" | "running" => CustomTone::Ok,
        "warn" | "warning" | "starting" => CustomTone::Warn,
        "error" | "fail" | "failed" | "down" | "waiting" | "offline" => CustomTone::Red,
        _ => CustomTone::Ink,
    }
}

fn truncate(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        text.to_string()
    } else {
        let mut out: String = text.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('\u{2026}');
        out
    }
}

/// Lays out a custom page for the given window, safe area and values.
pub fn layout_page(page: &CustomPage, context: &CustomContext) -> CustomPageModel {
    let width = if context.width.is_finite() {
        context.width.max(1.0)
    } else {
        1.0
    };
    let height = if context.height.is_finite() {
        context.height.max(1.0)
    } else {
        1.0
    };
    let orientation = Orientation::from_size(width, height);
    let safe = safe_content_rect(width, height, context.insets);
    let usable_height =
        (height - context.insets.top.max(0.0) - context.insets.bottom.max(0.0)).max(1.0);
    let text_floor = (usable_height * TEXT_FLOOR_CQH / 100.0).max(1.0);
    let label_font = (usable_height * 0.032).max(text_floor);
    let body_font = (usable_height * 0.042).max(text_floor);
    let detail_font = (usable_height * 0.036).max(text_floor);

    let header_row = if orientation == Orientation::Portrait {
        (usable_height * 0.10).clamp(44.0, 72.0)
    } else {
        (usable_height * 0.14).clamp(40.0, 56.0)
    };
    let grid_gap = (safe.h * 0.015).clamp(4.0, 10.0);
    // Portrait stacks the title above a button row, so reserve both rows.
    let header_height = if orientation == Orientation::Portrait {
        let button_height = (height * 0.13).clamp(42.0, 54.0);
        header_row + grid_gap + button_height
    } else {
        header_row
    }
    .min(safe.h * 0.4);
    let header = Rect::new(safe.x, safe.y, safe.w, header_height);
    let grid = Rect::new(
        safe.x,
        safe.y + header_height + grid_gap,
        safe.w,
        (safe.h - header_height - grid_gap).max(0.0),
    );

    let columns = page.grid.columns.max(1);
    let rows = page.grid.rows.max(1);
    let cell_gap = (grid.w.min(grid.h) * 0.02).clamp(4.0, 10.0);
    let cell_w =
        ((grid.w - cell_gap * f32::from(columns.saturating_sub(1))) / f32::from(columns)).max(0.0);
    let cell_h =
        ((grid.h - cell_gap * f32::from(rows.saturating_sub(1))) / f32::from(rows)).max(0.0);

    let mut shapes = Vec::new();
    let mut texts = Vec::new();
    let mut widgets = Vec::with_capacity(page.widgets.len());

    for (index, widget) in page.widgets.iter().enumerate() {
        let rect = Rect::new(
            grid.x + f32::from(widget.at.x) * (cell_w + cell_gap),
            grid.y + f32::from(widget.at.y) * (cell_h + cell_gap),
            (f32::from(widget.at.w) * cell_w + f32::from(widget.at.w.saturating_sub(1)) * cell_gap)
                .min(grid.w),
            (f32::from(widget.at.h) * cell_h + f32::from(widget.at.h.saturating_sub(1)) * cell_gap)
                .min(grid.h),
        );
        let radius = (rect.w.min(rect.h) * 0.12).clamp(6.0, 14.0);
        shapes.push(CustomShape {
            kind: CustomShapeKind::Card,
            rect,
            tone: CustomTone::Tile,
            radius,
            progress: 1.0,
        });
        let metrics = FontScale {
            floor: text_floor,
            label: label_font,
            body: body_font,
            detail: detail_font,
            usable_height,
        };
        let model = layout_widget(
            index,
            widget,
            rect,
            context,
            metrics,
            &mut shapes,
            &mut texts,
        );
        widgets.push(model);
    }

    CustomPageModel {
        name: page.name.clone(),
        orientation,
        safe,
        header,
        grid,
        columns,
        rows,
        text_floor,
        widgets,
        shapes,
        texts,
    }
}

#[derive(Clone, Copy)]
struct FontScale {
    floor: f32,
    label: f32,
    body: f32,
    detail: f32,
    usable_height: f32,
}

impl FontScale {
    fn line_height(self, font: f32) -> f32 {
        font.max(self.floor) * 1.22
    }

    fn clamp_primary(self, font: f32, max_cqh: f32) -> f32 {
        font.max(self.floor)
            .min((self.usable_height * max_cqh).max(self.floor))
    }
}

struct InnerRect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    bottom: f32,
}

impl InnerRect {
    fn new(rect: Rect) -> Self {
        let padding = (rect.w.min(rect.h) * 0.10).clamp(4.0, 12.0);
        let x = rect.x + padding;
        let y = rect.y + padding;
        let w = (rect.w - padding * 2.0).max(0.0);
        let h = (rect.h - padding * 2.0).max(0.0);
        Self {
            x,
            y,
            w,
            h,
            bottom: y + h,
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn add_text(
    texts: &mut Vec<CustomText>,
    rect: Rect,
    text: impl Into<String>,
    font_size: f32,
    weight: u16,
    tone: CustomTone,
    align: TextAlign,
    mono: bool,
) {
    if rect.w <= 0.0 || rect.h <= 6.0 {
        return;
    }
    texts.push(CustomText {
        rect,
        text: text.into(),
        font_size: font_size.max(1.0),
        weight,
        tone,
        align,
        mono,
    });
}

fn add_label(
    texts: &mut Vec<CustomText>,
    inner: &InnerRect,
    label: &str,
    metrics: FontScale,
) -> f32 {
    let label = label.trim();
    if label.is_empty() {
        return 0.0;
    }
    let height = metrics.line_height(metrics.label);
    add_text(
        texts,
        Rect::new(inner.x, inner.y, inner.w, height.min(inner.h)),
        label,
        metrics.label,
        700,
        CustomTone::Soft,
        TextAlign::Left,
        true,
    );
    height + (metrics.label * 0.2).min(4.0)
}

fn layout_widget(
    index: usize,
    widget: &Widget,
    rect: Rect,
    context: &CustomContext,
    metrics: FontScale,
    shapes: &mut Vec<CustomShape>,
    texts: &mut Vec<CustomText>,
) -> WidgetModel {
    let inner = InnerRect::new(rect);
    let mut model = WidgetModel {
        index,
        kind: widget.kind,
        type_name: widget.type_name(),
        rect,
        label: widget.label.trim().to_string(),
        value_text: String::new(),
        detail_text: String::new(),
        normalized: 0.0,
        severity: Severity::Normal,
        missing: false,
        stale: false,
        placeholder: false,
        items: Vec::new(),
        label_font: metrics.label,
        value_font: metrics.body,
        text_font: metrics.body,
    };
    match widget.kind {
        WidgetKind::Text => layout_text(widget, &inner, metrics, texts, &mut model),
        WidgetKind::Value => layout_value(widget, context, &inner, metrics, texts, &mut model),
        WidgetKind::Clock => layout_clock(widget, context, &inner, metrics, texts, &mut model),
        WidgetKind::Gauge => {
            layout_gauge(widget, context, &inner, metrics, shapes, texts, &mut model)
        }
        WidgetKind::List => {
            layout_list(widget, context, &inner, metrics, shapes, texts, &mut model)
        }
        WidgetKind::Unknown => layout_unknown(&inner, metrics, texts, &mut model),
    }
    model
}

fn layout_text(
    widget: &Widget,
    inner: &InnerRect,
    metrics: FontScale,
    texts: &mut Vec<CustomText>,
    model: &mut WidgetModel,
) {
    let top = inner.y + add_label(texts, inner, &widget.label, metrics);
    let raw = widget.text.as_deref().unwrap_or("").trim();
    let placeholder = raw.is_empty();
    let text = if placeholder {
        MISSING_PLACEHOLDER.to_string()
    } else {
        raw.to_string()
    };
    model.value_text = text.clone();
    model.placeholder = placeholder;
    model.missing = placeholder;
    model.severity = if placeholder {
        Severity::Missing
    } else {
        Severity::Normal
    };
    let available = (inner.bottom - top).max(metrics.floor);
    let font = metrics
        .clamp_primary(available * 0.54, 0.122)
        .max(metrics.body.min(available));
    model.value_font = font.max(metrics.floor);
    let rect = Rect::new(inner.x, top, inner.w, available);
    add_text(
        texts,
        rect,
        text,
        model.value_font,
        500,
        if placeholder {
            CustomTone::Soft
        } else {
            CustomTone::Ink
        },
        TextAlign::Left,
        false,
    );
}

fn layout_value(
    widget: &Widget,
    context: &CustomContext,
    inner: &InnerRect,
    metrics: FontScale,
    texts: &mut Vec<CustomText>,
    model: &mut WidgetModel,
) {
    let top = inner.y + add_label(texts, inner, &widget.label, metrics);
    let path = widget.value.as_deref().unwrap_or("");
    let resolved = resolve_value(path, &context.values);
    let mut stale = false;
    let text = match resolved {
        Some((value, status)) => {
            stale = status == FeedStatus::Stale;
            scalar_text(value, widget.unit.as_deref())
        }
        None => None,
    };
    let missing = text.is_none();
    model.stale = stale;
    model.missing = missing;
    model.placeholder = missing;
    model.severity = if missing {
        Severity::Missing
    } else {
        Severity::Normal
    };
    let primary = text.unwrap_or_else(|| MISSING_PLACEHOLDER.to_string());
    model.value_text = primary.clone();
    model.detail_text = if stale {
        "old".to_string()
    } else {
        String::new()
    };

    let detail_height = if stale {
        metrics.line_height(metrics.detail)
    } else {
        0.0
    };
    let available = (inner.bottom - top - detail_height).max(metrics.floor);
    let value_font = metrics.clamp_primary(available * 0.74, 0.122);
    model.value_font = value_font.max(metrics.floor);

    let value_height = metrics
        .line_height(model.value_font)
        .min(available.max(metrics.floor));
    add_text(
        texts,
        Rect::new(inner.x, top, inner.w, value_height),
        primary,
        model.value_font,
        600,
        if missing || stale {
            CustomTone::Soft
        } else {
            CustomTone::Ink
        },
        TextAlign::Left,
        false,
    );
    if stale {
        add_text(
            texts,
            Rect::new(
                inner.x,
                inner.bottom - detail_height,
                inner.w,
                detail_height,
            ),
            "old",
            metrics.detail,
            600,
            CustomTone::Warn,
            TextAlign::Right,
            true,
        );
    }
}

fn layout_clock(
    widget: &Widget,
    context: &CustomContext,
    inner: &InnerRect,
    metrics: FontScale,
    texts: &mut Vec<CustomText>,
    model: &mut WidgetModel,
) {
    let top = inner.y + add_label(texts, inner, &widget.label, metrics);
    let zone = widget
        .timezone
        .as_deref()
        .map(str::trim)
        .filter(|zone| !zone.is_empty())
        .unwrap_or(context.timezone.trim());
    let zone = if zone.is_empty() { "UTC" } else { zone };
    let clock = ClockModel::from_instant(
        context.instant,
        zone,
        ClockOptions {
            twelve_hour: context.twelve_hour,
            nepali_digits: false,
        },
    );
    let Ok(clock) = clock else {
        let available = (inner.bottom - top).max(metrics.floor);
        let font = metrics.clamp_primary(available * 0.5, 0.195);
        model.value_text = MISSING_PLACEHOLDER.to_string();
        model.missing = true;
        model.placeholder = true;
        model.severity = Severity::Missing;
        model.value_font = font;
        add_text(
            texts,
            Rect::new(inner.x, top, inner.w, available),
            MISSING_PLACEHOLDER,
            font,
            600,
            CustomTone::Soft,
            TextAlign::Left,
            false,
        );
        return;
    };
    let primary = if clock.am_pm.is_empty() {
        clock.time.clone()
    } else {
        format!("{} {}", clock.time, clock.am_pm.to_uppercase())
    };
    model.value_text = primary.clone();
    model.detail_text = clock.date.clone();
    let available = (inner.bottom - top).max(metrics.floor);
    let time_font = metrics.clamp_primary(available * 0.56, 0.195);
    let time_height = metrics.line_height(time_font);
    let detail_height = metrics.line_height(metrics.detail);
    let show_date = available >= time_height + detail_height;
    model.value_font = time_font;
    add_text(
        texts,
        Rect::new(
            inner.x,
            top,
            inner.w,
            if show_date {
                (available - detail_height).max(metrics.floor)
            } else {
                available
            },
        ),
        primary,
        time_font,
        600,
        CustomTone::Ink,
        TextAlign::Left,
        false,
    );
    if show_date {
        add_text(
            texts,
            Rect::new(
                inner.x,
                inner.bottom - detail_height,
                inner.w,
                detail_height,
            ),
            clock.date,
            metrics.detail,
            500,
            CustomTone::Soft,
            TextAlign::Left,
            false,
        );
    } else {
        model.detail_text.clear();
    }
}

fn layout_gauge(
    widget: &Widget,
    context: &CustomContext,
    inner: &InnerRect,
    metrics: FontScale,
    shapes: &mut Vec<CustomShape>,
    texts: &mut Vec<CustomText>,
    model: &mut WidgetModel,
) {
    let path = widget.value.as_deref().unwrap_or("");
    let resolved = resolve_value(path, &context.values);
    let mut stale = false;
    let number = match resolved {
        Some((value, status)) => {
            stale = status == FeedStatus::Stale;
            scalar_number(value)
        }
        None => None,
    };
    let min = widget.min.unwrap_or(0.0);
    let max = widget.max.unwrap_or(100.0);
    let span = if max.is_finite() && min.is_finite() && max > min {
        max - min
    } else {
        100.0
    };
    let missing = number.is_none();
    let normalized = number.map_or(0.0, |value| ((value - min) / span).clamp(0.0, 1.0)) as f32;
    let severity = if missing {
        Severity::Missing
    } else if widget
        .danger_above
        .is_some_and(|threshold| number.is_some_and(|value| value > threshold))
    {
        Severity::Danger
    } else if widget
        .warn_above
        .is_some_and(|threshold| number.is_some_and(|value| value > threshold))
    {
        Severity::Warn
    } else {
        Severity::Normal
    };
    let primary = number.map_or_else(
        || MISSING_PLACEHOLDER.to_string(),
        |value| {
            let base = if (value - value.round()).abs() < 0.005 {
                format!("{}", value.round() as i64)
            } else {
                format_float(value)
            };
            match widget
                .unit
                .as_deref()
                .map(str::trim)
                .filter(|u| !u.is_empty())
            {
                Some(unit) => format!("{base}{unit}"),
                None => base,
            }
        },
    );
    model.normalized = normalized;
    model.value_text = primary.clone();
    model.missing = missing;
    model.stale = stale;
    model.placeholder = missing;
    model.severity = severity;
    model.detail_text = if stale {
        "old".to_string()
    } else {
        String::new()
    };

    let label_font = metrics.label;
    let value_font = metrics
        .clamp_primary((inner.h * 0.38).max(metrics.floor), 0.122)
        .max(metrics.floor);
    model.label_font = label_font;
    model.value_font = value_font;
    let top_height = metrics.line_height(value_font).min(inner.h);
    let bar_height = (inner.h * 0.16).clamp(6.0, 14.0);
    let bar_y = (inner.bottom - bar_height).max(inner.y);
    let label_text = widget.label.trim();
    if !label_text.is_empty() {
        add_text(
            texts,
            Rect::new(inner.x, inner.y, inner.w * 0.48, top_height),
            label_text,
            label_font,
            700,
            CustomTone::Soft,
            TextAlign::Left,
            true,
        );
    }
    add_text(
        texts,
        Rect::new(
            if label_text.is_empty() {
                inner.x
            } else {
                inner.x + inner.w * 0.48
            },
            inner.y,
            if label_text.is_empty() {
                inner.w
            } else {
                inner.w * 0.52
            },
            top_height,
        ),
        primary,
        value_font,
        600,
        match severity {
            Severity::Missing => CustomTone::Soft,
            Severity::Danger => CustomTone::Red,
            Severity::Warn => CustomTone::Warn,
            Severity::Normal => {
                if stale {
                    CustomTone::Soft
                } else {
                    CustomTone::Ink
                }
            }
        },
        TextAlign::Right,
        false,
    );
    if stale {
        let detail_h = metrics
            .line_height(metrics.detail)
            .min((bar_y - inner.y).max(0.0));
        if detail_h >= metrics.floor * 1.1 {
            add_text(
                texts,
                Rect::new(inner.x, bar_y - detail_h, inner.w, detail_h),
                "old",
                metrics.detail,
                600,
                CustomTone::Warn,
                TextAlign::Left,
                true,
            );
        }
    }
    let track = Rect::new(inner.x, bar_y, inner.w, bar_height);
    shapes.push(CustomShape {
        kind: CustomShapeKind::Track,
        rect: track,
        tone: CustomTone::Track,
        radius: bar_height / 2.0,
        progress: 1.0,
    });
    if !missing {
        shapes.push(CustomShape {
            kind: CustomShapeKind::Fill,
            rect: track,
            tone: match severity {
                Severity::Danger => CustomTone::Red,
                Severity::Warn => CustomTone::Warn,
                Severity::Normal | Severity::Missing => {
                    if stale {
                        CustomTone::Soft
                    } else {
                        CustomTone::Ok
                    }
                }
            },
            radius: bar_height / 2.0,
            progress: normalized,
        });
    }
}

fn layout_list(
    widget: &Widget,
    context: &CustomContext,
    inner: &InnerRect,
    metrics: FontScale,
    shapes: &mut Vec<CustomShape>,
    texts: &mut Vec<CustomText>,
    model: &mut WidgetModel,
) {
    let top = inner.y + add_label(texts, inner, &widget.label, metrics);
    let path = widget.value.as_deref().unwrap_or("");
    let resolved = resolve_value(path, &context.values);
    let mut stale = false;
    let mut missing = false;
    let mut items = Vec::new();
    match resolved {
        Some((value, status)) => {
            stale = status == FeedStatus::Stale;
            items = list_items(value);
            if items.is_empty() {
                missing = true;
            }
        }
        None => missing = true,
    }
    model.items = items.clone();
    model.missing = missing;
    model.stale = stale;
    model.placeholder = missing;
    model.severity = if missing {
        Severity::Missing
    } else {
        Severity::Normal
    };
    model.detail_text = if stale {
        "old".to_string()
    } else {
        String::new()
    };
    if !items.is_empty() && !missing {
        model.value_text = items
            .first()
            .map(|item| {
                if item.detail.is_empty() {
                    item.text.clone()
                } else {
                    format!("{} · {}", item.text, item.detail)
                }
            })
            .unwrap_or_default();
    } else {
        model.value_text = MISSING_PLACEHOLDER.to_string();
    }

    let row_font = metrics.body.max(metrics.floor);
    model.value_font = row_font;
    let row_height = metrics.line_height(row_font) + (row_font * 0.22).min(6.0);
    let available = (inner.bottom - top).max(0.0);
    let max_rows = ((available / row_height).floor().max(1.0) as usize).clamp(1, 16);
    if items.is_empty() || missing {
        let placeholder = if missing {
            MISSING_PLACEHOLDER
        } else {
            "Empty"
        };
        add_text(
            texts,
            Rect::new(
                inner.x,
                top,
                inner.w,
                row_height.min(available.max(metrics.line_height(row_font))),
            ),
            placeholder,
            row_font,
            500,
            CustomTone::Soft,
            TextAlign::Left,
            false,
        );
        return;
    }
    let dot = (row_font * 0.34).max(3.0);
    let indent = dot + (row_font * 0.35).max(4.0);
    for (row, item) in items.iter().take(max_rows).enumerate() {
        let y = top + row as f32 * row_height;
        let line_h = metrics.line_height(row_font);
        shapes.push(CustomShape {
            kind: CustomShapeKind::Dot,
            rect: Rect::new(inner.x, y + (line_h - dot) / 2.0, dot, dot),
            tone: item.tone,
            radius: dot / 2.0,
            progress: 1.0,
        });
        let text = if item.detail.is_empty() {
            item.text.clone()
        } else {
            format!("{} · {}", item.text, item.detail)
        };
        add_text(
            texts,
            Rect::new(inner.x + indent, y, (inner.w - indent).max(0.0), line_h),
            text,
            row_font,
            500,
            if stale {
                CustomTone::Soft
            } else {
                CustomTone::Ink
            },
            TextAlign::Left,
            false,
        );
    }
    if stale {
        add_text(
            texts,
            Rect::new(
                inner.x,
                inner.bottom - metrics.line_height(metrics.detail),
                inner.w,
                metrics.line_height(metrics.detail),
            ),
            "old",
            metrics.detail,
            600,
            CustomTone::Warn,
            TextAlign::Right,
            true,
        );
    }
}

fn layout_unknown(
    inner: &InnerRect,
    metrics: FontScale,
    texts: &mut Vec<CustomText>,
    model: &mut WidgetModel,
) {
    let top = inner.y + add_label(texts, inner, &model.label, metrics);
    let available = (inner.bottom - top).max(metrics.floor);
    let detail = format!("Unknown widget: {}", model.type_name);
    model.value_text = MISSING_PLACEHOLDER.to_string();
    model.detail_text = detail.clone();
    model.missing = true;
    model.placeholder = true;
    model.severity = Severity::Missing;
    model.value_font = metrics.clamp_primary(available * 0.5, 0.122);
    add_text(
        texts,
        Rect::new(inner.x, top, inner.w, available),
        MISSING_PLACEHOLDER,
        model.value_font,
        600,
        CustomTone::Soft,
        TextAlign::Left,
        false,
    );
    let detail_height = metrics.line_height(metrics.detail);
    if available >= detail_height * 1.5 {
        add_text(
            texts,
            Rect::new(
                inner.x,
                inner.bottom - detail_height,
                inner.w,
                detail_height,
            ),
            detail,
            metrics.detail,
            500,
            CustomTone::Soft,
            TextAlign::Left,
            false,
        );
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::custom::page::{GridRect, parse_page_toml};
    use serde_json::json;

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

[[widget]]
type = "value"
at = [8, 0, 4, 2]
label = "Memory"
value = "legion/system.mem"
unit = "%"
"#;

    fn instant() -> Timestamp {
        "2026-12-16T12:09:00Z".parse().unwrap()
    }

    fn values() -> BTreeMap<String, FeedValue> {
        let mut values = BTreeMap::new();
        values.insert(
            "legion/system".to_string(),
            FeedValue::fresh(json!({"cpu": 92, "mem": 41.5})),
        );
        values.insert(
            "legion/custom".to_string(),
            FeedValue::fresh(json!({
                "items": [
                    {"title": "Docker", "detail": "running", "status": "ok"},
                    {"title": "Backup", "detail": "waiting", "status": "waiting"}
                ]
            })),
        );
        values
    }

    fn context(width: f32, height: f32, insets: Insets) -> CustomContext {
        let mut ctx = CustomContext::new(width, height, instant(), values());
        ctx.insets = insets;
        ctx
    }

    #[test]
    fn resolves_helper_topics_fields_and_missing() {
        let values = values();
        let (value, status) = resolve_value("legion/system.cpu", &values).unwrap();
        assert_eq!(value, &json!(92));
        assert_eq!(status, FeedStatus::Fresh);
        assert!(resolve_value("legion/system.missing", &values).is_none());
        assert!(resolve_value("other/system.cpu", &values).is_none());
        assert!(resolve_value("", &values).is_none());
    }

    #[test]
    fn stale_values_keep_the_value_and_are_marked() {
        let mut values = values();
        values.insert(
            "legion/system".to_string(),
            FeedValue::stale(json!({"cpu": 10})),
        );
        let (value, status) = resolve_value("legion/system.cpu", &values).unwrap();
        assert_eq!(value, &json!(10));
        assert_eq!(status, FeedStatus::Stale);
    }

    #[test]
    fn landscape_and_portrait_stay_inside_safe_area_and_text_floor() {
        let page = parse_page_toml(RACK).unwrap();
        let insets = Insets {
            left: 40.0,
            right: 40.0,
            top: 12.0,
            bottom: 8.0,
        };
        for (width, height, expected) in [
            (800.0, 360.0, Orientation::Landscape),
            (360.0, 800.0, Orientation::Portrait),
        ] {
            let ctx = context(width, height, insets);
            let model = layout_page(&page, &ctx);
            assert_eq!(model.orientation, expected);
            let floor = (height - insets.top - insets.bottom) * 0.03;
            assert!((model.text_floor - floor).abs() < 0.01);
            for widget in &model.widgets {
                assert!(widget.rect.x >= model.safe.x - 0.01);
                assert!(widget.rect.y >= model.grid.y - 0.01);
                assert!(widget.rect.right() <= model.safe.right() + 0.01);
                assert!(widget.rect.bottom() <= model.safe.bottom() + 0.01);
                assert!(widget.label_font >= floor - 0.01);
                assert!(widget.value_font >= floor - 0.01);
                assert!(widget.text_font >= floor - 0.01);
            }
            for text in &model.texts {
                assert!(text.font_size >= floor - 0.01, "{} below floor", text.text);
            }
            for shape in &model.shapes {
                if shape.kind == CustomShapeKind::Card {
                    assert!(shape.rect.x >= model.safe.x - 0.01);
                    assert!(shape.rect.y >= model.grid.y - 0.01);
                    assert!(shape.rect.right() <= model.safe.right() + 0.01);
                    assert!(shape.rect.bottom() <= model.safe.bottom() + 0.01);
                }
            }
        }
    }

    #[test]
    fn portrait_reserves_two_header_rows_before_the_grid() {
        let page = parse_page_toml(RACK).unwrap();
        let portrait = layout_page(&page, &context(360.0, 800.0, Insets::default()));
        assert_eq!(portrait.orientation, Orientation::Portrait);
        // Title row plus the button row the UI stacks below it.
        assert!(portrait.grid.y - portrait.safe.y >= 90.0);

        let landscape = layout_page(&page, &context(800.0, 360.0, Insets::default()));
        assert_eq!(landscape.orientation, Orientation::Landscape);
        assert!(landscape.grid.y - landscape.safe.y <= 66.0);
    }

    #[test]
    fn gauge_warn_missing_and_unknown_widget_render_models() {
        let page = parse_page_toml(
            r#"
name = "Mix"
[[widget]]
type = "gauge"
at = [0, 0, 4, 3]
label = "CPU"
value = "legion/system.cpu"
unit = "%"
warn_above = 85

[[widget]]
type = "value"
at = [4, 0, 4, 2]
label = "Disk"
value = "legion/system.disk"
unit = "%"

[[widget]]
type = "sparkline"
at = [8, 0, 4, 2]
label = "Load"
value = "legion/system.load"
"#,
        )
        .unwrap();
        let model = layout_page(&page, &context(800.0, 360.0, Insets::default()));
        let gauge = &model.widgets[0];
        assert_eq!(gauge.value_text, "92%");
        assert_eq!(gauge.severity, Severity::Warn);
        assert!((gauge.normalized - 0.92).abs() < 0.01);
        assert!(!gauge.missing);
        assert!(
            model
                .shapes
                .iter()
                .any(|shape| shape.kind == CustomShapeKind::Fill && shape.progress > 0.9)
        );

        let disk = &model.widgets[1];
        assert!(disk.missing && disk.placeholder);
        assert_eq!(disk.value_text, MISSING_PLACEHOLDER);
        assert_eq!(disk.severity, Severity::Missing);

        let unknown = &model.widgets[2];
        assert_eq!(unknown.kind, WidgetKind::Unknown);
        assert!(unknown.placeholder);
        assert_eq!(unknown.value_text, MISSING_PLACEHOLDER);
        assert!(unknown.detail_text.contains("Unknown widget"));
    }

    #[test]
    fn list_widget_lists_items_and_clock_formats_timezone() {
        let page = CustomPage {
            name: "Lists".to_string(),
            grid: Default::default(),
            widgets: vec![
                Widget::new(WidgetKind::List, GridRect::new(0, 0, 6, 4)),
                Widget::new(WidgetKind::Clock, GridRect::new(6, 0, 6, 4)),
            ],
        };
        let mut page = page;
        page.widgets[0].value = Some("legion/custom.items".to_string());
        page.widgets[1].timezone = Some("Asia/Kathmandu".to_string());
        let model = layout_page(&page, &context(800.0, 360.0, Insets::default()));
        let list = &model.widgets[0];
        assert_eq!(list.items.len(), 2);
        assert_eq!(list.items[0].text, "Docker");
        assert_eq!(list.items[0].detail, "running");
        assert_eq!(list.items[1].tone, CustomTone::Red);
        let clock = &model.widgets[1];
        assert!(clock.value_text.starts_with("17:54"));
        assert!(!clock.detail_text.is_empty());
    }

    #[test]
    fn invalid_clock_timezone_shows_placeholder() {
        let mut page = CustomPage::new("Clock");
        page.widgets
            .push(Widget::new(WidgetKind::Clock, GridRect::new(0, 0, 4, 2)));
        page.widgets[0].timezone = Some("Not/AZone".to_string());
        let model = layout_page(&page, &context(800.0, 360.0, Insets::default()));
        assert!(model.widgets[0].placeholder);
        assert_eq!(model.widgets[0].value_text, MISSING_PLACEHOLDER);
    }
}
