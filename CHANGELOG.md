# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.6.1](https://github.com/MidgardDesktop/hlidskjalf/compare/v0.6.0...v0.6.1) - 2026-12-28

### Fixed

- *(deps)* refuse a theme with numbers that would crash the panel ([#62](https://github.com/MidgardDesktop/hlidskjalf/pull/62))

## [0.6.0](https://github.com/MidgardDesktop/hlidskjalf/compare/v0.5.0...v0.6.0) - 2026-12-28

### Added

- ship a settings page for the Midgard settings app ([#56](https://github.com/MidgardDesktop/hlidskjalf/pull/56))
- remove agent sessions from the bar when their process ends ([#52](https://github.com/MidgardDesktop/hlidskjalf/pull/52))
- install the agent hook scripts with the Arch package ([#51](https://github.com/MidgardDesktop/hlidskjalf/pull/51))

### Fixed

- ship an Antigravity hooks example that agy loads, with setup steps ([#53](https://github.com/MidgardDesktop/hlidskjalf/pull/53))

## [0.5.0](https://github.com/JorDunn/hlidskjalf/compare/v0.4.0...v0.5.0) - 2026-12-26

### Added

- show the niri columns as a braid and draw the mark larger and bolder ([#43](https://github.com/JorDunn/hlidskjalf/pull/43))
- show all agent sessions in one AI island ([#42](https://github.com/JorDunn/hlidskjalf/pull/42))

### Changed

- [**breaking**] set the space around the panel for each side ([#38](https://github.com/JorDunn/hlidskjalf/pull/38))

### Fixed

- follow the transparency of icon colors ([#45](https://github.com/JorDunn/hlidskjalf/pull/45))

## [0.4.0](https://github.com/JorDunn/hlidskjalf/compare/v0.3.0...v0.4.0) - 2026-12-25

### Changed

- [**breaking**] rename the panel to hlidskjalf, with midgard-panel as an alias ([#30](https://github.com/JorDunn/hlidskjalf/pull/30))
- [**breaking**] use the Midgard names on D-Bus ([#29](https://github.com/JorDunn/hlidskjalf/pull/29))

## [0.3.0](https://github.com/JorDunn/saola-panel/compare/saola-panel-v0.2.1...saola-panel-v0.3.0) - 2026-12-24

### Added

- make the woven Mannaz rune the default mark ([#17](https://github.com/JorDunn/saola-panel/pull/17))
- read marquee timing from the theme's motion tokens
- re-derive on-surface roles when colors { } overrides ink or paper
- bump saola-theme to v0.15.0 and pass Chrome::Shell to the rest recipes
- add the Antigravity session module and the notifications bell

### Changed

- [**breaking**] read settings from the shared Midgard config file ([#23](https://github.com/JorDunn/saola-panel/pull/23))
- [**breaking**] follow the live Midgard theme ([#15](https://github.com/JorDunn/saola-panel/pull/15))
- *(tray)* split icon pixels with as_chunks ([#14](https://github.com/JorDunn/saola-panel/pull/14))
- [**breaking**] read panel.toml instead of panel.kdl

### Fixed

- show a pause icon in the bar while media is paused ([#22](https://github.com/JorDunn/saola-panel/pull/22))
- draw the bar and tray menu from the theme's shapes and colors ([#18](https://github.com/JorDunn/saola-panel/pull/18))
- breathe the session dots with the library's motion curve ([#16](https://github.com/JorDunn/saola-panel/pull/16))

## [0.2.1](https://github.com/JorDunn/saola-panel/compare/saola-panel-v0.2.0...saola-panel-v0.2.1) - 2026-08-02

### Fixed

- stop the Claude Code dot sticking on working after failed turns and stray SubagentStops

## [0.2.0](https://github.com/JorDunn/saola-panel/compare/saola-panel-v0.1.1...saola-panel-v0.2.0) - 2026-08-02

### Added

- add --help/-h flag printing the CLI flag reference
