//! Slint wiring for the Server and Pairing pages.
//!
//! Keeps the UI thread free of network I/O: commands go through the background
//! [`HelperManager`], and snapshots are copied into Slint properties.

use std::sync::Arc;

use glance_protocol::Permissions;
use slint::{ModelRc, SharedString, VecModel};

use crate::GlanceApp;
use crate::cli::Options;
use crate::helper_manager::{HelperManager, ManagerHandle, ManagerSnapshot};
use crate::pairing_store::PairingStore;
use crate::server_model::placeholder_server_view;
use crate::ui::{ServerContainerRow, ServerDiscoveredRow, ServerHelperRow};

/// Owns the helper manager and copies its state to the Slint pages.
pub struct ServerRuntime {
    manager: Option<HelperManager>,
    fallback: ManagerSnapshot,
}

impl ServerRuntime {
    /// Starts the background helper manager unless this is a fixed snapshot or test.
    pub fn start(options: &Options) -> Self {
        let fallback = standalone_snapshot("No helpers paired");
        if options.at.is_some() || cfg!(test) {
            return Self {
                manager: None,
                fallback,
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
                eprintln!("Glance: helper manager failed to start: {error}");
                let mut fallback = standalone_snapshot("Helper service unavailable");
                fallback.pairing_status = "Helper service unavailable".to_owned();
                return Self {
                    manager: None,
                    fallback,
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

    /// Copies the current state into the Slint properties.
    pub fn sync_to_ui(&self, ui: &GlanceApp) {
        apply_snapshot(ui, &self.snapshot());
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

fn standalone_snapshot(status: &str) -> ManagerSnapshot {
    ManagerSnapshot {
        helpers: Vec::new(),
        discovered: Vec::new(),
        selected: None,
        selected_index: 0,
        selected_count: 0,
        server: placeholder_server_view(),
        alerts: Vec::new(),
        home_alert: String::new(),
        pairing_status: status.to_owned(),
        pairing_busy: false,
        permissions: Permissions::default(),
    }
}

fn scan_qr(handle: &ManagerHandle) {
    #[cfg(target_os = "android")]
    {
        let handle = handle.clone();
        crate::permissions::request_permission(
            crate::permissions::Permission::Camera,
            move |outcome| {
                if !outcome.granted {
                    let _ = handle.note("Camera permission is needed to scan the QR code");
                    return;
                }
                if crate::android_bridge::start_qr_scanner() {
                    let _ = handle.note("Point the camera at the helper's pairing QR code");
                } else {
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
    ui.set_permission_view(snapshot.permissions.view);
    ui.set_permission_media(snapshot.permissions.media);
    ui.set_permission_actions(snapshot.permissions.actions);
    ui.set_home_alert(SharedString::from(snapshot.home_alert.as_str()));
    ui.set_home_alert_active(!snapshot.home_alert.is_empty());
}
