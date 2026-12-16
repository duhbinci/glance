//! Standalone data and small view helpers for the Music, System and Shortcuts pages.

use slint::{ModelRc, SharedString, VecModel};

use crate::GlanceApp;
use crate::server_model::ServerView;
use crate::ui::ShortcutItem;

/// Slint-ready values for the System page.
#[derive(Clone, Debug, PartialEq)]
pub struct SystemViewModel {
    /// CPU load without the percent sign.
    pub cpu_value: SharedString,
    /// CPU unit.
    pub cpu_unit: SharedString,
    /// CPU model and temperature line.
    pub cpu_sub: SharedString,
    /// GPU load without the percent sign.
    pub gpu_value: SharedString,
    /// GPU unit.
    pub gpu_unit: SharedString,
    /// GPU model and temperature line.
    pub gpu_sub: SharedString,
    /// Used memory.
    pub memory_value: SharedString,
    /// Memory unit.
    pub memory_unit: SharedString,
    /// Memory total line.
    pub memory_sub: SharedString,
    /// Used video memory.
    pub vram_value: SharedString,
    /// Video memory unit.
    pub vram_unit: SharedString,
    /// Video memory total line.
    pub vram_sub: SharedString,
    /// Used disk share.
    pub disk_value: SharedString,
    /// Disk unit.
    pub disk_unit: SharedString,
    /// Disk total line.
    pub disk_sub: SharedString,
    /// Download rate value.
    pub download_value: SharedString,
    /// Download rate unit.
    pub download_unit: SharedString,
    /// Download rate note.
    pub download_sub: SharedString,
    /// Upload rate value.
    pub upload_value: SharedString,
    /// Upload rate unit.
    pub upload_unit: SharedString,
    /// Upload rate note.
    pub upload_sub: SharedString,
}

/// Sample System figures used by the view tests.
#[cfg(test)]
pub fn sample_system() -> SystemViewModel {
    let text = |value: &str| SharedString::from(value);
    SystemViewModel {
        cpu_value: text("23"),
        cpu_unit: text("%"),
        cpu_sub: text("Demo CPU · 48°C"),
        gpu_value: text("14"),
        gpu_unit: text("%"),
        gpu_sub: text("Demo graphics · 41°C"),
        memory_value: text("9.8"),
        memory_unit: text("GB"),
        memory_sub: text("of 32 GB"),
        vram_value: text("2.4"),
        vram_unit: text("GB"),
        vram_sub: text("of 8 GB"),
        disk_value: text("62"),
        disk_unit: text("%"),
        disk_sub: text("of 1.8 TB"),
        download_value: text("12.4"),
        download_unit: text("MB/s"),
        download_sub: text(""),
        upload_value: text("1.8"),
        upload_unit: text("MB/s"),
        upload_sub: text(""),
    }
}

/// Placeholder System figures shown when the empty/no-helper state is requested.
pub fn placeholder_system() -> SystemViewModel {
    let text = |value: &str| SharedString::from(value);
    SystemViewModel {
        cpu_value: text("–"),
        cpu_unit: text("%"),
        cpu_sub: text(""),
        gpu_value: text("–"),
        gpu_unit: text("%"),
        gpu_sub: text(""),
        memory_value: text("–"),
        memory_unit: text(""),
        memory_sub: text(""),
        vram_value: text("–"),
        vram_unit: text(""),
        vram_sub: text(""),
        disk_value: text("–"),
        disk_unit: text(""),
        disk_sub: text(""),
        download_value: text("–"),
        download_unit: text(""),
        download_sub: text(""),
        upload_value: text("–"),
        upload_unit: text(""),
        upload_sub: text(""),
    }
}

/// Splits a Server page percentage such as `75%` or `95% · data` into value,
/// unit and trailing detail.
fn percent_parts(text: &str) -> (String, String, String) {
    let (head, detail) = text.split_once(" \u{00b7} ").unwrap_or((text, ""));
    match head.strip_suffix('%') {
        Some(value) => (value.to_owned(), "%".to_owned(), detail.to_owned()),
        None => (head.to_owned(), String::new(), detail.to_owned()),
    }
}

/// Splits a Server page rate such as `5.0 MB/s` into value and unit.
fn rate_parts(text: &str) -> (String, String) {
    match text.split_once(' ') {
        Some((value, unit)) if !value.is_empty() => (value.to_owned(), unit.to_owned()),
        _ => (text.to_owned(), String::new()),
    }
}

/// Builds System page values from the selected helper. Figures the helper does
/// not report (GPU and video memory) stay as dashes.
pub fn helper_system(server: &ServerView) -> SystemViewModel {
    let text = |value: &str| SharedString::from(value);
    let (cpu_value, cpu_unit, _) = percent_parts(&server.cpu);
    let (memory_value, memory_unit, _) = percent_parts(&server.memory);
    let (disk_value, disk_unit, disk_detail) = percent_parts(&server.disk);
    let (download_value, download_unit) = rate_parts(&server.download);
    let (upload_value, upload_unit) = rate_parts(&server.upload);
    let cpu_sub = if server.temperature == "\u{2013}" {
        String::new()
    } else {
        server.temperature.clone()
    };
    SystemViewModel {
        cpu_value: text(&cpu_value),
        cpu_unit: text(if cpu_unit.is_empty() {
            "%"
        } else {
            cpu_unit.as_str()
        }),
        cpu_sub: text(&cpu_sub),
        gpu_value: text("\u{2013}"),
        gpu_unit: text("%"),
        gpu_sub: text("Not reported"),
        memory_value: text(&memory_value),
        memory_unit: text(if memory_unit.is_empty() {
            "%"
        } else {
            memory_unit.as_str()
        }),
        memory_sub: text(""),
        vram_value: text("\u{2013}"),
        vram_unit: text(""),
        vram_sub: text("Not reported"),
        disk_value: text(&disk_value),
        disk_unit: text(if disk_unit.is_empty() {
            "%"
        } else {
            disk_unit.as_str()
        }),
        disk_sub: text(&disk_detail),
        download_value: text(&download_value),
        download_unit: text(&download_unit),
        download_sub: text(""),
        upload_value: text(&upload_value),
        upload_unit: text(&upload_unit),
        upload_sub: text(""),
    }
}

fn apply_system(ui: &GlanceApp, system: &SystemViewModel) {
    ui.set_system_cpu_value(system.cpu_value.clone());
    ui.set_system_cpu_unit(system.cpu_unit.clone());
    ui.set_system_cpu_sub(system.cpu_sub.clone());
    ui.set_system_gpu_value(system.gpu_value.clone());
    ui.set_system_gpu_unit(system.gpu_unit.clone());
    ui.set_system_gpu_sub(system.gpu_sub.clone());
    ui.set_system_memory_value(system.memory_value.clone());
    ui.set_system_memory_unit(system.memory_unit.clone());
    ui.set_system_memory_sub(system.memory_sub.clone());
    ui.set_system_vram_value(system.vram_value.clone());
    ui.set_system_vram_unit(system.vram_unit.clone());
    ui.set_system_vram_sub(system.vram_sub.clone());
    ui.set_system_disk_value(system.disk_value.clone());
    ui.set_system_disk_unit(system.disk_unit.clone());
    ui.set_system_disk_sub(system.disk_sub.clone());
    ui.set_system_download_value(system.download_value.clone());
    ui.set_system_download_unit(system.download_unit.clone());
    ui.set_system_download_sub(system.download_sub.clone());
    ui.set_system_upload_value(system.upload_value.clone());
    ui.set_system_upload_unit(system.upload_unit.clone());
    ui.set_system_upload_sub(system.upload_sub.clone());
}

/// Copies the selected helper's System figures into the page.
pub fn apply_system_to_ui(ui: &GlanceApp, server: &ServerView) {
    apply_system(ui, &helper_system(server));
}

/// Sample helper actions laid out in the 4 by 3 Shortcuts grid.
pub fn sample_shortcuts() -> Vec<ShortcutItem> {
    const ACTIONS: [(&str, &str, &str); 12] = [
        ("terminal", "Terminal", "terminal"),
        ("explorer", "File Explorer", "explorer"),
        ("vscode", "VS Code", "vscode"),
        ("browser", "Browser", "browser"),
        ("applemusic", "Apple Music", "applemusic"),
        ("settings", "Settings", "settings"),
        ("snip", "Snipping Tool", "snip"),
        ("taskmgr", "Task Manager", "taskmgr"),
        ("mute", "Mute", "mute"),
        ("monitoroff", "Monitor off", "monitoroff"),
        ("lock", "Lock", "lock"),
        ("server", "Server", "phone-settings"),
    ];
    ACTIONS
        .iter()
        .enumerate()
        .map(|(index, &(id, label, icon))| ShortcutItem {
            id: SharedString::from(id),
            label: SharedString::from(label),
            icon: SharedString::from(icon),
            symbol: SharedString::from(""),
            col: i32::try_from(index % 4).unwrap_or(0),
            row: i32::try_from(index / 4).unwrap_or(0),
        })
        .collect()
}

/// Applies the standalone Music, System and Shortcuts properties to the UI.
pub fn apply_to_ui(ui: &GlanceApp, empty: bool, playing: bool, volume: f32) {
    // Helper figures arrive through `apply_system_to_ui`; until then the page
    // shows dashes instead of demo numbers.
    apply_system(ui, &placeholder_system());
    let shortcuts = if empty {
        Vec::new()
    } else {
        sample_shortcuts()
    };
    ui.set_shortcut_items(ModelRc::new(VecModel::from(shortcuts)));

    ui.set_music_source(SharedString::from("NOW PLAYING"));
    ui.set_music_title(SharedString::from("Nothing playing"));
    ui.set_music_artist(SharedString::from(""));
    ui.set_music_album(SharedString::from(""));
    ui.set_music_progress(0.0);
    ui.set_music_position(SharedString::from(""));
    ui.set_music_duration(SharedString::from(""));
    ui.set_music_playing(playing);
    ui.set_music_has_track(false);
    ui.set_music_volume(volume);
}

/// Adjusts a 0 to 1 volume level and clamps it to the valid range.
pub fn adjust_volume(volume: f32, delta: f32) -> f32 {
    if !volume.is_finite() {
        return 0.0;
    }
    (volume + delta).clamp(0.0, 1.0)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn sample_system_has_all_readouts() {
        let view = sample_system();
        assert_eq!(view.cpu_value.as_str(), "23");
        assert_eq!(view.cpu_unit.as_str(), "%");
        assert!(!view.cpu_sub.is_empty());
        assert_eq!(view.memory_unit.as_str(), "GB");
        assert_eq!(view.disk_sub.as_str(), "of 1.8 TB");
        assert_eq!(view.download_unit.as_str(), "MB/s");
    }

    #[test]
    fn helper_system_splits_real_server_figures_and_keeps_unknowns_empty() {
        let mut server = crate::server_model::placeholder_server_view();
        let plain = helper_system(&server);
        assert_eq!(plain.cpu_value.as_str(), "–");
        assert_eq!(plain.cpu_unit.as_str(), "%");
        assert_eq!(plain.download_value.as_str(), "–");
        assert!(plain.download_unit.is_empty());
        assert_eq!(plain.gpu_value.as_str(), "–");

        server.cpu = "37%".to_owned();
        server.memory = "75%".to_owned();
        server.disk = "95% · data".to_owned();
        server.temperature = "52°C".to_owned();
        server.download = "5.0 MB/s".to_owned();
        server.upload = "2.0 KB/s".to_owned();
        let view = helper_system(&server);
        assert_eq!(view.cpu_value.as_str(), "37");
        assert_eq!(view.cpu_unit.as_str(), "%");
        assert_eq!(view.cpu_sub.as_str(), "52°C");
        assert_eq!(view.memory_value.as_str(), "75");
        assert_eq!(view.disk_value.as_str(), "95");
        assert_eq!(view.disk_sub.as_str(), "data");
        assert_eq!(view.download_value.as_str(), "5.0");
        assert_eq!(view.download_unit.as_str(), "MB/s");
        assert_eq!(view.upload_value.as_str(), "2.0");
        assert_eq!(view.upload_unit.as_str(), "KB/s");
        assert_eq!(view.vram_value.as_str(), "–");
    }

    #[test]
    fn placeholder_system_uses_dashes_without_totals() {
        let view = placeholder_system();
        assert_eq!(view.cpu_value.as_str(), "–");
        assert_eq!(view.cpu_unit.as_str(), "%");
        assert!(view.cpu_sub.is_empty());
        assert_eq!(view.memory_value.as_str(), "–");
        assert!(view.memory_sub.is_empty());
    }

    #[test]
    fn sample_shortcuts_fill_four_by_three_grid() {
        let items = sample_shortcuts();
        assert_eq!(items.len(), 12);
        for (index, item) in items.iter().enumerate() {
            assert!(!item.id.is_empty());
            assert!(!item.label.is_empty());
            assert_eq!(item.col, (index % 4) as i32);
            assert_eq!(item.row, (index / 4) as i32);
        }
        assert_eq!(items[0].id.as_str(), "terminal");
        assert_eq!(items[11].id.as_str(), "server");
    }

    #[test]
    fn volume_clamps_to_zero_and_one() {
        assert!((adjust_volume(0.0, 0.1) - 0.1).abs() < 1e-6);
        assert!((adjust_volume(0.95, 0.1) - 1.0).abs() < 1e-6);
        assert!((adjust_volume(0.05, -0.1) - 0.0).abs() < 1e-6);
        assert_eq!(adjust_volume(f32::NAN, 0.1), 0.0);
    }
}
