//! Calendar account settings screen, encrypted credential vault and sign-in flows.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use glance_calendar::{
    AccountRow, AppSettings, CalendarError, CalendarRow, CredentialVault, MicrosoftSignInStart,
    SecretString, SettingsView, SyncReport, TimeRange, add_caldav_account_checked, add_ics_account,
    add_microsoft_account, begin_microsoft_sign_in, remove_account, set_calendar_prefs, sync_all,
};
use glance_core::Timestamp;
use slint::{Color, ComponentHandle, ModelRc, SharedString, Timer, TimerMode, VecModel};

use crate::GlanceApp;
use crate::calendar_source::{DeviceSnapshot, SnapshotFetcher};
use crate::cli::Options;
use crate::secret_store::{SecretStore, default_secret_store};
use crate::ui::{AccountRowData, CalendarRowData};

const ACCOUNT_FILE: &str = "calendar-accounts.json";
const VAULT_DIR: &str = "calendar-vault";
const CALENDAR_SYNC_DAYS: i64 = 30;
const SIGN_IN_TIMEOUT_SECONDS: i64 = 600;

static OAUTH_REDIRECT: OnceLock<Mutex<Option<String>>> = OnceLock::new();

fn pending_redirect_slot() -> &'static Mutex<Option<String>> {
    OAUTH_REDIRECT.get_or_init(|| Mutex::new(None))
}

/// Stores an OAuth redirect received by the Android activity. Bounded and never logged.
pub fn store_oauth_redirect(url: &str) -> bool {
    if url.len() > 8192 || !url.starts_with("glance://oauth/") || url.chars().any(char::is_control)
    {
        return false;
    }
    let slot = pending_redirect_slot();
    let mut guard = slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    *guard = Some(url.to_owned());
    true
}

fn take_oauth_redirect() -> Option<String> {
    let slot = pending_redirect_slot();
    let mut guard = slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    guard.take()
}

#[cfg(target_os = "android")]
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_duhbinci_glance_GlanceActivity_nativeOnOAuthRedirect<'local>(
    mut unowned_env: jni::EnvUnowned<'local>,
    _activity: jni::objects::JObject<'local>,
    url: jni::objects::JString<'local>,
) {
    unowned_env
        .with_env(|env| -> jni::errors::Result<()> {
            let text = url.try_to_string(env)?;
            let _ = store_oauth_redirect(&text);
            Ok(())
        })
        .resolve::<jni::errors::ThrowRuntimeExAndDefault>();
}

#[cfg(target_os = "android")]
fn open_browser(url: &str) -> bool {
    if url.len() > 8192 || url.chars().any(char::is_control) {
        return false;
    }
    let Ok(vm) = jni::JavaVM::singleton() else {
        return false;
    };
    let result = vm.attach_current_thread(|env| -> jni::errors::Result<bool> {
        let string = env.new_string(url)?;
        let class = crate::android_bridge::activity_class_for(env)?;
        let value = env.call_static_method(
            class,
            jni::jni_str!("openSignIn"),
            jni::jni_sig!("(Ljava/lang/String;)Z"),
            &[jni::JValue::Object(&string)],
        )?;
        value.z()
    });
    match result {
        Ok(launched) => launched,
        Err(error) => {
            eprintln!("Glance: browser sign-in bridge failed: {error}");
            false
        }
    }
}

#[cfg(not(target_os = "android"))]
fn open_browser(_url: &str) -> bool {
    false
}

/// Credential vault backed by the platform SecretStore file, one encrypted map for all calendars.
///
/// Every call reads or writes the file, which may take long, so use it off the UI thread: through
/// [`AccountRuntime::with_vault`] or on the sync worker. It keeps no copy, so two of them never
/// undo each other's changes.
#[derive(Debug)]
pub(crate) struct CalendarVault {
    dir: PathBuf,
}

/// Held during a change, so sync and the secret thread cannot both start from the same old map.
static VAULT_CHANGE: Mutex<()> = Mutex::new(());

impl CalendarVault {
    fn open(dir: &Path) -> Self {
        Self {
            dir: dir.to_path_buf(),
        }
    }

    fn file(&self) -> Box<dyn SecretStore> {
        let _ = std::fs::create_dir_all(&self.dir);
        default_secret_store(&self.dir)
    }

    fn read(&self) -> Result<HashMap<String, String>, CalendarError> {
        let text = self
            .file()
            .load()
            .map_err(|error| CalendarError::Storage(error.to_string()))?;
        let Some(text) = text else {
            return Ok(HashMap::new());
        };
        if text.len() > 256 * 1024 {
            return Err(CalendarError::TooLarge);
        }
        serde_json::from_str(&text)
            .map_err(|_| CalendarError::Storage("credential vault is invalid".to_owned()))
    }

    fn change(&self, edit: impl FnOnce(&mut HashMap<String, String>)) -> Result<(), CalendarError> {
        let _change = VAULT_CHANGE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut entries = self.read()?;
        edit(&mut entries);
        let text = serde_json::to_string(&entries)
            .map_err(|_| CalendarError::Storage("cannot encode credential vault".to_owned()))?;
        self.file()
            .save(&text)
            .map_err(|error| CalendarError::Storage(error.to_string()))
    }
}

impl CredentialVault for CalendarVault {
    fn store(&mut self, account_id: &str, secret: &SecretString) -> Result<(), CalendarError> {
        self.change(|entries| {
            entries.insert(account_id.to_owned(), secret.as_str().to_owned());
        })
    }

    fn load(&self, account_id: &str) -> Result<Option<SecretString>, CalendarError> {
        Ok(self.read()?.remove(account_id).map(SecretString::new))
    }

    fn remove(&mut self, account_id: &str) -> Result<(), CalendarError> {
        self.change(|entries| {
            entries.remove(account_id);
        })
    }
}

/// Brings the account changes a background job made (`base` to `after`) into the settings, which
/// the user may have edited meanwhile. Their edits win over the job's.
fn merge_accounts(current: &mut AppSettings, base: &AppSettings, after: AppSettings) {
    current.accounts.retain(|account| {
        base.account(&account.id).is_none() || after.account(&account.id).is_some()
    });
    for mut account in after.accounts {
        let Some(old) = base.account(&account.id) else {
            if current.account(&account.id).is_none()
                && let Err(error) = current.add_account(account)
            {
                crate::logs::record("calendar", message_for_error(&error));
            }
            continue;
        };
        // Gone from `current`: the user removed it.
        let Some(mine) = current.account_mut(&account.id) else {
            continue;
        };
        if mine.label != old.label {
            account.label.clone_from(&mine.label);
        }
        if mine.enabled != old.enabled {
            account.enabled = mine.enabled;
        }
        if mine.calendars != old.calendars {
            account.calendars.clone_from(&mine.calendars);
        }
        *mine = account;
    }
}

/// Runs `job` on the secret thread with a copy of the settings and the vault. Back on the UI
/// thread its account changes are merged in, then `done` runs with its result, or with `None` if
/// the job was lost. Jobs run in the order they were submitted.
fn with_vault<T: Send + 'static>(
    ui: &GlanceApp,
    state: &Rc<RefCell<AccountState>>,
    job: impl FnOnce(&mut AppSettings, &mut CalendarVault) -> T + Send + 'static,
    done: impl FnOnce(&GlanceApp, Option<T>) + 'static,
) {
    let (base, dir) = {
        let state = state.borrow();
        (state.settings.clone(), state.vault_dir())
    };
    let mut after = base.clone();
    let state = state.clone();
    let weak = ui.as_weak();
    let done = Rc::new(RefCell::new(Some(done)));
    let later = done.clone();
    let queued = crate::secret_jobs::submit(
        move || {
            let result = job(&mut after, &mut CalendarVault::open(&dir));
            (after, result)
        },
        move |outcome| {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            let result = outcome.map(|(after, result)| {
                merge_accounts(&mut state.borrow_mut().settings, &base, after);
                result
            });
            let done = later.borrow_mut().take();
            if let Some(done) = done {
                done(&ui, result);
            }
        },
    );
    if queued.is_err() {
        let done = done.borrow_mut().take();
        if let Some(done) = done {
            done(ui, None);
        }
    }
}

/// Shows the outcome of adding an account and saves the settings when it worked.
fn finish_add(
    ui: &GlanceApp,
    state: &Rc<RefCell<AccountState>>,
    added: Option<Result<String, CalendarError>>,
    message: &str,
) {
    let mut guard = state.borrow_mut();
    guard.adding = false;
    let added =
        added.unwrap_or_else(|| Err(CalendarError::Storage("secret storage stopped".to_owned())));
    match added {
        Ok(id) => {
            guard.selected_account = id;
            guard.message = message.to_owned();
            guard.select_default();
            guard.persist();
        }
        Err(error) => {
            let message = message_for_error(&error);
            crate::logs::record("calendar", &message);
            guard.message = message;
        }
    }
    apply_to_ui(ui, &guard);
}

struct PendingCaldav {
    label: String,
    server: String,
    username: String,
    password: String,
    receiver: std::sync::mpsc::Receiver<Result<Vec<glance_calendar::CalendarInfo>, String>>,
}

/// Outcome of a Microsoft token exchange run on a worker thread, delivered to the UI thread.
enum TokenExchange {
    /// The blocking HTTPS client could not be built.
    Unavailable(glance_calendar::HttpError),
    /// The exchange or token encoding failed.
    Failed(CalendarError),
    /// Serialized OAuth tokens ready to store in the vault.
    Tokens(String),
}

struct PendingSignIn {
    start: MicrosoftSignInStart,
    receiver: std::sync::mpsc::Receiver<TokenExchange>,
}

struct AccountState {
    path: PathBuf,
    settings: AppSettings,
    /// An account is being written to the vault; a second tap is ignored.
    adding: bool,
    selected_account: String,
    message: String,
    pending: Option<MicrosoftSignInStart>,
    pending_until: Option<i64>,
    pending_sign_in: Option<PendingSignIn>,
    pending_caldav: Option<PendingCaldav>,
    pending_sync:
        Option<std::sync::mpsc::Receiver<(AppSettings, Result<SyncReport, CalendarError>)>>,
    sign_in_url: String,
    read_only: bool,
    busy: bool,
    events: Vec<glance_calendar::Event>,
    /// Bumped by every "Sync now", so an older startup phone read is dropped.
    phone_generation: u64,
}

impl AccountState {
    fn vault_dir(&self) -> PathBuf {
        self.path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default()
            .join(VAULT_DIR)
    }

    fn persist(&mut self) {
        crate::calendar_cache::update_settings(&self.settings);
        if self.read_only {
            return;
        }
        if let Err(error) = self.settings.save(&self.path) {
            let message = error.to_string();
            crate::logs::record("calendar", &message);
            self.message = message;
        }
    }

    fn select_default(&mut self) {
        if self.selected_account.is_empty()
            || self.settings.account(&self.selected_account).is_none()
        {
            self.selected_account = self
                .settings
                .accounts
                .first()
                .map(|account| account.id.clone())
                .unwrap_or_default();
        }
    }
}

fn parse_color(text: &str) -> Color {
    let bytes = text.as_bytes();
    if bytes.len() == 7 && bytes[0] == b'#' {
        let parse =
            |slice: &[u8]| u8::from_str_radix(std::str::from_utf8(slice).unwrap_or(""), 16).ok();
        if let (Some(red), Some(green), Some(blue)) = (
            parse(&bytes[1..3]),
            parse(&bytes[3..5]),
            parse(&bytes[5..7]),
        ) {
            return Color::from_rgb_u8(red, green, blue);
        }
    }
    Color::from_rgb_u8(0x6b, 0x72, 0x80)
}

fn account_rows(view: &SettingsView) -> Vec<AccountRowData> {
    view.accounts
        .iter()
        .map(|row| AccountRowData {
            id: SharedString::from(row.id.as_str()),
            label: SharedString::from(row.label.as_str()),
            provider: SharedString::from(row.provider.as_str()),
            status: SharedString::from(row.status.as_str()),
            needs_sign_in: row.needs_sign_in,
            enabled: row.enabled,
        })
        .collect()
}

fn calendar_rows(rows: &[CalendarRow]) -> Vec<CalendarRowData> {
    rows.iter()
        .map(|row| CalendarRowData {
            account_id: SharedString::from(row.account_id.as_str()),
            calendar_id: SharedString::from(row.id.as_str()),
            name: SharedString::from(row.name.as_str()),
            color: parse_color(&row.color),
            hidden: row.hidden,
            include_on_home: row.include_on_home,
        })
        .collect()
}

fn selected_calendar_rows(state: &AccountState) -> Vec<CalendarRow> {
    let Some(account) = state.settings.account(&state.selected_account) else {
        return Vec::new();
    };
    account
        .calendars
        .iter()
        .map(|pref| CalendarRow {
            account_id: account.id.clone(),
            id: pref.calendar_id.clone(),
            name: pref.name.clone(),
            color: pref.color.clone().unwrap_or_default(),
            hidden: pref.hidden,
            include_on_home: pref.include_on_home,
        })
        .collect()
}

fn apply_to_ui(ui: &GlanceApp, state: &AccountState) {
    crate::calendar_cache::update_settings(&state.settings);
    let view = SettingsView::from_settings(&state.settings);
    ui.set_accounts(ModelRc::new(VecModel::from(account_rows(&view))));
    ui.set_calendars(ModelRc::new(VecModel::from(calendar_rows(
        &selected_calendar_rows(state),
    ))));
    ui.set_selected_account(SharedString::from(state.selected_account.as_str()));
    ui.set_status_message(SharedString::from(state.message.as_str()));
    ui.set_empty_hint(SharedString::from(
        "Tap Add Google account (Android's own screen), or sign in below.",
    ));
    ui.set_sign_in_pending(state.pending.is_some());
    ui.set_sign_in_url(SharedString::from(state.sign_in_url.as_str()));
    ui.set_busy(state.busy);
    ui.set_microsoft_client_id(SharedString::from(view.microsoft_client_id.as_str()));
}

fn message_for_error(error: &CalendarError) -> String {
    let mut text: String = error.to_string().chars().take(180).collect();
    if text.trim().is_empty() {
        text = "Calendar operation failed".to_owned();
    }
    text
}

const CALENDAR_COLORS: [&str; 6] = [
    "#c3262e", "#1e7a3a", "#3c5fc4", "#f2c230", "#7a4cc2", "#e0502e",
];

fn next_calendar_color(current: Option<&str>) -> &'static str {
    match current {
        Some(current) => {
            let index = CALENDAR_COLORS
                .iter()
                .position(|color| color.eq_ignore_ascii_case(current))
                .map_or(0, |index| (index + 1) % CALENDAR_COLORS.len());
            CALENDAR_COLORS[index]
        }
        None => CALENDAR_COLORS[0],
    }
}

fn phone_account_id(key: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in key.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("phone-{hash:016x}")
}

fn phone_account_label(label: &str) -> String {
    let cleaned: String = label
        .chars()
        .filter(|character| !character.is_control())
        .collect();
    let trimmed = cleaned.trim();
    let text = if trimmed.is_empty() {
        "Phone account"
    } else {
        trimmed
    };
    text.chars().take(64).collect()
}

/// Adds or refreshes accounts discovered in Android's CalendarContract so the settings screen can
/// hide, colour and exclude their calendars. Returns true when the settings changed.
fn sync_phone_accounts(
    settings: &mut AppSettings,
    snapshot: &DeviceSnapshot,
    now: Timestamp,
) -> bool {
    use crate::calendar_source::PermissionState;

    if snapshot.permission != PermissionState::Granted {
        return false;
    }
    let mut changed = false;
    for phone_account in &snapshot.accounts {
        let id = phone_account_id(&phone_account.id);
        let label = phone_account_label(&phone_account.label);
        if settings.account(&id).is_none() {
            let Ok(mut account) = glance_calendar::AccountSettings::device(&label) else {
                continue;
            };
            account.id = id.clone();
            if settings.add_account(account).is_err() {
                continue;
            }
            changed = true;
        }
        let calendars: Vec<glance_core::calendar::Calendar> = snapshot
            .calendars
            .iter()
            .filter(|calendar| calendar.account_id == phone_account.id)
            .cloned()
            .collect();
        if let Some(account) = settings.account_mut(&id) {
            if account.label != label {
                account.label = label;
                changed = true;
            }
            if !matches!(account.status, glance_calendar::AccountStatus::Ready { .. }) {
                account.status = glance_calendar::AccountStatus::Ready {
                    last_sync: Some(now),
                };
                changed = true;
            }
            for calendar in calendars {
                let color = format!("#{:06x}", calendar.color & 0x00ff_ffff);
                if let Some(pref) = account
                    .calendars
                    .iter_mut()
                    .find(|pref| pref.calendar_id == calendar.id)
                {
                    if pref.name != calendar.name {
                        pref.name = calendar.name.clone();
                        changed = true;
                    }
                    if pref.color.is_none() {
                        pref.color = Some(color);
                        changed = true;
                    }
                } else {
                    account.calendars.push(glance_calendar::CalendarPref {
                        calendar_id: calendar.id.clone(),
                        name: calendar.name.clone(),
                        color: Some(color),
                        hidden: calendar.hidden,
                        include_on_home: calendar.show_in_next_meeting,
                    });
                    changed = true;
                }
            }
        }
    }
    changed
}

fn sync_range(now: Timestamp) -> Option<TimeRange> {
    let start = Timestamp::from_second(now.as_second().saturating_sub(86_400)).ok()?;
    let end = Timestamp::from_second(
        now.as_second()
            .saturating_add(CALENDAR_SYNC_DAYS.saturating_mul(86_400)),
    )
    .ok()?;
    TimeRange::new(start, end).ok()
}

fn sync_message(report: &SyncReport) -> String {
    let failed = report.accounts.iter().filter(|account| !account.ok).count();
    if failed == 0 {
        format!(
            "Synced {} events from {} account(s)",
            report.events.len(),
            report.accounts.len()
        )
    } else {
        format!(
            "Synced {} events; {} account(s) need attention",
            report.events.len(),
            failed
        )
    }
}

/// Reads the phone calendars on a worker thread, then hands the result to `apply` on the UI
/// thread. `apply` gets `None` when the read could not run.
fn read_phone_snapshot(
    ui: &GlanceApp,
    state: &Rc<RefCell<AccountState>>,
    timer: &Rc<Timer>,
    now: Timestamp,
    mut apply: impl FnMut(&GlanceApp, &mut AccountState, Option<DeviceSnapshot>) + 'static,
) {
    let fetcher = SnapshotFetcher::new();
    fetcher.request(now);
    let timer_weak = Rc::downgrade(timer);
    let state = state.clone();
    let weak = ui.as_weak();
    timer.start(TimerMode::Repeated, Duration::from_millis(150), move || {
        let Some(ui) = weak.upgrade() else {
            if let Some(timer) = timer_weak.upgrade() {
                timer.stop();
            }
            return;
        };
        let Ok(mut guard) = state.try_borrow_mut() else {
            return;
        };
        // Checked before taking: an idle fetcher has already stored its result.
        let idle = fetcher.is_idle();
        let snapshot = fetcher.take();
        if snapshot.is_none() && !idle {
            return;
        }
        if let Some(timer) = timer_weak.upgrade() {
            timer.stop();
        }
        apply(&ui, &mut guard, snapshot);
    });
}

/// Syncs every account: network accounts on a worker thread, device-only lists inline.
fn run_sync(
    ui: &GlanceApp,
    state: &Rc<RefCell<AccountState>>,
    guard: &mut AccountState,
    sync_timer: &Rc<Timer>,
    now: Timestamp,
) {
    let Some(range) = sync_range(now) else {
        crate::logs::record("calendar", "Calendar sync range is out of bounds");
        guard.message = "Calendar sync range is out of bounds".to_owned();
        apply_to_ui(ui, guard);
        return;
    };
    // Accounts that reach the network are synced on a worker thread: a slow or wedged
    // calendar host must never block the UI thread. Device-only lists stay inline.
    let needs_network = guard.settings.accounts.iter().any(|account| {
        account.enabled && !matches!(account.provider, glance_calendar::ProviderKind::Device)
    });
    if !needs_network {
        // Device-only accounts have no credentials, so the vault is not read.
        let mut vault = CalendarVault::open(&guard.vault_dir());
        let result = match glance_calendar::BlockingHttpClient::new() {
            Ok(client) => Ok(sync_all(
                &mut guard.settings,
                &mut vault,
                &client,
                now,
                range,
            )),
            Err(error) => Err(CalendarError::Http(error)),
        };
        finish_sync(ui, guard, result);
        return;
    }
    guard.busy = true;
    apply_to_ui(ui, guard);
    let base = guard.settings.clone();
    let mut settings = base.clone();
    let vault_dir = guard.vault_dir();
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut vault = CalendarVault::open(&vault_dir);
        let result = match glance_calendar::BlockingHttpClient::new() {
            Ok(client) => Ok(sync_all(&mut settings, &mut vault, &client, now, range)),
            Err(error) => Err(CalendarError::Http(error)),
        };
        let _ = sender.send((settings, result));
    });
    guard.pending_sync = Some(receiver);
    let state = state.clone();
    let weak = ui.as_weak();
    let stop_timer = sync_timer.clone();
    sync_timer.start(TimerMode::Repeated, Duration::from_millis(150), move || {
        let Some(ui) = weak.upgrade() else {
            stop_timer.stop();
            return;
        };
        let Ok(mut guard) = state.try_borrow_mut() else {
            return;
        };
        let outcome = match guard.pending_sync.as_ref().map(|rx| rx.try_recv()) {
            None => return,
            Some(Ok(outcome)) => outcome,
            Some(Err(std::sync::mpsc::TryRecvError::Empty)) => return,
            Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) => {
                guard.pending_sync = None;
                guard.busy = false;
                crate::logs::record("calendar", "Calendar sync failed");
                guard.message = "Calendar sync failed".to_owned();
                apply_to_ui(&ui, &guard);
                stop_timer.stop();
                return;
            }
        };
        guard.pending_sync = None;
        guard.busy = false;
        let (settings, result) = outcome;
        merge_accounts(&mut guard.settings, &base, settings);
        finish_sync(&ui, &mut guard, result);
        stop_timer.stop();
    });
}

/// Applies a finished sync result to the account screen and the shared calendar cache.
fn finish_sync(
    ui: &GlanceApp,
    guard: &mut AccountState,
    result: Result<SyncReport, CalendarError>,
) {
    match result {
        Ok(report) => {
            guard.message = sync_message(&report);
            guard.events = report.events.clone();
            guard.persist();
            crate::calendar_cache::set_events(&guard.events, &guard.settings);
            crate::calendar_cache::request_refresh();
        }
        Err(error) => {
            let message = message_for_error(&error);
            crate::logs::record("calendar", &message);
            guard.message = message;
        }
    }
    apply_to_ui(ui, guard);
}

fn microsoft_exchange_config(
    settings: &AppSettings,
    account: &glance_calendar::AccountSettings,
) -> Result<glance_calendar::MicrosoftConfig, CalendarError> {
    match &account.config {
        glance_calendar::ProviderConfig::Microsoft {
            tenant,
            redirect_uri,
            ..
        } => glance_calendar::MicrosoftConfig::new(
            settings.microsoft_client_id(),
            if tenant.trim().is_empty() {
                glance_calendar::DEFAULT_MICROSOFT_TENANT.to_owned()
            } else {
                tenant.clone()
            },
            if redirect_uri.trim().is_empty() {
                glance_calendar::DEFAULT_MICROSOFT_REDIRECT_URI.to_owned()
            } else {
                redirect_uri.clone()
            },
        ),
        _ => Err(CalendarError::Storage(
            "account is not a Microsoft account".to_owned(),
        )),
    }
}

/// Network half of [`glance_calendar::complete_microsoft_sign_in`], run on a worker thread with
/// plain-data snapshots so the UI thread never blocks or shares the vault.
fn exchange_microsoft_tokens(
    client: &glance_calendar::BlockingHttpClient,
    settings: &AppSettings,
    pending: &MicrosoftSignInStart,
    redirect_url: &str,
    now: Timestamp,
) -> Result<String, CalendarError> {
    let account = settings
        .account(&pending.account_id)
        .cloned()
        .ok_or_else(|| CalendarError::Storage("account was not found".to_owned()))?;
    let config = microsoft_exchange_config(settings, &account)?;
    let code = glance_calendar::parse_redirect(redirect_url, pending.pkce.state())?;
    let tokens =
        glance_calendar::exchange_code(client, &config, &pending.pkce, code.code.as_str(), now)?;
    tokens.to_vault_json()
}

/// Applies a finished token exchange to the account screen. Tokens are stored first, off the UI
/// thread.
fn finish_microsoft_redirect(
    ui: &GlanceApp,
    state: &Rc<RefCell<AccountState>>,
    pending: MicrosoftSignInStart,
    outcome: TokenExchange,
) {
    let error = match outcome {
        TokenExchange::Unavailable(error) => {
            let message = message_for_error(&CalendarError::Http(error));
            crate::logs::record("calendar", &message);
            let mut guard = state.borrow_mut();
            guard.message = message;
            apply_to_ui(ui, &guard);
            return;
        }
        TokenExchange::Failed(error) => error,
        TokenExchange::Tokens(serialized) => {
            let id = pending.account_id;
            let job_id = id.clone();
            let state = state.clone();
            let handle = state.clone();
            with_vault(
                ui,
                &handle,
                move |_, vault| vault.store(&job_id, &SecretString::new(serialized)),
                move |ui, stored| {
                    let stored = stored.unwrap_or_else(|| {
                        Err(CalendarError::Storage("secret storage stopped".to_owned()))
                    });
                    match stored {
                        Ok(()) => finish_sign_in(ui, &mut state.borrow_mut(), &id),
                        Err(error) => fail_sign_in(ui, &mut state.borrow_mut(), &error),
                    }
                },
            );
            return;
        }
    };
    fail_sign_in(ui, &mut state.borrow_mut(), &error);
}

fn finish_sign_in(ui: &GlanceApp, guard: &mut AccountState, account_id: &str) {
    if let Some(account) = guard.settings.account_mut(account_id) {
        account.status = glance_calendar::AccountStatus::Ready { last_sync: None };
    }
    guard.pending = None;
    guard.pending_until = None;
    guard.sign_in_url.clear();
    guard.message = "Microsoft account signed in".to_owned();
    guard.selected_account = account_id.to_owned();
    guard.persist();
    guard.select_default();
    apply_to_ui(ui, guard);
}

fn fail_sign_in(ui: &GlanceApp, guard: &mut AccountState, error: &CalendarError) {
    guard.pending = None;
    guard.pending_until = None;
    let message = message_for_error(error);
    crate::logs::record("calendar", &message);
    guard.message = message;
    guard.select_default();
    apply_to_ui(ui, guard);
}

fn complete_microsoft_redirect(
    ui: &GlanceApp,
    state: &Rc<RefCell<AccountState>>,
    timer: &Rc<Timer>,
    redirect_url: &str,
) {
    let (pending, settings, in_flight) = {
        let Ok(guard) = state.try_borrow() else {
            return;
        };
        (
            guard.pending.clone(),
            guard.settings.clone(),
            guard.pending_sign_in.is_some(),
        )
    };
    let Some(pending) = pending else {
        if let Ok(mut guard) = state.try_borrow_mut() {
            crate::logs::record("calendar", "No Microsoft sign-in is waiting");
            guard.message = "No Microsoft sign-in is waiting".to_owned();
            apply_to_ui(ui, &guard);
        }
        return;
    };
    if in_flight {
        return;
    }
    let redirect_url = redirect_url.to_owned();
    let now = Timestamp::now();
    let worker_pending = pending.clone();
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let outcome = match glance_calendar::BlockingHttpClient::new() {
            Ok(client) => match exchange_microsoft_tokens(
                &client,
                &settings,
                &worker_pending,
                &redirect_url,
                now,
            ) {
                Ok(tokens) => TokenExchange::Tokens(tokens),
                Err(error) => TokenExchange::Failed(error),
            },
            Err(error) => TokenExchange::Unavailable(error),
        };
        let _ = sender.send(outcome);
    });
    if let Ok(mut guard) = state.try_borrow_mut() {
        guard.pending_sign_in = Some(PendingSignIn {
            start: pending,
            receiver,
        });
    }
    let timer_weak = Rc::downgrade(timer);
    let state = state.clone();
    let weak = ui.as_weak();
    timer.start(TimerMode::Repeated, Duration::from_millis(150), move || {
        let Some(ui) = weak.upgrade() else {
            if let Some(timer) = timer_weak.upgrade() {
                timer.stop();
            }
            return;
        };
        let Ok(mut guard) = state.try_borrow_mut() else {
            return;
        };
        let Some(pending) = guard.pending_sign_in.as_ref() else {
            if let Some(timer) = timer_weak.upgrade() {
                timer.stop();
            }
            return;
        };
        let outcome = match pending.receiver.try_recv() {
            Ok(outcome) => outcome,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => TokenExchange::Failed(
                CalendarError::SignInFailed("token exchange stopped".to_owned()),
            ),
        };
        let Some(pending) = guard.pending_sign_in.take() else {
            return;
        };
        drop(guard);
        finish_microsoft_redirect(&ui, &state, pending.start, outcome);
        if let Some(timer) = timer_weak.upgrade() {
            timer.stop();
        }
    });
}

fn start_poll(
    ui: &GlanceApp,
    state: Rc<RefCell<AccountState>>,
    timer: Rc<Timer>,
    sign_in_timer: Rc<Timer>,
) {
    let weak = ui.as_weak();
    let timer_handle = timer.clone();
    timer.start(TimerMode::Repeated, Duration::from_millis(500), move || {
        let Some(ui) = weak.upgrade() else {
            timer_handle.stop();
            return;
        };
        let Ok(guard) = state.try_borrow() else {
            // A sign-in or sync is using the state; retry on the next tick instead of losing the redirect.
            return;
        };
        let pending_until = guard.pending_until;
        let pending = guard.pending.is_some();
        drop(guard);
        if !pending {
            let _ = take_oauth_redirect();
            timer_handle.stop();
            return;
        }
        if pending_until.is_some_and(|until| Timestamp::now().as_second() > until) {
            let _ = take_oauth_redirect();
            if let Ok(mut guard) = state.try_borrow_mut() {
                guard.pending = None;
                guard.pending_until = None;
                guard.sign_in_url.clear();
                crate::logs::record("calendar", "Sign-in timed out; start again");
                guard.message = "Sign-in timed out; start again".to_owned();
                apply_to_ui(&ui, &guard);
            }
            timer_handle.stop();
            return;
        }
        if let Some(redirect) = take_oauth_redirect() {
            complete_microsoft_redirect(&ui, &state, &sign_in_timer, &redirect);
            timer_handle.stop();
        }
    });
}

/// Checks a CalDAV login and adds the account, both off the UI thread.
fn start_caldav_add(
    ui: &GlanceApp,
    state: &Rc<RefCell<AccountState>>,
    timer: &Rc<Timer>,
    label: String,
    server: String,
    username: String,
    password: String,
) {
    let (sender, receiver) = std::sync::mpsc::channel();
    let thread_server = server.clone();
    let thread_username = username.clone();
    let thread_password = password.clone();
    std::thread::spawn(move || {
        let outcome = glance_calendar::BlockingHttpClient::new()
            .map_err(CalendarError::Http)
            .and_then(|client| {
                glance_calendar::check_caldav_account(
                    &client,
                    &thread_server,
                    &thread_username,
                    &thread_password,
                )
            })
            .map_err(|error| message_for_error(&error));
        let _ = sender.send(outcome);
    });
    if let Ok(mut guard) = state.try_borrow_mut() {
        guard.pending_caldav = Some(PendingCaldav {
            label,
            server,
            username,
            password,
            receiver,
        });
    }
    let timer_weak = Rc::downgrade(timer);
    let state = state.clone();
    let weak = ui.as_weak();
    timer.start(TimerMode::Repeated, Duration::from_millis(150), move || {
        let Some(ui) = weak.upgrade() else {
            if let Some(timer) = timer_weak.upgrade() {
                timer.stop();
            }
            return;
        };
        let Ok(mut guard) = state.try_borrow_mut() else {
            return;
        };
        let Some(pending) = guard.pending_caldav.as_ref() else {
            if let Some(timer) = timer_weak.upgrade() {
                timer.stop();
            }
            return;
        };
        let outcome = match pending.receiver.try_recv() {
            Ok(outcome) => outcome,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                Err("Calendar server unreachable".to_owned())
            }
        };
        let Some(pending) = guard.pending_caldav.take() else {
            return;
        };
        if let Some(timer) = timer_weak.upgrade() {
            timer.stop();
        }
        guard.busy = false;
        let calendars = match outcome {
            Ok(calendars) => calendars,
            Err(message) => {
                crate::logs::record("calendar", &message);
                guard.message = message;
                apply_to_ui(&ui, &guard);
                return;
            }
        };
        guard.adding = true;
        drop(guard);
        let done_state = state.clone();
        with_vault(
            &ui,
            &state,
            move |settings, vault| {
                add_caldav_account_checked(
                    settings,
                    vault,
                    &pending.label,
                    &pending.server,
                    &pending.username,
                    &pending.password,
                    &calendars,
                )
            },
            move |ui, added| finish_add(ui, &done_state, added, "CalDAV account added"),
        );
    });
}

/// Keeps the account screen state and redirect poll timer alive while the UI runs. Clones share
/// the same state.
#[derive(Clone)]
pub struct AccountRuntime {
    _state: Rc<RefCell<AccountState>>,
    _timer: Rc<Timer>,
    _sign_in_timer: Rc<Timer>,
    _caldav_timer: Rc<Timer>,
    _sync_timer: Rc<Timer>,
    _phone_timer: Rc<Timer>,
}

/// A calendar account the helper provisions to the phone. The secret itself (the ICS URL or the
/// CalDAV password) is passed separately and never stored in this value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProvisionedAccount<'a> {
    /// An ICS feed link; the URL is the secret.
    Ics,
    /// A CalDAV login.
    CalDav {
        /// Server URL.
        server: &'a str,
        /// User name.
        username: &'a str,
    },
}

/// Ids of the accounts a provisioned item would replace: the same CalDAV server and user, the
/// same ICS link, or (when the helper sent a name) the same label as that name.
pub(crate) fn provision_matches(
    settings: &AppSettings,
    vault: &dyn CredentialVault,
    item: ProvisionedAccount<'_>,
    ics_url: Option<&str>,
    name: Option<&str>,
) -> Vec<String> {
    let ics_url = ics_url.and_then(|url| {
        glance_calendar::IcsLinkProvider::new(url)
            .ok()
            .map(|provider| provider.url().to_owned())
    });
    settings
        .accounts
        .iter()
        .filter(|account| {
            let same_label = name.is_some_and(|name| account.label == name.trim());
            match (&account.config, item) {
                (glance_calendar::ProviderConfig::Ics { .. }, ProvisionedAccount::Ics) => {
                    same_label
                        || ics_url.as_deref().is_some_and(|url| {
                            vault
                                .load(&account.id)
                                .ok()
                                .flatten()
                                .is_some_and(|stored| stored.as_str() == url)
                        })
                }
                (
                    glance_calendar::ProviderConfig::CalDav {
                        server_url,
                        username: existing_user,
                    },
                    ProvisionedAccount::CalDav { server, username },
                ) => {
                    same_label
                        || (server_url.trim_end_matches('/') == server.trim().trim_end_matches('/')
                            && existing_user == username)
                }
                _ => false,
            }
        })
        .map(|account| account.id.clone())
        .collect()
}

/// Maps a CalDAV login error to a fixed text for the provisioning screen.
pub(crate) fn provision_caldav_error(error: &CalendarError) -> &'static str {
    match error {
        CalendarError::Storage(_) | CalendarError::TooLarge => {
            "could not save the calendar account"
        }
        _ => "calendar server rejected the login or is unreachable",
    }
}

fn provision_label<'a>(item: ProvisionedAccount<'_>, name: Option<&'a str>) -> &'a str {
    name.unwrap_or(match item {
        ProvisionedAccount::Ics => "Calendar link",
        ProvisionedAccount::CalDav { .. } => "CalDAV",
    })
}

fn finish_provision_account(
    settings: &mut AppSettings,
    vault: &mut dyn CredentialVault,
    old: Vec<String>,
    replace: bool,
    added: Result<(), &'static str>,
) -> Result<(), &'static str> {
    added?;
    if replace {
        for id in old {
            remove_account(settings, vault, &id);
        }
    }
    Ok(())
}

/// Adds the account, then removes the ones it replaces. A CalDAV login must have been checked, and
/// its `calendars` fetched, before. Error texts are fixed strings: calendar errors can quote the
/// URL, which is a secret.
pub(crate) fn provision_account(
    settings: &mut AppSettings,
    vault: &mut dyn CredentialVault,
    item: ProvisionedAccount<'_>,
    name: Option<&str>,
    secret: &str,
    replace: bool,
    calendars: &[glance_calendar::CalendarInfo],
) -> Result<(), &'static str> {
    let ics_url = matches!(item, ProvisionedAccount::Ics).then_some(secret);
    let old = provision_matches(settings, &*vault, item, ics_url, name);
    let label = provision_label(item, name);
    let added = match item {
        ProvisionedAccount::Ics => add_ics_account(settings, vault, label, secret)
            .map(|_| ())
            .map_err(|_| "invalid calendar link"),
        ProvisionedAccount::CalDav { server, username } => {
            add_caldav_account_checked(settings, vault, label, server, username, secret, calendars)
                .map(|_| ())
                .map_err(|error| provision_caldav_error(&error))
        }
    };
    finish_provision_account(settings, vault, old, replace, added)
}

impl AccountRuntime {
    /// Runs `job` with the accounts and their vault off the UI thread; see [`with_vault`].
    pub(crate) fn with_vault<T: Send + 'static>(
        &self,
        ui: &GlanceApp,
        job: impl FnOnce(&mut AppSettings, &mut CalendarVault) -> T + Send + 'static,
        done: impl FnOnce(&GlanceApp, Option<T>) + 'static,
    ) {
        with_vault(ui, &self._state, job, done);
    }

    /// Saves and shows the accounts after a provisioned one was added.
    pub(crate) fn provisioned(&self, ui: &GlanceApp) {
        let mut guard = self._state.borrow_mut();
        guard.message = "Account added from your PC".to_owned();
        guard.select_default();
        guard.persist();
        crate::calendar_cache::request_refresh();
        apply_to_ui(ui, &guard);
    }
}

/// Moves ICS links that an older version kept in the settings file into the vault.
fn migrate_links(ui: &GlanceApp, state: &Rc<RefCell<AccountState>>) {
    let old = state.borrow().settings.accounts.iter().any(|account| {
        matches!(
            account.config,
            glance_calendar::ProviderConfig::Ics { url: Some(_) }
        )
    });
    if !old {
        return;
    }
    let done_state = state.clone();
    with_vault(
        ui,
        state,
        |settings, vault| glance_calendar::migrate_ics_urls(settings, vault),
        move |_, moved| match moved {
            Some(Ok(_)) => done_state.borrow_mut().persist(),
            Some(Err(error)) => {
                crate::logs::record(
                    "calendar",
                    format!("Could not move ICS links into the vault: {error}"),
                );
                eprintln!("Glance: could not move ICS links into the vault: {error}");
            }
            None => crate::logs::record("calendar", "Could not move ICS links into the vault"),
        },
    );
}

/// Wires calendar account callbacks and loads persisted accounts without touching the network.
pub fn attach(ui: &GlanceApp, options: &Options) -> AccountRuntime {
    let data_dir = options
        .data_dir
        .clone()
        .or_else(crate::storage::app_data_dir)
        .unwrap_or_else(|| std::env::temp_dir().join("glance-calendar-data"));
    let path = data_dir.join(ACCOUNT_FILE);
    let settings = match AppSettings::load(&path) {
        Ok(settings) => settings,
        Err(error) => {
            crate::logs::record(
                "calendar",
                format!("Using empty calendar accounts: {error}"),
            );
            eprintln!("Glance: using empty calendar accounts: {error}");
            AppSettings::default()
        }
    };
    if options.at.is_some() {
        crate::calendar_cache::init_blocking(&data_dir);
    } else {
        crate::calendar_cache::init(&data_dir);
    }
    crate::calendar_cache::update_settings(&settings);
    let state = Rc::new(RefCell::new(AccountState {
        path,
        settings,
        adding: false,
        selected_account: String::new(),
        message: String::new(),
        pending: None,
        pending_until: None,
        pending_sign_in: None,
        pending_caldav: None,
        pending_sync: None,
        sign_in_url: String::new(),
        read_only: options.at.is_some(),
        busy: false,
        events: Vec::new(),
        phone_generation: 0,
    }));
    {
        let mut guard = state.borrow_mut();
        guard.select_default();
        let client_id = guard.settings.microsoft_client_id().to_owned();
        ui.set_client_id_input(SharedString::from(client_id.as_str()));
        apply_to_ui(ui, &guard);
    }
    if !state.borrow().read_only {
        migrate_links(ui, &state);
    }
    let phone_timer = Rc::new(Timer::default());
    if !state.borrow().read_only && crate::calendar_source::reads_block() {
        let now = Timestamp::now();
        let generation = state.borrow().phone_generation;
        read_phone_snapshot(ui, &state, &phone_timer, now, move |ui, guard, snapshot| {
            if guard.phone_generation == generation
                && let Some(snapshot) = snapshot
                && sync_phone_accounts(&mut guard.settings, &snapshot, now)
            {
                guard.persist();
                guard.select_default();
                apply_to_ui(ui, guard);
            }
        });
    }
    let timer = Rc::new(Timer::default());
    let sign_in_timer = Rc::new(Timer::default());
    let caldav_timer = Rc::new(Timer::default());
    let sync_timer = Rc::new(Timer::default());
    let weak = ui.as_weak();
    ui.on_close_requested(move || {
        if let Some(ui) = weak.upgrade() {
            ui.set_calendar_accounts_open(false);
            crate::calendar_cache::request_refresh();
        }
    });

    {
        let state = state.clone();
        let timer = timer.clone();
        let weak = ui.as_weak();
        ui.on_select_account(move |id| {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            if let Ok(mut guard) = state.try_borrow_mut() {
                guard.selected_account = id.to_string();
                apply_to_ui(&ui, &guard);
            }
        });
        let _ = timer;
    }

    {
        let state = state.clone();
        let weak = ui.as_weak();
        ui.on_dismiss_status(move || {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            if let Ok(mut guard) = state.try_borrow_mut() {
                guard.message.clear();
                apply_to_ui(&ui, &guard);
            }
        });
    }

    {
        let state = state.clone();
        let weak = ui.as_weak();
        ui.on_set_add_mode(move |mode| {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            let mode = mode.to_string();
            if matches!(mode.as_str(), "microsoft" | "caldav" | "ics") {
                ui.set_add_mode(SharedString::from(mode.as_str()));
            }
            let _ = &state;
        });
    }

    {
        let state = state.clone();
        let timer = timer.clone();
        let sign_in_timer = sign_in_timer.clone();
        let weak = ui.as_weak();
        ui.on_add_microsoft(move |label, tenant| {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            let mut guard = match state.try_borrow_mut() {
                Ok(guard) => guard,
                Err(_) => return,
            };
            let tenant = tenant.to_string();
            let label = label.to_string();
            let added = add_microsoft_account(
                &mut guard.settings,
                &label,
                (!tenant.trim().is_empty()).then_some(tenant.as_str()),
            );
            let result = match added {
                Ok(id) => match begin_microsoft_sign_in(&guard.settings, &id) {
                    Ok(start) => Ok((id, start)),
                    Err(error) => {
                        // The placeholder account is useless without a sign-in URL; keep the list clean.
                        guard.settings.remove_account(&id);
                        Err(error)
                    }
                },
                Err(error) => Err(error),
            };
            match result {
                Ok((id, start)) => {
                    guard.selected_account = id;
                    guard.sign_in_url = start.authorize_url.clone();
                    let opened = open_browser(&start.authorize_url);
                    guard.pending = Some(start);
                    guard.pending_until =
                        Some(Timestamp::now().as_second() + SIGN_IN_TIMEOUT_SECONDS);
                    guard.message = if opened {
                        "Complete sign-in in the browser, then return to Glance".to_owned()
                    } else {
                        "Sign-in URL ready; paste the redirect URL below".to_owned()
                    };
                    guard.persist();
                    drop(guard);
                    if let Ok(guard) = state.try_borrow() {
                        apply_to_ui(&ui, &guard);
                    }
                    start_poll(&ui, state.clone(), timer.clone(), sign_in_timer.clone());
                }
                Err(error) => {
                    let message = message_for_error(&error);
                    crate::logs::record("calendar", &message);
                    guard.message = message;
                    apply_to_ui(&ui, &guard);
                }
            }
        });
    }

    {
        let state = state.clone();
        let timer = timer.clone();
        let sign_in_timer = sign_in_timer.clone();
        let weak = ui.as_weak();
        ui.on_begin_sign_in(move |account_id| {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            let account_id = account_id.to_string();
            let mut guard = match state.try_borrow_mut() {
                Ok(guard) => guard,
                Err(_) => return,
            };
            match guard.settings.account(&account_id) {
                None => {
                    guard.message = "Select an account first".to_owned();
                    apply_to_ui(&ui, &guard);
                    return;
                }
                Some(account) if account.provider != glance_calendar::ProviderKind::Microsoft => {
                    let message =
                        "Only Microsoft accounts sign in here; remove and re-add this account"
                            .to_owned();
                    crate::logs::record("calendar", &message);
                    guard.message = message;
                    apply_to_ui(&ui, &guard);
                    return;
                }
                Some(_) => {}
            }
            // Reopening the browser keeps the PKCE verifier the user may already have copied.
            if let Some(existing) = guard
                .pending
                .clone()
                .filter(|pending| pending.account_id == account_id)
            {
                guard.selected_account = account_id;
                guard.sign_in_url = existing.authorize_url.clone();
                let opened = open_browser(&existing.authorize_url);
                guard.pending_until = Some(Timestamp::now().as_second() + SIGN_IN_TIMEOUT_SECONDS);
                guard.message = if opened {
                    "Complete sign-in in the browser, then return to Glance".to_owned()
                } else {
                    "Sign-in URL ready; paste the redirect URL below".to_owned()
                };
                drop(guard);
                if let Ok(guard) = state.try_borrow() {
                    apply_to_ui(&ui, &guard);
                }
                start_poll(&ui, state.clone(), timer.clone(), sign_in_timer.clone());
                return;
            }
            match begin_microsoft_sign_in(&guard.settings, &account_id) {
                Ok(start) => {
                    guard.selected_account = account_id;
                    guard.sign_in_url = start.authorize_url.clone();
                    let opened = open_browser(&start.authorize_url);
                    guard.pending = Some(start);
                    guard.pending_until =
                        Some(Timestamp::now().as_second() + SIGN_IN_TIMEOUT_SECONDS);
                    guard.message = if opened {
                        "Complete sign-in in the browser, then return to Glance".to_owned()
                    } else {
                        "Sign-in URL ready; paste the redirect URL below".to_owned()
                    };
                    drop(guard);
                    if let Ok(guard) = state.try_borrow() {
                        apply_to_ui(&ui, &guard);
                    }
                    start_poll(&ui, state.clone(), timer.clone(), sign_in_timer.clone());
                }
                Err(error) => {
                    let message = message_for_error(&error);
                    crate::logs::record("calendar", &message);
                    guard.message = message;
                    apply_to_ui(&ui, &guard);
                }
            }
        });
    }

    {
        let state = state.clone();
        let sign_in_timer = sign_in_timer.clone();
        let weak = ui.as_weak();
        ui.on_complete_sign_in(move |redirect| {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            let redirect = redirect.to_string();
            if redirect.trim().is_empty() {
                if let Ok(mut guard) = state.try_borrow_mut() {
                    guard.message = "Paste the redirect URL from the browser first".to_owned();
                    apply_to_ui(&ui, &guard);
                }
                return;
            }
            complete_microsoft_redirect(&ui, &state, &sign_in_timer, redirect.trim());
        });
    }

    {
        let state = state.clone();
        let timer = caldav_timer.clone();
        let weak = ui.as_weak();
        ui.on_add_caldav(move |label, server, username, password| {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            let label = label.to_string();
            let server = server.to_string();
            let username = username.to_string();
            let password = password.to_string();
            {
                let mut guard = match state.try_borrow_mut() {
                    Ok(guard) => guard,
                    Err(_) => return,
                };
                if guard.busy || guard.adding || guard.pending_caldav.is_some() {
                    return;
                }
                guard.busy = true;
                guard.message = "Signing in to CalDAV...".to_owned();
                apply_to_ui(&ui, &guard);
            }
            start_caldav_add(&ui, &state, &timer, label, server, username, password);
        });
    }

    {
        let state = state.clone();
        let weak = ui.as_weak();
        ui.on_add_ics(move |label, url| {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            {
                let Ok(mut guard) = state.try_borrow_mut() else {
                    return;
                };
                if guard.adding {
                    return;
                }
                guard.adding = true;
            }
            let label = label.to_string();
            let url = url.to_string();
            let done_state = state.clone();
            with_vault(
                &ui,
                &state,
                move |settings, vault| add_ics_account(settings, vault, &label, &url),
                move |ui, added| {
                    let message = "ICS link added; tap Sync now to fetch events";
                    finish_add(ui, &done_state, added, message);
                },
            );
        });
    }

    {
        let state = state.clone();
        let weak = ui.as_weak();
        ui.on_save_microsoft_client_id(move |client_id| {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            let client_id = client_id.to_string();
            let mut guard = match state.try_borrow_mut() {
                Ok(guard) => guard,
                Err(_) => return,
            };
            let value = (!client_id.trim().is_empty()).then_some(client_id);
            match guard.settings.set_microsoft_client_id(value) {
                Ok(()) => {
                    guard.message = "Microsoft app id saved".to_owned();
                    guard.persist();
                }
                Err(error) => {
                    let message = message_for_error(&error);
                    crate::logs::record("calendar", &message);
                    guard.message = message;
                }
            }
            apply_to_ui(&ui, &guard);
        });
    }

    {
        let state = state.clone();
        let weak = ui.as_weak();
        ui.on_remove_account(move |account_id| {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            let account_id = account_id.to_string();
            let done_state = state.clone();
            with_vault(
                &ui,
                &state,
                move |settings, vault| remove_account(settings, vault, &account_id),
                move |ui, removed| {
                    let mut guard = done_state.borrow_mut();
                    if removed == Some(true) {
                        guard.message = "Account removed".to_owned();
                        guard.persist();
                    }
                    guard.select_default();
                    apply_to_ui(ui, &guard);
                },
            );
        });
    }

    {
        let state = state.clone();
        let weak = ui.as_weak();
        ui.on_toggle_hidden(move |account_id, calendar_id| {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            let account_id = account_id.to_string();
            let calendar_id = calendar_id.to_string();
            let mut guard = match state.try_borrow_mut() {
                Ok(guard) => guard,
                Err(_) => return,
            };
            let pref = guard.settings.account(&account_id).and_then(|account| {
                account
                    .calendars
                    .iter()
                    .find(|pref| pref.calendar_id == calendar_id)
                    .cloned()
            });
            if let Some(pref) = pref {
                if let Err(error) = set_calendar_prefs(
                    &mut guard.settings,
                    &account_id,
                    &pref.calendar_id,
                    &pref.name,
                    pref.color.clone(),
                    !pref.hidden,
                    pref.include_on_home,
                ) {
                    let message = message_for_error(&error);
                    crate::logs::record("calendar", &message);
                    guard.message = message;
                } else {
                    guard.persist();
                }
            }
            apply_to_ui(&ui, &guard);
        });
    }

    {
        let state = state.clone();
        let weak = ui.as_weak();
        ui.on_toggle_home(move |account_id, calendar_id| {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            let account_id = account_id.to_string();
            let calendar_id = calendar_id.to_string();
            let mut guard = match state.try_borrow_mut() {
                Ok(guard) => guard,
                Err(_) => return,
            };
            let pref = guard.settings.account(&account_id).and_then(|account| {
                account
                    .calendars
                    .iter()
                    .find(|pref| pref.calendar_id == calendar_id)
                    .cloned()
            });
            if let Some(pref) = pref {
                if let Err(error) = set_calendar_prefs(
                    &mut guard.settings,
                    &account_id,
                    &pref.calendar_id,
                    &pref.name,
                    pref.color.clone(),
                    pref.hidden,
                    !pref.include_on_home,
                ) {
                    let message = message_for_error(&error);
                    crate::logs::record("calendar", &message);
                    guard.message = message;
                } else {
                    guard.persist();
                }
            }
            apply_to_ui(&ui, &guard);
        });
    }

    {
        let state = state.clone();
        let weak = ui.as_weak();
        ui.on_cycle_color(move |account_id, calendar_id| {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            let account_id = account_id.to_string();
            let calendar_id = calendar_id.to_string();
            let mut guard = match state.try_borrow_mut() {
                Ok(guard) => guard,
                Err(_) => return,
            };
            let pref = guard.settings.account(&account_id).and_then(|account| {
                account
                    .calendars
                    .iter()
                    .find(|pref| pref.calendar_id == calendar_id)
                    .cloned()
            });
            if let Some(pref) = pref {
                let next = next_calendar_color(pref.color.as_deref());
                if let Err(error) = set_calendar_prefs(
                    &mut guard.settings,
                    &account_id,
                    &pref.calendar_id,
                    &pref.name,
                    Some(next.to_owned()),
                    pref.hidden,
                    pref.include_on_home,
                ) {
                    let message = message_for_error(&error);
                    crate::logs::record("calendar", &message);
                    guard.message = message;
                } else {
                    guard.persist();
                }
            }
            apply_to_ui(&ui, &guard);
        });
    }

    {
        let state = state.clone();
        let weak = ui.as_weak();
        ui.on_add_phone_account(move |kind| {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            let google_only = kind.eq_ignore_ascii_case("google");
            let opened = crate::calendar_source::open_add_account(google_only);
            if let Ok(mut guard) = state.try_borrow_mut() {
                guard.message = if opened {
                    "Android's add-account screen opened".to_owned()
                } else {
                    "Add the account in Android settings, then come back".to_owned()
                };
                apply_to_ui(&ui, &guard);
            }
        });
    }

    {
        let state = state.clone();
        let weak = ui.as_weak();
        let sync_timer = sync_timer.clone();
        let sync_phone_timer = Rc::new(Timer::default());
        ui.on_sync_now(move || {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            let mut guard = match state.try_borrow_mut() {
                Ok(guard) => guard,
                Err(_) => return,
            };
            if guard.busy {
                return;
            }
            guard.phone_generation += 1;
            let now = Timestamp::now();
            if guard.read_only || !crate::calendar_source::reads_block() {
                run_sync(&ui, &state, &mut guard, &sync_timer, now);
                return;
            }
            guard.busy = true;
            apply_to_ui(&ui, &guard);
            let shared = state.clone();
            let sync_timer = sync_timer.clone();
            read_phone_snapshot(
                &ui,
                &state,
                &sync_phone_timer,
                now,
                move |ui, guard, snapshot| {
                    guard.busy = false;
                    if let Some(snapshot) = snapshot
                        && sync_phone_accounts(&mut guard.settings, &snapshot, now)
                    {
                        guard.persist();
                    }
                    run_sync(ui, &shared, guard, &sync_timer, now);
                },
            );
        });
    }

    // Keep the unmodified account view in sync with persisted data on first paint.
    {
        let guard = state.borrow();
        apply_to_ui(ui, &guard);
    }

    AccountRuntime {
        _state: state,
        _timer: timer,
        _sign_in_timer: sign_in_timer,
        _caldav_timer: caldav_timer,
        _sync_timer: sync_timer,
        _phone_timer: phone_timer,
    }
}

/// Maps one account row without a Slint model, used by tests and preview summaries.
pub fn view_accounts(settings: &AppSettings) -> Vec<AccountRow> {
    SettingsView::from_settings(settings).accounts
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use glance_calendar::{ICS_CALENDAR_ID, MemoryVault, ProviderConfig};
    use slint::Model;

    use crate::test_platform::test_ui;

    #[test]
    fn provisioned_ics_accounts_add_match_and_replace() {
        let mut settings = AppSettings::default();
        let mut vault = MemoryVault::new();
        let url = "https://cal.example/secret-token/a.ics";
        let item = ProvisionedAccount::Ics;
        assert!(provision_matches(&settings, &vault, item, Some(url), None).is_empty());
        provision_account(&mut settings, &mut vault, item, None, url, false, &[]).unwrap();
        assert_eq!(settings.accounts.len(), 1);
        assert_eq!(settings.accounts[0].label, "Calendar link");
        let first = settings.accounts[0].id.clone();
        assert_eq!(vault.load(&first).unwrap().unwrap().as_str(), url);
        assert_eq!(
            provision_matches(&settings, &vault, item, Some(url), None),
            vec![first.clone()]
        );
        // A different link with a different name is a new account; with the same name it matches.
        let other = "https://cal.example/other.ics";
        assert!(provision_matches(&settings, &vault, item, Some(other), None).is_empty());
        assert_eq!(
            provision_matches(&settings, &vault, item, Some(other), Some("Calendar link")),
            vec![first.clone()]
        );
        // Replacing adds the new account first and then removes the old one.
        provision_account(&mut settings, &mut vault, item, None, url, true, &[]).unwrap();
        assert_eq!(settings.accounts.len(), 1);
        assert_ne!(settings.accounts[0].id, first);
    }

    #[test]
    fn provisioned_caldav_checked_uses_prefetched_calendars_and_keeps_password_in_vault() {
        let mut settings = AppSettings::default();
        let mut vault = MemoryVault::new();
        let item = ProvisionedAccount::CalDav {
            server: "https://dav.example/",
            username: "me",
        };
        let calendars = vec![glance_calendar::CalendarInfo {
            id: "https://dav.example/work/".to_owned(),
            name: "Work".to_owned(),
            color: Some("#1e7a3a".to_owned()),
        }];
        provision_account(
            &mut settings,
            &mut vault,
            item,
            Some("Work"),
            "app-password",
            false,
            &calendars,
        )
        .unwrap();
        assert_eq!(settings.accounts.len(), 1);
        let id = settings.accounts[0].id.clone();
        assert_eq!(vault.load(&id).unwrap().unwrap().as_str(), "app-password");
        assert_eq!(settings.accounts[0].calendars.len(), 1);
        assert_eq!(settings.accounts[0].calendars[0].name, "Work");
        assert_eq!(
            provision_matches(&settings, &vault, item, None, Some("Work")),
            vec![id.clone()]
        );
        // Replacing swaps in a fresh account with the same label.
        provision_account(
            &mut settings,
            &mut vault,
            item,
            Some("Work"),
            "new-password",
            true,
            &calendars,
        )
        .unwrap();
        assert_eq!(settings.accounts.len(), 1);
        let new_id = settings.accounts[0].id.clone();
        assert_ne!(new_id, id);
        assert!(vault.load(&id).unwrap().is_none());
        assert_eq!(
            vault.load(&new_id).unwrap().unwrap().as_str(),
            "new-password"
        );
    }

    #[test]
    fn provisioned_account_errors_never_quote_the_secret() {
        let mut settings = AppSettings::default();
        let mut vault = MemoryVault::new();
        let error = provision_account(
            &mut settings,
            &mut vault,
            ProvisionedAccount::Ics,
            None,
            "ftp://cal.example/SECRET-TOKEN.ics",
            false,
            &[],
        )
        .unwrap_err();
        assert!(!error.contains("SECRET-TOKEN"));
        assert!(settings.accounts.is_empty());
        let caldav = ProvisionedAccount::CalDav {
            server: "not a server",
            username: "me",
        };
        let error = provision_account(
            &mut settings,
            &mut vault,
            caldav,
            None,
            "SECRET-PW",
            false,
            &[],
        )
        .unwrap_err();
        assert!(!error.contains("SECRET-PW"));
        assert!(settings.accounts.is_empty());
    }

    #[test]
    fn oauth_redirect_store_is_bounded_and_only_accepts_app_scheme() {
        assert!(!store_oauth_redirect("https://evil.example/redirect"));
        assert!(!store_oauth_redirect("glance://oauth/microsoft?code=abc\n"));
        assert!(store_oauth_redirect(
            "glance://oauth/microsoft?code=abc&state=xyz"
        ));
        assert_eq!(
            take_oauth_redirect().as_deref(),
            Some("glance://oauth/microsoft?code=abc&state=xyz")
        );
        assert!(take_oauth_redirect().is_none());
    }

    #[test]
    fn vault_round_trips_through_secret_store_file() {
        let dir = std::env::temp_dir().join(format!(
            "glance-account-vault-test-{}-{}",
            std::process::id(),
            Timestamp::now().as_second()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let mut vault = CalendarVault::open(&dir);
        let secret = SecretString::new("{\"refresh_token\":\"test\"}");
        vault.store("acct-1", &secret).unwrap();
        assert_eq!(
            vault.load("acct-1").unwrap().unwrap().as_str(),
            "{\"refresh_token\":\"test\"}"
        );
        let disk = std::fs::read_to_string(dir.join("secrets.json")).unwrap();
        assert!(disk.contains("acct-1"));
        vault.remove("acct-1").unwrap();
        assert!(vault.load("acct-1").unwrap().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn two_open_vaults_keep_each_others_changes() {
        let dir = temp_data_dir("two-vaults");
        let (mut sync, mut screen) = (CalendarVault::open(&dir), CalendarVault::open(&dir));
        sync.store("work", &SecretString::new("old")).unwrap();
        screen.store("home", &SecretString::new("link")).unwrap();
        sync.store("work", &SecretString::new("new")).unwrap();
        screen.remove("home").unwrap();
        assert_eq!(screen.load("work").unwrap().unwrap().as_str(), "new");
        assert!(sync.load("home").unwrap().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn merging_a_job_keeps_what_the_user_changed_meanwhile() {
        let account = |label: &str| glance_calendar::AccountSettings::ics(label).unwrap();
        let mut base = AppSettings::default();
        for label in ["edited", "removed by user", "removed by job"] {
            base.add_account(account(label)).unwrap();
        }
        let id = |index: usize| base.accounts[index].id.clone();
        let (edited, by_user, by_job) = (id(0), id(1), id(2));

        let mut after = base.clone();
        after.remove_account(&by_job);
        after.account_mut(&edited).unwrap().status =
            glance_calendar::AccountStatus::Ready { last_sync: None };
        after.add_account(account("added by job")).unwrap();

        let mut current = base.clone();
        current.remove_account(&by_user);
        current.account_mut(&edited).unwrap().enabled = false;
        current.add_account(account("added by user")).unwrap();

        merge_accounts(&mut current, &base, after);
        let labels: Vec<&str> = current
            .accounts
            .iter()
            .map(|account| account.label.as_str())
            .collect();
        assert_eq!(labels, ["edited", "added by user", "added by job"]);
        let kept = current.account(&edited).unwrap();
        assert!(!kept.enabled);
        assert_eq!(
            kept.status,
            glance_calendar::AccountStatus::Ready { last_sync: None }
        );
    }

    #[test]
    fn old_ics_links_move_into_the_vault_after_the_start() {
        let dir = temp_data_dir("migrate");
        let path = dir.join(ACCOUNT_FILE);
        let url = "https://example.invalid/old.ics";
        let mut settings = AppSettings::default();
        let mut account = glance_calendar::AccountSettings::ics("Old").unwrap();
        account.config = ProviderConfig::Ics {
            url: Some(url.to_owned()),
        };
        let id = account.id.clone();
        settings.add_account(account).unwrap();
        settings.save(&path).unwrap();

        let ui = test_ui();
        let options = Options {
            data_dir: Some(dir.clone()),
            ..Options::default()
        };
        let runtime = attach(&ui, &options);
        crate::secret_jobs::settle();
        let vault = CalendarVault::open(&dir.join(VAULT_DIR));
        assert_eq!(vault.load(&id).unwrap().unwrap().as_str(), url);
        assert!(!std::fs::read_to_string(&path).unwrap().contains(url));
        drop(runtime);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn phone_account_ids_are_stable_and_labels_are_bounded() {
        let first = phone_account_id("com.google:user@example.test");
        assert_eq!(first, phone_account_id("com.google:user@example.test"));
        assert_ne!(first, phone_account_id("com.google:other@example.test"));
        assert!(first.starts_with("phone-"));
        assert_eq!(phone_account_label("  Work\n"), "Work");
        assert_eq!(phone_account_label("   "), "Phone account");
        assert_eq!(phone_account_label(&"x".repeat(100)).chars().count(), 64);
    }

    #[test]
    fn calendar_colors_cycle_through_the_palette() {
        assert_eq!(next_calendar_color(None), CALENDAR_COLORS[0]);
        assert_eq!(
            next_calendar_color(Some(CALENDAR_COLORS[0])),
            CALENDAR_COLORS[1]
        );
        assert_eq!(next_calendar_color(Some("#ffffff")), CALENDAR_COLORS[0]);
        assert_eq!(
            next_calendar_color(Some(CALENDAR_COLORS[5])),
            CALENDAR_COLORS[0]
        );
    }

    #[test]
    fn error_messages_are_readable_and_bounded() {
        let long = CalendarError::Storage("x".repeat(400));
        let text = message_for_error(&long);
        assert_eq!(text.chars().count(), 180);
        let blank = message_for_error(&CalendarError::Storage("   ".to_owned()));
        assert!(!blank.trim().is_empty());
        let auth = message_for_error(&CalendarError::AuthExpired);
        assert!(auth.contains("sign in again"));
    }

    #[test]
    fn sync_range_covers_yesterday_through_thirty_days() {
        let now: Timestamp = "2026-12-16T12:09:00Z".parse().unwrap();
        let range = sync_range(now).unwrap();
        assert_eq!(range.start.as_second(), now.as_second() - 86_400);
        assert_eq!(
            range.end.as_second(),
            now.as_second() + CALENDAR_SYNC_DAYS * 86_400
        );
    }

    #[test]
    fn view_rows_keep_provider_status_and_calendar_preferences() {
        let mut settings = AppSettings::default();
        let mut account = glance_calendar::AccountSettings::ics("Family").unwrap();
        account
            .set_calendar_prefs(
                ICS_CALENDAR_ID,
                "Family feed",
                Some("#1e7a3a".to_owned()),
                false,
                true,
            )
            .unwrap();
        account.status = glance_calendar::AccountStatus::SignInAgain {
            reason: Some("expired".to_owned()),
        };
        assert!(matches!(account.config, ProviderConfig::Ics { .. }));
        settings.add_account(account).unwrap();
        let view = SettingsView::from_settings(&settings);
        let accounts = account_rows(&view);
        assert_eq!(accounts.len(), 1);
        assert_eq!(accounts[0].provider.as_str(), "ICS link");
        assert!(accounts[0].needs_sign_in);
        let calendars = selected_calendar_rows(&AccountState {
            path: PathBuf::new(),
            settings,
            adding: false,
            selected_account: view.accounts[0].id.clone(),
            message: String::new(),
            pending: None,
            pending_until: None,
            pending_sign_in: None,
            pending_caldav: None,
            pending_sync: None,
            sign_in_url: String::new(),
            read_only: true,
            busy: false,
            events: Vec::new(),
            phone_generation: 0,
        });
        let rows = calendar_rows(&calendars);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name.as_str(), "Family feed");
        assert!(rows[0].include_on_home);
    }

    fn temp_data_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "glance-account-{tag}-{}-{}",
            std::process::id(),
            Timestamp::now().as_second()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp data dir");
        dir
    }

    fn saved_prefs(path: &Path, account_id: &str) -> glance_calendar::CalendarPref {
        AppSettings::load(path)
            .expect("load settings")
            .account(account_id)
            .expect("account")
            .calendars
            .iter()
            .find(|pref| pref.calendar_id == ICS_CALENDAR_ID)
            .cloned()
            .expect("calendar preference")
    }

    #[test]
    fn phone_accounts_are_merged_only_from_a_granted_snapshot() {
        use crate::calendar_source::PermissionState;

        let now: Timestamp = "2026-12-16T12:00:00Z".parse().unwrap();
        let mut snapshot = crate::calendar_source::sample_snapshot(now);
        let mut settings = AppSettings::default();
        assert!(!sync_phone_accounts(&mut settings, &snapshot, now));
        assert!(settings.accounts.is_empty());

        snapshot.permission = PermissionState::Granted;
        assert!(sync_phone_accounts(&mut settings, &snapshot, now));
        assert_eq!(settings.accounts.len(), snapshot.accounts.len());
        assert!(!sync_phone_accounts(&mut settings, &snapshot, now));
    }

    #[test]
    fn attach_callbacks_edit_accounts_and_calendar_preferences() {
        let dir = temp_data_dir("attach");
        let path = dir.join(ACCOUNT_FILE);
        let mut settings = AppSettings::default();
        let mut account = glance_calendar::AccountSettings::ics("Family").expect("account");
        account
            .set_calendar_prefs(
                ICS_CALENDAR_ID,
                "Family feed",
                Some("#1e7a3a".to_owned()),
                false,
                true,
            )
            .expect("prefs");
        let account_id = account.id.clone();
        settings.add_account(account).expect("add account");
        settings.save(&path).expect("save settings");

        let ui = test_ui();
        let options = Options {
            data_dir: Some(dir.clone()),
            ..Options::default()
        };
        let runtime = attach(&ui, &options);
        assert_eq!(ui.get_accounts().row_count(), 1);
        assert_eq!(ui.get_calendars().row_count(), 1);
        assert_eq!(ui.get_selected_account().as_str(), account_id);

        ui.invoke_select_account(account_id.clone().into());
        assert_eq!(ui.get_selected_account().as_str(), account_id);

        ui.invoke_toggle_hidden(account_id.clone().into(), ICS_CALENDAR_ID.into());
        assert!(saved_prefs(&path, &account_id).hidden);
        ui.invoke_toggle_home(account_id.clone().into(), ICS_CALENDAR_ID.into());
        assert!(!saved_prefs(&path, &account_id).include_on_home);
        let before = saved_prefs(&path, &account_id).color;
        ui.invoke_cycle_color(account_id.clone().into(), ICS_CALENDAR_ID.into());
        let after = saved_prefs(&path, &account_id).color;
        assert_ne!(before, after);

        // Unknown ids are ignored without changing the saved settings.
        let saved = std::fs::read(&path).expect("settings file");
        ui.invoke_toggle_hidden("missing".into(), "missing".into());
        ui.invoke_toggle_home("missing".into(), "missing".into());
        ui.invoke_cycle_color("missing".into(), "missing".into());
        assert_eq!(std::fs::read(&path).expect("settings file"), saved);

        ui.invoke_save_microsoft_client_id("client-123".into());
        assert_eq!(ui.get_microsoft_client_id().as_str(), "client-123");
        assert_eq!(ui.get_status_message().as_str(), "Microsoft app id saved");
        ui.invoke_save_microsoft_client_id("".into());
        assert_eq!(
            ui.get_microsoft_client_id().as_str(),
            AppSettings::default().microsoft_client_id()
        );
        assert_ne!(ui.get_microsoft_client_id().as_str(), "client-123");

        ui.invoke_begin_sign_in(account_id.clone().into());
        assert!(
            ui.get_status_message()
                .as_str()
                .contains("Only Microsoft accounts")
        );
        ui.invoke_begin_sign_in("missing".into());
        assert_eq!(ui.get_status_message().as_str(), "Select an account first");
        ui.invoke_complete_sign_in("".into());
        assert!(
            ui.get_status_message()
                .as_str()
                .contains("Paste the redirect URL")
        );

        ui.invoke_set_add_mode("ics".into());
        assert_eq!(ui.get_add_mode().as_str(), "ics");
        ui.invoke_set_add_mode("nonsense".into());
        assert_eq!(ui.get_add_mode().as_str(), "ics");

        ui.invoke_dismiss_status();
        assert_eq!(ui.get_status_message().as_str(), "");

        // Adding a Microsoft account starts a pending browser sign-in.
        ui.invoke_add_microsoft("Work".into(), "".into());
        assert!(ui.get_sign_in_pending());
        assert!(!ui.get_sign_in_url().is_empty());
        assert_eq!(ui.get_accounts().row_count(), 2);
        let microsoft_id = ui
            .get_accounts()
            .row_data(1)
            .expect("microsoft row")
            .id
            .to_string();
        ui.invoke_remove_account(microsoft_id.into());
        crate::secret_jobs::settle();
        assert_eq!(ui.get_accounts().row_count(), 1);
        assert_eq!(ui.get_status_message().as_str(), "Account removed");

        // Adding an ICS account persists it, and a bad URL is explained.
        ui.invoke_add_ics(
            "Holidays".into(),
            "https://example.invalid/holidays.ics".into(),
        );
        crate::secret_jobs::settle();
        assert!(ui.get_status_message().as_str().contains("ICS link added"));
        assert_eq!(ui.get_accounts().row_count(), 2);
        ui.invoke_add_ics("Bad".into(), "ftp://example.invalid/x".into());
        crate::secret_jobs::settle();
        assert!(!ui.get_status_message().as_str().contains("ICS link added"));

        ui.invoke_add_phone_account("google".into());
        assert!(
            ui.get_status_message().as_str().contains("add-account")
                || ui
                    .get_status_message()
                    .as_str()
                    .contains("Android settings")
        );

        ui.set_calendar_accounts_open(true);
        ui.invoke_close_requested();
        assert!(!ui.get_calendar_accounts_open());

        drop(runtime);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn attach_sync_now_with_no_accounts_is_offline_and_reports() {
        let dir = temp_data_dir("sync");
        let ui = test_ui();
        let options = Options {
            data_dir: Some(dir.clone()),
            ..Options::default()
        };
        let runtime = attach(&ui, &options);
        ui.invoke_sync_now();
        assert!(!ui.get_busy());
        assert!(!ui.get_status_message().is_empty());
        drop(runtime);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
