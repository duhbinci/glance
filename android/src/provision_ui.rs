//! Confirmation screen and storage for secrets the helper sends to this phone (GL-8).
//!
//! The helper manager hands over each `provision` message as a [`ProvisionRequest`]. One request
//! is shown at a time on top of whatever page is open; the rest wait in a queue. Nothing is
//! stored until the user taps Save, and the value is never shown, not even masked: the screen
//! gets only a character count. Answers to the helper never contain the value.
//!
//! Secret store reads and writes run on the [`crate::secret_jobs`] thread, and the helper is
//! answered only once they have finished.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use glance_calendar::{AppSettings, CalendarInfo, CredentialVault};
use glance_client::{ProvisionEvent, ProvisionKind};
use slint::{ComponentHandle, SharedString};

use crate::GlanceApp;
use crate::accounts::{AccountRuntime, ProvisionedAccount, provision_account, provision_matches};
use crate::helper_manager::{ManagerHandle, PROVISION_STALE_AFTER, ProvisionRequest};
use crate::remote::{KeyKind, KeyStore, RemoteWorker};
use crate::secret_store::named_secret_store;

const POLL_INTERVAL: Duration = Duration::from_millis(500);

/// Answers sent to the helper. These exact strings are part of the protocol docs.
pub const DECLINED: &str = "declined by user";
/// The value already exists and the helper did not ask to replace it.
pub const ALREADY_SET: &str = "already set";
/// Unknown or malformed item.
pub const UNSUPPORTED: &str = "unsupported item";
/// The user took too long; the helper has already given up.
pub const TIMED_OUT: &str = "timed out";
/// The secret store failed.
pub const NOT_SAVED: &str = "Could not save the secret securely.";

/// Where a provisioned value goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// The API keys page store for the OpenCode Go key (`opencode-go-key`).
    OpenCodeKey,
    /// The API keys page store for the GitHub token (`github-token`).
    GithubToken,
    /// A named secret file (`<stem>.bin` on the phone) that nothing reads yet.
    Named(String),
    /// A calendar ICS link account.
    IcsAccount,
    /// A CalDAV calendar account.
    CalDavAccount,
}

/// Keeps `[a-z0-9._-]` and turns everything else into `_`, so a display name can never reach
/// outside the data folder. Empty results become `default`.
pub fn file_part(text: &str) -> String {
    let cleaned: String = text
        .trim()
        .chars()
        .take(64)
        .map(|c| {
            let c = c.to_ascii_lowercase();
            if c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "default".to_owned()
    } else {
        cleaned
    }
}

/// Chooses the store for an item. `None` means the phone cannot take it.
pub fn route(item: &ProvisionKind, name: Option<&str>) -> Option<Target> {
    match item {
        ProvisionKind::OpencodeApiKey => Some(Target::OpenCodeKey),
        ProvisionKind::GithubToken => Some(Target::GithubToken),
        ProvisionKind::CalendarIcsUrl => Some(Target::IcsAccount),
        ProvisionKind::Caldav { .. } => Some(Target::CalDavAccount),
        ProvisionKind::ClaudeApiKey => Some(Target::Named(format!(
            "{}-{}",
            item.label(),
            file_part(name.unwrap_or_default())
        ))),
        ProvisionKind::Generic { name: generic } => Some(Target::Named(format!(
            "{}-{}",
            item.label(),
            file_part(generic)
        ))),
        ProvisionKind::Unknown => None,
    }
}

/// What to do once the target is known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    /// Ask the user. `replacing` shows the "Replace existing" note.
    Show {
        /// An existing value will be overwritten.
        replacing: bool,
    },
    /// Answer `already set` without bothering the user.
    AlreadySet,
}

/// Replace rules: an existing value is only overwritten when the helper asked for it.
pub fn decide(replace: bool, exists: bool) -> Decision {
    match (exists, replace) {
        (true, false) => Decision::AlreadySet,
        (exists, _) => Decision::Show { replacing: exists },
    }
}

/// Friendly name shown on the confirmation screen.
pub fn kind_label(item: &ProvisionKind) -> String {
    match item {
        ProvisionKind::OpencodeApiKey => "OpenCode Go API key".to_owned(),
        ProvisionKind::GithubToken => "GitHub token".to_owned(),
        ProvisionKind::ClaudeApiKey => "Claude key".to_owned(),
        ProvisionKind::CalendarIcsUrl => "Calendar link".to_owned(),
        ProvisionKind::Caldav { .. } => "CalDAV account".to_owned(),
        ProvisionKind::Generic { name } => name.clone(),
        ProvisionKind::Unknown => "Unknown item".to_owned(),
    }
}

/// Extra lines under the kind: the name, and the server and user for CalDAV.
pub fn detail_lines(item: &ProvisionKind, name: Option<&str>) -> Vec<String> {
    let mut lines = Vec::new();
    if let Some(name) = name.map(str::trim).filter(|name| !name.is_empty()) {
        lines.push(format!("Name: {name}"));
    }
    if let ProvisionKind::Caldav { server, username } = item {
        lines.push(format!("Server: {server}"));
        lines.push(format!("User: {username}"));
    }
    lines
}

/// One sentence on what saving does.
pub fn note_for(item: &ProvisionKind) -> &'static str {
    match item {
        ProvisionKind::OpencodeApiKey => {
            "Saved like a key typed on the API keys page. AI Usages will use it right away."
        }
        ProvisionKind::GithubToken => {
            "Saved like a token typed on the API keys page. Ship will use it right away."
        }
        ProvisionKind::CalendarIcsUrl => "Adds a calendar link account. The link stays hidden.",
        ProvisionKind::Caldav { .. } => {
            "Signs in to the server and adds a calendar account. The password stays hidden."
        }
        ProvisionKind::ClaudeApiKey | ProvisionKind::Generic { .. } => {
            "Saved privately on this phone. Nothing in Glance uses it yet."
        }
        ProvisionKind::Unknown => "",
    }
}

fn key_kind(target: &Target) -> Option<KeyKind> {
    match target {
        Target::OpenCodeKey => Some(KeyKind::OpenCodeGo),
        Target::GithubToken => Some(KeyKind::Github),
        Target::Named(_) | Target::IcsAccount | Target::CalDavAccount => None,
    }
}

/// Calendar accounts are settings plus a vault entry; every other target is only a secret file.
fn is_secret_file(target: &Target) -> bool {
    !matches!(target, Target::IcsAccount | Target::CalDavAccount)
}

fn secret_exists(dir: Option<&Path>, target: &Target) -> bool {
    if let Some(kind) = key_kind(target) {
        return KeyStore::new(dir).load(kind).is_some();
    }
    match target {
        Target::Named(stem) => {
            dir.is_some_and(|dir| matches!(named_secret_store(dir, stem).load(), Ok(Some(_))))
        }
        _ => false,
    }
}

/// Writes a key or named secret; a saved key is masked and fetched at once.
fn secret_write(
    dir: Option<&Path>,
    worker: Option<&RemoteWorker>,
    target: &Target,
    value: &str,
) -> Result<(), String> {
    if let Some(kind) = key_kind(target) {
        let keys = KeyStore::new(dir);
        keys.save(kind, value)?;
        crate::remote::refresh_masks(&keys);
        if let Some(worker) = worker {
            worker.wake();
        }
        return Ok(());
    }
    let Target::Named(stem) = target else {
        return Err(UNSUPPORTED.to_owned());
    };
    let dir = dir.ok_or_else(|| "No private storage on this device.".to_owned())?;
    named_secret_store(dir, stem)
        .save(value)
        .map_err(|_| NOT_SAVED.to_owned())
}

/// The Save tap for a key or named secret, run on the secret thread. It may have waited behind
/// other store work, so the age is checked again here.
fn commit_secret(
    dir: Option<&Path>,
    worker: Option<&RemoteWorker>,
    target: &Target,
    event: &ProvisionEvent,
    received: Instant,
) -> Result<(), String> {
    if received.elapsed() >= PROVISION_STALE_AFTER {
        return Err(TIMED_OUT.to_owned());
    }
    match decide(event.replace, secret_exists(dir, target)) {
        Decision::AlreadySet => Err(ALREADY_SET.to_owned()),
        Decision::Show { .. } => secret_write(dir, worker, target, event.value.expose()),
    }
}

fn calendar_item(item: &ProvisionKind) -> Option<ProvisionedAccount<'_>> {
    match item {
        ProvisionKind::CalendarIcsUrl => Some(ProvisionedAccount::Ics),
        ProvisionKind::Caldav { server, username } => {
            Some(ProvisionedAccount::CalDav { server, username })
        }
        _ => None,
    }
}

/// True when an account for this item already exists.
fn calendar_exists(
    settings: &AppSettings,
    vault: &dyn CredentialVault,
    event: &ProvisionEvent,
) -> bool {
    calendar_item(&event.item).is_some_and(|item| {
        let ics = matches!(item, ProvisionedAccount::Ics).then(|| event.value.expose());
        !provision_matches(settings, vault, item, ics, event.name.as_deref()).is_empty()
    })
}

/// The Save tap for a calendar account, run on the secret thread like [`commit_secret`]. The
/// `calendars` are the ones a CalDAV login found.
fn commit_calendar(
    settings: &mut AppSettings,
    vault: &mut dyn CredentialVault,
    event: &ProvisionEvent,
    calendars: &[CalendarInfo],
    received: Instant,
) -> Result<(), String> {
    if received.elapsed() >= PROVISION_STALE_AFTER {
        return Err(TIMED_OUT.to_owned());
    }
    let item = calendar_item(&event.item).ok_or_else(|| UNSUPPORTED.to_owned())?;
    match decide(event.replace, calendar_exists(settings, vault, event)) {
        Decision::AlreadySet => Err(ALREADY_SET.to_owned()),
        Decision::Show { .. } => provision_account(
            settings,
            vault,
            item,
            event.name.as_deref(),
            event.value.expose(),
            event.replace,
            calendars,
        )
        .map_err(str::to_owned),
    }
}

/// What the current request is waiting for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    /// Looking for an existing value; not on screen yet.
    Checking,
    /// On screen, waiting for the user.
    Ready,
    /// Being stored; Save and Decline are ignored until it has finished.
    Saving,
}

struct Current {
    request: ProvisionRequest,
    stage: Stage,
}

#[derive(Default)]
struct Queue {
    waiting: VecDeque<ProvisionRequest>,
    current: Option<Current>,
}

struct PendingSave {
    receiver: std::sync::mpsc::Receiver<Result<Vec<CalendarInfo>, &'static str>>,
}

struct Shared {
    dir: Option<PathBuf>,
    accounts: AccountRuntime,
    worker: Option<RemoteWorker>,
    manager: Option<ManagerHandle>,
    queue: RefCell<Queue>,
    pending_save: RefCell<Option<PendingSave>>,
}

/// Keeps the polling timer alive.
pub struct ProvisionRuntime {
    _timer: slint::Timer,
}

fn show(ui: &GlanceApp, request: &ProvisionRequest, replacing: bool, waiting: usize) {
    let event = &request.event;
    ui.set_provision_helper(SharedString::from(request.helper_name.as_str()));
    ui.set_provision_kind(SharedString::from(kind_label(&event.item)));
    ui.set_provision_detail(SharedString::from(
        detail_lines(&event.item, event.name.as_deref()).join("\n"),
    ));
    ui.set_provision_note(SharedString::from(note_for(&event.item)));
    ui.set_provision_size(SharedString::from(format!(
        "{} characters, hidden",
        event.value.expose().chars().count()
    )));
    ui.set_provision_replace(replacing);
    ui.set_provision_waiting(i32::try_from(waiting).unwrap_or(i32::MAX));
    ui.set_provision_open(true);
}

/// Moves the next usable request on screen, answering the ones that never need the user.
fn advance(ui: &GlanceApp, shared: &Rc<Shared>) {
    loop {
        let next = {
            let mut queue = shared.queue.borrow_mut();
            if queue.current.is_some() {
                return;
            }
            queue.waiting.pop_front()
        };
        let Some(request) = next else {
            ui.set_provision_open(false);
            return;
        };
        if !request.reply.is_open() {
            continue;
        }
        if request.received.elapsed() >= PROVISION_STALE_AFTER {
            request.reply.answer(Err(TIMED_OUT));
            continue;
        }
        let Some(target) = route(&request.event.item, request.event.name.as_deref()) else {
            request.reply.answer(Err(UNSUPPORTED));
            continue;
        };
        check_existing(ui, shared, request, target);
        return;
    }
}

/// Holds the request off screen while the secret thread looks for an existing value.
fn check_existing(ui: &GlanceApp, shared: &Rc<Shared>, request: ProvisionRequest, target: Target) {
    ui.set_provision_open(false);
    let event = (!is_secret_file(&target)).then(|| request.event.clone());
    shared.queue.borrow_mut().current = Some(Current {
        request,
        stage: Stage::Checking,
    });
    let done_shared = shared.clone();
    if let Some(event) = event {
        shared.accounts.with_vault(
            ui,
            move |settings, vault| calendar_exists(settings, vault, &event),
            move |ui, exists| checked(ui, &done_shared, exists),
        );
        return;
    }
    let dir = shared.dir.clone();
    let weak = ui.as_weak();
    let queued = crate::secret_jobs::submit(
        move || secret_exists(dir.as_deref(), &target),
        move |exists| {
            if let Some(ui) = weak.upgrade() {
                checked(&ui, &done_shared, exists);
            }
        },
    );
    if queued.is_err() {
        checked(ui, shared, None);
    }
}

/// Shows the checked request, or answers it when the user need not be asked.
fn checked(ui: &GlanceApp, shared: &Rc<Shared>, exists: Option<bool>) {
    let Some(current) = shared.queue.borrow_mut().current.take() else {
        return;
    };
    let request = current.request;
    if !request.reply.is_open() {
        advance(ui, shared);
        return;
    }
    let decision = exists.map(|exists| decide(request.event.replace, exists));
    match decision {
        _ if request.received.elapsed() >= PROVISION_STALE_AFTER => {
            request.reply.answer(Err(TIMED_OUT));
        }
        None => request.reply.answer(Err(NOT_SAVED)),
        Some(Decision::AlreadySet) => request.reply.answer(Err(ALREADY_SET)),
        Some(Decision::Show { replacing }) => {
            let mut queue = shared.queue.borrow_mut();
            show(ui, &request, replacing, queue.waiting.len());
            queue.current = Some(Current {
                request,
                stage: Stage::Ready,
            });
            return;
        }
    }
    advance(ui, shared);
}

fn poll(ui: &GlanceApp, shared: &Rc<Shared>) {
    poll_pending_save(ui, shared);
    if let Some(manager) = &shared.manager {
        let incoming = manager.take_provisions();
        if !incoming.is_empty() {
            shared.queue.borrow_mut().waiting.extend(incoming);
        }
    }
    let has_current = shared.queue.borrow().current.is_some();
    if has_current {
        let waiting = shared.queue.borrow().waiting.len();
        ui.set_provision_waiting(i32::try_from(waiting).unwrap_or(i32::MAX));
    } else {
        advance(ui, shared);
    }
}

/// Answers a CalDAV Save once its background login check returns.
fn poll_pending_save(ui: &GlanceApp, shared: &Rc<Shared>) {
    let outcome = {
        let pending = shared.pending_save.borrow();
        let Some(pending) = pending.as_ref() else {
            return;
        };
        match pending.receiver.try_recv() {
            Ok(outcome) => outcome,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => Err("calendar server unavailable"),
        }
    };
    shared.pending_save.borrow_mut().take();
    match outcome {
        Ok(calendars) => save_calendar(ui, shared, calendars),
        Err(error) => saved(ui, shared, Some(Err(error.to_owned()))),
    }
}

/// Adds the calendar account of the request being saved off the UI thread, then answers.
fn save_calendar(ui: &GlanceApp, shared: &Rc<Shared>, calendars: Vec<CalendarInfo>) {
    let (event, received) = {
        let queue = shared.queue.borrow();
        let Some(current) = queue.current.as_ref() else {
            return;
        };
        (current.request.event.clone(), current.request.received)
    };
    let done_shared = shared.clone();
    shared.accounts.with_vault(
        ui,
        move |settings, vault| commit_calendar(settings, vault, &event, &calendars, received),
        move |ui, result| {
            if matches!(result, Some(Ok(()))) {
                done_shared.accounts.provisioned(ui);
            }
            saved(ui, &done_shared, result);
        },
    );
}

/// Saves a key or named secret off the UI thread and answers when it is done.
fn save_secret(ui: &GlanceApp, shared: &Rc<Shared>, target: Target) {
    let (event, received) = {
        let queue = shared.queue.borrow();
        let Some(current) = queue.current.as_ref() else {
            return;
        };
        // The copy's value is wiped when the job drops it.
        (current.request.event.clone(), current.request.received)
    };
    let dir = shared.dir.clone();
    let worker = shared.worker.clone();
    let done_shared = shared.clone();
    let weak = ui.as_weak();
    let queued = crate::secret_jobs::submit(
        move || commit_secret(dir.as_deref(), worker.as_ref(), &target, &event, received),
        move |result| {
            if let Some(ui) = weak.upgrade() {
                saved(&ui, &done_shared, result);
            }
        },
    );
    if queued.is_err() {
        saved(ui, shared, None);
    }
}

/// Checks a CalDAV login on a thread of its own; [`poll_pending_save`] picks up the answer.
fn check_login(shared: &Rc<Shared>, server: String, username: String, password: String) {
    let password = glance_calendar::SecretString::new(password);
    let (sender, receiver) = std::sync::mpsc::channel();
    // A failed spawn drops the sender, which the poll reports as unavailable.
    let _ = std::thread::Builder::new().spawn(move || {
        let outcome = glance_calendar::BlockingHttpClient::new()
            .map_err(|_| "calendar server unavailable")
            .and_then(|client| {
                glance_calendar::check_caldav_account(
                    &client,
                    &server,
                    &username,
                    password.as_str(),
                )
                .map_err(|error| crate::accounts::provision_caldav_error(&error))
            });
        let _ = sender.send(outcome);
    });
    *shared.pending_save.borrow_mut() = Some(PendingSave { receiver });
}

/// The Save tap: starts saving the request on screen, or answers it when it is already dead.
fn save_current(ui: &GlanceApp, shared: &Rc<Shared>) {
    let (target, item, value) = {
        let mut queue = shared.queue.borrow_mut();
        let Some(current) = queue.current.as_mut() else {
            return;
        };
        if current.stage != Stage::Ready {
            return;
        }
        current.stage = Stage::Saving;
        let request = &current.request;
        let alive = request.reply.is_open() && request.received.elapsed() < PROVISION_STALE_AFTER;
        let target = route(&request.event.item, request.event.name.as_deref());
        (
            target.filter(|_| alive),
            request.event.item.clone(),
            request.event.value.clone(),
        )
    };
    match (target, item) {
        (None, _) => saved(ui, shared, Some(Err(TIMED_OUT.to_owned()))),
        (Some(_), ProvisionKind::Caldav { server, username }) => {
            check_login(shared, server, username, value.expose().to_owned());
        }
        (Some(Target::IcsAccount), _) => save_calendar(ui, shared, Vec::new()),
        (Some(target), _) => save_secret(ui, shared, target),
    }
}

/// Answers the request on screen and moves on. After a save the store has finished, so its result
/// is the truth even if the stale limit passed meanwhile.
fn saved(ui: &GlanceApp, shared: &Rc<Shared>, result: Option<Result<(), String>>) {
    let Some(current) = shared.queue.borrow_mut().current.take() else {
        return;
    };
    let result = result.unwrap_or_else(|| Err(NOT_SAVED.to_owned()));
    current
        .request
        .reply
        .answer(result.as_ref().map(|_| ()).map_err(String::as_str));
    advance(ui, shared);
}

/// Wires the confirmation screen to the helper manager. With no manager (snapshots, tests) the
/// screen just never opens.
pub fn attach(
    ui: &GlanceApp,
    manager: Option<ManagerHandle>,
    dir: Option<&Path>,
    accounts: AccountRuntime,
    worker: Option<RemoteWorker>,
) -> ProvisionRuntime {
    let shared = Rc::new(Shared {
        dir: dir.map(Path::to_path_buf),
        accounts,
        worker,
        manager,
        queue: RefCell::new(Queue::default()),
        pending_save: RefCell::new(None),
    });
    wire(ui, &shared);
    let timer = slint::Timer::default();
    if shared.manager.is_some() {
        let weak = ui.as_weak();
        timer.start(slint::TimerMode::Repeated, POLL_INTERVAL, move || {
            if let Some(ui) = weak.upgrade() {
                poll(&ui, &shared);
            }
        });
    }
    ProvisionRuntime { _timer: timer }
}

fn wire(ui: &GlanceApp, shared: &Rc<Shared>) {
    {
        let weak = ui.as_weak();
        let shared = shared.clone();
        ui.on_provision_save(move || {
            let Some(ui) = weak.upgrade() else { return };
            save_current(&ui, &shared);
        });
    }
    {
        let weak = ui.as_weak();
        let shared = shared.clone();
        ui.on_provision_decline(move || {
            let Some(ui) = weak.upgrade() else { return };
            let busy = shared
                .queue
                .borrow()
                .current
                .as_ref()
                .is_some_and(|current| current.stage != Stage::Ready);
            if busy {
                return;
            }
            saved(&ui, &shared, Some(Err(DECLINED.to_owned())));
        });
    }
}

/// Fills the screen with made-up values for design checks (`GLANCE_PREVIEW_STATE=provision`).
/// Nothing is stored and nobody is answered.
pub fn preview(ui: &GlanceApp) {
    ui.set_provision_helper("Kshitiz's PC".into());
    ui.set_provision_kind("CalDAV account".into());
    ui.set_provision_detail(
        "Name: Work\nServer: https://dav.example.com/\nUser: me@example.com".into(),
    );
    ui.set_provision_note(
        note_for(&ProvisionKind::Caldav {
            server: String::new(),
            username: String::new(),
        })
        .into(),
    );
    ui.set_provision_size("24 characters, hidden".into());
    ui.set_provision_replace(true);
    ui.set_provision_waiting(2);
    ui.set_provision_open(true);
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use glance_client::SecretText;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use crate::cli::Options;
    use crate::secret_jobs::settle;
    use crate::test_platform::test_ui;

    static COUNTER: AtomicUsize = AtomicUsize::new(1);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let n = COUNTER.fetch_add(1, Ordering::SeqCst);
            let path = std::env::temp_dir()
                .join(format!("glance-provision-test-{}-{n}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Saves like a tap on Save would.
    fn commit(dir: Option<&Path>, event: &ProvisionEvent) -> Result<(), String> {
        let target = route(&event.item, event.name.as_deref()).unwrap();
        commit_secret(dir, None, &target, event, Instant::now())
    }

    fn event(
        item: ProvisionKind,
        name: Option<&str>,
        value: &str,
        replace: bool,
    ) -> ProvisionEvent {
        ProvisionEvent {
            id: 1,
            schema: 1,
            item,
            name: name.map(str::to_owned),
            value: SecretText::new(value.to_owned()),
            replace,
            requires_confirmation: true,
        }
    }

    fn files(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn routes_each_kind_to_its_store() {
        assert_eq!(
            route(&ProvisionKind::OpencodeApiKey, None),
            Some(Target::OpenCodeKey)
        );
        assert_eq!(
            route(&ProvisionKind::GithubToken, Some("x")),
            Some(Target::GithubToken)
        );
        assert_eq!(
            route(&ProvisionKind::CalendarIcsUrl, None),
            Some(Target::IcsAccount)
        );
        assert_eq!(
            route(
                &ProvisionKind::Caldav {
                    server: "https://dav.example/".into(),
                    username: "me".into()
                },
                None
            ),
            Some(Target::CalDavAccount)
        );
        assert_eq!(
            route(&ProvisionKind::ClaudeApiKey, None),
            Some(Target::Named("claude_api_key-default".into()))
        );
        assert_eq!(
            route(
                &ProvisionKind::Generic {
                    name: "weather.api-key".into()
                },
                Some("ignored")
            ),
            Some(Target::Named("generic-weather_api-key".into()))
        );
        assert_eq!(route(&ProvisionKind::Unknown, None), None);
    }

    #[test]
    fn display_names_cannot_escape_the_data_folder() {
        assert_eq!(file_part("../../etc/passwd"), "______etc_passwd");
        assert_eq!(file_part("Work Key"), "work_key");
        assert_eq!(file_part("  "), "default");
        assert!(!file_part("a/b\\c:d").contains(['/', '\\', ':', '.']));
        let target = route(&ProvisionKind::ClaudeApiKey, Some("../x")).unwrap();
        assert_eq!(target, Target::Named("claude_api_key-___x".into()));
    }

    #[test]
    fn replace_rules() {
        assert_eq!(decide(false, false), Decision::Show { replacing: false });
        assert_eq!(decide(true, false), Decision::Show { replacing: false });
        assert_eq!(decide(true, true), Decision::Show { replacing: true });
        assert_eq!(decide(false, true), Decision::AlreadySet);
    }

    #[test]
    fn friendly_labels_and_details() {
        assert_eq!(
            kind_label(&ProvisionKind::OpencodeApiKey),
            "OpenCode Go API key"
        );
        assert_eq!(kind_label(&ProvisionKind::GithubToken), "GitHub token");
        assert_eq!(kind_label(&ProvisionKind::CalendarIcsUrl), "Calendar link");
        assert_eq!(kind_label(&ProvisionKind::ClaudeApiKey), "Claude key");
        assert_eq!(
            kind_label(&ProvisionKind::Generic {
                name: "weather.api-key".into()
            }),
            "weather.api-key"
        );
        let caldav = ProvisionKind::Caldav {
            server: "https://dav.example/".into(),
            username: "me".into(),
        };
        assert_eq!(kind_label(&caldav), "CalDAV account");
        assert_eq!(
            detail_lines(&caldav, Some("Work")),
            vec!["Name: Work", "Server: https://dav.example/", "User: me"]
        );
        assert!(detail_lines(&ProvisionKind::GithubToken, None).is_empty());
        assert!(note_for(&ProvisionKind::ClaudeApiKey).contains("Nothing in Glance uses it yet"));
    }

    #[test]
    fn api_keys_go_to_the_api_keys_page_stores() {
        let _snapshot = crate::secret_jobs::snapshot_test_lock();
        let dir = TempDir::new();
        commit(
            Some(&dir.0),
            &event(
                ProvisionKind::OpencodeApiKey,
                None,
                "sk-opencode-1234",
                false,
            ),
        )
        .unwrap();
        commit(
            Some(&dir.0),
            &event(ProvisionKind::GithubToken, None, "ghp_token5678", false),
        )
        .unwrap();
        let keys = KeyStore::new(Some(&dir.0));
        assert_eq!(
            keys.load(KeyKind::OpenCodeGo).unwrap().as_str(),
            "sk-opencode-1234"
        );
        assert_eq!(
            keys.load(KeyKind::Github).unwrap().as_str(),
            "ghp_token5678"
        );
        assert_eq!(
            files(&dir.0),
            vec!["github-token.txt", "opencode-go-key.txt"]
        );
    }

    #[test]
    fn named_secrets_use_their_own_files() {
        let dir = TempDir::new();
        commit(
            Some(&dir.0),
            &event(ProvisionKind::ClaudeApiKey, Some("Work"), "sk-ant-1", false),
        )
        .unwrap();
        commit(
            Some(&dir.0),
            &event(
                ProvisionKind::Generic {
                    name: "weather.api-key".into(),
                },
                None,
                "w-1",
                false,
            ),
        )
        .unwrap();
        assert_eq!(
            files(&dir.0),
            vec!["claude_api_key-work.txt", "generic-weather_api-key.txt"]
        );
        assert!(
            KeyStore::new(Some(&dir.0))
                .load(KeyKind::OpenCodeGo)
                .is_none()
        );
    }

    #[test]
    fn existing_values_need_replace() {
        let _snapshot = crate::secret_jobs::snapshot_test_lock();
        let dir = TempDir::new();
        commit(
            Some(&dir.0),
            &event(ProvisionKind::GithubToken, None, "ghp_old11111", false),
        )
        .unwrap();
        let again = commit(
            Some(&dir.0),
            &event(ProvisionKind::GithubToken, None, "ghp_new22222", false),
        );
        assert_eq!(again, Err(ALREADY_SET.to_owned()));
        assert_eq!(
            KeyStore::new(Some(&dir.0))
                .load(KeyKind::Github)
                .unwrap()
                .as_str(),
            "ghp_old11111"
        );
        commit(
            Some(&dir.0),
            &event(ProvisionKind::GithubToken, None, "ghp_new22222", true),
        )
        .unwrap();
        assert_eq!(
            KeyStore::new(Some(&dir.0))
                .load(KeyKind::Github)
                .unwrap()
                .as_str(),
            "ghp_new22222"
        );
        // Named secrets follow the same rule.
        let claude =
            |value: &str, replace| event(ProvisionKind::ClaudeApiKey, None, value, replace);
        commit(Some(&dir.0), &claude("one", false)).unwrap();
        assert_eq!(
            commit(Some(&dir.0), &claude("two", false)),
            Err(ALREADY_SET.to_owned())
        );
        commit(Some(&dir.0), &claude("two", true)).unwrap();
    }

    #[test]
    fn calendar_items_become_accounts_with_their_secret_in_the_vault() {
        let mut settings = AppSettings::default();
        let mut vault = glance_calendar::MemoryVault::new();
        let mut commit = |settings: &mut AppSettings, event: &ProvisionEvent, received| {
            commit_calendar(settings, &mut vault, event, &[], received)
        };
        let link = |replace| {
            let url = "https://cal.example/a.ics";
            event(ProvisionKind::CalendarIcsUrl, None, url, replace)
        };
        let login = |replace| {
            let item = ProvisionKind::Caldav {
                server: "https://dav.example/".into(),
                username: "me".into(),
            };
            event(item, Some("Work"), "app-password", replace)
        };
        let now = Instant::now();
        let stale = now - PROVISION_STALE_AFTER;
        assert_eq!(
            commit(&mut settings, &link(false), stale),
            Err(TIMED_OUT.to_owned())
        );
        assert!(settings.accounts.is_empty());
        for item in [link(false), login(false)] {
            assert_eq!(commit(&mut settings, &item, now), Ok(()));
        }
        assert_eq!(settings.accounts.len(), 2);
        for item in [link(false), login(false)] {
            assert_eq!(
                commit(&mut settings, &item, now),
                Err(ALREADY_SET.to_owned())
            );
        }
        for item in [link(true), login(true)] {
            assert_eq!(commit(&mut settings, &item, now), Ok(()));
        }
        assert_eq!(settings.accounts.len(), 2);
        let secrets: Vec<String> = settings
            .accounts
            .iter()
            .map(|account| {
                vault
                    .load(&account.id)
                    .unwrap()
                    .unwrap()
                    .as_str()
                    .to_owned()
            })
            .collect();
        assert_eq!(secrets, ["https://cal.example/a.ics", "app-password"]);
    }

    #[test]
    fn missing_storage_and_bad_keys_are_refused_without_the_value() {
        let _snapshot = crate::secret_jobs::snapshot_test_lock();
        let error = commit(
            None,
            &event(ProvisionKind::GithubToken, None, "SECRET-VALUE", true),
        )
        .unwrap_err();
        assert!(!error.contains("SECRET-VALUE"));
        // A rejected key is explained without echoing it.
        let dir = TempDir::new();
        let error = commit(
            Some(&dir.0),
            &event(
                ProvisionKind::GithubToken,
                None,
                "SECRET VALUE with spaces",
                true,
            ),
        )
        .unwrap_err();
        assert!(!error.contains("SECRET"));
        assert!(files(&dir.0).is_empty());
    }

    fn queue_shared(dir: &Path, ui: &GlanceApp) -> Rc<Shared> {
        let options = Options {
            data_dir: Some(dir.to_path_buf()),
            ..Options::default()
        };
        let shared = Rc::new(Shared {
            dir: Some(dir.to_path_buf()),
            accounts: crate::accounts::attach(ui, &options),
            worker: None,
            manager: None,
            queue: RefCell::new(Queue::default()),
            pending_save: RefCell::new(None),
        });
        wire(ui, &shared);
        shared
    }

    #[test]
    fn advance_shows_one_request_and_decline_answers_it() {
        let _snapshot = crate::secret_jobs::snapshot_test_lock();
        let dir = TempDir::new();
        let ui = test_ui();
        let shared = queue_shared(&dir.0, &ui);
        let (request, mut answers) = ProvisionRequest::test_request(
            event(
                ProvisionKind::OpencodeApiKey,
                Some("Work"),
                "sk-1234",
                false,
            ),
            "Kshitiz's PC",
        );
        shared.queue.borrow_mut().waiting.push_back(request);
        advance(&ui, &shared);
        settle();
        assert!(ui.get_provision_open());
        assert_eq!(ui.get_provision_helper().as_str(), "Kshitiz's PC");
        assert_eq!(ui.get_provision_kind().as_str(), "OpenCode Go API key");
        assert_eq!(ui.get_provision_detail().as_str(), "Name: Work");
        assert_eq!(ui.get_provision_size().as_str(), "7 characters, hidden");
        assert!(!ui.get_provision_replace());
        assert_eq!(ui.get_provision_waiting(), 0);

        ui.invoke_provision_decline();
        assert_eq!(answers.try_recv().unwrap(), (1, Err(DECLINED.to_owned())));
        assert!(!ui.get_provision_open());
    }

    #[test]
    fn advance_answers_requests_that_need_no_user() {
        let _snapshot = crate::secret_jobs::snapshot_test_lock();
        let dir = TempDir::new();
        KeyStore::new(Some(&dir.0))
            .save(KeyKind::Github, "ghp_old")
            .unwrap();
        let ui = test_ui();
        let shared = queue_shared(&dir.0, &ui);
        let (already, mut already_answers) = ProvisionRequest::test_request(
            event(ProvisionKind::GithubToken, None, "ghp_new", false),
            "pc",
        );
        let (unsupported, mut unsupported_answers) =
            ProvisionRequest::test_request(event(ProvisionKind::Unknown, None, "x", false), "pc");
        let (mut stale, mut stale_answers) = ProvisionRequest::test_request(
            event(ProvisionKind::OpencodeApiKey, None, "x", false),
            "pc",
        );
        stale.received = Instant::now() - PROVISION_STALE_AFTER;
        let (closed, closed_answers) = ProvisionRequest::test_request(
            event(ProvisionKind::OpencodeApiKey, None, "x", false),
            "pc",
        );
        drop(closed_answers);
        let (shown, _shown_answers) = ProvisionRequest::test_request(
            event(ProvisionKind::OpencodeApiKey, None, "x", false),
            "pc",
        );
        shared
            .queue
            .borrow_mut()
            .waiting
            .extend([already, unsupported, stale, closed, shown]);
        advance(&ui, &shared);
        settle();
        assert_eq!(
            already_answers.try_recv().unwrap(),
            (1, Err(ALREADY_SET.to_owned()))
        );
        assert_eq!(
            unsupported_answers.try_recv().unwrap(),
            (1, Err(UNSUPPORTED.to_owned()))
        );
        assert_eq!(
            stale_answers.try_recv().unwrap(),
            (1, Err(TIMED_OUT.to_owned()))
        );
        assert!(ui.get_provision_open());
    }

    #[test]
    fn save_stores_the_value_and_answers_ok() {
        let _snapshot = crate::secret_jobs::snapshot_test_lock();
        let dir = TempDir::new();
        let ui = test_ui();
        let shared = queue_shared(&dir.0, &ui);
        let (request, mut answers) = ProvisionRequest::test_request(
            event(
                ProvisionKind::OpencodeApiKey,
                None,
                "sk-opencode-1234",
                false,
            ),
            "pc",
        );
        shared.queue.borrow_mut().waiting.push_back(request);
        advance(&ui, &shared);
        settle();
        ui.invoke_provision_save();
        // Stored is not reported until the store has answered; a second tap and Decline are
        // ignored meanwhile.
        assert!(answers.try_recv().is_err());
        ui.invoke_provision_save();
        ui.invoke_provision_decline();
        assert!(answers.try_recv().is_err());
        settle();
        assert_eq!(answers.try_recv().unwrap(), (1, Ok(())));
        assert!(answers.try_recv().is_err());
        assert_eq!(
            KeyStore::new(Some(&dir.0))
                .load(KeyKind::OpenCodeGo)
                .unwrap()
                .as_str(),
            "sk-opencode-1234"
        );
        assert!(!ui.get_provision_open());
    }

    #[test]
    fn queued_saves_recheck_age_and_replace_rules() {
        let _snapshot = crate::secret_jobs::snapshot_test_lock();
        let dir = TempDir::new();
        let commit = |value: &str, replace, received| {
            commit_secret(
                Some(&dir.0),
                None,
                &Target::GithubToken,
                &event(ProvisionKind::GithubToken, None, value, replace),
                received,
            )
        };
        let stale = Instant::now() - PROVISION_STALE_AFTER;
        assert_eq!(commit("ghp_late", false, stale), Err(TIMED_OUT.to_owned()));
        assert!(files(&dir.0).is_empty());
        assert_eq!(commit("ghp_first", false, Instant::now()), Ok(()));
        assert_eq!(
            commit("ghp_second", false, Instant::now()),
            Err(ALREADY_SET.to_owned())
        );
    }

    #[test]
    fn a_failed_save_is_answered_as_an_error() {
        let _snapshot = crate::secret_jobs::snapshot_test_lock();
        let dir = TempDir::new();
        // A folder where the secret file belongs makes the write fail.
        std::fs::create_dir_all(dir.0.join("claude_api_key-default.txt")).unwrap();
        let ui = test_ui();
        let shared = queue_shared(&dir.0, &ui);
        let (request, mut answers) = ProvisionRequest::test_request(
            event(ProvisionKind::ClaudeApiKey, None, "SECRET-VALUE", true),
            "pc",
        );
        shared.queue.borrow_mut().waiting.push_back(request);
        advance(&ui, &shared);
        settle();
        ui.invoke_provision_save();
        settle();
        assert_eq!(answers.try_recv().unwrap(), (1, Err(NOT_SAVED.to_owned())));
        assert!(!ui.get_provision_open());
    }

    #[test]
    fn save_adds_a_calendar_account_and_answers_ok() {
        let dir = TempDir::new();
        let ui = test_ui();
        let shared = queue_shared(&dir.0, &ui);
        let (request, mut answers) = ProvisionRequest::test_request(
            event(
                ProvisionKind::CalendarIcsUrl,
                None,
                "https://cal.example/a.ics",
                false,
            ),
            "pc",
        );
        shared.queue.borrow_mut().waiting.push_back(request);
        advance(&ui, &shared);
        settle();
        assert!(ui.get_provision_open());
        ui.invoke_provision_save();
        // Not reported until the vault has it; a second tap adds nothing.
        ui.invoke_provision_save();
        assert!(answers.try_recv().is_err());
        settle();
        assert_eq!(answers.try_recv().unwrap(), (1, Ok(())));
        assert!(answers.try_recv().is_err());
        assert!(!ui.get_provision_open());
        assert_eq!(slint::Model::row_count(&ui.get_accounts()), 1);
        let saved = AppSettings::load(&dir.0.join("calendar-accounts.json")).unwrap();
        assert_eq!(saved.accounts.len(), 1);
    }

    #[test]
    fn poll_advances_the_queue_and_keeps_the_waiting_count() {
        let _snapshot = crate::secret_jobs::snapshot_test_lock();
        let dir = TempDir::new();
        let ui = test_ui();
        let shared = queue_shared(&dir.0, &ui);
        poll(&ui, &shared);
        assert!(!ui.get_provision_open());
        let (first, _first_answers) = ProvisionRequest::test_request(
            event(ProvisionKind::OpencodeApiKey, None, "a", false),
            "pc",
        );
        let (second, _second_answers) = ProvisionRequest::test_request(
            event(ProvisionKind::OpencodeApiKey, None, "b", false),
            "pc",
        );
        shared.queue.borrow_mut().waiting.extend([first, second]);
        poll(&ui, &shared);
        // Buttons do nothing while the existing value is still being looked up.
        assert!(!ui.get_provision_open());
        ui.invoke_provision_decline();
        settle();
        poll(&ui, &shared);
        assert!(ui.get_provision_open());
        assert_eq!(ui.get_provision_waiting(), 1);
    }

    #[test]
    fn attach_without_a_manager_wires_the_screen_and_preview_fills_it() {
        let dir = TempDir::new();
        let ui = test_ui();
        let options = Options {
            data_dir: Some(dir.0.clone()),
            ..Options::default()
        };
        let accounts = crate::accounts::attach(&ui, &options);
        let runtime = attach(&ui, None, Some(&dir.0), accounts, None);
        // Nothing is queued, so both buttons are safe no-ops.
        ui.invoke_provision_save();
        ui.invoke_provision_decline();
        assert!(!ui.get_provision_open());

        preview(&ui);
        assert!(ui.get_provision_open());
        assert_eq!(ui.get_provision_helper().as_str(), "Kshitiz's PC");
        assert_eq!(ui.get_provision_kind().as_str(), "CalDAV account");
        assert!(ui.get_provision_replace());
        assert_eq!(ui.get_provision_waiting(), 2);
        assert!(
            ui.get_provision_detail()
                .as_str()
                .contains("Server: https://dav.example.com/")
        );
        drop(runtime);
    }
}
