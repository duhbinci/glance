//! Slint wiring for the Server and Pairing pages.
//!
//! Keeps the UI thread free of network I/O: commands go through the background
//! [`HelperManager`], and snapshots are copied into Slint properties.

use std::sync::Arc;

use glance_core::settings::{Purpose, SourceSettings};
use glance_protocol::Permissions;
use slint::{Model, ModelRc, SharedString, VecModel};

use crate::GlanceApp;
use crate::cli::Options;
use crate::helper_manager::{HelperManager, ManagerHandle, ManagerSnapshot};
use crate::pages::CoverLoader;
use crate::pairing_store::PairingStore;
use crate::server_model::placeholder_server_view;
use crate::ui::{
    ServerContainerRow, ServerDiscoveredRow, ServerDownloadRow, ServerHelperRow, ServerMediaRow,
    SourceRow,
};

/// Owns the helper manager and copies its state to the Slint pages.
pub struct ServerRuntime {
    manager: Option<HelperManager>,
    fallback: ManagerSnapshot,
    covers: CoverLoader,
    /// What the Library page shows, to leave it alone until something changes.
    library: std::cell::RefCell<Option<crate::library::LibraryView>>,
}

impl ServerRuntime {
    /// Starts the background helper manager unless this is a fixed snapshot or test.
    pub fn start(options: &Options) -> Self {
        let fallback = standalone_snapshot("No helpers paired");
        if options.at.is_some() || cfg!(test) {
            return Self {
                manager: None,
                fallback,
                covers: CoverLoader::default(),
                library: std::cell::RefCell::default(),
            };
        }
        let data_dir = options
            .data_dir
            .clone()
            .or_else(crate::storage::app_data_dir)
            .unwrap_or_else(crate::secret_store::default_data_dir);
        let store = Arc::new(PairingStore::new(
            data_dir.clone(),
            crate::secret_store::default_secret_store(&data_dir),
        ));
        let manager = match HelperManager::start(store, "Glance".to_owned()) {
            Ok(manager) => manager,
            Err(error) => {
                crate::logs::record(
                    "pairing",
                    format!("Helper manager failed to start: {error}"),
                );
                eprintln!("Glance: helper manager failed to start: {error}");
                let mut fallback = standalone_snapshot("Helper service unavailable");
                fallback.pairing_status = "Helper service unavailable".to_owned();
                return Self {
                    manager: None,
                    fallback,
                    covers: CoverLoader::default(),
                    library: std::cell::RefCell::default(),
                };
            }
        };
        let handle = manager.handle();
        let qr_handle = handle.clone();
        crate::qr::set_uri_listener(Some(Box::new(move |uri| {
            let _ = qr_handle.pair_uri(uri);
        })));
        let network_handle = handle.clone();
        crate::android_bridge::set_network_listener(Some(Box::new(move || {
            let _ = network_handle.network_changed();
        })));
        Self {
            manager: Some(manager),
            fallback,
            covers: CoverLoader::default(),
            library: std::cell::RefCell::default(),
        }
    }

    /// Returns the current manager command handle when running live.
    pub fn handle(&self) -> Option<ManagerHandle> {
        self.manager.as_ref().map(|manager| manager.handle())
    }

    /// Returns a snapshot of the current helper state.
    pub fn snapshot(&self) -> ManagerSnapshot {
        self.manager
            .as_ref()
            .map(|manager| manager.handle().snapshot())
            .unwrap_or_else(|| self.fallback.clone())
    }

    /// Lists the paired computers and which of them serves what in Settings.
    pub fn show_sources(&self, ui: &GlanceApp, sources: &SourceSettings) {
        let snapshot = self.snapshot();
        let row = |name: &str, chosen: Option<usize>, automatic: bool| SourceRow {
            name: name.into(),
            computer: chosen
                .and_then(|index| snapshot.helpers.get(index))
                .map_or(
                    if automatic {
                        "Automatic"
                    } else {
                        "None paired"
                    },
                    |helper| helper.name.as_str(),
                )
                .into(),
            chosen: chosen
                .and_then(|index| i32::try_from(index).ok())
                .unwrap_or(-1),
            automatic,
        };
        let mut rows: Vec<SourceRow> = Purpose::ALL
            .into_iter()
            .map(|purpose| {
                let chosen = snapshot
                    .helpers
                    .iter()
                    .position(|helper| helper.id == sources.get(purpose));
                row(purpose.label(), chosen, true)
            })
            .collect();
        // The System and Server pages follow the selected computer, as their own picker does.
        rows.push(row(
            "System",
            (!snapshot.helpers.is_empty()).then_some(snapshot.selected_index),
            false,
        ));
        let shown = ui.get_config_sources();
        if shown.row_count() != rows.len() || shown.iter().zip(&rows).any(|(old, new)| old != *new)
        {
            ui.set_config_sources(ModelRc::new(VecModel::from(rows)));
        }
        let names: Vec<SharedString> = snapshot
            .helpers
            .iter()
            .map(|helper| helper.name.as_str().into())
            .collect();
        let shown = ui.get_config_computers();
        if shown.row_count() != names.len() || shown.iter().zip(&names).any(|(old, new)| old != new)
        {
            ui.set_config_computers(ModelRc::new(VecModel::from(names)));
        }
    }

    /// Copies the current state into the Slint properties.
    pub fn sync_to_ui(&self, ui: &GlanceApp, zone: &str) {
        let snapshot = self.snapshot();
        apply_snapshot(ui, &snapshot);
        let library = crate::library::LibraryView::build(
            &snapshot.library,
            glance_core::Timestamp::now(),
            zone,
        );
        if self.library.borrow().as_ref() != Some(&library) {
            library.apply(ui);
            self.library.replace(Some(library));
        }
        // Without a live manager the Music page keeps its local state; resetting
        // it from the empty fallback every tick would wipe it.
        if self.manager.is_some() {
            crate::pages::apply_music_to_ui(ui, snapshot.media.as_ref(), &self.covers, zone);
        }
    }

    /// Wires pairing, reconnect and server picker callbacks.
    pub fn bind_callbacks(&self, ui: &GlanceApp) {
        let Some(handle) = self.handle() else {
            return;
        };
        {
            let handle = handle.clone();
            ui.on_scan_qr(move || scan_qr(&handle));
        }
        {
            let handle = handle.clone();
            ui.on_pair_typed(move |address, code| {
                let _ = handle.pair_typed(address.as_str(), code.as_str());
            });
        }
        {
            let handle = handle.clone();
            ui.on_reconnect_helper(move |id| {
                let _ = handle.reconnect(id.as_str());
            });
        }
        {
            let handle = handle.clone();
            ui.on_forget_helper(move |id| {
                let _ = handle.forget(id.as_str());
            });
        }
        {
            let handle = handle.clone();
            ui.on_server_picker_prev(move || {
                let _ = handle.cycle_server(-1);
            });
        }
        {
            let handle = handle.clone();
            ui.on_server_picker_next(move || {
                let _ = handle.cycle_server(1);
            });
        }
    }
}

/// Sample computers for design checks.
pub fn preview_sources(ui: &GlanceApp) {
    let rows = [
        ("Music", "Automatic", -1),
        ("Shortcuts", "Automatic", -1),
        ("AI usage", "Desk PC", 0),
        ("Library", "Automatic", -1),
        ("System", "Home server", 1),
    ];
    ui.set_config_sources(ModelRc::new(VecModel::from(
        rows.map(|(name, computer, chosen)| SourceRow {
            name: name.into(),
            computer: computer.into(),
            chosen,
            automatic: name != "System",
        })
        .to_vec(),
    )));
    ui.set_config_computers(ModelRc::new(VecModel::from(vec![
        SharedString::from("Desk PC"),
        "Home server".into(),
    ])));
    ui.set_shortcuts_ready(true);
    ui.set_shortcuts_target("Desk PC".into());
}

fn standalone_snapshot(status: &str) -> ManagerSnapshot {
    ManagerSnapshot {
        helpers: Vec::new(),
        discovered: Vec::new(),
        selected: None,
        selected_index: 0,
        selected_count: 0,
        server: placeholder_server_view(),
        library: placeholder_server_view(),
        alerts: Vec::new(),
        home_alert: String::new(),
        pairing_status: status.to_owned(),
        pairing_busy: false,
        permissions: Permissions::default(),
        shortcuts: Err("Connect a PC by USB"),
        media: None,
        usage: Vec::new(),
        ai_activity: None,
        work: None,
        ship: None,
    }
}

fn scan_qr(handle: &ManagerHandle) {
    #[cfg(target_os = "android")]
    {
        let handle = handle.clone();
        crate::permissions::request_permission(
            crate::permissions::Permission::Camera,
            move |outcome| {
                if !outcome.granted() {
                    crate::logs::record(
                        "pairing",
                        "Camera permission is needed to scan the QR code",
                    );
                    let _ = handle.note("Camera permission is needed to scan the QR code");
                    return;
                }
                if crate::android_bridge::start_qr_scanner() {
                    let _ = handle.note("Point the camera at the helper's pairing QR code");
                } else {
                    crate::logs::record(
                        "pairing",
                        "Camera scanner is unavailable; type the address and code",
                    );
                    let _ = handle.note("Camera scanner is unavailable; type the address and code");
                }
            },
        );
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = handle.note("QR scanning needs the Android camera; type the address and code");
    }
}

/// Copies one manager snapshot into all Server, Pairing and Home alert properties.
pub fn apply_snapshot(ui: &GlanceApp, snapshot: &ManagerSnapshot) {
    let server = &snapshot.server;
    ui.set_server_helper_name(SharedString::from(server.helper_name.as_str()));
    ui.set_server_host(SharedString::from(server.host.as_str()));
    ui.set_server_picker(SharedString::from(server.picker.as_str()));
    ui.set_server_status(SharedString::from(server.status.as_str()));
    ui.set_server_live(server.live);
    ui.set_server_download(SharedString::from(server.download.as_str()));
    ui.set_server_upload(SharedString::from(server.upload.as_str()));
    ui.set_server_cpu(SharedString::from(server.cpu.as_str()));
    ui.set_server_cpu_bar(server.cpu_bar);
    ui.set_server_memory(SharedString::from(server.memory.as_str()));
    ui.set_server_memory_bar(server.memory_bar);
    ui.set_server_disk(SharedString::from(server.disk.as_str()));
    ui.set_server_disk_bar(server.disk_bar);
    ui.set_server_temperature(SharedString::from(server.temperature.as_str()));
    ui.set_server_temperature_bar(server.temperature_bar);
    ui.set_server_system_placeholder(SharedString::from(server.system_placeholder.as_str()));
    ui.set_server_containers_summary(SharedString::from(server.containers_summary.as_str()));
    ui.set_server_docker_placeholder(SharedString::from(server.docker_placeholder.as_str()));
    ui.set_server_footer(SharedString::from(server.footer.as_str()));
    ui.set_server_has_helper(server.has_helper);
    ui.set_server_can_cycle(snapshot.helpers.len() > 1);
    ui.set_server_helper_count(i32::try_from(snapshot.helpers.len()).unwrap_or(i32::MAX));
    let containers: Vec<ServerContainerRow> = server
        .container_rows
        .iter()
        .map(|row| ServerContainerRow {
            name: SharedString::from(row.name.as_str()),
            status: SharedString::from(row.status_text()),
            bad: row.bad,
        })
        .collect();
    ui.set_server_container_rows(ModelRc::new(VecModel::from(containers)));
    ui.set_server_downloads_summary(SharedString::from(server.downloads_summary.as_str()));
    ui.set_server_downloads_placeholder(SharedString::from(server.downloads_placeholder.as_str()));
    let downloads: Vec<ServerDownloadRow> = server
        .download_rows
        .iter()
        .map(|row| ServerDownloadRow {
            name: SharedString::from(row.name.as_str()),
            detail: SharedString::from(row.detail.as_str()),
            progress: row.progress,
            bad: row.bad,
        })
        .collect();
    ui.set_server_download_rows(ModelRc::new(VecModel::from(downloads)));
    ui.set_server_activity_placeholder(SharedString::from(server.activity_placeholder.as_str()));
    let activity: Vec<ServerMediaRow> = server
        .activity_rows
        .iter()
        .map(|row| ServerMediaRow {
            title: SharedString::from(row.title.as_str()),
            detail: SharedString::from(row.detail.as_str()),
            bad: row.bad,
        })
        .collect();
    ui.set_server_activity_rows(ModelRc::new(VecModel::from(activity)));
    ui.set_server_upcoming_placeholder(SharedString::from(server.upcoming_placeholder.as_str()));
    let upcoming: Vec<ServerMediaRow> = server
        .upcoming_rows
        .iter()
        .map(|row| ServerMediaRow {
            title: SharedString::from(row.title.as_str()),
            detail: SharedString::from(row.detail.as_str()),
            bad: row.bad,
        })
        .collect();
    ui.set_server_upcoming_rows(ModelRc::new(VecModel::from(upcoming)));

    // The System page reads the same helper figures; unknown values stay dashed.
    crate::pages::apply_system_to_ui(ui, server);

    let helpers: Vec<ServerHelperRow> = snapshot
        .helpers
        .iter()
        .map(|row| ServerHelperRow {
            id: SharedString::from(row.id.as_str()),
            name: SharedString::from(row.name.as_str()),
            status: SharedString::from(row.status.as_str()),
            detail: SharedString::from(row.detail.as_str()),
            permissions: SharedString::from(row.permissions.as_str()),
            connected: row.connected,
            reconnect_label: SharedString::from(row.reconnect_label.as_str()),
        })
        .collect();
    ui.set_pairing_helpers(ModelRc::new(VecModel::from(helpers)));

    let discovered: Vec<ServerDiscoveredRow> = snapshot
        .discovered
        .iter()
        .map(|helper| {
            let detail = match helper.addresses.first() {
                Some(first) if helper.addresses.len() > 1 => {
                    format!("{first}  +{}", helper.addresses.len() - 1)
                }
                Some(first) => first.clone(),
                None => "No address yet".to_owned(),
            };
            ServerDiscoveredRow {
                id: SharedString::from(helper.id.as_str()),
                name: SharedString::from(helper.name.as_str()),
                detail: SharedString::from(detail),
                paired: snapshot.helpers.iter().any(|row| row.id == helper.id),
            }
        })
        .collect();
    ui.set_pairing_discovered(ModelRc::new(VecModel::from(discovered)));

    ui.set_pairing_status(SharedString::from(snapshot.pairing_status.as_str()));
    ui.set_pairing_busy(snapshot.pairing_busy);
    ui.set_shortcuts_ready(snapshot.shortcuts.is_ok());
    ui.set_shortcuts_target(SharedString::from(match &snapshot.shortcuts {
        Ok(name) => name.as_str(),
        Err(missing) => missing,
    }));
    ui.set_permission_view(snapshot.permissions.view);
    ui.set_permission_media(snapshot.permissions.media);
    ui.set_permission_actions(snapshot.permissions.actions);
    ui.set_home_alert(SharedString::from(snapshot.home_alert.as_str()));
    ui.set_home_alert_active(!snapshot.home_alert.is_empty());
}

/// Preview-only: opens the Server page with sample helper panels.
pub fn preview(ui: &GlanceApp) {
    ui.set_server_open(true);
    ui.set_server_helper_name(SharedString::from("Home server"));
    ui.set_server_host(SharedString::from("helper.example"));
    ui.set_server_picker(SharedString::from("Home server"));
    ui.set_server_status(SharedString::from("Live"));
    ui.set_server_live(true);
    ui.set_server_download(SharedString::from("5.0 MB/s"));
    ui.set_server_upload(SharedString::from("2.0 KB/s"));
    ui.set_server_cpu(SharedString::from("37%"));
    ui.set_server_cpu_bar(0.37);
    ui.set_server_memory(SharedString::from("75%"));
    ui.set_server_memory_bar(0.75);
    ui.set_server_disk(SharedString::from("95% \u{00b7} data"));
    ui.set_server_disk_bar(0.95);
    ui.set_server_temperature(SharedString::from("52\u{00b0}C"));
    ui.set_server_temperature_bar(0.52);
    ui.set_server_system_placeholder(SharedString::from(""));
    ui.set_server_containers_summary(SharedString::from("1 / 2 running"));
    ui.set_server_docker_placeholder(SharedString::from(""));
    ui.set_server_container_rows(ModelRc::new(VecModel::from(vec![
        ServerContainerRow {
            name: SharedString::from("web"),
            status: SharedString::from("running \u{00b7} healthy"),
            bad: false,
        },
        ServerContainerRow {
            name: SharedString::from("db"),
            status: SharedString::from("exited"),
            bad: true,
        },
    ])));
    ui.set_server_downloads_summary(SharedString::from("1.0 MB/s down  \u{00b7}  2.0 KB/s up"));
    ui.set_server_downloads_placeholder(SharedString::from(""));
    ui.set_server_download_rows(ModelRc::new(VecModel::from(vec![
        ServerDownloadRow {
            name: SharedString::from("ubuntu.iso"),
            detail: SharedString::from("50% \u{00b7} downloading \u{00b7} 900 KB/s \u{00b7} 2m"),
            progress: 0.5,
            bad: false,
        },
        ServerDownloadRow {
            name: SharedString::from("broken.zip"),
            detail: SharedString::from("12% \u{00b7} error"),
            progress: 0.12,
            bad: true,
        },
    ])));
    ui.set_server_activity_placeholder(SharedString::from(""));
    ui.set_server_activity_rows(ModelRc::new(VecModel::from(vec![
        ServerMediaRow {
            title: SharedString::from("Show A"),
            detail: SharedString::from("S01E02 \u{00b7} TV \u{00b7} Sonarr \u{00b7} 2h ago"),
            bad: false,
        },
        ServerMediaRow {
            title: SharedString::from("Movie B"),
            detail: SharedString::from("2024 \u{00b7} Movie \u{00b7} Radarr \u{00b7} 1 day ago"),
            bad: false,
        },
    ])));
    ui.set_server_upcoming_placeholder(SharedString::from(""));
    ui.set_server_upcoming_rows(ModelRc::new(VecModel::from(vec![ServerMediaRow {
        title: SharedString::from("Future Show"),
        detail: SharedString::from("S02E01 \u{00b7} TV \u{00b7} Sonarr \u{00b7} Fri 01:45 PM"),
        bad: false,
    }])));
    ui.set_server_footer(SharedString::from(
        "Up 1d 1h  \u{00b7}  Containers 1/2  \u{00b7}  Load 0.42",
    ));
    ui.set_server_has_helper(true);
    ui.set_server_can_cycle(true);
    ui.set_server_helper_count(2);
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::cli::Options;
    use crate::discovery::DiscoveredHelper;
    use crate::helper_manager::HelperRow;
    use crate::server_model::{ContainerRow, DownloadViewRow, MediaViewRow};
    use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
    use slint::platform::{
        Platform, PlatformError, PointerEventButton, WindowAdapter, WindowEvent,
    };
    use slint::{ComponentHandle, LogicalPosition, LogicalSize, Model};
    use std::rc::Rc;

    struct TestPlatform;

    impl Platform for TestPlatform {
        fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
            Ok(MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer))
        }
    }

    fn test_ui() -> GlanceApp {
        // The Slint platform lives per thread; reuse it if this test thread has one.
        let _ = slint::platform::set_platform(Box::new(TestPlatform));
        GlanceApp::new().unwrap()
    }

    fn helper_row(id: &str, name: &str, connected: bool) -> HelperRow {
        HelperRow {
            id: id.to_owned(),
            name: name.to_owned(),
            status: if connected {
                "Connected · v0.1.0".to_owned()
            } else {
                "Unreachable — retrying".to_owned()
            },
            detail: if connected {
                "192.0.2.10:47800".to_owned()
            } else {
                "No address yet".to_owned()
            },
            permissions: if connected {
                "view · actions".to_owned()
            } else {
                "none".to_owned()
            },
            connected,
            reconnect_label: "Reconnect".to_owned(),
        }
    }

    fn sample_snapshot() -> ManagerSnapshot {
        let mut server = placeholder_server_view();
        server.helper_name = "Home server".to_owned();
        server.host = "helper.example".to_owned();
        server.picker = "1 / 2 · Home server".to_owned();
        server.status = "Live".to_owned();
        server.live = true;
        server.download = "5.0 MB/s".to_owned();
        server.upload = "2.0 KB/s".to_owned();
        server.cpu = "37%".to_owned();
        server.cpu_bar = 0.37;
        server.memory = "75%".to_owned();
        server.memory_bar = 0.75;
        server.disk = "95% · data".to_owned();
        server.disk_bar = 0.95;
        server.temperature = "52°C".to_owned();
        server.temperature_bar = 0.52;
        server.system_placeholder = String::new();
        server.containers_summary = "1 / 2 running".to_owned();
        server.docker_placeholder = String::new();
        server.container_rows = vec![
            ContainerRow {
                name: "web".to_owned(),
                state: "running".to_owned(),
                health: Some("healthy".to_owned()),
                bad: false,
            },
            ContainerRow {
                name: "db".to_owned(),
                state: "exited".to_owned(),
                health: None,
                bad: true,
            },
        ];
        server.downloads_summary = "1.0 MB/s down  \u{00b7}  2.0 KB/s up".to_owned();
        server.downloads_placeholder = String::new();
        server.download_rows = vec![DownloadViewRow {
            name: "fast.mkv".to_owned(),
            detail: "75% \u{00b7} downloading".to_owned(),
            progress: 0.75,
            bad: false,
            state: "downloading".to_owned(),
            down_bps: 0,
            eta_sec: None,
        }];
        server.activity_placeholder = String::new();
        server.activity_rows = vec![MediaViewRow {
            title: "Show A".to_owned(),
            detail: "S01E02 \u{00b7} TV \u{00b7} Sonarr".to_owned(),
            bad: false,
        }];
        server.upcoming_placeholder = "Nothing upcoming.".to_owned();
        server.upcoming_rows = Vec::new();
        server.footer = "Up 1d 1h  ·  Containers 1/2  ·  Load 0.42".to_owned();
        server.has_helper = true;
        ManagerSnapshot {
            helpers: vec![
                helper_row("h0123456789abcdef", "Home server", true),
                helper_row("hfedcba9876543210", "Office", false),
            ],
            discovered: vec![DiscoveredHelper {
                id: "hfedcba9876543210".to_owned(),
                name: "Office helper".to_owned(),
                addresses: vec!["192.0.2.20:47800".to_owned(), "192.0.2.21:47800".to_owned()],
            }],
            selected: Some("h0123456789abcdef".to_owned()),
            selected_index: 0,
            selected_count: 2,
            library: server.clone(),
            server,
            alerts: vec!["Office unreachable".to_owned()],
            home_alert: "Office unreachable".to_owned(),
            pairing_status: "Paired with Home server".to_owned(),
            pairing_busy: true,
            shortcuts: Ok("Desk PC".to_owned()),
            permissions: Permissions {
                view: true,
                media: false,
                actions: true,
            },
            media: None,
            usage: Vec::new(),
            ai_activity: None,
            work: None,
            ship: None,
        }
    }

    fn click(ui: &GlanceApp, x: f32, y: f32) {
        let window = ui.window();
        for event in [
            WindowEvent::PointerPressed {
                position: LogicalPosition::new(x, y),
                button: PointerEventButton::Left,
            },
            WindowEvent::PointerReleased {
                position: LogicalPosition::new(x, y),
                button: PointerEventButton::Left,
            },
        ] {
            window.dispatch_event(event);
        }
    }

    #[test]
    fn server_and_pairing_overlays_open_and_close() {
        let ui = test_ui();
        ui.window().set_size(LogicalSize::new(800.0, 360.0));
        ui.set_server_open(true);
        assert!(!ui.get_pairing_open());

        // "Pair a helper" in the Server header opens Pairing.
        click(&ui, 712.0, 38.0);
        assert!(ui.get_pairing_open(), "pairing did not open");

        // Pairing's "Server" button closes Pairing back to Server.
        click(&ui, 719.0, 37.0);
        assert!(!ui.get_pairing_open(), "pairing did not close");
        assert!(ui.get_server_open(), "server closed together with pairing");

        // The ✕ at the top right closes Server.
        click(&ui, 768.0, 30.0);
        assert!(!ui.get_server_open(), "server did not close");
    }

    #[test]
    fn standalone_runtime_shows_the_pairing_placeholder() {
        let ui = test_ui();
        let runtime = ServerRuntime::start(&Options::default());
        assert!(runtime.handle().is_none());
        runtime.bind_callbacks(&ui);
        runtime.sync_to_ui(&ui, "Asia/Kathmandu");

        let snapshot = runtime.snapshot();
        assert_eq!(snapshot.pairing_status, "No helpers paired");
        assert!(snapshot.helpers.is_empty());
        assert!(!snapshot.server.has_helper);

        assert_eq!(ui.get_pairing_status().as_str(), "No helpers paired");
        assert!(!ui.get_pairing_busy());
        assert_eq!(ui.get_server_helper_name().as_str(), "No helper");
        assert_eq!(ui.get_server_host().as_str(), "No helper paired");
        assert_eq!(ui.get_server_status().as_str(), "Standalone");
        assert!(!ui.get_server_has_helper());
        assert!(!ui.get_server_can_cycle());
        assert_eq!(ui.get_server_helper_count(), 0);
        assert_eq!(ui.get_pairing_helpers().row_count(), 0);
        assert_eq!(ui.get_pairing_discovered().row_count(), 0);
        assert!(!ui.get_permission_view());
        assert!(!ui.get_permission_media());
        assert!(!ui.get_permission_actions());
        assert!(!ui.get_home_alert_active());
    }

    #[test]
    fn preview_work_states_fill_the_ui() {
        let ui = test_ui();
        let now = glance_core::Timestamp::now();
        crate::work::apply_preview_sessions(&ui, now);
        assert_eq!(ui.get_sessions_working().as_str(), "2");
        assert_eq!(ui.get_sessions_reviews().as_str(), "2");
        assert_eq!(ui.get_sessions_github().row_count(), 4);
        crate::work::apply_preview_ship(&ui, now);
        assert_eq!(ui.get_ship_shipped().row_count(), 4);
        assert_eq!(ui.get_ship_failed().row_count(), 2);
        assert_eq!(ui.get_ship_merged_today().as_str(), "2");
        crate::pages::apply_preview_system(&ui);
        assert_eq!(ui.get_system_cpu_value().as_str(), "23");
        preview(&ui);
        assert!(ui.get_server_open());
        assert_eq!(ui.get_server_helper_name().as_str(), "Home server");
        assert_eq!(ui.get_server_container_rows().row_count(), 2);
        assert_eq!(ui.get_server_download_rows().row_count(), 2);
        assert_eq!(ui.get_server_activity_rows().row_count(), 2);
        assert_eq!(ui.get_server_upcoming_rows().row_count(), 1);
    }

    #[test]
    fn apply_snapshot_copies_server_pairing_and_container_rows() {
        let ui = test_ui();
        let snapshot = sample_snapshot();
        apply_snapshot(&ui, &snapshot);

        assert_eq!(ui.get_server_helper_name().as_str(), "Home server");
        assert_eq!(ui.get_server_host().as_str(), "helper.example");
        assert_eq!(ui.get_server_picker().as_str(), "1 / 2 · Home server");
        assert_eq!(ui.get_server_status().as_str(), "Live");
        assert!(ui.get_server_live());
        assert_eq!(ui.get_server_download().as_str(), "5.0 MB/s");
        assert_eq!(ui.get_server_upload().as_str(), "2.0 KB/s");
        assert_eq!(ui.get_server_cpu().as_str(), "37%");
        assert!((ui.get_server_cpu_bar() - 0.37).abs() < 1e-6);
        assert_eq!(ui.get_server_memory().as_str(), "75%");
        assert_eq!(ui.get_server_disk().as_str(), "95% · data");
        assert_eq!(ui.get_server_temperature().as_str(), "52°C");
        assert_eq!(ui.get_server_containers_summary().as_str(), "1 / 2 running");
        assert!(ui.get_server_has_helper());
        assert!(ui.get_server_can_cycle());
        assert_eq!(ui.get_server_helper_count(), 2);

        let containers = ui.get_server_container_rows();
        assert_eq!(containers.row_count(), 2);
        assert_eq!(
            containers.row_data(0).unwrap().status.as_str(),
            "running · healthy"
        );
        assert!(containers.row_data(1).unwrap().bad);

        assert_eq!(
            ui.get_server_downloads_summary().as_str(),
            "1.0 MB/s down  \u{00b7}  2.0 KB/s up"
        );
        assert!(ui.get_server_downloads_placeholder().is_empty());
        let downloads = ui.get_server_download_rows();
        assert_eq!(downloads.row_count(), 1);
        let download = downloads.row_data(0).unwrap();
        assert_eq!(download.name.as_str(), "fast.mkv");
        assert_eq!(download.detail.as_str(), "75% \u{00b7} downloading");
        assert!((download.progress - 0.75).abs() < 1e-6);
        assert!(!download.bad);

        assert!(ui.get_server_activity_placeholder().is_empty());
        let activity = ui.get_server_activity_rows();
        assert_eq!(activity.row_count(), 1);
        let activity_row = activity.row_data(0).unwrap();
        assert_eq!(activity_row.title.as_str(), "Show A");
        assert_eq!(
            activity_row.detail.as_str(),
            "S01E02 \u{00b7} TV \u{00b7} Sonarr"
        );
        assert!(!activity_row.bad);

        assert_eq!(
            ui.get_server_upcoming_placeholder().as_str(),
            "Nothing upcoming."
        );
        assert_eq!(ui.get_server_upcoming_rows().row_count(), 0);

        let helpers = ui.get_pairing_helpers();
        assert_eq!(helpers.row_count(), 2);
        let first = helpers.row_data(0).unwrap();
        assert_eq!(first.id.as_str(), "h0123456789abcdef");
        assert_eq!(first.name.as_str(), "Home server");
        assert!(first.connected);
        assert_eq!(first.permissions.as_str(), "view · actions");
        assert!(!helpers.row_data(1).unwrap().connected);

        let discovered = ui.get_pairing_discovered();
        assert_eq!(discovered.row_count(), 1);
        let row = discovered.row_data(0).unwrap();
        assert_eq!(row.name.as_str(), "Office helper");
        assert_eq!(row.detail.as_str(), "192.0.2.20:47800  +1");
        assert!(row.paired);

        assert_eq!(ui.get_pairing_status().as_str(), "Paired with Home server");
        assert!(ui.get_pairing_busy());
        assert!(ui.get_permission_view());
        assert!(!ui.get_permission_media());
        assert!(ui.get_permission_actions());
        assert_eq!(ui.get_home_alert().as_str(), "Office unreachable");
        assert!(ui.get_home_alert_active());
    }
}
