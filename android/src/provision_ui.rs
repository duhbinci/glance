//! Confirmation screen for calendars the helper sends to this phone (GL-8): a secret link or a
//! CalDAV login. Anything else a helper may send is refused.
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
use std::rc::Rc;
use std::time::{Duration, Instant};

use glance_calendar::{AppSettings, CalendarInfo, CredentialVault};
use glance_client::{ProvisionEvent, ProvisionKind};
use slint::{ComponentHandle, SharedString};

use crate::GlanceApp;
use crate::accounts::{AccountRuntime, ProvisionedAccount, provision_account, provision_matches};
use crate::helper_manager::{ManagerHandle, PROVISION_STALE_AFTER, ProvisionRequest};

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

/// What to do with an item this phone takes.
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
pub fn kind_label(item: &ProvisionKind) -> &'static str {
    match item {
        ProvisionKind::CalendarIcsUrl => "Calendar link",
        ProvisionKind::Caldav { .. } => "CalDAV account",
        _ => "Unknown item",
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
        ProvisionKind::CalendarIcsUrl => "Adds a calendar link account. The link stays hidden.",
        ProvisionKind::Caldav { .. } => {
            "Signs in to the server and adds a calendar account. The password stays hidden."
        }
        _ => "",
    }
}

/// The account an item becomes. `None` means the phone does not take it.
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

/// The Save tap for a calendar account, run on the secret thread. It may have waited behind
/// other store work, so the age is checked again here. The `calendars` are the ones a CalDAV login found.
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
    accounts: AccountRuntime,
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
        if calendar_item(&request.event.item).is_none() {
            request.reply.answer(Err(UNSUPPORTED));
            continue;
        }
        check_existing(ui, shared, request);
        return;
    }
}

/// Holds the request off screen while the secret thread looks for an existing account.
fn check_existing(ui: &GlanceApp, shared: &Rc<Shared>, request: ProvisionRequest) {
    ui.set_provision_open(false);
    let event = request.event.clone();
    shared.queue.borrow_mut().current = Some(Current {
        request,
        stage: Stage::Checking,
    });
    let done_shared = shared.clone();
    shared.accounts.with_vault(
        ui,
        move |settings, vault| calendar_exists(settings, vault, &event),
        move |ui, exists| checked(ui, &done_shared, exists),
    );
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
    let (alive, item, value) = {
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
        (
            alive,
            request.event.item.clone(),
            request.event.value.clone(),
        )
    };
    match item {
        _ if !alive => saved(ui, shared, Some(Err(TIMED_OUT.to_owned()))),
        ProvisionKind::Caldav { server, username } => {
            check_login(shared, server, username, value.expose().to_owned());
        }
        _ => save_calendar(ui, shared, Vec::new()),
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
    accounts: AccountRuntime,
) -> ProvisionRuntime {
    let shared = Rc::new(Shared {
        accounts,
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
    ui.set_provision_helper("Alex's PC".into());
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
    use std::path::{Path, PathBuf};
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

    fn link(url: &str, replace: bool) -> ProvisionEvent {
        event(ProvisionKind::CalendarIcsUrl, None, url, replace)
    }

    #[test]
    fn only_calendars_are_taken() {
        assert!(calendar_item(&ProvisionKind::CalendarIcsUrl).is_some());
        let caldav = ProvisionKind::Caldav {
            server: "https://dav.example/".into(),
            username: "me".into(),
        };
        assert!(calendar_item(&caldav).is_some());
        for item in [
            ProvisionKind::OpencodeApiKey,
            ProvisionKind::GithubToken,
            ProvisionKind::ClaudeApiKey,
            ProvisionKind::Generic { name: "x".into() },
            ProvisionKind::Unknown,
        ] {
            assert!(calendar_item(&item).is_none());
        }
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
        assert_eq!(kind_label(&ProvisionKind::CalendarIcsUrl), "Calendar link");
        let caldav = ProvisionKind::Caldav {
            server: "https://dav.example/".into(),
            username: "me".into(),
        };
        assert_eq!(kind_label(&caldav), "CalDAV account");
        assert_eq!(
            detail_lines(&caldav, Some("Work")),
            vec!["Name: Work", "Server: https://dav.example/", "User: me"]
        );
        assert!(detail_lines(&ProvisionKind::CalendarIcsUrl, None).is_empty());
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

    fn queue_shared(dir: &Path, ui: &GlanceApp) -> Rc<Shared> {
        let options = Options {
            data_dir: Some(dir.to_path_buf()),
            ..Options::default()
        };
        let shared = Rc::new(Shared {
            accounts: crate::accounts::attach(ui, &options),
            manager: None,
            queue: RefCell::new(Queue::default()),
            pending_save: RefCell::new(None),
        });
        wire(ui, &shared);
        shared
    }

    #[test]
    fn advance_shows_one_request_and_decline_answers_it() {
        let dir = TempDir::new();
        let ui = test_ui();
        let shared = queue_shared(&dir.0, &ui);
        let (request, mut answers) = ProvisionRequest::test_request(
            event(
                ProvisionKind::CalendarIcsUrl,
                Some("Work"),
                "https://cal.example/a.ics",
                false,
            ),
            "Alex's PC",
        );
        shared.queue.borrow_mut().waiting.push_back(request);
        advance(&ui, &shared);
        settle();
        assert!(ui.get_provision_open());
        assert_eq!(ui.get_provision_helper().as_str(), "Alex's PC");
        assert_eq!(ui.get_provision_kind().as_str(), "Calendar link");
        assert_eq!(ui.get_provision_detail().as_str(), "Name: Work");
        assert_eq!(ui.get_provision_size().as_str(), "25 characters, hidden");
        assert!(!ui.get_provision_replace());
        assert_eq!(ui.get_provision_waiting(), 0);

        ui.invoke_provision_decline();
        assert_eq!(answers.try_recv().unwrap(), (1, Err(DECLINED.to_owned())));
        assert!(!ui.get_provision_open());
    }

    #[test]
    fn advance_answers_requests_that_need_no_user() {
        let dir = TempDir::new();
        let ui = test_ui();
        let shared = queue_shared(&dir.0, &ui);
        let url = "https://cal.example/a.ics";
        let (first, mut first_answers) = ProvisionRequest::test_request(link(url, false), "pc");
        shared.queue.borrow_mut().waiting.push_back(first);
        advance(&ui, &shared);
        settle();
        ui.invoke_provision_save();
        settle();
        assert_eq!(first_answers.try_recv().unwrap(), (1, Ok(())));
        let (already, mut already_answers) = ProvisionRequest::test_request(link(url, false), "pc");
        let (unsupported, mut unsupported_answers) = ProvisionRequest::test_request(
            event(ProvisionKind::GithubToken, None, "x", false),
            "pc",
        );
        let (mut stale, mut stale_answers) =
            ProvisionRequest::test_request(link("https://cal.example/b.ics", false), "pc");
        stale.received = Instant::now() - PROVISION_STALE_AFTER;
        let (closed, closed_answers) =
            ProvisionRequest::test_request(link("https://cal.example/b.ics", false), "pc");
        drop(closed_answers);
        let (shown, _shown_answers) =
            ProvisionRequest::test_request(link("https://cal.example/b.ics", false), "pc");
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
        // Not reported until the vault has it; a second tap and Decline are ignored.
        ui.invoke_provision_save();
        ui.invoke_provision_decline();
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
        let dir = TempDir::new();
        let ui = test_ui();
        let shared = queue_shared(&dir.0, &ui);
        poll(&ui, &shared);
        assert!(!ui.get_provision_open());
        let (first, _first_answers) =
            ProvisionRequest::test_request(link("https://cal.example/a.ics", false), "pc");
        let (second, _second_answers) =
            ProvisionRequest::test_request(link("https://cal.example/b.ics", false), "pc");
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
        let runtime = attach(&ui, None, accounts);
        // Nothing is queued, so both buttons are safe no-ops.
        ui.invoke_provision_save();
        ui.invoke_provision_decline();
        assert!(!ui.get_provision_open());

        preview(&ui);
        assert!(ui.get_provision_open());
        assert_eq!(ui.get_provision_helper().as_str(), "Alex's PC");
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
