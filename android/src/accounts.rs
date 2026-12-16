//! Calendar account settings screen, encrypted credential vault and sign-in flows.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use glance_calendar::{
    AccountRow, AppSettings, CalendarError, CalendarRow, CredentialVault, MicrosoftSignInStart,
    SecretString, SettingsView, SyncReport, TimeRange, add_caldav_account, add_ics_account,
    add_microsoft_account, begin_microsoft_sign_in, complete_microsoft_sign_in, remove_account,
    set_calendar_prefs, sync_all,
};
use glance_core::Timestamp;
use slint::{Color, ComponentHandle, ModelRc, SharedString, Timer, TimerMode, VecModel};

use crate::GlanceApp;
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
        let value = env.call_static_method(
            jni::jni_str!("dev/duhbinci/glance/GlanceActivity"),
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
struct CalendarVault {
    store: Box<dyn SecretStore>,
    entries: HashMap<String, SecretString>,
    loaded: bool,
}

impl std::fmt::Debug for CalendarVault {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("CalendarVault")
            .field("entries", &self.entries.len())
            .finish()
    }
}

impl CalendarVault {
    fn open(dir: &Path) -> Self {
        let _ = std::fs::create_dir_all(dir);
        Self {
            store: default_secret_store(dir),
            entries: HashMap::new(),
            loaded: false,
        }
    }

    fn ensure_loaded(&mut self) -> Result<(), CalendarError> {
        if self.loaded {
            return Ok(());
        }
        let text = self
            .store
            .load()
            .map_err(|error| CalendarError::Storage(error.to_string()))?;
        if let Some(text) = text {
            if text.len() > 256 * 1024 {
                return Err(CalendarError::TooLarge);
            }
            let raw: HashMap<String, String> = serde_json::from_str(&text)
                .map_err(|_| CalendarError::Storage("credential vault is invalid".to_owned()))?;
            self.entries = raw
                .into_iter()
                .map(|(key, value)| (key, SecretString::new(value)))
                .collect();
        }
        self.loaded = true;
        Ok(())
    }

    fn persist(&self) -> Result<(), CalendarError> {
        let raw: HashMap<&str, &str> = self
            .entries
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str()))
            .collect();
        let text = serde_json::to_string(&raw)
            .map_err(|_| CalendarError::Storage("cannot encode credential vault".to_owned()))?;
        self.store
            .save(&text)
            .map_err(|error| CalendarError::Storage(error.to_string()))
    }
}

impl CredentialVault for CalendarVault {
    fn store(&mut self, account_id: &str, secret: &SecretString) -> Result<(), CalendarError> {
        self.ensure_loaded()?;
        self.entries.insert(account_id.to_owned(), secret.clone());
        self.persist()
    }

    fn load(&self, _account_id: &str) -> Result<Option<SecretString>, CalendarError> {
        // Loading may happen through an immutable reference in the provider layer; use a fresh
        // read so the vault does not need interior mutability.
        let text = self
            .store
            .load()
            .map_err(|error| CalendarError::Storage(error.to_string()))?;
        let Some(text) = text else {
            return Ok(None);
        };
        if text.len() > 256 * 1024 {
            return Err(CalendarError::TooLarge);
        }
        let raw: HashMap<String, String> = serde_json::from_str(&text)
            .map_err(|_| CalendarError::Storage("credential vault is invalid".to_owned()))?;
        Ok(raw
            .get(_account_id)
            .map(|value| SecretString::new(value.clone())))
    }

    fn remove(&mut self, account_id: &str) -> Result<(), CalendarError> {
        self.ensure_loaded()?;
        self.entries.remove(account_id);
        self.persist()
    }
}

struct AccountState {
    path: PathBuf,
    settings: AppSettings,
    vault: CalendarVault,
    selected_account: String,
    message: String,
    pending: Option<MicrosoftSignInStart>,
    pending_until: Option<i64>,
    sign_in_url: String,
    read_only: bool,
    busy: bool,
    events: Vec<glance_calendar::Event>,
}

impl AccountState {
    fn persist(&mut self) {
        crate::calendar_cache::update_settings(&self.settings);
        if self.read_only {
            return;
        }
        if let Err(error) = self.settings.save(&self.path) {
            self.message = error.to_string();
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
fn sync_phone_accounts(settings: &mut AppSettings, now: Timestamp) -> bool {
    use crate::calendar_source::PermissionState;

    let snapshot = crate::calendar_source::read_device_snapshot(now, false);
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

fn complete_microsoft_redirect(
    ui: &GlanceApp,
    state: &Rc<RefCell<AccountState>>,
    redirect_url: &str,
) {
    let pending = {
        let guard = state.borrow();
        guard.pending.clone()
    };
    let Some(pending) = pending else {
        if let Ok(mut guard) = state.try_borrow_mut() {
            guard.message = "No Microsoft sign-in is waiting".to_owned();
            apply_to_ui(ui, &guard);
        }
        return;
    };
    let client = match glance_calendar::BlockingHttpClient::new() {
        Ok(client) => client,
        Err(error) => {
            if let Ok(mut guard) = state.try_borrow_mut() {
                guard.message = message_for_error(&CalendarError::Http(error));
                apply_to_ui(ui, &guard);
            }
            return;
        }
    };
    let now = Timestamp::now();
    let result = {
        let mut guard = match state.try_borrow_mut() {
            Ok(guard) => guard,
            Err(_) => return,
        };
        let result = {
            let AccountState {
                settings, vault, ..
            } = &mut *guard;
            complete_microsoft_sign_in(settings, vault, &client, &pending, redirect_url, now)
        };
        let succeeded = match result {
            Ok(()) => {
                guard.pending = None;
                guard.pending_until = None;
                guard.sign_in_url.clear();
                guard.message = "Microsoft account signed in".to_owned();
                guard.selected_account = pending.account_id.clone();
                guard.persist();
                true
            }
            Err(error) => {
                guard.pending = None;
                guard.pending_until = None;
                guard.message = message_for_error(&error);
                false
            }
        };
        guard.select_default();
        apply_to_ui(ui, &guard);
        succeeded
    };
    let _ = result;
}

fn start_poll(ui: &GlanceApp, state: Rc<RefCell<AccountState>>, timer: Rc<Timer>) {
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
                guard.message = "Sign-in timed out; start again".to_owned();
                apply_to_ui(&ui, &guard);
            }
            timer_handle.stop();
            return;
        }
        if let Some(redirect) = take_oauth_redirect() {
            complete_microsoft_redirect(&ui, &state, &redirect);
            timer_handle.stop();
        }
    });
}

/// Keeps the account screen state and redirect poll timer alive while the UI runs.
pub struct AccountRuntime {
    _state: Rc<RefCell<AccountState>>,
    _timer: Rc<Timer>,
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
            eprintln!("Glance: using empty calendar accounts: {error}");
            AppSettings::default()
        }
    };
    let vault = CalendarVault::open(&data_dir.join(VAULT_DIR));
    crate::calendar_cache::init(&data_dir);
    crate::calendar_cache::update_settings(&settings);
    let state = Rc::new(RefCell::new(AccountState {
        path,
        settings,
        vault,
        selected_account: String::new(),
        message: String::new(),
        pending: None,
        pending_until: None,
        sign_in_url: String::new(),
        read_only: options.at.is_some(),
        busy: false,
        events: Vec::new(),
    }));
    {
        let mut guard = state.borrow_mut();
        if !guard.read_only && sync_phone_accounts(&mut guard.settings, Timestamp::now()) {
            guard.persist();
        }
        guard.select_default();
        let client_id = guard.settings.microsoft_client_id().to_owned();
        ui.set_client_id_input(SharedString::from(client_id.as_str()));
        apply_to_ui(ui, &guard);
    }
    let timer = Rc::new(Timer::default());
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
                    start_poll(&ui, state.clone(), timer.clone());
                }
                Err(error) => {
                    guard.message = message_for_error(&error);
                    apply_to_ui(&ui, &guard);
                }
            }
        });
    }

    {
        let state = state.clone();
        let timer = timer.clone();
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
                    guard.message =
                        "Only Microsoft accounts sign in here; remove and re-add this account"
                            .to_owned();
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
                start_poll(&ui, state.clone(), timer.clone());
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
                    start_poll(&ui, state.clone(), timer.clone());
                }
                Err(error) => {
                    guard.message = message_for_error(&error);
                    apply_to_ui(&ui, &guard);
                }
            }
        });
    }

    {
        let state = state.clone();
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
            complete_microsoft_redirect(&ui, &state, redirect.trim());
        });
    }

    {
        let state = state.clone();
        let weak = ui.as_weak();
        ui.on_add_caldav(move |label, server, username, password| {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            let label = label.to_string();
            let server = server.to_string();
            let username = username.to_string();
            let password = password.to_string();
            let mut guard = match state.try_borrow_mut() {
                Ok(guard) => guard,
                Err(_) => return,
            };
            guard.busy = true;
            apply_to_ui(&ui, &guard);
            let result = match glance_calendar::BlockingHttpClient::new() {
                Ok(client) => {
                    let AccountState {
                        settings, vault, ..
                    } = &mut *guard;
                    add_caldav_account(
                        settings, vault, &client, &label, &server, &username, &password,
                    )
                }
                Err(error) => Err(CalendarError::Http(error)),
            };
            guard.busy = false;
            match result {
                Ok(id) => {
                    guard.selected_account = id;
                    guard.message = "CalDAV account added".to_owned();
                    guard.select_default();
                    guard.persist();
                }
                Err(error) => guard.message = message_for_error(&error),
            }
            apply_to_ui(&ui, &guard);
        });
    }

    {
        let state = state.clone();
        let weak = ui.as_weak();
        ui.on_add_ics(move |label, url| {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            let label = label.to_string();
            let url = url.to_string();
            let mut guard = match state.try_borrow_mut() {
                Ok(guard) => guard,
                Err(_) => return,
            };
            match add_ics_account(&mut guard.settings, &label, &url) {
                Ok(id) => {
                    guard.selected_account = id;
                    guard.message = "ICS link added; tap Sync now to fetch events".to_owned();
                    guard.select_default();
                    guard.persist();
                }
                Err(error) => guard.message = message_for_error(&error),
            }
            apply_to_ui(&ui, &guard);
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
                Err(error) => guard.message = message_for_error(&error),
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
            let mut guard = match state.try_borrow_mut() {
                Ok(guard) => guard,
                Err(_) => return,
            };
            let removed = {
                let AccountState {
                    settings, vault, ..
                } = &mut *guard;
                remove_account(settings, vault, &account_id)
            };
            if removed {
                guard.message = "Account removed".to_owned();
                guard.persist();
            }
            guard.select_default();
            apply_to_ui(&ui, &guard);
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
                    guard.message = message_for_error(&error);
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
                    guard.message = message_for_error(&error);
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
                    guard.message = message_for_error(&error);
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
        ui.on_sync_now(move || {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            let mut guard = match state.try_borrow_mut() {
                Ok(guard) => guard,
                Err(_) => return,
            };
            let now = Timestamp::now();
            if !guard.read_only && sync_phone_accounts(&mut guard.settings, now) {
                guard.persist();
            }
            let Some(range) = sync_range(now) else {
                guard.message = "Calendar sync range is out of bounds".to_owned();
                apply_to_ui(&ui, &guard);
                return;
            };
            guard.busy = true;
            apply_to_ui(&ui, &guard);
            let result = match glance_calendar::BlockingHttpClient::new() {
                Ok(client) => {
                    let AccountState {
                        settings, vault, ..
                    } = &mut *guard;
                    Ok(sync_all(settings, vault, &client, now, range))
                }
                Err(error) => Err(CalendarError::Http(error)),
            };
            guard.busy = false;
            match result {
                Ok(report) => {
                    guard.message = sync_message(&report);
                    guard.events = report.events.clone();
                    guard.persist();
                    crate::calendar_cache::set_events(&guard.events, &guard.settings);
                    crate::calendar_cache::request_refresh();
                }
                Err(error) => guard.message = message_for_error(&error),
            }
            apply_to_ui(&ui, &guard);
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
    use glance_calendar::{ICS_CALENDAR_ID, ProviderConfig};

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
        let mut account =
            glance_calendar::AccountSettings::ics("Family", "https://example.test/family.ics")
                .unwrap();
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
            vault: CalendarVault::open(&std::env::temp_dir()),
            selected_account: view.accounts[0].id.clone(),
            message: String::new(),
            pending: None,
            pending_until: None,
            sign_in_url: String::new(),
            read_only: true,
            busy: false,
            events: Vec::new(),
        });
        let rows = calendar_rows(&calendars);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name.as_str(), "Family feed");
        assert!(rows[0].include_on_home);
    }
}
