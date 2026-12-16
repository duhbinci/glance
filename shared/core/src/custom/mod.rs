//! Custom pages: page definitions, persistence and native widget models.
//!
//! A custom page is data in TOML (or JSON), never executable code. It is parsed
//! and validated here, laid out for the current window and safe area, and
//! handed to the platform UI as a list of native shapes and text lines.

pub mod layout;
pub mod page;
pub mod store;

pub use layout::{
    CustomContext, CustomPageModel, CustomShape, CustomShapeKind, CustomText, CustomTone,
    FeedStatus, FeedValue, Insets, ListItem, Orientation, Rect, Severity, TextAlign, WidgetModel,
    layout_page, resolve_value, safe_content_rect, system_timezone,
};
pub use page::{
    CustomPage, CustomPages, GridRect, GridSize, Widget, WidgetKind, export_page_json,
    export_page_toml, import_page_text, parse_page_json, parse_page_text, parse_page_toml,
    widget_summary,
};
pub use store::{CustomPageStore, StoreError};
