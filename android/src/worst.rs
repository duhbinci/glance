//! Preview-only: the least kind data that can really arrive, to see what breaks.
//!
//! `GLANCE_PREVIEW_STATE=worst` fills every page with it, `one` with single items and counts of 1.

use crate::calendar_source::{DeviceSnapshot, sample_snapshot};
use crate::ui::{GlanceApp, ServerContainerRow, ServerDownloadRow, ServerMediaRow, ShortcutItem};
use crate::usage_focus::{
    ACTIVITY_DAYS, AiActivity, DayActivity, ProviderId, UsageFocus, UsageMeter, UsageProvider,
};
use crate::work::{
    AiSession, FailedAction, GithubWork, MyPullRequest, ReviewRequest, ShipData,
    ShippedPullRequest, WorkData,
};
use glance_core::Timestamp;
use slint::{ModelRc, SharedString, VecModel};

/// A pull request title at the 256 characters GitHub allows.
const LONG_TITLE: &str = "fix(android/calendar): stop the agenda from skipping all-day events that start before midnight in the home time zone when the phone was restarted while a daylight saving change was pending, and add regression tests for Kathmandu, Lord Howe and the Azores";
/// A repository name at the 100 characters GitHub allows, without a place to break.
const LONG_REPO: &str = "northwind-industries-holdings-internal-platform-infrastructure-terraform-modules-and-shared-actions1";
const LONG_BRANCH: &str =
    "dependabot/npm_and_yarn/packages/dashboard/typescript-eslint/eslint-plugin-8.46.2";

fn ago(now: Timestamp, seconds: i64) -> Timestamp {
    Timestamp::from_second(now.as_second().saturating_sub(seconds)).unwrap_or(now)
}

fn text(value: &str) -> SharedString {
    SharedString::from(value)
}

/// Fills every page with the worst case.
pub fn apply(ui: &GlanceApp, now: Timestamp) {
    music(ui);
    crate::work::show_sessions(ui, &sessions(now), now);
    crate::work::show_ship(ui, &ship(now), now);
    crate::work::show_usages(ui, usages(now), now);
    system(ui);
    shortcuts(ui);
    // The icon joins the row after the first layout, as it does when weather loads.
    ui.set_home_mood(text("partly"));
    ui.set_home_temp(text("-12°"));
    ui.set_home_cond(text("Partly cloudy"));
    ui.set_home_detail(text("high -10°, low -28° · old"));
    ui.set_world_city(text("San Fernando del Valle de Catamarca (Argentina)"));
    ui.set_focus_total(text("48 sessions · 1,200 min today"));
}

/// Fills the server screen with the worst case and opens it.
pub fn apply_server(ui: &GlanceApp) {
    crate::server_ui::preview(ui);
    let host = "nas-basement-rack-2.tail1a2b3c.ts.net";
    ui.set_server_helper_name(text("Aleksandra Wiśniewska-Kowalczyk's basement server"));
    ui.set_server_picker(text("Aleksandra Wiśniewska-Kowalczyk's basement server"));
    ui.set_server_host(text(host));
    ui.set_server_status(text("Last update 3 days ago"));
    ui.set_server_download(text("1,023.9 MB/s"));
    ui.set_server_upload(text("1,023.9 KB/s"));
    ui.set_server_cpu(text("100%"));
    ui.set_server_cpu_bar(1.0);
    ui.set_server_disk(text("100% · /mnt/backup-drive-western-digital"));
    ui.set_server_disk_bar(1.0);
    ui.set_server_containers_summary(text("124 / 128 running"));
    ui.set_server_container_rows(ModelRc::new(VecModel::from(vec![
        ServerContainerRow {
            name: text("northwind-monitoring-stack-prometheus-node-exporter-1"),
            status: text("restarting · unhealthy · exit code 137"),
            bad: true,
        },
        ServerContainerRow {
            name: text("db"),
            status: text(""),
            bad: false,
        },
    ])));
    ui.set_server_download_rows(ModelRc::new(VecModel::from(vec![ServerDownloadRow {
        name: text(
            "The.Lord.of.the.Rings.The.Return.of.the.King.2003.EXTENDED.2160p.UHD.BluRay.x265.mkv",
        ),
        detail: text("99.9% · downloading metadata · 1,023 KB/s · 128d 14h"),
        progress: 1.0,
        bad: false,
    }])));
    ui.set_server_activity_rows(ModelRc::new(VecModel::from(vec![ServerMediaRow {
        title: text("Dr. Strangelove or: How I Learned to Stop Worrying and Love the Bomb"),
        detail: text("1964 · Movie · Radarr · 365 days ago"),
        bad: true,
    }])));
    ui.set_server_footer(text("Up 1,284d 23h  ·  Containers 124/128  ·  Load 128.42"));
}

/// Fills the pages with single items, so every count reads 1.
pub fn apply_one(ui: &GlanceApp, now: Timestamp) {
    let mut work = sessions(now);
    work.sessions.truncate(1);
    if let Some(github) = &mut work.github {
        github.review_requests.drain(..1);
        github.review_requests.truncate(1);
        github.my_prs.clear();
    }
    let mut merged = ship(now);
    merged.shipped.drain(..1);
    merged.shipped.truncate(1);
    merged.failed.drain(..1);
    merged.failed.truncate(1);
    crate::work::show_sessions(ui, &work, now);
    crate::work::show_ship(ui, &merged, now);
    let mut focus = UsageFocus::default();
    let mut today = [DayActivity::default(); ACTIVITY_DAYS];
    today[ACTIVITY_DAYS - 1] = DayActivity {
        written: 1,
        read: 1,
        replies: 1,
        sessions: 1,
    };
    focus.activity = Some(AiActivity {
        day: jiff::tz::TimeZone::system().to_datetime(now).date(),
        tools: vec![(ProviderId::Claude, today)],
        models: vec![("o3".to_owned(), 1)],
    });
    crate::work::show_usages(ui, focus, now);
    ui.set_focus_total(text("1 session · 1 min today"));
}

fn music(ui: &GlanceApp) {
    ui.set_music_source(text("YouTube Music Desktop App"));
    // Falls back to a real song title at the long end, with tall accents.
    let title = std::env::var("GLANCE_PREVIEW_TITLE").unwrap_or_else(|_| {
        "Several Species of Small Furry Animals Gathered Together in a Cave and Grooving with a Pict (2011 Remastered Version)".to_owned()
    });
    ui.set_music_title(title.into());
    ui.set_music_artist(text(
        "Nguyễn Hồng Ẩn, Sigur Rós, The Presidents of the United States of America, …And You Will Know Us by the Trail of Dead",
    ));
    ui.set_music_album(text(
        "When the Pawn Hits the Conflicts He Thinks Like a King (Deluxe Anniversary Edition)",
    ));
    ui.set_music_progress(0.999);
    ui.set_music_time(text("-11:59:59"));
    ui.set_music_ends(text("Ends at 12:59 AM"));
    ui.set_music_playing(true);
    ui.set_music_has_track(true);
    ui.set_music_has_volume(true);
    ui.set_music_volume(1.0);
}

fn sessions(now: Timestamp) -> WorkData {
    let session = |title: &str, status: &str, age: i64| AiSession {
        title: title.to_owned(),
        tool: "claude".to_owned(),
        status: status.to_owned(),
        since: (age > 0).then(|| ago(now, age)),
    };
    let review = |title: &str, repo: &str, number: u64, ci: &str| ReviewRequest {
        title: title.to_owned(),
        repo: repo.to_owned(),
        number,
        ci: ci.to_owned(),
    };
    let mine = |title: &str, repo: &str, number: u64, review: &str, ci: &str| MyPullRequest {
        title: title.to_owned(),
        repo: repo.to_owned(),
        number,
        review: review.to_owned(),
        ci: ci.to_owned(),
    };
    WorkData {
        sessions: (0..12)
            .map(|index| session(LONG_REPO, "busy", 86_400 * index))
            .collect(),
        github: Some(GithubWork {
            review_requests: vec![
                review(LONG_TITLE, LONG_REPO, 184_213, "FAILURE"),
                review("x", "x", 1, ""),
                review(
                    "修复安卓日历页面在夏令时切换时跳过全天事件的问题",
                    "glance",
                    7,
                    "PENDING",
                ),
            ],
            my_prs: vec![
                mine(LONG_REPO, LONG_REPO, 99_999, "CHANGES_REQUESTED", "FAILURE"),
                mine("", "glance", 8, "", ""),
            ],
            error: None,
        }),
    }
}

fn ship(now: Timestamp) -> ShipData {
    let merged =
        |title: &str, repo: &str, number: u64, age: i64, deploy: &str| ShippedPullRequest {
            title: title.to_owned(),
            repo: repo.to_owned(),
            number,
            at: ago(now, age),
            deploy: deploy.to_owned(),
        };
    let failed = |name: &str, repo: &str, branch: &str, age: i64| FailedAction {
        name: name.to_owned(),
        repo: repo.to_owned(),
        branch: branch.to_owned(),
        at: ago(now, age),
    };
    let mut shipped = vec![
        merged(LONG_TITLE, LONG_REPO, 184_213, 5, "failure"),
        merged("x", "x", 1, 59, ""),
        merged(
            "Cập nhật giao diện đồng hồ thế giới",
            "glance",
            7,
            400 * 86_400,
            "success",
        ),
    ];
    shipped.extend((0..125).map(|_| merged(LONG_REPO, LONG_REPO, 99_999, 60, "running")));
    ShipData {
        error: None,
        shipped,
        failed: vec![
            failed(
                "Build, test and publish the signed Android release for all architectures",
                LONG_REPO,
                LONG_BRANCH,
                60,
            ),
            failed("CI", "x", "", 23 * 3_600),
            failed("CI", "glance", LONG_BRANCH, 3_600),
        ],
    }
}

fn usages(now: Timestamp) -> UsageFocus {
    let meter = |label: &str, pct: f64, reset: Option<i64>, limited: bool| UsageMeter {
        label: label.to_owned(),
        pct,
        resets_at: reset.map(|seconds| ago(now, -seconds)),
        limited,
    };
    let provider = |id: ProviderId, meters: Vec<UsageMeter>, error: Option<&str>| UsageProvider {
        id,
        name: id.name().to_owned(),
        at: ago(now, 3 * 86_400),
        meters,
        error: error.map(str::to_owned),
    };
    let mut focus = UsageFocus::default();
    focus.observe(
        &provider(
            ProviderId::Claude,
            vec![
                meter("5-hour", 100.0, Some(59), true),
                meter(
                    "Weekly",
                    99.6,
                    Some(6 * 86_400 + 23 * 3_600 + 59 * 60),
                    false,
                ),
                meter("Weekly (Sonnet and Haiku)", 0.4, None, false),
            ],
            Some("The sign-in has expired. Run claude on the PC to sign in again."),
        ),
        now,
    );
    focus.observe(
        &provider(
            ProviderId::Codex,
            vec![meter("Monthly", 100.0, Some(30 * 86_400), true)],
            None,
        ),
        now,
    );
    let day = |written: u64| DayActivity {
        written,
        read: written * 900,
        replies: written / 900,
        sessions: 1_284,
    };
    focus.activity = Some(AiActivity {
        day: jiff::tz::TimeZone::system().to_datetime(now).date(),
        tools: vec![
            (
                ProviderId::Claude,
                [
                    day(1),
                    day(0),
                    day(188_888_888),
                    day(0),
                    day(3),
                    day(9_999),
                    day(128_888_888),
                ],
            ),
            (ProviderId::Codex, [day(999_999); ACTIVITY_DAYS]),
        ],
        models: vec![
            (
                "us.anthropic.claude-sonnet-4-5-20250929-v1:0".to_owned(),
                288_888_888,
            ),
            (
                "accounts/fireworks/models/qwen3-coder-480b-a35b-instruct".to_owned(),
                999_999,
            ),
            ("o3".to_owned(), 1),
        ],
    });
    focus
}

fn system(ui: &GlanceApp) {
    ui.set_system_cpu_value(text("100"));
    ui.set_system_cpu_sub(text("Intel(R) Xeon(R) Platinum 8592+ Processor · 104°C"));
    ui.set_system_gpu_value(text("100"));
    ui.set_system_gpu_sub(text("NVIDIA GeForce RTX 4070 Ti SUPER Laptop GPU · 104°C"));
    ui.set_system_memory_value(text("1023.9"));
    ui.set_system_memory_unit(text("GB"));
    ui.set_system_memory_sub(text("of 1024 GB"));
    ui.set_system_vram_value(text("127.9"));
    ui.set_system_vram_unit(text("GB"));
    ui.set_system_vram_sub(text("of 128 GB"));
    ui.set_system_disk_value(text("100"));
    ui.set_system_disk_unit(text("%"));
    ui.set_system_disk_sub(text("of 1023.9 TB"));
    ui.set_system_download_value(text("1023.9"));
    ui.set_system_download_unit(text("MB/s"));
    ui.set_system_upload_value(text("1023.9"));
    ui.set_system_upload_unit(text("KB/s"));
}

fn shortcuts(ui: &GlanceApp) {
    let labels = [
        "Visual Studio Code - Insiders",
        "X",
        "Aufgabenverwaltung",
        "Geschwindigkeitsbegrenzung",
        "Restart the home media server",
        "",
        "Bật chế độ ban đêm",
        "Mute",
        "Lock",
        "打开终端",
        "Server",
        "Snipping Tool",
    ];
    let items: Vec<ShortcutItem> = crate::pages::sample_shortcuts()
        .into_iter()
        .zip(labels)
        .map(|(item, label)| ShortcutItem {
            label: text(label),
            ..item
        })
        .collect();
    ui.set_shortcut_items(ModelRc::new(VecModel::from(items)));
}

/// The sample calendars with the worst titles, places and lengths.
pub fn calendar(now: Timestamp) -> DeviceSnapshot {
    let mut snapshot = sample_snapshot(now);
    for calendar in &mut snapshot.calendars {
        calendar.name =
            "aleksandra.wisniewska-kowalczyk@northwind-industries-holdings.example.com".to_owned();
    }
    for account in &mut snapshot.accounts {
        account.label =
            "bartholomew.fitzgerald@northwind-industries-holdings.example.com".to_owned();
    }
    let titles = [
        "Quarterly business review with the platform, design and customer success teams (rescheduled from Thursday)",
        "",
        "1:1",
        "Họp nhóm về Ẩm thực và Kỹ thuật",
    ];
    for (event, title) in snapshot.events.iter_mut().skip(1).zip(titles) {
        event.title = title.to_owned();
        event.location =
            "Conference room Kilimanjaro, 14th floor, 1600 Pennsylvania Avenue NW, Washington, DC 20500"
                .to_owned();
    }
    if let Some(first) = snapshot.events.first().cloned() {
        snapshot.events[0].title = titles[0].to_owned();
        for index in 0..60 {
            let mut event = first.clone();
            event.uid = format!("worst-{index}");
            event.title = "Donaudampfschifffahrtsgesellschaftskapitänsbesprechung".to_owned();
            event.start = ago(now, -(3 + index) * 3_600);
            event.end = ago(now, -(4 + index) * 3_600);
            snapshot.events.push(event);
        }
    }
    snapshot
}
