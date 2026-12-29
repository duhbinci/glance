You are the orchestrator for one task: build the World clock page of Glance, in the root of this repository. You plan, delegate and review. The subagents write the code.

## Read first

1. `docs/world-clock-dial.md`: the spec. It decides how everything behaves and looks.
2. `docs/design/world-clock/design.png`: the approved design. In order: Home, Sydney, Delhi, partway between Delhi and Home, London, then upright with Home and with Tokyo.
3. `docs/design/world-clock/design-source.html`: the source of that design, with the working maths for stops, label places, blending, drag and flick. Use it as reference for the maths. It needs its own runtime, so it won't run in a browser.

If the spec and the design disagree, follow the spec and tell me.

## Current state

- The repo has a lot of uncommitted work that this task builds on. Work in the current directory on the current branch. Don't create a git worktree: it would not contain that work. Don't stash, reset, restore or check out files.
- `android/src/world_page.rs` has `pub mod arc` with tests. It was written for an earlier design where dragging moved the time. Reuse what fits and remove the rest: the time shift, ±12 hour span, two label levels and night ranges are gone.
- `Haptics.kt`, `GlanceActivity.haptic(kind)` and `android_bridge::haptic(kind: i32)` exist, but nothing calls them. Kinds: 0 step, 1 hour, 2 select, 3 reset. Use 0 for the light tick and 2 for a new city, and remove kinds that end up unused.
- The page still draws the old compass dial. Its code is in `world_page.rs`, `runtime.rs`, `app.slint`, `world.slint`, `dial.slint` and `shared/core/src/dial.rs`. Search for `Gesture::Compass`, `dial_rotation`, `rest_rotation`, `nearest_city` and `wrap_180`.

## Subagents

Use Paseo to create both as your own subagents in this workspace, with local isolation and `notifyOnFinish` on. Check the model IDs with `list_models` first. If one is missing, ask me instead of choosing another.

**1. Logic: `opencode/opencode-go/deepseek-v4-pro`**
Owns all Rust and Kotlin files the page needs: `android/src/**`, `android/kotlin/**`, `shared/core/src/dial.rs` and `shared/core/src/settings.rs`.
- Pure, tested functions for stops, label places, blending between cities, end stops, flick, settling and haptic steps. Time is passed in, never read inside.
- The page's data, the drag, tap and 60-second return, haptics, and removal of the compass code.
- Home's time zone: when Home follows the phone's location, use the phone's time zone. `effective_home()` in `shared/core/src/settings.rs` uses the saved place's zone today, which is wrong away from it.

**2. Interface: `opencode/opencode-go/subq-savant-1.4-free`**
Owns `android/ui/world.slint`, `android/ui/dial.slint`, and only the World clock parts of `android/ui/app.slint`.
- The disc, marks, city lines, labels, pointer, top text and city details, in landscape and upright, scaled as the spec says.
- Dragging on the dial must not change the page. Swiping outside it must.

## Order

1. Read the code, then write the contract between Rust and Slint yourself: property names, types, callbacks, and which side works out what. Rust does the maths and Slint only draws. Give both agents the same contract.
2. Start Logic. Start Interface at the same time, with sample values that match the contract.
3. Each agent edits only its own files. If it needs a change elsewhere, it asks you.
4. When both finish, read the whole diff yourself, connect the two sides, and send problems back to the agent that owns the file.
5. Update `docs/design-system.md` and the World clock lines in `docs/plan.md`.

Give each subagent the paths of the spec and design, its files, the contract, the rules below and the checks it must run. They can't see this conversation.

## Rules

- Don't commit, push, tag, open a pull request or change `.github/`.
- Don't change other pages. Their layout is separate work.
- Location stays rounded to one decimal.
- No personal details, tokens or keys in code, docs or tests.
- Don't delete files you didn't create, except compass code that nothing uses any more.

## Checks

Run these yourself at the end. A subagent saying they passed is not enough.

- `cargo test -p glance-android`, plus the tests of the crate in `shared/core`
- `cargo fmt --check`
- `cargo clippy -p glance-android --all-targets`
- Preview snapshots of the World page with `glance-preview` (`--page`, `--size WxH` and `--snapshot`; see `android/src/cli.rs`) at 800x360, 360x800, 640x360, 915x412, 1280x800 and 412x915. Open each picture and compare it with `design.png`. Nothing may overlap or be cut off.
- Snapshots with Home, a city ahead, a city behind, and two cities 15 minutes apart selected.

## Report

Tell me what was built, the result of each check, where the snapshots are, anything that differs from the spec, and what still needs checking on a real phone. Haptics and the feel of the drag can only be checked there.
