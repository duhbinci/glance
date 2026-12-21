//! Android permission state, user-visible requests, first-launch setup and location fixes.
//!
//! The Android activity owns the system dialogs. Rust keeps the pending callbacks
//! and the last known granted/denied state, and rewrites a small file in the app's
//! private data directory so the first-launch prompt is only shown once.

use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
#[cfg(any(target_os = "android", test))]
use std::sync::atomic::AtomicBool;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

const STORE_HEADER: &str = "glance-permissions-v1";
#[cfg(target_os = "android")]
const STORE_FILE: &str = "permissions.txt";

/// An Android capability Glance asks the user for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Permission {
    /// Approximate and precise location for local weather.
    Location,
    /// Read-only access to the phone's calendars.
    CalendarRead,
    /// Camera access for pairing by QR code.
    Camera,
    /// Notification permission on Android 13 and newer.
    Notifications,
}

impl Permission {
    /// All permissions in first-launch request order.
    pub const ALL: [Self; 4] = [
        Self::Location,
        Self::CalendarRead,
        Self::Camera,
        Self::Notifications,
    ];

    /// A short human-readable name for UI and logs.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Location => "Location",
            Self::CalendarRead => "Calendar",
            Self::Camera => "Camera",
            Self::Notifications => "Notifications",
        }
    }

    /// Android manifest permission names requested together for this capability.
    pub const fn android_names(self) -> &'static [&'static str] {
        match self {
            Self::Location => &[
                "android.permission.ACCESS_COARSE_LOCATION",
                "android.permission.ACCESS_FINE_LOCATION",
            ],
            Self::CalendarRead => &["android.permission.READ_CALENDAR"],
            Self::Camera => &["android.permission.CAMERA"],
            Self::Notifications => &["android.permission.POST_NOTIFICATIONS"],
        }
    }

    #[cfg(target_os = "android")]
    fn request_group(self) -> String {
        self.android_names().join(",")
    }
}

/// Current status of one permission.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PermissionStatus {
    /// Never requested and not granted.
    Unknown,
    /// The user granted the capability.
    Granted,
    /// The user refused it or revoked it in Android settings.
    Denied,
    /// Not needed on this Android version (for example notifications before API 33).
    NotRequired,
}

impl PermissionStatus {
    /// Human-readable status for the Permissions UI.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Unknown => "Not asked",
            Self::Granted => "Granted",
            Self::Denied => "Denied",
            Self::NotRequired => "Not needed",
        }
    }

    /// True only when the capability is usable.
    pub const fn is_granted(self) -> bool {
        matches!(self, Self::Granted)
    }

    fn key(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Granted => "granted",
            Self::Denied => "denied",
            Self::NotRequired => "not-required",
        }
    }

    fn parse(text: &str) -> Self {
        match text.trim() {
            "granted" => Self::Granted,
            "denied" => Self::Denied,
            "not-required" => Self::NotRequired,
            _ => Self::Unknown,
        }
    }
}

/// Snapshot of every permission shown in Settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PermissionSnapshot {
    /// Location, requested as coarse plus fine.
    pub location: PermissionStatus,
    /// Calendar read access.
    pub calendar: PermissionStatus,
    /// Camera access for QR pairing.
    pub camera: PermissionStatus,
    /// Notification permission on API 33+.
    pub notifications: PermissionStatus,
}

impl Default for PermissionSnapshot {
    fn default() -> Self {
        Self {
            location: PermissionStatus::Unknown,
            calendar: PermissionStatus::Unknown,
            camera: PermissionStatus::Unknown,
            notifications: PermissionStatus::Unknown,
        }
    }
}

impl PermissionSnapshot {
    /// Returns the status for one permission.
    pub const fn status(self, permission: Permission) -> PermissionStatus {
        match permission {
            Permission::Location => self.location,
            Permission::CalendarRead => self.calendar,
            Permission::Camera => self.camera,
            Permission::Notifications => self.notifications,
        }
    }

    /// Updates one permission in place.
    pub fn set(&mut self, permission: Permission, status: PermissionStatus) {
        match permission {
            Permission::Location => self.location = status,
            Permission::CalendarRead => self.calendar = status,
            Permission::Camera => self.camera = status,
            Permission::Notifications => self.notifications = status,
        }
    }

    /// True when any permission the user can grant is missing.
    pub fn has_missing(self) -> bool {
        Permission::ALL
            .into_iter()
            .any(|permission| self.status(permission) == PermissionStatus::Denied)
    }
}

/// The answer to one permission request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PermissionOutcome {
    /// The permission that was requested.
    pub permission: Permission,
    /// The resulting status.
    pub status: PermissionStatus,
}

impl PermissionOutcome {
    /// True when the capability became usable.
    pub const fn granted(self) -> bool {
        self.status.is_granted()
    }
}

/// A coarse coordinates fix from the phone.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LocationFix {
    /// Latitude in degrees.
    pub latitude: f64,
    /// Longitude in degrees.
    pub longitude: f64,
}

impl fmt::Display for LocationFix {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{:.4}, {:.4}", self.latitude, self.longitude)
    }
}

type PermissionCallback = Box<dyn FnOnce(PermissionOutcome) + Send + 'static>;
type LocationCallback = Box<dyn FnOnce(Result<LocationFix, String>) + Send + 'static>;

struct PendingRequest {
    permission: Permission,
    callback: PermissionCallback,
}

#[derive(Clone, Copy, Debug, Default)]
struct StoredState {
    snapshot: PermissionSnapshot,
    first_launch_requested: bool,
}

static NEXT_REQUEST_ID: AtomicI32 = AtomicI32::new(1);
static PENDING: OnceLock<Mutex<HashMap<i32, PendingRequest>>> = OnceLock::new();
static LOCATION_PENDING: OnceLock<Mutex<HashMap<i32, LocationCallback>>> = OnceLock::new();
static STATE: OnceLock<Mutex<StoredState>> = OnceLock::new();
#[cfg(target_os = "android")]
static FIRST_LAUNCH_RUNNING: AtomicBool = AtomicBool::new(false);

fn pending() -> &'static Mutex<HashMap<i32, PendingRequest>> {
    PENDING.get_or_init(|| Mutex::new(HashMap::new()))
}

fn location_pending() -> &'static Mutex<HashMap<i32, LocationCallback>> {
    LOCATION_PENDING.get_or_init(|| Mutex::new(HashMap::new()))
}

fn state() -> &'static Mutex<StoredState> {
    STATE.get_or_init(|| Mutex::new(load_state(store_path().as_deref())))
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn next_request_id() -> i32 {
    let id = NEXT_REQUEST_ID.fetch_add(1, Ordering::Relaxed);
    if id == i32::MAX {
        NEXT_REQUEST_ID.store(1, Ordering::Relaxed);
    }
    id.max(1)
}

/// Current status of every permission.
///
/// On Android this queries the operating system so revocations made in system
/// settings are reflected immediately. Desktop builds return the stored state.
pub fn snapshot() -> PermissionSnapshot {
    #[cfg(target_os = "android")]
    {
        let mut fresh = current_state();
        let sdk = platform_sdk_int();
        for permission in Permission::ALL {
            let status = if permission == Permission::Notifications && sdk < 33 {
                PermissionStatus::NotRequired
            } else {
                query_permission(permission).unwrap_or_else(|| current_state().status(permission))
            };
            fresh.set(permission, status);
        }
        store_snapshot(fresh);
        fresh
    }
    #[cfg(not(target_os = "android"))]
    {
        current_state()
    }
}

fn current_state() -> PermissionSnapshot {
    lock(state()).snapshot
}

fn store_snapshot(fresh: PermissionSnapshot) {
    let changed = {
        let mut stored = lock(state());
        if stored.snapshot == fresh {
            false
        } else {
            stored.snapshot = fresh;
            true
        }
    };
    if changed {
        save_state();
    }
}

/// True once the first-launch permission pass has been started.
pub fn first_launch_done() -> bool {
    lock(state()).first_launch_requested
}

/// Marks the first-launch permission pass as shown and persists it.
#[cfg(any(target_os = "android", test))]
pub fn mark_first_launch_started() {
    let changed = {
        let mut stored = lock(state());
        if stored.first_launch_requested {
            false
        } else {
            stored.first_launch_requested = true;
            true
        }
    };
    if changed {
        save_state();
    }
}

fn register(request_id: i32, permission: Permission, callback: PermissionCallback) {
    lock(pending()).insert(
        request_id,
        PendingRequest {
            permission,
            callback,
        },
    );
}

/// Completes a pending permission request. Returns false when the id is not waiting.
pub fn complete_permission(request_id: i32, granted: bool) -> bool {
    let Some(request) = lock(pending()).remove(&request_id) else {
        return false;
    };
    let status = if request.permission == Permission::Notifications && platform_sdk_int() < 33 {
        PermissionStatus::NotRequired
    } else if granted {
        PermissionStatus::Granted
    } else {
        PermissionStatus::Denied
    };
    let mut updated = current_state();
    updated.set(request.permission, status);
    store_snapshot(updated);
    (request.callback)(PermissionOutcome {
        permission: request.permission,
        status,
    });
    true
}

/// Requests one permission and calls `callback` with the result.
///
/// Location requests coarse and fine location together. If the user chooses
/// approximate-only, location still counts as granted because weather only
/// needs the rounded coarse fix. On desktop, or when the activity is not ready,
/// the callback receives `Denied` immediately.
pub fn request_permission(
    permission: Permission,
    callback: impl FnOnce(PermissionOutcome) + Send + 'static,
) {
    let _ = request_permission_inner(permission, callback, true);
}

/// Shared by [`request_permission`] and the first-launch pass. Returns false when the
/// request never reached the activity (so no dialog can have appeared). In that case
/// the callback runs with `Denied` only when `deny_on_fail` is set, otherwise it is dropped.
fn request_permission_inner(
    permission: Permission,
    callback: impl FnOnce(PermissionOutcome) + Send + 'static,
    deny_on_fail: bool,
) -> bool {
    if permission == Permission::Notifications && platform_sdk_int() < 33 {
        let mut updated = current_state();
        updated.set(permission, PermissionStatus::NotRequired);
        store_snapshot(updated);
        callback(PermissionOutcome {
            permission,
            status: PermissionStatus::NotRequired,
        });
        return true;
    }
    let id = next_request_id();
    register(id, permission, Box::new(callback));
    let queued = platform_request(id, permission);
    if !queued {
        if deny_on_fail {
            complete_permission(id, false);
        } else {
            lock(pending()).remove(&id);
        }
    }
    queued
}

/// Requests the current coarse location, asking for location permission first when needed.
pub fn request_location(callback: impl FnOnce(Result<LocationFix, String>) + Send + 'static) {
    if snapshot().location == PermissionStatus::Granted {
        start_location(callback);
        return;
    }
    request_permission(Permission::Location, move |outcome| {
        if outcome.granted() {
            start_location(callback);
        } else {
            callback(Err(
                "Location permission is needed for local weather".to_owned()
            ));
        }
    });
}

fn start_location(callback: impl FnOnce(Result<LocationFix, String>) + Send + 'static) {
    let id = next_request_id();
    lock(location_pending()).insert(id, Box::new(callback) as LocationCallback);
    if !platform_request_location(id) {
        complete_location(id, Err("Location needs the Android app".to_owned()));
    }
}

/// Completes a pending location request. Returns false when the id is not waiting.
pub fn complete_location(request_id: i32, result: Result<LocationFix, String>) -> bool {
    let Some(callback) = lock(location_pending()).remove(&request_id) else {
        return false;
    };
    callback(result);
    true
}

/// Runs the one-time first-launch permission pass on Android.
///
/// Each permission is requested in order, and `on_change` receives the refreshed
/// snapshot after every answer. `on_change` should update the UI and can start
/// the location and weather flow when location becomes granted. On desktop this
/// is a no-op.
pub fn start_first_launch(on_change: Arc<dyn Fn(PermissionSnapshot) + Send + Sync + 'static>) {
    #[cfg(target_os = "android")]
    {
        if first_launch_done() || FIRST_LAUNCH_RUNNING.swap(true, Ordering::SeqCst) {
            return;
        }
        let sdk = platform_sdk_int();
        let queue: Vec<Permission> = Permission::ALL
            .into_iter()
            .filter(|permission| *permission != Permission::Notifications || sdk >= 33)
            .collect();
        request_next_first_launch(queue, 0, on_change);
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = on_change;
    }
}

#[cfg(target_os = "android")]
fn request_next_first_launch(
    queue: Vec<Permission>,
    index: usize,
    on_change: Arc<dyn Fn(PermissionSnapshot) + Send + Sync + 'static>,
) {
    let Some(&permission) = queue.get(index) else {
        on_change(snapshot());
        return;
    };
    let queued = request_permission_inner(
        permission,
        move |_outcome| {
            on_change(snapshot());
            request_next_first_launch(queue, index + 1, on_change);
        },
        false,
    );
    if queued {
        // A dialog was handed to the activity, so the pass counts as shown.
        mark_first_launch_started();
    } else if index == 0 {
        // The activity was not ready: nothing was shown, so allow a later retry.
        FIRST_LAUNCH_RUNNING.store(false, Ordering::SeqCst);
    } else {
        eprintln!(
            "Glance: first-launch pass stopped before {}",
            permission.label()
        );
    }
}

/// Opens this app's page in Android system settings so refused permissions can be changed.
pub fn open_app_settings() -> bool {
    #[cfg(target_os = "android")]
    {
        platform_open_app_settings()
    }
    #[cfg(not(target_os = "android"))]
    {
        false
    }
}

/// True on Android where permission dialogs are available.
pub const fn permissions_supported() -> bool {
    cfg!(target_os = "android")
}

fn store_path() -> Option<PathBuf> {
    #[cfg(target_os = "android")]
    {
        crate::platform::files_dir().map(|dir| dir.join(STORE_FILE))
    }
    #[cfg(not(target_os = "android"))]
    {
        None
    }
}

fn load_state(path: Option<&Path>) -> StoredState {
    let Some(path) = path else {
        return StoredState::default();
    };
    match fs::read_to_string(path) {
        Ok(text) => decode_state(&text).unwrap_or_default(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => StoredState::default(),
        Err(error) => {
            eprintln!("Glance: could not read permission state: {error}");
            StoredState::default()
        }
    }
}

fn save_state() {
    let Some(path) = store_path() else {
        return;
    };
    let text = {
        let stored = lock(state());
        encode_state(*stored)
    };
    if let Err(error) = crate::storage::write_atomic(&path, &text) {
        eprintln!("Glance: could not save permission state: {error}");
    }
}

fn encode_state(state: StoredState) -> String {
    let mut text = String::from(STORE_HEADER);
    text.push('\n');
    text.push_str(&format!(
        "first_launch={}\n",
        if state.first_launch_requested { 1 } else { 0 }
    ));
    text.push_str(&format!("location={}\n", state.snapshot.location.key()));
    text.push_str(&format!("calendar={}\n", state.snapshot.calendar.key()));
    text.push_str(&format!("camera={}\n", state.snapshot.camera.key()));
    text.push_str(&format!(
        "notifications={}\n",
        state.snapshot.notifications.key()
    ));
    text
}

fn decode_state(text: &str) -> Option<StoredState> {
    let mut lines = text.lines();
    if lines.next()?.trim() != STORE_HEADER {
        return None;
    }
    let mut state = StoredState::default();
    for line in lines {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        match key.trim() {
            "first_launch" => state.first_launch_requested = value.trim() == "1",
            "location" => state.snapshot.location = PermissionStatus::parse(value),
            "calendar" => state.snapshot.calendar = PermissionStatus::parse(value),
            "camera" => state.snapshot.camera = PermissionStatus::parse(value),
            "notifications" => state.snapshot.notifications = PermissionStatus::parse(value),
            _ => {}
        }
    }
    Some(state)
}

#[cfg(target_os = "android")]
fn query_permission(permission: Permission) -> Option<PermissionStatus> {
    let mut any = false;
    for name in permission.android_names() {
        match platform_has_permission(name) {
            Some(true) => any = true,
            Some(false) => {}
            None => return None,
        }
    }
    Some(if any {
        PermissionStatus::Granted
    } else {
        PermissionStatus::Denied
    })
}

#[cfg(target_os = "android")]
fn platform_sdk_int() -> i32 {
    let Ok(vm) = jni::JavaVM::singleton() else {
        return 33;
    };
    vm.attach_current_thread(|env| -> jni::errors::Result<i32> {
        let class = crate::android_bridge::activity_class_for(env)?;
        let value =
            env.call_static_method(class, jni::jni_str!("sdkInt"), jni::jni_sig!("()I"), &[])?;
        value.i()
    })
    .unwrap_or(33)
}

#[cfg(target_os = "android")]
fn platform_has_permission(name: &str) -> Option<bool> {
    let vm = jni::JavaVM::singleton().ok()?;
    vm.attach_current_thread(|env| -> jni::errors::Result<bool> {
        let class = crate::android_bridge::activity_class_for(env)?;
        let argument = env.new_string(name)?;
        let value = env.call_static_method(
            class,
            jni::jni_str!("hasPermission"),
            jni::jni_sig!("(Ljava/lang/String;)Z"),
            &[jni::JValue::Object(&argument)],
        )?;
        value.z()
    })
    .ok()
}

#[cfg(target_os = "android")]
fn platform_open_app_settings() -> bool {
    let Ok(vm) = jni::JavaVM::singleton() else {
        return false;
    };
    vm.attach_current_thread(|env| -> jni::errors::Result<bool> {
        let class = crate::android_bridge::activity_class_for(env)?;
        let value = env.call_static_method(
            class,
            jni::jni_str!("openAppSettings"),
            jni::jni_sig!("()Z"),
            &[],
        )?;
        value.z()
    })
    .unwrap_or(false)
}

#[cfg(not(target_os = "android"))]
fn platform_sdk_int() -> i32 {
    0
}

#[cfg(not(target_os = "android"))]
fn platform_request(_request_id: i32, _permission: Permission) -> bool {
    false
}

#[cfg(target_os = "android")]
fn platform_request(request_id: i32, permission: Permission) -> bool {
    let Ok(vm) = jni::JavaVM::singleton() else {
        eprintln!("Glance: Java VM is not ready for permission requests");
        return false;
    };
    let group = permission.request_group();
    let result = vm.attach_current_thread(|env| -> jni::errors::Result<bool> {
        let class = crate::android_bridge::activity_class_for(env)?;
        let name = env.new_string(group)?;
        let value = env.call_static_method(
            class,
            jni::jni_str!("requestPermission"),
            jni::jni_sig!("(Ljava/lang/String;I)Z"),
            &[jni::JValue::Object(&name), jni::JValue::Int(request_id)],
        )?;
        value.z()
    });
    match result {
        Ok(queued) => queued,
        Err(error) => {
            eprintln!("Glance: permission bridge failed: {error}");
            false
        }
    }
}

#[cfg(not(target_os = "android"))]
fn platform_request_location(_request_id: i32) -> bool {
    false
}

#[cfg(target_os = "android")]
fn platform_request_location(request_id: i32) -> bool {
    let Ok(vm) = jni::JavaVM::singleton() else {
        eprintln!("Glance: Java VM is not ready for location requests");
        return false;
    };
    let result = vm.attach_current_thread(|env| -> jni::errors::Result<bool> {
        let class = crate::android_bridge::activity_class_for(env)?;
        let value = env.call_static_method(
            class,
            jni::jni_str!("requestLocation"),
            jni::jni_sig!("(I)Z"),
            &[jni::JValue::Int(request_id)],
        )?;
        value.z()
    });
    match result {
        Ok(queued) => queued,
        Err(error) => {
            eprintln!("Glance: location bridge failed: {error}");
            false
        }
    }
}

/// Called by [`GlanceActivity.onRequestPermissionsResult`].
#[cfg(target_os = "android")]
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_duhbinci_glance_GlanceActivity_nativeOnPermissionResult<'local>(
    mut unowned_env: jni::EnvUnowned<'local>,
    _activity: jni::objects::JObject<'local>,
    request_id: jni::sys::jint,
    granted: jni::sys::jboolean,
) {
    unowned_env
        .with_env(|_env| -> jni::errors::Result<()> {
            complete_permission(request_id, granted);
            Ok(())
        })
        .resolve::<jni::errors::ThrowRuntimeExAndDefault>();
}

/// Called by [`GlanceActivity`] when a location lookup completes.
#[cfg(target_os = "android")]
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_duhbinci_glance_GlanceActivity_nativeOnLocationResult<'local>(
    mut unowned_env: jni::EnvUnowned<'local>,
    _activity: jni::objects::JObject<'local>,
    request_id: jni::sys::jint,
    ok: jni::sys::jboolean,
    latitude: jni::sys::jdouble,
    longitude: jni::sys::jdouble,
    error: jni::objects::JString<'local>,
) {
    unowned_env
        .with_env(|_env| -> jni::errors::Result<()> {
            let result = if ok {
                Ok(LocationFix {
                    latitude,
                    longitude,
                })
            } else {
                let message = error
                    .try_to_string(_env)
                    .unwrap_or_else(|_| "Location unavailable".to_owned());
                Err(message)
            };
            complete_location(request_id, result);
            Ok(())
        })
        .resolve::<jni::errors::ThrowRuntimeExAndDefault>();
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn permission_names_cover_the_manifest() {
        assert_eq!(
            Permission::Location.android_names(),
            &[
                "android.permission.ACCESS_COARSE_LOCATION",
                "android.permission.ACCESS_FINE_LOCATION"
            ]
        );
        assert_eq!(
            Permission::CalendarRead.android_names(),
            &["android.permission.READ_CALENDAR"]
        );
        assert_eq!(
            Permission::Camera.android_names(),
            &["android.permission.CAMERA"]
        );
        assert_eq!(
            Permission::Notifications.android_names(),
            &["android.permission.POST_NOTIFICATIONS"]
        );
    }

    #[test]
    fn state_round_trips_through_text() {
        let original = StoredState {
            snapshot: PermissionSnapshot {
                location: PermissionStatus::Granted,
                calendar: PermissionStatus::Denied,
                camera: PermissionStatus::Unknown,
                notifications: PermissionStatus::NotRequired,
            },
            first_launch_requested: true,
        };
        let text = encode_state(original);
        let decoded = decode_state(&text).unwrap();
        assert_eq!(decoded.snapshot, original.snapshot);
        assert!(decoded.first_launch_requested);
        assert!(decode_state("wrong header\n").is_none());
    }

    #[test]
    fn late_callback_answers_the_rust_request() {
        let answered = Arc::new(AtomicBool::new(false));
        let outcome = Arc::new(Mutex::new(None));
        let id = 9_001;
        let answered_clone = Arc::clone(&answered);
        let outcome_clone = Arc::clone(&outcome);
        register(
            id,
            Permission::Location,
            Box::new(move |result| {
                answered_clone.store(true, Ordering::SeqCst);
                *outcome_clone.lock().unwrap() = Some(result);
            }),
        );
        assert!(complete_permission(id, true));
        assert!(answered.load(Ordering::SeqCst));
        assert_eq!(
            (*outcome.lock().unwrap()).unwrap().status,
            PermissionStatus::Granted
        );
        assert!(!complete_permission(id, false));
    }

    #[test]
    fn location_callback_returns_a_fix_or_error() {
        let answered = Arc::new(AtomicBool::new(false));
        let outcome = Arc::new(Mutex::new(None));
        let id = 9_002;
        let answered_clone = Arc::clone(&answered);
        let outcome_clone = Arc::clone(&outcome);
        lock(location_pending()).insert(
            id,
            Box::new(move |result| {
                answered_clone.store(true, Ordering::SeqCst);
                *outcome_clone.lock().unwrap() = Some(result);
            }),
        );
        assert!(complete_location(
            id,
            Ok(LocationFix {
                latitude: 27.7,
                longitude: 85.3,
            })
        ));
        assert!(answered.load(Ordering::SeqCst));
        let guard = outcome.lock().unwrap();
        let fix = guard.as_ref().unwrap().as_ref().unwrap();
        assert_eq!(fix.latitude, 27.7);
        assert_eq!(fix.longitude, 85.3);
        assert!(!complete_location(id, Err("done".to_owned())));
    }

    #[test]
    fn desktop_request_denies_immediately_without_hanging() {
        let outcome = Arc::new(Mutex::new(None));
        let outcome_clone = Arc::clone(&outcome);
        request_permission(Permission::CalendarRead, move |result| {
            *outcome_clone.lock().unwrap() = Some(result);
        });
        let result = (*outcome.lock().unwrap()).unwrap();
        assert_eq!(result.permission, Permission::CalendarRead);
        assert_eq!(result.status, PermissionStatus::Denied);
    }
}
