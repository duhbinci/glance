# Glance Design System Schema

Canonical UI specification for **Glance** (Slint on Android at **1600×720 physical / 800×360 logical, scale 2.0**, and later SwiftUI on iOS).  
Reconciles:
- Latest implemented PhoneBox styles (`phonebox-config/screens/styles/{tokens,base,components}.css`, `scripts/shared.js`, `pages/*`)
- 11-screen mock-up deck (`PhoneBox screens.pdf`)
- Jolly Door-experience token schema (`data-dc-design-system-vars` and `day`/`dusk`/`night` palettes)
- Glance architecture and A1 prototype ([plan.md](plan.md), [milestones.md](milestones.md), [a1-design.md](../.worktrees/briefs/a1-design.md))

---

## 1. Machine-Readable Token Schema

`1 cqh = 3.6 dp (7.2 px)`, `1 cqw = 8.0 dp (16.0 px)` on the reference `800×360 dp` (`1600×720 px`) panel. All layout sizes scale proportionally from usable height `u = window_height - inset_top - inset_bottom`.

```json
{
  "schemaVersion": "1.0.0",
  "canvas": {
    "referencePhysical": { "width": 1600, "height": 720, "ppi": 270 },
    "referenceLogical": { "width": 800, "height": 360, "scale": 2.0 },
    "units": { "cqhToDp": 3.6, "cqwToDp": 8.0, "capHeightRatio": 0.7, "mmPerDp": 0.188 }
  },
  "safeArea": {
    "gutterCqw": 4.5,
    "gutterDp": 36,
    "worstCaseHorizontalInsetDp": 40,
    "minBottomPaddingDp": 8.5,
    "rules": {
      "skyAndArtBleed": "full_window",
      "interactiveAndText": "inside_safe_area_plus_gutter"
    }
  },
  "spacing": {
    "xs": { "dp": 4, "px": 8, "cqh": 1.11 },
    "sm": { "dp": 8, "px": 16, "cqw": 1.0, "jolly": "--space-1 (8px)" },
    "controlGap": { "dp": 10, "px": 20, "cqw": 1.25 },
    "md": { "dp": 12, "px": 24, "jolly": "--space-3 (24px)" },
    "marginA1": { "dp": 15, "px": 30, "formula": "u / 24" },
    "lg": { "dp": 22, "px": 44, "jolly": "--space-4 (44px)" },
    "gutter": { "dp": 36, "px": 72, "cqw": 4.5, "jolly": "--space-5 (72px)" },
    "dotSize": { "dp": 6.5, "px": 13, "cqh": 1.8 },
    "dotGap": { "dp": 7.2, "px": 14.4, "cqw": 0.9 }
  },
  "radii": {
    "sm": { "cqh": 1.0, "dp": 3.6, "px": 7.2 },
    "tile": { "cqh": 2.4, "dp": 8.5, "px": 17, "jolly": "--radius-tile (17px)" },
    "pill": { "dp": 999, "px": 999, "jolly": "--radius-pill (999px)" },
    "circle": "50%"
  },
  "borders": {
    "ruleWidth": { "cqh": 0.28, "dp": 1.0, "px": 2.0 },
    "ruleVerticalTopCqh": 7.8,
    "ruleVerticalHeightCqh": 66.7,
    "badgeStroke": { "cqh": 0.3, "dp": 1.1, "px": 2.2 },
    "dividerHeightDp": 1.0,
    "focusOutlineWidthCqh": 0.3,
    "focusOutlineOffsetCqh": 0.6
  },
  "touchTargets": {
    "minSizeCqh": 11.0,
    "minSizeDp": 48,
    "invisibleHitPadCqh": 1.5,
    "invisibleHitPadMaxDp": 8,
    "swipeDeadzoneDp": 12,
    "swipeCommitDp": 72,
    "swipeAxisRatio": 1.5,
    "dialTapThresholdDp": 4,
    "dialDeadCenterRadiusDp": 20,
    "homeSwipeStartBottomRatio": 0.75,
    "homeSwipeMinVerticalRatio": 0.16
  },
  "motion": {
    "easeOut": [0.23, 1.0, 0.32, 1.0],
    "pressDurationMs": 160,
    "pressScale": 0.97,
    "pageSpring": { "damping": 1.0, "responseSec": 0.45, "startsAtFingerSpeed": true },
    "pageCard": { "restScale": 1.0, "awayScale": 0.82, "dim": 0.55, "cornerRatio": 0.09, "followsFinger": true },
    "enterDurationMs": 240,
    "enterMaxDurationMs": 420,
    "staggerMs": 40,
    "dialSettleDurationMs": [480, 700],
    "marquee": {
      "dwellMs": 2000,
      "speedDpPerSec": 40,
      "minDurationSec": 14,
      "reset": "hard_cut"
    },
    "reducedMotion": {
      "transitions": false,
      "entrances": "fade_only",
      "marquee": "static_ellipsis"
    },
    "artIdleMotion": "none"
  },
  "typography": {
    "families": {
      "display": ["Space Grotesk", "Segoe UI", "Roboto", "sans-serif"],
      "mono": ["Space Mono", "ui-monospace", "Cascadia Mono", "Consolas", "monospace"],
      "devanagariFallback": ["Noto Sans Devanagari"]
    },
    "numericRules": {
      "tabularNums": true,
      "steadyClockCells": { "digitWidthEm": 0.62, "colonWidthEm": 0.30, "devanagariMaxEm": 0.66 },
      "minusChar": "\u2212"
    },
    "leading": {
      "none": 1.0,
      "clockStack": 0.94,
      "heading": 1.15,
      "tight": 1.2,
      "text": 1.25,
      "loose": 1.3
    },
    "roles": {
      "count":    { "cqh": 22.2, "dp": 80.0, "px": 160, "weight": 600, "family": "display", "leading": 1.0,  "tracking": "-0.04em", "read3m": "easy" },
      "clock2L":  { "cqh": 19.5, "dp": 70.2, "px": 140, "weight": 600, "family": "display", "leading": 0.94, "tracking": "-0.04em", "read3m": "easy" },
      "display":  { "cqh": 12.2, "dp": 43.9, "px": 88,  "weight": 600, "family": "display", "leading": 1.0,  "tracking": "-0.04em", "read3m": "effort_to_easy" },
      "heading":  { "cqh": 10.0, "dp": 36.0, "px": 72,  "weight": 600, "family": "display", "leading": 1.15, "tracking": "-0.02em", "read3m": "effort" },
      "title":    { "cqh": 7.2,  "dp": 25.9, "px": 52,  "weight": 600, "family": "display", "leading": 1.15, "tracking": "0em",     "read3m": "borderline" },
      "subtitle": { "cqh": 6.1,  "dp": 22.0, "px": 44,  "weight": 500, "family": "display", "leading": 1.25, "tracking": "0em",     "read3m": "not_3m" },
      "callout":  { "cqh": 6.0,  "dp": 21.6, "px": 43,  "weight": 600, "family": "display", "leading": 1.25, "tracking": "0em",     "read3m": "not_3m" },
      "lead":     { "cqh": 5.6,  "dp": 20.2, "px": 40,  "weight": 600, "family": "display", "leading": 1.25, "tracking": "0em",     "read3m": "not_3m" },
      "key":      { "cqh": 5.0,  "dp": 18.0, "px": 36,  "weight": 600, "family": "display", "leading": 1.25, "tracking": "0em",     "read3m": "not_3m" },
      "strong":   { "cqh": 4.4,  "dp": 15.8, "px": 32,  "weight": 600, "family": "display", "leading": 1.25, "tracking": "0em",     "read3m": "not_3m" },
      "body":     { "cqh": 4.2,  "dp": 15.1, "px": 30,  "weight": 500, "family": "display", "leading": 1.25, "tracking": "0em",     "read3m": "not_3m" },
      "small":    { "cqh": 4.0,  "dp": 14.4, "px": 29,  "weight": 500, "family": "display", "leading": 1.25, "tracking": "0em",     "read3m": "not_3m" },
      "caption":  { "cqh": 3.9,  "dp": 14.0, "px": 28,  "weight": 500, "family": "display", "leading": 1.25, "tracking": "0em",     "read3m": "not_3m" },
      "note":     { "cqh": 3.6,  "dp": 13.0, "px": 26,  "weight": 500, "family": "display", "leading": 1.3,  "tracking": "0em",     "read3m": "not_3m" },
      "label":    { "cqh": 3.2,  "dp": 11.5, "px": 23,  "weight": 700, "family": "mono",    "leading": 1.25, "tracking": "0.08em",  "transform": "uppercase", "read3m": "not_3m" },
      "floor":    { "cqh": 3.0,  "dp": 10.8, "px": 21.6,"weight": 600, "family": "display", "leading": 1.25, "tracking": "0em",     "read3m": "hard_floor" }
    }
  },
  "colors": {
    "themes": {
      "day": {
        "skyTop": "#6fa5df",
        "skyBottom": "#cfe3f5",
        "ink": "#141414",
        "onInk": "#ffffff",
        "soft": "rgba(20, 20, 20, 0.72)",
        "accentRed": "#c3262e",
        "tile": "rgba(255, 255, 255, 0.34)",
        "track": "rgba(20, 20, 20, 0.18)",
        "ok": "#1e7a3a",
        "warn": "#f2c230",
        "artC1": "#f4f9ff",
        "artC2": "#3c5fc4",
        "artC3": "#7aa2ec",
        "artGold": "#ffb400",
        "artBrick": "#e0502e",
        "artBrickShade": "#a8301c",
        "artLeaf": "#22b05a",
        "artEmber": "#ff8a1a",
        "orb": "#fdf3c8",
        "flags": ["#ffffff", "#e6232b", "#14a553", "#ffc800", "#1f5fe6"]
      },
      "night": {
        "skyTop": "#14203a",
        "skyBottom": "#2b3a5c",
        "ink": "#eef2f8",
        "onInk": "#14203a",
        "soft": "rgba(238, 242, 248, 0.72)",
        "accentRed": "#ff5a62",
        "tile": "rgba(255, 255, 255, 0.12)",
        "track": "rgba(238, 242, 248, 0.18)",
        "ok": "#4cc46c",
        "warn": "#f2c230",
        "artC1": "#a9c0ff",
        "artC2": "#3347b8",
        "artC3": "#5b78e0",
        "artGold": "#f0b020",
        "artBrick": "#c2455a",
        "artBrickShade": "#82284a",
        "artLeaf": "#1f9a78",
        "artEmber": "#f08a28",
        "orb": "#e9edf5"
      },
      "dusk": {
        "skyTop": "#eba64e",
        "skyBottom": "#fde6a6",
        "ink": "#1a1410",
        "onInk": "#ffffff",
        "soft": "rgba(26, 20, 16, 0.72)",
        "accentRed": "#c3262e",
        "tile": "rgba(255, 255, 255, 0.34)",
        "track": "rgba(26, 20, 16, 0.18)",
        "ok": "#1e7a3a",
        "warn": "#f2c230",
        "artC1": "#fff1c8",
        "artC2": "#b8456e",
        "artC3": "#f0956a",
        "orb": "#ffe0a3"
      },
      "dawn": {
        "skyTop": "#9a88d0",
        "skyBottom": "#f6cfdc",
        "ink": "#1a1430",
        "onInk": "#ffffff",
        "soft": "rgba(26, 20, 48, 0.74)",
        "accentRed": "#b81f3a",
        "tile": "rgba(255, 255, 255, 0.34)",
        "track": "rgba(26, 20, 48, 0.18)",
        "ok": "#1e7a3a",
        "warn": "#f2c230",
        "artC1": "#fbe8f0",
        "artC2": "#5b4a9e",
        "artC3": "#d98cb8"
      },
      "musicFixed": {
        "ground": "#15161a",
        "ink": "#f3f3f3",
        "soft": "rgba(243, 243, 243, 0.72)",
        "tile": "#2a2c35",
        "track": "#3a3c46",
        "artOpacity": 0.75
      }
    },
    "weatherModifiers": {
      "dayCloudy": {
        "appliesTo": ["overcast", "rain", "drizzle", "storm", "fog", "snow"],
        "skyTop": "#7f9ec6",
        "skyBottom": "#d2deec",
        "artC1": "#e8f0fa",
        "artC2": "#4d6aa8",
        "artC3": "#86a2d0",
        "artGold": "#e0a838",
        "artBrick": "#cc5a40",
        "artBrickShade": "#98402f",
        "artLeaf": "#3a9a68",
        "artEmber": "#e8902e"
      },
      "dayStormOverride": {
        "skyTop": "#556c94",
        "skyBottom": "#6a80a6",
        "ink": "#eef2f8",
        "onInk": "#14203a",
        "soft": "rgba(238, 242, 248, 0.82)",
        "accentRed": "#ff5a62",
        "tile": "rgba(20, 32, 58, 0.30)",
        "ok": "#4cc46c"
      },
      "nightCloudy": {
        "appliesTo": ["overcast", "rain", "drizzle", "storm", "fog", "snow"],
        "skyTop": "#1c2230",
        "skyBottom": "#323a4a",
        "artC1": "#8fa4d8",
        "artC2": "#34478e",
        "artC3": "#546fb4",
        "artGold": "#c89a2c",
        "artBrick": "#a8465a",
        "artBrickShade": "#702c48",
        "artLeaf": "#2c8068",
        "artEmber": "#d08030"
      },
      "dayHaze": {
        "skyTop": "#7fb0de",
        "skyBottom": "#e2ecf2",
        "washRgb": [245, 236, 214],
        "washTopAlpha": 0.06,
        "washBottomAlpha": 0.25
      },
      "nightHaze": {
        "washRgb": [245, 236, 214],
        "washTopAlpha": 0.03,
        "washBottomAlpha": 0.12
      },
      "fog": {
        "washRgb": [225, 233, 243],
        "washTopAlpha": 0.10,
        "washBottomAlpha": 0.35
      }
    },
    "series": {
      "a1Cities": ["#a277ff", "#61ffca", "#82e2ff", "#f694ff", "#ff6767", "#e8e08a"]
    },
    "freshnessStates": {
      "fresh": { "label": null, "opacity": 1.0 },
      "stale": { "label": "old", "opacity": 0.72, "badgeColor": "warn" },
      "missing": { "placeholder": "\u2013", "color": "soft" }
    }
  }
}
```

**Theme cascade precedence** (highest wins):
1. Fixed page ground (`music`: `#15161a`)
2. Time-of-day phase (`night`, `dusk`, `dawn`; default `day`)
3. Weather modifier (`wx-storm` flips day ink light; `night` overrides `wx-storm` ink/sky; `wx-haze` and `wx-fog` apply static `.wxfx` wash)

---

## 2. Component Inventory & Schema

| Component | Structure & Props | Visual Spec |
|---|---|---|
| **Stage / Page Shell** | `{ theme, weather, safeInsets, artScene, pageIndex, pageCount }` | Full-bleed sky gradient `180deg (s1 0%..70%, s2 100%)`. Z-layers: `0` sky + celestial, `1` static weather wash, `2` bottom SVG art band, `3` static rain/snow/mist, `4` UI content inside safe area. |
| **Vertical Rule (`.rule.v`)** | `{ x, top, height }` | `0.28 cqh` (`1 dp`) solid `accentRed`. Default `top: 7.8 cqh`, `height: 66.7 cqh`. Separates left hero block from right columns. |
| **Label (`.lbl`)** | `{ text }` | `Space Mono` 700, `3.2 cqh`, `0.08em` tracking, uppercase, `soft` color. |
| **Pill Badge (`.host` / `Now`)** | `{ text, variant: "outline" \| "solid" }` | Outline: `0.3 cqh` border in `ink`, pill radius, `0.2 cqh 1.4 cqh` pad, `label` type. Solid CTA: `accentRed` or `ink` fill, `onInk` text, `>= 48 dp` height. |
| **Hero Clock / Tally (`.num`)** | `{ primary, secondary, unit, steadyCells }` | Tabular numerals, weight `600`, `-0.04em` tracking, line-height `1.0` (`0.94` stacked 2-line). In Slint/SwiftUI without `tnum`, render fixed cells (`0.62 em` digit, `0.30 em` colon). |
| **Tile** | `{ label, title, subtitle, surface: "plain" \| "card" }` | Plain (Home/System): `.lbl` + `.mq` title (`key` 600) + `.mq` subtitle (`small` 500, `soft`). Card (Shortcuts): `tile` fill, `radius_tile` (`2.4 cqh`), `0 1.25 cqw` pad. |
| **List Row (`.it` / `.ev`)** | `{ dot?: StatusDot, title, subtitle, live?: bool, duration? }` | Status dot (`1.8 cqh` circle: `ok` green, `red` error/waiting, `warn` running, `soft` idle) + bold single-line `.mq` title + indented note line (`padding-left: dotSize + dotGap`). Live calendar event adds `0.8 cqh` left `accentRed` bar. |
| **Marquee (`.mq`)** | `{ text, align, active }` | Single-line, `clip: true`. If text fits: static at `align`. If overflow `> 2 px`: dwell `2.0 s`, linear scroll left at `40 px/s` (`max(14s, over/14)`), dwell `2.0 s`, hard-cut to `0`. Restarts on page show/text change; reduced-motion uses static ellipsis. |
| **World Clock Dial** | `{ discCx, discCy, discR, discGlass, marks, cityLines, pointer, cities[] (label x/y/angle/opacity/selected) }` | Hanging dark glass disc (`#05070C`, `0.62` night / `0.82` otherwise, `1 px` white `10%` outline), quarter/hour marks fading at the edges, white city lines, yellow pointer (`#FFD60A`), rotated code/time labels (selected yellow). Rust owns all geometry, stops, spreading, drag, flick, settle (240/420 ms quartic), haptics and 60 s Home return; Slint only draws. Portrait uses 108 px digits and the full-height scene. |
| **Buttons & Controls (`.k`, `.sc`)** | `{ icon, label, size: "sm" \| "lg", state }` | Circular `.k`: secondary `15 cqh` (`tile` fill), primary `20 cqh` (`ink` fill, `onInk` icon/text). Invisible hit halo `inset: -1.5 cqh`. Pressed state: `scale(0.97)` over `160 ms`. Volume pair: `13.5 cqh` rounded-tile buttons under level bar. |
| **Progress Ring** | `{ progress01, timeText, hintText }` | `65.3 cqh` circle, `-90°` start, `2.4` viewBox stroke (`track` background, `accentRed` draining arc), centered `16.7 cqh` `MM:SS` + `3.9 cqh` hint. Pulses `420 ms` on completion. |
| **Progress Bars & Gauges** | `{ value01, variant: "ink" \| "red" }` | Track `1.7–2.2 cqh` height (`track` fill, pill radius), filled bar (`ink` for media/vitals, `accentRed` for Claude/torrents). Custom-page `gauge` and `sparkline` reuse `track` + `ok`/`warn`/`accentRed` thresholds. |
| **Page Dots & Homebar** | `{ count, activeIndex, previewIndex? }` | Page dots (`a1-design.md`): `8 dp` (`10 dp` active), `16 dp` center spacing, `ink` active / `dim` inactive, centered at bottom safe edge. Homebar (non-Home pages): `14 cqw × 0.9 cqh` pill at `bottom: 2 cqh`, `ink` at `0.30` opacity. |
| **Weather & Art Layers** | `{ sceneId, phase, mood }` | Scene art: drawn city skylines (`scene-cities.slint`), generic city skyline (`scene-generic.slint`, per-city accent), or the London PNG. `WeatherFx` (`weather-fx.slint`) overlays a static phase/mood wash plus rain, snow or mist patterns mapped from the real weather mood; clear/partly stay clean, and a day storm flips info ink light. |
| **Empty / Loading / Stale / Missing** | `{ status: "fresh" \| "stale" \| "missing" \| "empty", ageText?, error? }` | Loading/missing numbers show `–` (`soft`). Empty collections show single-line `.empty` prompt (`4.0 cqh`, `soft`). Stale feeds keep last value, dim secondary accent or show `"updated X ago"` / `"old"` badge (never look live when disconnected). |

---

## 3. Layout Rules, 800×360 Grid & 3 m Readability

### Safe Area, Notch & Grid
- **Full-bleed canvas:** Stage fills `100%` of the window (`1600×720 px` / `800×360 dp`). Never letterbox.
- **Safe-area box:** `x0 = inset_left + gutter (36 dp)`, `Wc = width - inset_left - inset_right - 2 * gutter`. Worst case (both-side `40 dp` insets): `Wc = 648 dp` (or `690 dp` with `15 dp` margin). All single-line text boxes must fit or marquee inside `Wc`.
- **No text on art:** Reserve content zones first (`top: 4–7.8 cqh`, ending by `~75–82 cqh`); art sits below in the remaining `18–35 cqh` (`130–250 px` at `720 px`), or in a sky zone with stars/clouds pushed to `x >= 900 px` away from clock/weather text.
- **One line per field:** Titles, place names, tracks, and metrics never wrap; overflowing text uses `Marquee`. **Only exception:** Calendar hero event title wraps up to **3 lines** (`8 cqh`, `-webkit-line-clamp: 3`).
- **5 Page Layout Archetypes:**
  1. **Sky + Hero Clock + Detail + Art** (`Home`, `World clock`)
  2. **Left Tally + Red Rule + Multi-Column Lists** (`Calendar`, `Sessions`, `Ship`)
  3. **Left Hero Load + Red Rule + Metric Grid + Footer Tiles** (`System`, `Server`)
  4. **Media / Timer Split** (`Focus`: ring + center controls + rule + today list; `Music`: square cover + track + controls + volume)
  5. **Grid 4×3 + Bottom Action Bar** (`Shortcuts`; also `Custom pages` `12×6` grid)

### 3 m Readability Reconciliation
On a 6.5" `1600×720` screen (`~270 ppi`), `1 dp = 0.188 mm` and cap height `≈ 0.132 × dp`.
- **True 3 m readability** (5 arcmin = `4.4 mm` cap height) requires **`>= 33 dp` (`9.2 cqh`)**, and comfortable 3 m reading (`8.8 mm`) requires **`>= 67 dp` (`18.6 cqh`)**.
- **PhoneBox's `--text-floor`** is `3.0 cqh` (`10.8 dp`, `1.4 mm` cap)—readable at **~1 m (arm's length)**, while key numbers (`15–23.6 cqh`) and headings (`9.5–10 cqh`) carry **3 m glanceability**.
- **Canonical rule:** Keep primary values/clocks/counts at **`12.2–23.6 cqh`** (3 m glanceable) and never drop any text below **`3.0 cqh` (`11 dp`)** (`2.6–2.9 cqh` in `Server` must be raised to `>= 3.0 cqh`). Custom page editor enforces `>= 3.0 cqh` floor.

---

## 4. Built-in Page Map (All 11 Pages)

| # | Page | Purpose & Key Content | Data / State | Layout Pattern | Mock-up vs Implemented vs Glance Target |
|---|---|---|---|---|---|
| 1 | **Home** | Primary room-distance clock, dual date, local weather, next meeting | Local time, `npDate` (BS), `weather` (Open-Meteo), `cal` (next 24h non-all-day); `fresh`/`stale` | Archetype 1: 2-line clock (`19.5 cqh`) + red rule + weekday/EN+BS dates top-left; city/weather/rain mid-left; `Next meeting` tile top-right; Nepal art + sky | **PDF p.1/11** had hourly rain table, `New on server`, HN feed, corner stupa. **Implemented** drops HN/server tiles & hourly table for 3 m calm, drops AM/PM (sky phase conveys it), uses Nepali digits & full-bleed bottom art. **A1** uses 1-line horizontal clock; **A4** migrates to canonical implemented layout. |
| 2 | **World clock** | Saved cities, time diff, city weather & skyline | `places[]`, `weather` per place, local & city TZ; 60 s idle timer -> Home | Archetype 1/3: hanging city dial across the top; 2-line clock + date + red rule left; weekday/date/weather/diff right; city name under clock; scene art (Kathmandu vector, London/Sydney PNGs, generic skyline) and static `WeatherFx` wash/rain/snow/mist below. Portrait uses 108 px digits and fills the bottom with the scene | **Built (pending phone check):** hanging city dial replaces both the old compass dial and the A1 24 h scrub dial; see `docs/world-clock-dial.md` and `docs/design/world-clock/contract.md`. |
| 3 | **Calendar** | Current/next meeting hero + multi-day agenda | `cal` merged from device/Graph/CalDAV/ICS; 2–3 day window; live flag | Archetype 2: Left `30 cqw` hero (`Now`/`Next`, `20.8 cqh` time, 3-line title wrap, `in`/`until`) + red rule + right `57.1 cqw` agenda (roomy mode `<=5` rows, `+N more`) + temple art | **PDF p.2** and **Implemented** match closely; implemented adds `.roomy` scaling for `<=5` events, `live` red bar indicator, and temple pool (`nyatapola`/`patan`/`basantapur`). |
| 4 | **Focus** | Persistent Pomodoro timer + today's schedule | Persistent timer state (`focus` 25m / `short` 5m / `long` 15m, rounds, daily done) + `cal` today | Archetype 4: `65.3 cqh` draining progress ring left + mode/round/3 circular controls/today total center + red rule + `Today` list right + lake art | **PDF p.10** and **Implemented** match 1:1; Glance adds persistent timer storage across restarts (`plan.md §4`, `milestones.md A5`) and lake scenes (`phewa`/`rara`/`gosaikunda`). |
| 5 | **Music** | Now playing media + cover art + transport & volume | Helper `media` feed + binary cover art + `media` actions; `12 s` freshness window | Archetype 4: Fixed `#15161a` dark ground, `46 cqh` rounded square cover left; right column: source label, title/artist/album, progress bar + timestamps, `prev`/`play-pause`/`next` circles, volume bar + `−`/`+` tiles; `0.75` dimmed bottom art | **PDF p.3** has no art band and no volume level bar above `−`/`+`. **Implemented** adds the volume level bar and dimmed `0.75` bottom art band (keep both). |
| 6 | **Claude** | Multi-profile Claude Code 5-hour & weekly usage | Helper `claude-usage` per profile (`5h`, `7d`, `resetsAt`, `age`); `1..=3` columns | Archetype 3/split: Top header (`Claude` + host pill + `updated X ago` when `n=1`); `1..=3` equal columns with `15–22.2 cqh` `%` + reset time + red progress bar + stupa art | **PDF p.6** shows 1 host with pace text (`Plenty left`, `Ahead of pace`) and prayer flags. **Implemented** removes pace strings, supports `1..=3` hosts/profiles (`.n2`, `.n3`), and uses stupa scenes (`boudhanath`/`swayambhunath`/`changu`). |
| 7 | **Server** | Server bandwidth, vitals, containers, downloads, media | Helper `system`, `docker`, `downloads`, `media-library`; multi-server picker | Archetype 3: Left bandwidth `↓`/`↑` (`15 cqh`) + red rule + vitals bars (`CPU`, `Memory`, `Disk`, `Temp`) + `53..96 cqw` 2×2 columns + footer (`Up`, `Containers`, `Load`) + alpine peak art (`24 cqh`) | **Not in PDF.** **Implemented** includes `Calendar` in top-right 2×2 cell; **Glance** replaces `Calendar` cell with `docker` container status (L1) and adds a server picker + Home alerts (`plan.md §6`, `milestones.md A7`). |
| 8 | **System** | Desktop/laptop PC telemetry + latest server media | Tray helper `system` (`cpu`, `gpu`, `ram`, `vram`, `disk`, `net`) + `media-library` | Archetype 3: Left `CPU %` + `GPU %` (`23.6 cqh`) + red rule + right 6-track grid (`3` over `2`: Memory, Video memory, Disk; Download, Upload) + 2 bottom tiles (`New on server`, `Up next`) + peak art | **PDF p.4** puts `GPU temp` in a 3×2 grid and omits server tiles. **Implemented** folds GPU temp under `GPU %` to make room for `New on the server` / `Up next` tiles below (`62.5 cqh`). |
| 9 | **Sessions** | Active AI coding sessions + GitHub PR/review queue | Helper `ai-sessions` hooks + `github` module (`reviewRequests`, `myPrs`) | Archetype 2: Left `.tally` (`AI working`, `Reviews for you`, `22.2 cqh`) + red rule + 2 equal columns (`Sessions`, `GitHub`) with `.dot` status items + wildlife art | **PDF p.7** omits status dots and uses simple prayer flags. **Implemented** adds `.dot` status indicators (`ok`/`red`/`warn`) and wildlife scenes (`rhino`/`tiger`/`gharial`). |
| 10 | **Ship** | Today's merged PRs/deploys + failed CI runs (24 h) | Helper `github` module (`shipped`, `failed` runs) | Archetype 2: Left `.tally` (`Merged today`, `Failed runs · 24h`) + red rule + `Shipped` (`38.75 cqw`) + `Failed actions` (`26.25 cqw`) with `.dot` items + flora/fauna art | **PDF p.8** omits status dots and uses simple prayer flags. **Implemented** adds `.dot` deploy/failure dots and `ship` scenes (`danphe`/`redpanda`/`rhododendron`). |
| 11 | **Shortcuts** | Remote helper actions + Android launcher entry | Helper `actions` list (up to 12, icons or emoji) + phone `Launcher` drawer | Archetype 5: `4×3` tile grid (`18.6 cqh` rows, `1.1 cqw` col gap) + full-width `All apps` bar (`11.5 cqh` at `top: 68.9 cqh`) + mountain/bridge art (`120 px`) | **PDF p.9** shows 4×3 grid without `All apps`. **Implemented** adds the `All apps` bar at bottom (essential because Glance is the POCO C31 launcher) and `shortcuts` scenes. |

---

## 5. Reconciliation Decisions & Open Uncertainties

### Canonical Choices Made
1. **Colour & Theme System:** Use **PhoneBox `tokens.css`** (`day`, `night`, `dusk`, `dawn` + `wx-*` modifiers, `#141414`/`#eef2f8` inks, `#c3262e`/`#ff5a62` crimson accent, `#15161a` fixed Music ground) as canonical. Jolly's `Door-desktop` embeds the same sky palettes; Jolly's outer wrapper (`#f6f5f2` light surface, `#0b6e69` teal) was for the portfolio shell, not the wall clock.
2. **A1 vs Full Glance:** [a1-design.md](../.worktrees/briefs/a1-design.md) defines the **A1 interim milestone** (Aura dark `#15141b`, page dots, 48 dp top art reserve) so A1 can ship before `shared/weather` and SVG art exist. From **A4/A5 onward**, screens migrate to the sky-first palette and bottom SVG art bands above, keeping A1's safe-area math, `page_dots`, and fixed-cell clock fallback.
3. **Typography & Readability:** Use PhoneBox's `cqh` scale (`--text-floor: 3.0 cqh` = `10.8 dp`) with `Space Grotesk` + `Space Mono` (if bundled; otherwise system sans + mono with weights `400`/`700` fallback and steady digit cells). Raise `Server`'s `2.6–2.9 cqh` sub-labels (`server/page.css`) to `3.0 cqh` so no page violates the floor.
4. **Home, System, Music, Claude, Sessions, Ship, Shortcuts:** Adopt the **latest implemented PhoneBox layouts** over the earlier PDF mock-ups (they fix real clutter, add multi-account Claude, add status dots on Sessions/Ship, add volume bar on Music, and reserve the `All apps` launcher button on Shortcuts).
5. **Custom Pages & Stale States:** Keep [plan.md §5 & §12](plan.md#L155-L157) rules (`fresh`/`stale`/`missing` states and `12×6` custom widget grid respecting `>= 3.0 cqh` and safe area) even though PhoneBox HTML pages had no explicit stale badge.

### Flagged Uncertainties (Verify Before A4/A5/A7)
1. **World Clock Dial Mode (resolved):** The A1 24 h scrub dial and the old PhoneBox compass dial are both replaced by the hanging city dial in [world-clock-dial.md](world-clock-dial.md): a dark glass disc with quarter/hour marks, white city lines, a fixed yellow pointer and rotating city labels. It is built in Rust/Slint; real-phone drag, haptic and swipe feel still need checking.
2. **Home Clock Layout & Nepali Digits (A1 vs A4):** Implemented PhoneBox Home stacks `HH` over `MM` (`19.5 cqh`) with Nepali digits unconditionally and no AM/PM; `a1-design.md` puts `HH:MM am/pm` on one line (`180 dp` / `50 cqh`) and makes Nepali digits a setting ([milestones.md A4](milestones.md#L72)). Keep Nepali digits as a setting (`plan.md#L60`, `milestones.md#L72`); decide in A4 whether Home uses the 2-line stacked clock (leaving room for BS date + weather + meeting) or A1's single-line `180 dp` clock.
3. **Bundled Fonts on POCO C31 & iOS:** PhoneBox loads `Space Grotesk` and `Space Mono` from Google Fonts; Glance must work offline. Verify in A2/A4 whether to bundle `Space Grotesk` (`500`/`600`) + `Space Mono` (`700`) `.ttf`/`.woff2` assets (keeping APK size and Noto Sans Devanagari fallback in check) vs system default fonts (`400`/`700`).
4. **Server Page Cell Allocation (A7):** Implemented `Server` puts `Calendar` in the top-right 2×2 grid and lacks a server picker or `docker` container list. In A7, decide whether `docker` containers replace the `Calendar` cell (since Glance has a dedicated Calendar page) and where the multi-server picker lives (header pill beside `Server · <host>`).
5. **Page Switching & Home Gesture in Slint:** Implemented PhoneBox uses horizontal swipe + swipe-up from bottom 25% to jump Home; A1 uses horizontal swipe + bottom page dots (`72 dp` threshold, instant swap). Resolved: the pages are a ring (past the last comes the first), and dragging up from the bottom quarter goes Home. The app drawer opens from Shortcuts → All apps.
