# World clock: Rust and Slint contract

Written by the orchestrator before the build agents start. Both agents must follow it exactly.
If a name or unit here is wrong, tell the orchestrator. Don't change it silently.

Spec: `docs/world-clock-dial.md`. Reference maths: `docs/design/world-clock/design-source.html`.

Where this contract and the spec differ, this contract wins. It holds the developer's changes from
2026-12-17: the portrait redesign and the Kathmandu scene.

## Split of work

- **Rust (logic agent) does all the maths.** That covers stops, label places, blending, end stops,
  drag, flick, settle, tap and readout hit tests, haptics, the 60-second return, and every string.
- **Slint (interface agent) only draws.** It places what Rust hands it and has no dial maths.
- **Scene art is static vector.** The Kathmandu scene is Slint `Path` data in its own file, drawn by
  the art agent. Nothing is generated at runtime, and no LLM is involved.
- **Input stays in Rust.** Slint already forwards every pointer event on the World page to Rust
  (`pointer-down`, `pointer-move`, `pointer-up`, `pointer-cancel`). Rust decides whether a touch is on
  the dial or is a page swipe. Slint doesn't add tap or drag callbacks.

## Coordinates and scale

- Rust works in **logical pixels of the actual window**, with all geometry already scaled.
- Slint publishes two values for Rust to read:
  - `world-scale` (float): `window width / base width`, where base width is 360 upright and 800 landscape.
  - `world-portrait` (bool): `window width < window height`.
- Base geometry from the spec, in base px, multiplied by `world-scale` before Rust returns it:

| | Landscape | Upright |
|---|---|---|
| Disc centre x, y | 400, -660 | 180, -34 |
| Disc radius | 782 | 232 |
| Degrees per hour | 3.3 | 9 |
| Touch band height (from top, full width) | 128 | 204 |
| Smallest label distance | 60 | 52 |
| Readout top `y` | 0 | 62 |

- **Text and tap targets** use the factor `max(1, world-scale)`, so they never go below base size.
  Slint applies it itself, from `world-scale`.
- **Stroke widths** are fixed base values and are not scaled: quarter marks 1.25, hour marks 1.75,
  city lines 3, pointer 10 wide at the rim.
- **Far cities** (spec section 2) and the degree formula are Rust's job.

## Rust to Slint: properties on `GlanceApp`

All are declared in `android/ui/app.slint`, in the block marked "World clock dial contract".
Rust sets them with the generated `set_*` methods. Units are logical px unless stated.

**Dial**

| Property | Type | Meaning |
|---|---|---|
| `world-disc-cx` | float | Disc centre x |
| `world-disc-cy` | float | Disc centre y (can be negative, off-window) |
| `world-disc-r` | float | Disc radius |
| `world-disc-glass` | float | Disc opacity: 0.62 at night, 0.82 otherwise |
| `world-marks-quarter` | string | SVG path commands for quarter-hour marks |
| `world-marks-hour` | string | SVG path commands for full-hour marks |
| `world-city-lines` | string | SVG path commands for city lines |
| `world-pointer` | string | SVG path commands for the yellow pointer triangle |
| `world-cities` | `[WorldCityLabel]` | City labels, one per city on the dial, Home included |

- Slint draws the disc with a fill of `#05070C` at `world-disc-glass`, and a 1 px white outline at 10%.
- Slint strokes the marks white (quarter at 0.38 opacity). Marks fade out towards both edges, using a
  gradient across the window width with stops 0, 0.16, 0.84 and 1. The city lines and the pointer
  don't fade.
- Slint fills the pointer with `#FFD60A`.

`WorldCityLabel` (in `types.slint`):

| Field | Type | Meaning |
|---|---|---|
| `code` | string | `KTM`, `DEL`, ... |
| `time` | string | `11:36PM` in 12-hour mode, `23:36` in 24-hour mode |
| `x` | float | Label centre x, px |
| `y` | float | Label centre y, px |
| `angle` | float | Rotation in degrees, clockwise, applied around the label centre |
| `opacity` | float | 0 to 1 (edge fade) |
| `selected` | bool | The selected city: code and time turn `#FFD60A` |

- Unselected: code white, time `#B4B8C0`.
- Code is Noto Sans 17 px, weight 600. Time is Noto Sans Mono 12 px, weight 500.
- Rust hands Slint the label as a whole. Slint draws it as a column centred on (x, y).

**Readout (the text at the top)**

| Property | Type | Meaning |
|---|---|---|
| `world-readout` | string | `Home`, or a signed difference such as `+5 h 15 m` or `−15 m` |
| `world-readout-x` | float | Centre x |
| `world-readout-y` | float | Top y, px |
| `world-readout-ink` | color | `#B4B8C0` at Home, `#FFD60A` elsewhere |
| `world-readout-away` | bool | Show the return arrow (any city except Home) |

Slint draws the readout as Noto Sans 14 px, weight 600, centred on `x`.

**Info block (left side)**

| Property | Type | Meaning |
|---|---|---|
| `world-hh` | string | Hours. Two digits in 24-hour mode. Existing property. |
| `world-mm` | string | Minutes, two digits. Existing property. |
| `world-ampm` | string | `AM` or `PM`, or empty in 24-hour mode. Existing property. |
| `world-weekday` | string | Upper case, e.g. `WEDNESDAY`. Existing property. |
| `world-date` | string | e.g. `16 December`. New. |
| `world-weather-line` | string | e.g. `7° Partly cloudy`. Empty means the line is hidden. New. |
| `world-mood` | string | Weather mood key for the sky effects: `clear`, `partly`, `overcast`, `haze`, `fog`, `drizzle`, `rain`, `snow`, `storm`; empty when missing. Existing property, kept for weather skies. |
| `world-diff` | string | `Local time`, `5 h 15 m ahead of Home`, `15 m behind Home`. New. |
| `world-city` | string | City name, e.g. `Sydney`. Existing property. |
| `world-ink` | color | Text colour for the info block |
| `world-red` | color | The thin divider line |
| `world-sky` | color | Sky fallback colour behind the scene image |
| `world-phase` | string | Existing. `dawn`, `day`, `dusk` or `night`. Picks the scene palette and the colours. |
| `world-scene` | string | Existing. `london`, `sydney`, `kathmandu` or `generic`. Picks the background art. See Scenes. |
| `world-scene-accent` | color | New. Accent colour for `GenericScene`, chosen per city by Rust. Unused by London, Sydney and Kathmandu. |

- Colours per phase come from spec section 6. Rust sets `world-ink`, `world-red` and `world-sky` from
  the selected city's phase.
- Layout: landscape as spec section 6 (left 36, top 114; clock 54 px; weekday 16 px mono, date 25 px,
  weather 17 px, difference 15 px, city name 26 px). Upright as "Portrait layout" below.
  Positions and sizes are multiplied by `world-scale`; text uses `max(1, world-scale)`.

### Portrait layout (developer request, 2026-12-17)

The developer asked for the portrait screen to use its full height. The old layout left most of the
lower half empty. The dial stays as it is. The info block moves up with larger digits, and the scene
fills the bottom of the screen.

Base size 360 × 800.

| Part | Position and size |
|---|---|
| Info block | left 24, top 236 |
| Hours and minutes | 108 px, bold, line height 0.92 |
| AM or PM | 20 px, below the digits |
| Red divider | 1.5 px wide, x 164, from the top of the digits to the bottom of AM/PM |
| Right column: weekday, date, weather, difference | left 178, top 236, width 166 |
| Weekday | 16 px mono, capitals |
| Date | 26 px bold, may wrap to two lines |
| Weather | 18 px |
| Difference | 15 px, may wrap |
| City name | 30 px bold, left 24, top 468 |
| Scene | Skyline at y 560 to 800; the ridge behind it starts at y 420 (see the Kathmandu brief) |

Landscape is unchanged.

### Scenes (background art)

`world-scene` picks the art and `world-phase` picks the palette. Rust sets `world-scene`:

| Value | Used for | Drawn by |
|---|---|---|
| `london` | London | Existing PNG, `bg-world-london-<phase>.png`, unchanged |
| `sydney` | Sydney | Existing PNG, `bg-world-sydney-<phase>.png`, unchanged |
| `kathmandu` | Kathmandu / Home (KTM) | Vector, `KathmanduScene` in `android/ui/scene-kathmandu.slint` |
| `generic` | Every other city (developer decision Q5, 2026-12-17) | Vector, `GenericScene` in `android/ui/scene-generic.slint` |

Rust maps a place's art key: `london` → `london`, `sydney` → `sydney`, `KTM` → `kathmandu`, anything
else → `generic`. Slint treats any unknown `world-scene` value as `generic`.
Rust also sets `world-scene-accent` for generic cities: `DEL` `#E08A5B`, `NYC` `#5B8DEF`, `HKG`
`#3FB8A0`, `TYO` `#E56B8A`; any other generic place picks one of those four or `#D9A441` / `#8D7BE8`
from a deterministic hash of its code or name. London, Sydney and Kathmandu get `#7A8CA8` (unused).

`KathmanduScene` is stubbed by the orchestrator. The art agent fills it in and keeps these names:

```
export component KathmanduScene inherits Rectangle {
    in property <string> phase: "day";   // dawn, day, dusk or night
    in property <bool> portrait: false;
}
```

- Drawn with Slint `Path` elements and gradients. No PNG, no runtime generation: the shapes are
  static data in the file.
- Base sizes: landscape 800 × 360, upright 360 × 800. Scale with cover semantics:
  `s = max(width / base-w, height / base-h)`, centred horizontally, aligned to the bottom edge.
- The composition, palettes and checks are in the brief below.

`GenericScene` is a simple generic city skyline for cities without their own art. Keep these names:

```
export component GenericScene inherits Rectangle {
    in property <string> phase: "day";     // dawn, day, dusk or night
    in property <bool> portrait: false;
    in property <color> accent: #7A8CA8;   // city accent from world-scene-accent
}
```

- Static vector only, same cover scaling as `KathmanduScene` (landscape 800 × 360, upright 360 × 800).
- Simple rows of flat-roofed skyline blocks, a few spires or roof shapes and small windows, drawn in
  the city's `accent` colour over the phase palette (sky gradient, far buildings, ground, sun or moon,
  stars at night). It must read as a city skyline, not a single building on empty sky.
- Landscape: the lower third holds the skyline; keep x 36–330, y 114–300 free of art (info text).
- Upright: fill the bottom of the screen from about y 560 to 800; keep the info block and city name
  legible.
- Four phases with phase colours from the table in the Kathmandu brief: day, dawn, dusk, night
  (lit windows at night). No PNG, no runtime generation.

### Generic skyline scene brief (developer decision Q5)

The developer chose a simple generic skyline for every city without its own art (Q5: "No, a simple
generic skyline"), so Delhi, New York, Tokyo, Hong Kong and other places no longer reuse Kathmandu.
The existing `bg-world-<phase>.png` images are the old single-temple art and must not be used for
generic cities.

`GenericScene` draws in base coordinates (800 × 360 landscape, 360 × 800 upright) with the same
cover scaling as `KathmanduScene` (scale = max(width / base-w, height / base-h), centred
horizontally, aligned to the bottom).

- Sky: linear gradient top to bottom per phase: day `#6FA5DF` → `#CFE3F5`, dawn `#9A88D0` →
  `#F6CFDC`, dusk `#E8A06B` → `#FDE6A6`, night `#141F3A` → `#2B3A5C`.
- Landscape: a back row of muted distant blocks around y 230–300 (use `accent` at about 35%
  opacity), and a front row of darker blocks standing on ground y 300 with varied heights (tops
  between y 215 and y 285), flat roofs, a few stepped towers, antennae and a dome or spire for
  variety. Use `accent` for the front row; at night use dark silhouettes with lit windows
  (`#FFD60A`, 4–8 per building group). Small windows (3 × 5 px) in a regular grid. Ground band
  y 300–360 in a darker phase tone.
- Upright: the same idea filling y 560–800: back row around y 650–790, front row standing on ground
  y 790 with tops between y 600 and y 760, cut off at the left/right edges. Keep y 236–530 clear
  behind the info block and city name.
- Celestial: day has a soft sun disc in the upper right (around x 700, y 70 landscape; around x 300,
  y 120 upright) and 2–3 small white clouds; dawn and dusk sit low near the horizon; night has a
  moon (`#EEF2F8`, radius 16 landscape, 12 upright) with a faint glow ring and 25–35 small stars in
  the top 180 px.
- `accent` is the main skyline colour; apply it directly (or with opacity) on blocks, and keep
  phase-appropriate contrast so the skyline is clearly visible in all four phases.
- Checks: render `glance-preview --page world --world-start DEL ...` at 800x360 and 360x800 for all
  four phases. Inspect each PNG: skyline readable, no art under info text (landscape x 36–330,
  y 114–300), info block/city name legible upright.

### Kathmandu scene brief

Style (updated by the developer on 2026-12-17 with two reference images): **use the style in
`docs/design/world-clock/ktm-style-ref-1.jpg` and `ktm-style-ref-2.jpg`**. Flat, clean vector
illustration with rich layered colours, luminous pale blue-white buildings and stupas, warm gold
pagoda roofs and lit windows, a dramatic snow-capped Himalayan range behind the city, dense temple
and palace skyline along the bottom, calm water/reflection in the foreground, big stylized clouds,
moon with glow rings and many stars at night. Simple shapes, one or two colours per building, few
outlines. Recognisable landmarks come before realism. Add supporting unnamed buildings and trees
freely to get the dense, lush skyline of the references. The BICC building may carry a clean "BICC"
facade label like the reference. For day, dawn and dusk, translate this same illustrated richness to
those phase palettes instead of flat empty sky. Not photorealistic, and not a PNG.

Landmarks wanted (the developer's list): Swayambhunath, Boudhanath, Pashupatinath, Budhanilkantha,
Singha Durbar, Rastrapati Bhawan, Narayanhiti Palace, Babar Mahal, **BICC** (Birendra International
Convention Centre; named by the developer on 2026-12-17), **Lumbini** (developer asked on 2026-12-17
to add it as a small vignette even though it is not visible from Kathmandu and is in the same time
zone; no need to depict the whole city), and Everest as the tallest peak of the backdrop.
Include BICC and Lumbini in the landscape scene. Include them upright too if space allows without
hurting legibility; otherwise note what was left out.

**Landscape (800 × 360, y down)**

- Sky: full width, gradient per phase.
- Himalayan backdrop: one jagged ridge across the full width, apexes between y 125 and 175. Everest at
  x ~560, apex y 128, the tallest. Lhotse/Nuptse at x ~470, apex ~150. Ama Dablam at x ~690, apex ~145.
  Ganesh Himal at x ~150, apex ~140. Langtang at x ~260, apex ~158. Snow is a lighter fill on the upper
  third of each peak.
- The dial's disc covers the top of the screen down to about y 105–122 in the middle. Keep the peaks
  below that line.
- Valley rim: rounded hills, y 215–245.
- The left third (x 0–330) has no buildings, because the info block sits there. The only exception is
  the Budhanilkantha vignette at the bottom left.
- City plane (x 330–790), ground line y 300. Landmarks, left to right:
  1. **Swayambhunath**, on a hill rising to y 240 at x 340–420. Stupa dome centred at x 380, y 226 to
     270. Harmika box with painted eyes at y 212–224. Tiered spire to y 160, gold tip at y 150.
  2. **Singha Durbar**: long low facade at x 432–522, top y 262. Central tower at x 470–484, rising to
     y 222. A row of windows.
  3. **Rastrapati Bhawan**: x 534–600, white neoclassical front. Central dome of radius 16, centre
     x 567, top y 236. A row of columns.
  4. **Pashupatinath**: gold two-tier pagoda roof at x 612–652, eaves at y 232 and y 214, tip at y 198.
     Gold `#E6B422`.
  5. **Boudhanath**: large white dome at x 664–740 (centre x 702, radius 34, top y 236). Cube base at
     y 282–300 with painted eyes. Spire to y 192, gold tip.
  6. **Narayanhiti Palace**: white facade at x 752–800, partly cut at the right edge, with columns.
  7. **Babar Mahal**: a tall block behind the others at x 640–700, top y 180, in a darker tone, with a
     window grid. Drop it first if space is short.
- Prayer flags: a sagging line from the Swayambhunath spire (x 380, y 160) to the Boudhanath spire
  (x 702, y 192), dipping to y 200. About 14 flags, 6 × 8 px, in the order blue, white, red, green,
  yellow.
- Budhanilkantha: a foreground vignette at the bottom left, x 40–200, y 326–346. A reclining-figure
  silhouette over a pool strip at y 344–352. Low contrast.
- Trees: 4–6 dark round shapes on the hills.
- Ground: a darker band at y 300–360 across the city plane, with small windows on the buildings.

**Upright (360 × 800, y down)**

- The info block and dial are as in the Portrait layout table.
- Himalayan ridge: y 420–500, the same peak mix (Everest at about x 250, apex y 410). Keep the ridge
  pale behind the city name (y 468–504), because the name is dark by day and light at night.
- Skyline: ground line y 790. Foreground row, left to right:
  1. **Swayambhunath**: x 8–92. Hill from y 700. Stupa dome top y 640. Spire tip y 590, gold.
  2. **Narayanhiti Palace**: x 96–150, top y 700, with columns.
  3. **Singha Durbar**: x 154–232, top y 660, central tower to y 630.
  4. **Boudhanath**: x 236–306. Dome centred at x 271, radius 30, top y 650. Spire tip y 600, gold.
  5. **Pashupatinath**: x 310–352, gold pagoda top y 640, cut at the right edge.
- Rastrapati Bhawan and Babar Mahal are left out of the upright skyline, for space.
- Prayer flags: a sagging line from the Swayambhunath spire (x 50, y 596) to the Boudhanath spire
  (x 271, y 606), dipping to y 618. About 12 flags.
- Budhanilkantha, optional: a reclining-figure silhouette at x 10–70, y 774–786, over a pool strip at
  y 786–792.

**Palettes** (sky top → bottom, then the other colours)

- day: sky `#6FA5DF` → `#CFE3F5`; snow `#F2F6FB`; rock `#5B6F94`; hills `#3F6B4E`; buildings `#EFEDE6`;
  stupa `#F4F1EA`; gold `#E6B422`; roof edges `#B5452F`. Two or three white clouds at the top left.
- dawn: sky `#9A88D0` → `#F6CFDC`; alpenglow `#F4B6C2` on the snow tops; rock `#6D6A9A`; hills
  `#3E4A6E`; buildings `#E9DDE4`; stupa `#F2E6E0`; gold `#E6B422`.
- dusk: sky `#E8A06B` → `#FDE6A6`; alpenglow `#F7A76C`; rock `#8A5A56`; hills `#4A3B3A`; buildings
  `#E8C9A8`; stupa `#F6E3C8`; gold `#E6B422`.
- night: sky `#141F3A` → `#2B3A5C`; moonlit snow `#8FA3C7`; rock `#2A3556`; hills `#0F1A2E`; buildings
  `#0F1A2E` as silhouettes; stupa `#C9D3E6`; gold dimmed `#9C8440`; lit windows `#FFD60A` (4–8 per
  building group); a moon `#EEF2F8`, radius 16, at x 720, y 80, with a faint glow ring; 35 small stars
  in the top 180 px.

**Checks**

- Render with `glance-preview` at 800x360, 360x800, 1280x800 and 412x915, for all four phases. View
  each PNG.
- Landscape: nothing from the scene sits under the info text (x 36–330, y 114–300).
- Upright: the digits, the city name and the right column stay legible over the scene.
- Each landmark is recognisable in the render. If one isn't, simplify it rather than adding detail.

**Existing properties Rust will stop setting**

These are replaced by the contract above and are removed at the end of the work: `dial-labels`,
`dial-rotation`, `world-day`, `world-month`, `world-temp`, `world-cond`, `world-region`,
`world-sun`, `world-hub-time`, `world-stale`, `world-missing`, `world-age`,
`home-selected`, and `layout-dial-*` for the World page only. Slint removes their declarations and
bindings only after Rust stops setting them. (`world-mood` is **not** removed: keep setting it as
described in the Info block table.)

## Slint to Rust: `out` properties on `GlanceApp`

| Property | Type | Meaning |
|---|---|---|
| `world-scale` | float | Window width / base width (see above) |
| `world-portrait` | bool | Window is taller than it is wide |

Rust reads both on each refresh. When `world-portrait` changes, Rust recomputes the geometry.

## Input (Rust)

- Pointer events arrive in logical px of the window, as they do now.
- Touch band: the top `128 × world-scale` px (landscape) or `204 × world-scale` px (upright), full
  width. A touch that starts inside it is a dial gesture. Anything else is a page swipe.
- Tap on a label: the label's box is 50 × 44 px × `world-scale`, centred on (x, y). Labels with
  opacity below 0.5 can't be tapped.
- Tap on the readout: 160 × 44 px × `world-scale`, centred on (`world-readout-x`, `world-readout-y`).
- Drag starts after 5 px. A drag never counts as a tap and never changes the page.
- Settling uses slint timers that Rust runs, 240 ms, or 420 ms for turns over 1.5 hours of dial.
  Glide is quartic ease-out. Touching the dial while it moves stops it where it is.
- 60 seconds with no touch returns to Home.

## Haptics (Rust)

`android_bridge::haptic(kind)`, where kind 0 is the light step and kind 2 is the strong select.

- Kind 0 fires each time the dial crosses a 15-minute step.
- Kind 2 fires when a new city becomes the selected one, in place of the step.
- Kinds 1 and 3 are not used, so remove them from Kotlin and the bridge if nothing else uses them.

## Home and time zones (Rust)

- Times use the Home place's zone. If Home follows the phone's location, use the phone's zone.
- Settings (`shared/core/src/settings.rs`, `effective_home`) must not reuse the saved place's zone for
  approximate current location.

## Preview (Rust)

- `glance-preview --page world --size WxH --snapshot PATH --at 2026-12-16T17:51:00Z --twelve-hour` is
  the standard check. 17:51Z is 11:36 PM in Kathmandu, as in `design.png`. The design's home scene is
  superseded by the Kathmandu scene, so compare layout, not art.
- Kathmandu scene phases (Home's local time sets the phase): dawn `2026-12-16T00:15:00Z` (06:00),
  day `06:15Z` (12:00), dusk `12:15Z` (18:00), night `17:15Z` (23:00).
- Snapshot files go in `/tmp/glance-world/`, named `<scene>-<phase>-<WxH>.png`.
- The logic agent adds `--world-start CODE` to choose the city the dial starts on. It is required for
  the four scenes: Home, a city ahead, a city behind, and two cities 15 minutes apart. Use `KTM` for
  Home, `SYD` ahead, `DEL` behind, and `DEL` with `KTM` 15 minutes apart.
- Saved places for previews: `docs/design/world-clock/places.txt` matches the design
  (KTM home, DEL, LON, NYC, HKG, TYO, SYD). The places format is pipe-delimited text, not JSON.

## Ownership

| Files | Owner |
|---|---|
| `android/src/**`, `android/kotlin/**`, `shared/core/src/dial.rs` (delete), `shared/core/src/lib.rs` (drop `dial`), `shared/core/src/settings.rs` | Logic |
| `android/ui/world.slint`, `android/ui/dial.slint`, `android/ui/types.slint` (`WorldCityLabel` only), World parts of `android/ui/app.slint` | Interface |
| `android/ui/scene-kathmandu.slint` | Art |
| `android/ui/scene-generic.slint` | Generic Skyline Art (new agent) |
| The declarations in `app.slint` marked "World clock dial contract" | Created by the orchestrator. Interface may edit them. Logic only calls them from Rust. |

None of the agents touches `.github/`, commits, pushes, tags, or changes other pages.
