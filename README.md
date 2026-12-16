# Glance

A wall display for Android and jailbroken iPhones, with a shared Rust core, a SwiftUI interface on iOS, and helpers that run on your own computers and servers. It shows time, weather, calendars, music, server status and pages you build yourself.

On Android it is also the launcher. **On iOS it needs a jailbroken device**; a stock iPhone is not supported.

Early development: the first Android preview APKs are on [GitHub Releases](https://github.com/duhbinci/glance/releases/latest) — choose `android-arm32` for 32-bit phones (`armeabi-v7a`) or `android-arm64` for 64-bit phones (`arm64-v8a`), Android 7.0 or newer. It is a standalone clock: swipe between the Home clock and the World clock compass dial, and tap a city label or drag the dial to switch cities. Helpers, weather, calendars, music and the other pages are not wired up yet.

The design is in [docs/plan.md](docs/plan.md), the [design system schema](docs/design-system.md), and the to-do list in [docs/milestones.md](docs/milestones.md).
