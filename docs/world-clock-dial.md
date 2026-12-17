# World clock page: dial specification

Status: built (pending real-phone drag/haptic check). This replaces the compass dial. The implemented
Rust/Slint contract, portrait layout, scene briefs and preview places are in
`docs/design/world-clock/contract.md`.

The page shows one city, large. A dark disc hangs from the top edge, like the zoom dial in the iPhone camera. Turning it changes the city.

## 1. Rules

1. Marks and cities are one solid piece and turn together. Only the yellow pointer stays still, in the middle.
2. Home starts in the middle. Cities behind Home in time are on the left, cities ahead are on the right.
3. The city at the pointer is the selected city. The whole page shows that city.
4. Every time shown is the real time now. The dial does not move time forward or back.
5. The dial holds Home and the 5 saved cities closest to Home in time.
6. The dial ends at the last city on each side. It can't be turned further.

## 2. Dial geometry

Sizes are logical pixels at the base size. `R` is the disc's radius.

| | Landscape | Upright |
|---|---|---|
| Base size | 800 x 360 | 360 x 800 |
| Disc centre (x, y) | 400, -660 | 180, -34 |
| Disc radius `R` | 782 | 232 |
| Degrees per hour | 3.3 | 9 |
| Touch area, from the top, full width | 128 high | 204 high |
| Smallest distance between labels | 60 | 52 |

**Far cities:** if the farthest city shown is more than 6 hours from Home, degrees per hour become `base * 6 / farthest hours`.

**Other screen sizes:** multiply the dial geometry by `width / base width`. Text and touch targets use the same factor but never go below the base size. The label distance grows with the text.

**Position of a point** `h` hours from the pointer, at radius `r`:

    angle = h * degrees per hour
    x = centre x + r * sin(angle)
    y = centre y + r * cos(angle)

## 3. What is drawn

| Part | From the rim | Style |
|---|---|---|
| Disc | | `#05070C`, opacity 0.62 at night and 0.82 otherwise, 1 px white outline at 10% |
| Quarter-hour mark | `R-9` to `R-26` | White, 1.25 wide, opacity 0.38 |
| Full-hour mark | `R-9` to `R-26` | White, 1.75 wide |
| City line | `R-8` to `R-31` | White, 3 wide |
| Pointer | `R-5` to `R-25` | Yellow `#FFD60A` triangle, 10 wide at the rim, tip pointing up |
| City code | Label centre at `R-54` | Noto Sans 17 px, weight 600, white |
| City time | Under the code | Noto Sans Mono 12 px, weight 500, `#B4B8C0`, for example `11:36PM` |

- Full-hour marks sit on the full hours of the clock at the pointer. A city's line therefore sits at that city's own time.
- Marks fade out towards the left and right edges, over about 16% of the width.
- No mark is drawn within 5 px of a city line. No mark or city line is drawn within 7 px of the pointer.
- Labels turn with the curve. The selected city's code and time are yellow.
- A label fades out near the edge, before it would be cut in half. An invisible label can't be tapped.

**Text at the top of the dial:** 14 px, weight 600, centred, in a 160 x 44 tap area. Its top is at y 0 in landscape and y 62 upright.

- At Home: `Home`, in grey `#B4B8C0`.
- Elsewhere: the difference from Home, such as `+5 h 15 m` or `−15 m`, in yellow with a return arrow. It follows the dial in 15-minute steps while turning.

## 4. Cities close in time

Delhi and Kathmandu are 15 minutes apart, so their labels would overlap.

- A city's **line** is always at its true time difference.
- Its **label** is pushed away from the selected city, only as far as needed to keep the smallest distance.
- While the dial is between two cities, label places are a blend of the two layouts, so labels never jump or touch.
- Each city has a **stop** on the dial. Neighbouring stops are as far apart as their time difference, or the smallest label distance if that is larger. Dragging moves between stops, so the labels follow the finger even when two cities are minutes apart.
- Cities with the same time get separate stops.

## 5. Touch

| Action | Result |
|---|---|
| Drag on the dial | Follows the finger 1:1. Dragging left goes to later cities. Starts after 5 px. |
| Let go | Settles on the nearest city in 240 ms, or 420 ms for a longer turn (over 1.5 hours of dial) |
| Flick | Carries on by speed x 120 ms, then settles on the nearest city |
| Drag past the last city | Resists: `x / (1 + x / 1.2)`, where `x` is the hours past the end. Springs back on release. |
| Tap a city | Turns that city to the middle in 240 ms |
| Tap the text at the top | Turns back to Home in 240 ms |
| No touch for 60 seconds | Turns back to Home |
| Swipe outside the dial | Changes the page, as on other pages |

- Movement starts fast and slows down (quartic ease-out).
- Touching the dial while it moves stops it there, and the finger takes over.
- A drag never counts as a tap, and never changes the page.
- With reduced motion on, the dial goes straight to the city.

**Haptics**

| When | Strength |
|---|---|
| Every 15 minutes of dial | Light |
| A new city becomes the selected one | Strong, in place of the light tick |

Haptics also play while the dial settles. They follow the phone's touch feedback setting.

## 6. City details

| Part | Landscape | Upright |
|---|---|---|
| Left edge, top | 36, 114 | 24, 248 |
| Clock digits | 54 px | 84 px |

- Hours over minutes, then AM or PM (18 px) in 12-hour mode.
- A thin red line, then: weekday (16 px mono, capitals), date (25 px), weather (17 px), and time difference (15 px), such as `5 h 15 m ahead of Home` or `Local time`.
- City name under the clock, 26 px.

The skyline and colours follow the selected city's own time:

| | Hours | Text | Sky | Red line |
|---|---|---|---|---|
| Dawn | 5:00 to 7:00 | `#1A1430` | `#9A88D0` | `#B81F3A` |
| Day | 7:00 to 17:00 | `#141414` | `#6FA5DF` | `#C3262E` |
| Dusk | 17:00 to 19:00 | `#1A1410` | `#E8A06B` | `#C3262E` |
| Night | 19:00 to 5:00 | `#EEF2F8` | `#141F3A` | `#FF5A62` |

Kathmandu, London and Sydney have their own skylines; every other city uses the simple generic
skyline in that city's accent colour. Real weather overlays a static sky wash and rain, snow or mist
(clear and partly cloudy stay clean). The upright layout moves the info block up with 108 px digits
and fills the bottom of the screen with the scene; the landscape layout is unchanged.

## 7. Cases the design doesn't show

These are proposals:

- **No saved cities:** the dial shows only Home and springs back when dragged.
- **All cities on one side of Home:** the other side has marks but no cities, and the dial stops at Home.
- **Daylight saving:** time differences are recalculated every minute, so a change moves the city by itself.
- **Weather not available:** that line is left out.
- **Saved cities beyond the closest 5:** they stay in the settings but are not on the dial.
- **Home follows the phone's location:** Home uses the phone's time zone.

## 8. Done when

- The preview matches the design at 800 x 360 and 360 x 800, with nothing overlapping or cut off at 640 x 360, 915 x 412, 1280 x 800 and 412 x 915.
- Tests cover stops, label distances, the blend between cities, end stops, flick, and cities 0 and 15 minutes apart.
- The compass dial and its code are gone, and `design-system.md` and `plan.md` describe this dial.
- Dragging, haptics and page swipes are checked on a real phone.
