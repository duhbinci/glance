//! Logs overlay wiring: populate on open, clear on demand.

use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::GlanceApp;
use crate::logs::{self, LogEntry};

fn populate(ui: &GlanceApp) {
    let rows: Vec<crate::ui::LogEntryView> = logs::entries()
        .into_iter()
        .map(|entry: LogEntry| crate::ui::LogEntryView {
            time: SharedString::from(entry.time),
            category: SharedString::from(entry.category),
            message: SharedString::from(entry.message),
        })
        .collect();
    ui.set_logs_has_entries(!rows.is_empty());
    ui.set_logs_entries(ModelRc::new(VecModel::from(rows)));
}

/// Applies the current log entries and wires the overlay callbacks.
pub fn attach(ui: &GlanceApp) {
    {
        let weak = ui.as_weak();
        ui.on_logs_opened(move || {
            if let Some(ui) = weak.upgrade() {
                populate(&ui);
            }
        });
    }
    {
        let weak = ui.as_weak();
        ui.on_logs_clear(move || {
            logs::clear();
            if let Some(ui) = weak.upgrade() {
                populate(&ui);
            }
        });
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn attach_populates_and_clears_the_log_page() {
        let _guard = crate::logs::tests::test_guard();
        logs::reset_for_tests();
        logs::record("ui-test", "something broke");
        let ui = crate::test_platform::test_ui();
        attach(&ui);
        ui.invoke_logs_opened();
        assert!(ui.get_logs_has_entries());
        ui.invoke_logs_clear();
        assert!(!ui.get_logs_has_entries());
    }
}
