//! The panel's settings: the `[panel]` table of `~/.config/midgard/config.toml`
//! — layout, module placement, the mark and its launcher (style guide §10).
//!
//! # Who does what (teaching note)
//!
//! All Midgard apps share that one file, and each owns one table in it. The
//! `midgard-config` crate finds the file, parses it, picks our table out and
//! tells the running panel when the table changes. This module only says what
//! the table *means*. The two meet in [`PanelSettings`], the type the crate
//! fills in through serde's `Deserialize` trait:
//!
//! ```toml
//! [panel]
//! style = "ledger"
//! edge = "top"
//! left = ["mark", "window-title"]
//!
//! [panel.window-title]
//! max-chars = 50
//! overflow = "truncate"
//! ```
//!
//! # Why the table is walked by hand
//!
//! `#[derive(Deserialize)]` stops at the first value that doesn't fit, and
//! `midgard-config` then has nothing but the defaults to give: one typo in
//! `edge` would also throw away `left`. So [`PanelSettings`] has a small
//! hand-written `Deserialize` that accepts any table ([`toml::Table`], a tree
//! of generic values) and walks it key by key (`get`, `as_str`, `as_array`,
//! …). That also allows *precise* warnings ("unknown module `weather` in
//! `right` — skipped"), and explicit code is easier to trace line by line.
//!
//! # Warnings are values, not prints
//!
//! `midgard-config` deserializes the table every time it looks at the file,
//! which is more often than the settings change (twice at start-up alone). A
//! parser that printed would repeat itself, so it *collects* its warnings in
//! [`PanelSettings::warnings`] and the caller prints them: all of them at
//! start-up ([`ConfigFile::startup_report`]), and after that only the ones
//! that are new ([`new_warnings`]). They take part in `==`, so an edit whose
//! only effect is a new typo still reaches the panel and gets reported.
//!
//! # Resilience rules
//!
//! A status bar must never fail to start because of a config typo:
//!
//! - **No file, or no `[panel]` in it** → [`PanelConfig::default`], silently.
//! - **The file is not valid TOML** (or `panel` is not a table) → one line on
//!   stderr with the file, the line number and the reason. At start-up the
//!   panel uses the defaults; a running panel keeps the settings it has, so a
//!   typo in the middle of an edit doesn't reset the bar.
//! - **One value is nonsense** (an unrecognized `style`, a `max-chars` of
//!   zero, a `left` that isn't an array, …) → a warning, and only that
//!   setting gets its default.
//! - **Unknown module name** in a `left`/`center`/`right` array → a warning,
//!   and only that entry is skipped.
//! - **A `panel.toml` (or the older `panel.kdl`) from before the shared file
//!   existed** → never read; one line at start-up says where the settings
//!   live now ([`leftover_file_warning`]).
//!
//! Unknown keys are ignored silently: a key this build doesn't know is either
//! a typo the user will notice by the setting not taking effect, or a setting
//! from a newer release.
//!
//! # How module lists become bar regions (read this before touching `main.rs`)
//!
//! [`PanelConfig::left`] / `.center` / `.right` are `Vec<ModuleName>` — a
//! *name*, not a view. `main.rs`'s `Panel::module_view` is the other half of
//! this: one `match` arm per [`ModuleName`] variant, each producing that
//! module's real `Element` (`self.mark.view(t).map(Message::Mark)`, etc).
//! Keeping "which modules, in which order" (this file) separate from
//! "how each one renders" (`main.rs`) is what lets a config change reorder
//! or drop modules without either file needing to know the other's
//! internals — `main.rs`'s `match` is exhaustive over [`ModuleName`], so
//! the compiler catches a forgotten arm the moment a variant is added here.
//!
//! # `margin` is gone
//!
//! `margin` set only the left and right sides. `padding-top`,
//! `padding-right`, `padding-bottom` and `padding-left` replace it (see
//! [`PanelConfig::padding`]). Like `colors` below, a leftover key is ignored,
//! with a warning that names the replacement.
//!
//! # `colors` is gone
//!
//! The panel's colors come from the live Midgard theme, which this file has
//! no say in: `main.rs` holds the theme, and neither the start-up load nor a
//! reload touches it. A `colors` table carried over from an older config is
//! ignored like any other unknown key, except that a warning names the
//! replacement.

use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use iced::futures::{stream, Stream};
use iced::Subscription;
use midgard::Theme;
use midgard_config::{Config, ConfigError, Event, Loaded};
use serde::{Deserialize, Deserializer};
use toml::{Table, Value};

/// The two panel layouts the style guide defines (§7/§10). Only [`Ledger`]
/// actually renders today — `Panel::bar_view` is Ledger-shaped and Stage 15
/// is what teaches `Panel::view` to draw Islands. This field exists *now*,
/// ahead of that stage, precisely so Stage 15 reads `style = "islands"` out
/// of a config knob that already exists rather than inventing a throwaway
/// CLI flag first and migrating it later (PLAN.md Stage 14's own stated
/// reason for this stage's placement in the plan).
///
/// [`Ledger`]: PanelStyle::Ledger
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PanelStyle {
    #[default]
    Ledger,
    Islands,
}

/// Which screen edge the bar's layer-shell surface anchors to. Replaces the
/// `--bottom` CLI flag (PLAN.md Stage 14, bullet 3) — `edge = "bottom"` in
/// `config.toml` is now the only way to flip it; `main.rs` no longer reads
/// `std::env::args()` at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Edge {
    #[default]
    Top,
    Bottom,
}

/// Every module name recognized in a `left`/`center`/`right` array: `mark`,
/// `window-title`, `mpris`, `clock`, `niri-columns`, `volume`, `network`,
/// `bluetooth`, `battery`, `claude`, `antigravity`, `tray`, `notifications`
/// (the first eleven from PLAN.md Stage 14's list, plus `antigravity` from
/// Phase 3 and `notifications` from Phase 4).
///
/// The style guide's own panel sketch is now fully covered: every name it
/// lists has a variant here and a live `Panel::module_view` arm. A name
/// this enum doesn't know is therefore a typo (or a knob from a newer
/// `config.toml` than this build), and falls through [`ModuleName::parse`]'s
/// `None` arm to be warned-and-skipped.
///
/// [`Tray`] was recognized here before `src/modules/tray/` existed, so that a
/// config written against the style guide's own sketch kept parsing cleanly
/// in the meantime rather than needing an edit when Stage 18 landed.
/// It now maps to the real module (`modules::tray`), and every name in this
/// enum has a live `Panel::module_view` arm.
///
/// [`Tray`]: ModuleName::Tray
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModuleName {
    Mark,
    /// The focused window's title (style guide §7, 2026-08-01) — ambient text
    /// to the right of the mark. Its own knobs live in the `[panel.window-title]`
    /// table, not here: this enum only says *where* a module sits (see [`WindowTitleConfig`]).
    WindowTitle,
    Mpris,
    Clock,
    NiriColumns,
    Volume,
    Network,
    Bluetooth,
    Battery,
    Claude,
    /// The Antigravity (`agy`) sessions. This name and [`Claude`](Self::Claude)
    /// say which agents the one AI island shows; they are not two places on
    /// the bar (see [`PanelConfig::regions`]). The two listeners stay separate
    /// modules: two agents, two D-Bus interfaces.
    ///
    /// **No `antigravity-icon` counterpart to [`ClaudeIcon`]**, and that
    /// asymmetry is intentional rather than an oversight: `claude-icon` exists
    /// only because Claude Code ships *two* brand marks worth choosing between
    /// (the Anthropic "A" and Claude Code's terminal window). Antigravity
    /// ships one, so there is nothing for a knob to choose.
    Antigravity,
    Tray,
    /// The notification indicator (Phase 4, 2026-09-05) — the bell, its count,
    /// and the two clicks that reach `saola-notifications`. **Rendered last in
    /// the right region regardless of where it appears in the array**, like
    /// `claude`/`antigravity`/`tray`: `main.rs`'s `Panel::right_region_split`
    /// pulls them out of the status cluster and lays them down in a fixed
    /// order, which puts the bell at the trailing end — directly above where
    /// the daemon anchors its centre.
    ///
    /// The bar hosts no notification surface: popups and the centre are the
    /// daemon's own layer-shell windows, and this module is a readout plus two
    /// remote calls (see `modules::notifications`).
    Notifications,
}

impl ModuleName {
    /// Whether this name stands for an AI agent, and so for a share of the AI
    /// island instead of a place of its own.
    pub fn is_agent(self) -> bool {
        matches!(self, Self::Claude | Self::Antigravity)
    }

    /// The wire name → variant mapping. `None` means "not a module this
    /// phase knows about" — the caller's job is to warn and skip, not to
    /// treat that as a fatal parse error (see the module doc comment's
    /// resilience rules).
    fn parse(name: &str) -> Option<Self> {
        match name {
            "mark" => Some(Self::Mark),
            "window-title" => Some(Self::WindowTitle),
            "mpris" => Some(Self::Mpris),
            "clock" => Some(Self::Clock),
            "niri-columns" => Some(Self::NiriColumns),
            "volume" => Some(Self::Volume),
            "network" => Some(Self::Network),
            "bluetooth" => Some(Self::Bluetooth),
            "battery" => Some(Self::Battery),
            "claude" => Some(Self::Claude),
            "antigravity" => Some(Self::Antigravity),
            "tray" => Some(Self::Tray),
            "notifications" => Some(Self::Notifications),
            _ => None,
        }
    }
}

/// Where the bar's mark glyph (style guide §9, "The mark") comes from, chosen by the
/// top-level `mark = "…"` key. Consumed by `modules::mark::Mark`, which
/// stores one of these and switches on it in `view` — see that module for
/// how each variant actually reaches the screen (the built-in
/// variants draw libmidgard's marks; [`File`] loads an SVG from disk through
/// `iced::widget::svg::Handle::from_path`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum MarkSource {
    /// `mark = "builtin:mannaz"` — the woven Mannaz rune, the default. Also
    /// the fallback for an absent or unrecognized `mark`.
    #[default]
    BuiltinMannaz,
    /// `mark = "builtin:mannaz-plain"` — Mannaz without the gap, for where
    /// the woven one's gap would close up.
    BuiltinMannazPlain,
    /// `mark = "builtin:horns"` — two splaying strokes.
    BuiltinHorns,
    /// `mark = "builtin:notch"` — a broken ring with a dot at the break.
    BuiltinNotch,
    /// `mark = "file:~/.icons/arch.svg"` — an arbitrary user SVG. `~` is
    /// expanded against `$HOME` at parse time (see [`expand_tilde`]); the
    /// file is not read until `Mark::view` builds an `svg::Handle` from it,
    /// so a path that doesn't exist yet is a render-time SVG error (handled
    /// by iced/resvg), not a config-parse error.
    File(PathBuf),
    /// `mark = "none"` — no mark at all. Distinct from simply leaving `mark`
    /// out of a module array: this is "the mark module has nothing to draw",
    /// not "the mark module isn't in the bar".
    None,
}

impl MarkSource {
    fn parse(value: &str) -> Option<Self> {
        match value {
            "builtin:mannaz" => Some(Self::BuiltinMannaz),
            "builtin:mannaz-plain" => Some(Self::BuiltinMannazPlain),
            "builtin:horns" => Some(Self::BuiltinHorns),
            "builtin:notch" => Some(Self::BuiltinNotch),
            "none" => Some(Self::None),
            other => other
                .strip_prefix("file:")
                .map(|path| Self::File(expand_tilde(path))),
        }
    }
}

/// Which glyph stands for a Claude Code session in the AI island, chosen by
/// the top-level `claude-icon = "…"` key. A closed two-value set (like
/// `style`/`edge`, unlike `mark`'s open `file:` form): both glyphs are
/// embedded brand assets (`crate::icons::Icon::{Anthropic, ClaudeCode}`),
/// and a user SVG here would be a third brand where the design language
/// wants a known mark — anyone who feels strongly can still ask for the
/// knob to grow a `file:` form later. `main.rs`'s `Panel::agent_sessions` reads
/// it on every render, so a change needs no hand-over to a module.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ClaudeIcon {
    /// `claude-icon = "anthropic"` — the Anthropic "A" mark. Also the
    /// fallback for an absent key, matching the default glyph the module
    /// drew before this knob existed.
    #[default]
    Anthropic,
    /// `claude-icon = "claude-code"` — Claude Code's own terminal-window mark.
    ClaudeCode,
}

impl ClaudeIcon {
    fn parse(value: &str) -> Option<Self> {
        match value {
            "anthropic" => Some(Self::Anthropic),
            "claude-code" => Some(Self::ClaudeCode),
            _ => None,
        }
    }
}

/// How the AI island shows a session's status, chosen by the top-level
/// `ai-style = "…"` key. A closed set, like `claude-icon`. The three looks are
/// libmidgard's (style guide §3, "Agent icons"); `modules::agents` draws them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AiStyle {
    /// `ai-style = "tint"` — the agent's icon in the status color. The default.
    #[default]
    Tint,
    /// `ai-style = "badge"` — a plain icon with a small status dot on its
    /// corner.
    Badge,
    /// `ai-style = "tile"` — the icon on a square filled with the status color.
    Tile,
}

impl AiStyle {
    fn parse(value: &str) -> Option<Self> {
        match value {
            "tint" => Some(Self::Tint),
            "badge" => Some(Self::Badge),
            "tile" => Some(Self::Tile),
            _ => None,
        }
    }
}

/// The shape of the braid that shows the niri columns, chosen by the top-level
/// `strip-style = "…"` key. A closed set, like `ai-style`. The shapes are the
/// style guide's (§9, "The braid"); `crate::braid` draws them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StripStyle {
    /// `strip-style = "knotwork"`: two strands with straight edges, one loop
    /// per column. The default.
    #[default]
    Knotwork,
    /// `strip-style = "twist"`: the same with rounded strands.
    Twist,
    /// `strip-style = "beard"`: a plait of three strands.
    Beard,
}

impl StripStyle {
    fn parse(value: &str) -> Option<Self> {
        match value {
            "knotwork" => Some(Self::Knotwork),
            "twist" => Some(Self::Twist),
            "beard" => Some(Self::Beard),
            _ => None,
        }
    }
}

/// What the focused-window-title module does with a title longer than its
/// character limit (style guide §7's two modes; the motion of the second is
/// specced exactly in §6).
///
/// A closed two-value set, like `style`/`edge`/`claude-icon` — so an
/// unrecognized value warns and falls back to the default, per the module
/// doc comment's per-knob resilience rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TitleOverflow {
    /// `overflow = "truncate"` — cut at the limit with a single `…`, no
    /// motion. The default, and the whole of a stock Saola desktop's
    /// behavior.
    #[default]
    Truncate,
    /// `overflow = "marquee"` — the opt-in ping-pong sweep (style guide §6:
    /// 2s dwell, 24px/s linear, 2s dwell, back).
    ///
    /// The one knob in `config.toml` that starts an animation, which is why
    /// it is opt-in and why the module gates it so tightly: a title that fits
    /// (or a window losing focus) renders exactly like
    /// [`Truncate`](Self::Truncate) and runs no timer at all. See
    /// `modules::window_title` for the state machine and the gate.
    Marquee,
}

impl TitleOverflow {
    fn parse(value: &str) -> Option<Self> {
        match value {
            "truncate" => Some(Self::Truncate),
            "marquee" => Some(Self::Marquee),
            _ => None,
        }
    }
}

/// The default `max-chars`, straight from the style guide (§7: "Titles stop at
/// a configurable number of characters (default 50)").
pub const DEFAULT_TITLE_MAX_CHARS: usize = 50;

/// The `[panel.window-title]` table — the focused-window title's two knobs,
/// resolved to concrete values (unlike `height` and the paddings, neither of these
/// has a theme token to defer to, so there is no `Option` to resolve later).
///
/// `max_chars` is a count of **characters**, not pixels: approximate under a
/// proportional face, but the knob a human can reason about (style guide §7).
/// `usize` because that is what the truncation walks with; the parser is what
/// guarantees it is positive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowTitleConfig {
    pub max_chars: usize,
    pub overflow: TitleOverflow,
}

impl Default for WindowTitleConfig {
    fn default() -> Self {
        Self {
            max_chars: DEFAULT_TITLE_MAX_CHARS,
            overflow: TitleOverflow::Truncate,
        }
    }
}

/// The built-in launcher command for an absent `launcher` key — see
/// [`read_launcher`]. `fuzzel` is the default app launcher this panel ships
/// alongside; anyone running a different one overrides it with one line.
pub const DEFAULT_LAUNCHER: &str = "fuzzel";

/// A leading `~/` (or a bare `~`) expands against `$HOME`; anything else
/// passes through unchanged. Deliberately minimal — no `~user/` form, no
/// crate dependency — because the style guide's own example
/// (`file:~/.icons/arch.svg`) only needs the common case.
fn expand_tilde(path: &str) -> PathBuf {
    expand_tilde_with_home(path, std::env::var_os("HOME"))
}

/// Where a panel from before the shared `config.toml` looked for its own
/// `panel.toml`: `--config-dir`, `$SAOLA_CONFIG_DIR`, `$XDG_CONFIG_HOME/saola`,
/// then `~/.config/saola`. Nothing is read from there anymore; the chain is
/// only kept to find a file the user still has to move
/// ([`leftover_file_warning`]).
///
/// It takes every environment variable as a plain argument instead of reading
/// the environment itself, for exactly the reason [`expand_tilde_with_home`]
/// below does — precedence can be unit-tested without mutating (and thereby
/// racing every other test in this binary against) the process's real
/// environment.
///
/// An env var set to the **empty string** is treated as unset and falls
/// through to the next rung — the XDG spec's own rule for
/// `$XDG_CONFIG_HOME` ("if $XDG_CONFIG_HOME is either not set or empty"),
/// applied uniformly to `$SAOLA_CONFIG_DIR` too, since `VAR= cmd` is how a
/// shell one-liner *clears* a variable, not how it names a directory.
fn old_config_dir(
    cli: Option<&Path>,
    saola: Option<std::ffi::OsString>,
    xdg: Option<std::ffi::OsString>,
    home: Option<std::ffi::OsString>,
) -> Option<PathBuf> {
    if let Some(dir) = cli {
        return Some(dir.to_path_buf());
    }
    if let Some(saola) = saola {
        if !saola.is_empty() {
            return Some(PathBuf::from(saola));
        }
    }
    if let Some(xdg) = xdg {
        if !xdg.is_empty() {
            return Some(PathBuf::from(xdg).join("saola"));
        }
    }
    // The same empty-means-unset rule as the two vars above — a `HOME=""`
    // would otherwise produce the *relative* path `.config/saola`, i.e. a
    // config resolved against whatever directory the panel happened to be
    // started from.
    home.filter(|home| !home.is_empty())
        .map(|home| PathBuf::from(home).join(".config/saola"))
}

/// The testable core of [`expand_tilde`]: takes `$HOME` as a plain
/// argument instead of reading the environment itself, so the tilde-
/// expansion behavior can be unit-tested without mutating (and thereby
/// racing every other test in this binary against) the process's real
/// `$HOME`.
fn expand_tilde_with_home(path: &str, home: Option<std::ffi::OsString>) -> PathBuf {
    if let Some(rest) = path.strip_prefix("~/") {
        if let Some(home) = home {
            return PathBuf::from(home).join(rest);
        }
    } else if path == "~" {
        if let Some(home) = home {
            return PathBuf::from(home);
        }
    }
    PathBuf::from(path)
}

/// The panel's settings, resolved to typed values — loaded at boot
/// ([`ConfigFile::open`]) and again whenever they change on disk
/// ([`ConfigFile::subscription`]; `main.rs`'s reload arm is what re-applies
/// the result to the running panel).
///
/// `height` and the four paddings are `Option<f32>` rather than plain `f32`: "absent
/// knob → today's behavior" (the module doc comment's resilience rules)
/// needs a theme in hand to know what "today's behavior" *is* (the
/// `sizes.panel_bar` and `sizes.panel_margin_ledger*` tokens), and `PanelConfig`
/// itself is built before `main.rs` necessarily has a `&Theme` reference
/// threaded all the way through parsing. Resolving the `Option` against a
/// theme is [`PanelConfig::height`]/[`PanelConfig::padding`]'s job, called at
/// the sites in `main.rs`'s layer-shell setup that actually need a
/// concrete number — this is the same "tokens are the only source of a real
/// default number" discipline CLAUDE.md asks of the rest of the codebase.
#[derive(Debug, Clone, PartialEq)]
pub struct PanelConfig {
    pub style: PanelStyle,
    pub edge: Edge,
    pub height: Option<f32>,
    /// The `padding-*` settings, one per side — see
    /// [`PanelConfig::padding`], which fills in the ones left out.
    pub padding_top: Option<f32>,
    pub padding_right: Option<f32>,
    pub padding_bottom: Option<f32>,
    pub padding_left: Option<f32>,
    pub left: Vec<ModuleName>,
    pub center: Vec<ModuleName>,
    pub right: Vec<ModuleName>,
    pub mark: MarkSource,
    /// Which command clicking the mark glyph runs (`modules::mark::Mark`'s
    /// click handler — see that module's doc comment). `Some(cmd)` is the
    /// command line to spawn (default [`DEFAULT_LAUNCHER`], `"fuzzel"`);
    /// `None` is the `launcher = "none"` key, which disables the mark's
    /// click behavior entirely (it renders as the same bare, unclickable
    /// glyph the panel always drew before this knob existed). Resolved at
    /// parse time, same as `mark` above.
    pub launcher: Option<String>,
    /// Which glyph stands for a Claude Code session in the AI island — see
    /// [`ClaudeIcon`].
    pub claude_icon: ClaudeIcon,
    /// How the AI island shows a session's status — see [`AiStyle`].
    pub ai_style: AiStyle,
    /// The shape of the niri column strip (see [`StripStyle`]).
    pub strip_style: StripStyle,
    /// The focused-window-title module's own knobs — see
    /// [`WindowTitleConfig`]. A *table* rather than two top-level keys
    /// because both knobs belong to one module, and because that is the
    /// shape the style guide's own §10 sketch writes.
    pub window_title: WindowTitleConfig,
}

impl Default for PanelConfig {
    /// The style guide's own module order: mark+window-title left,
    /// clock+niri-columns center,
    /// mpris/volume/network/bluetooth/battery/claude/antigravity/tray/
    /// notifications right
    /// (media moved here from the left region on 2026-08-01 — style guide §7,
    /// "Media is a status glyph" — and heads the cluster, ahead of
    /// volume; Bluetooth sits with the other radios, immediately after
    /// Wi-Fi; `claude`, `antigravity` and `tray` close the region — and
    /// `main.rs` renders them as standalone groups *beside* the status
    /// cluster rather than inside it, see `Panel::right_region_split`: the
    /// first two names share one AI island, left of the tray — and
    /// `notifications` closes the list as a group of its own at the very
    /// trailing end). Top edge, ledger style, the
    /// built-in Mannaz mark
    /// clicking through to `fuzzel` ([`DEFAULT_LAUNCHER`]). This is
    /// also what an absent `[panel]` table produces, and what a file that
    /// can't be parsed falls back to at start-up.
    fn default() -> Self {
        PanelConfig {
            style: PanelStyle::Ledger,
            edge: Edge::Top,
            height: None,
            padding_top: None,
            padding_right: None,
            padding_bottom: None,
            padding_left: None,
            left: vec![ModuleName::Mark, ModuleName::WindowTitle],
            center: vec![ModuleName::Clock, ModuleName::NiriColumns],
            right: vec![
                ModuleName::Mpris,
                ModuleName::Volume,
                ModuleName::Network,
                ModuleName::Bluetooth,
                ModuleName::Battery,
                ModuleName::Claude,
                ModuleName::Antigravity,
                ModuleName::Tray,
                ModuleName::Notifications,
            ],
            mark: MarkSource::BuiltinMannaz,
            launcher: Some(DEFAULT_LAUNCHER.to_string()),
            claude_icon: ClaudeIcon::Anthropic,
            ai_style: AiStyle::Tint,
            strip_style: StripStyle::Knotwork,
            window_title: WindowTitleConfig::default(),
        }
    }
}

impl PanelConfig {
    /// Whether `name` is in any of the three module lists. For the agents this
    /// is the whole question of who appears in the AI island.
    pub fn lists(&self, name: ModuleName) -> bool {
        [&self.left, &self.center, &self.right]
            .iter()
            .any(|list| list.contains(&name))
    }

    /// The left, center and right module lists as they are laid out: the first
    /// agent name of all three keeps its place, which becomes the AI island's,
    /// and later agent names are dropped. That is what makes it one island
    /// however the lists are written.
    pub fn regions(&self) -> [Vec<ModuleName>; 3] {
        let mut placed = false;
        // Teaching note: `mem::replace` stores `true` and hands back what was
        // there before, so only the first agent name sees `false`. `map` on an
        // array runs left to right, which is the order that decides the place.
        [&self.left, &self.center, &self.right].map(|list| {
            list.iter()
                .copied()
                .filter(|name| !name.is_agent() || !std::mem::replace(&mut placed, true))
                .collect()
        })
    }

    /// The height (logical pixels) the bar's layer-shell surface and
    /// exclusive zone should use: the `height` knob if set, otherwise
    /// `theme.sizes.panel_bar` — today's hardcoded value.
    pub fn height(&self, theme: &Theme) -> f32 {
        self.height.unwrap_or(theme.sizes.panel_bar)
    }

    /// The **space around the panel** (the bar, or the row of islands) in
    /// logical pixels: each `padding-*` knob if set, otherwise the theme's
    /// token. The sides default to `panel_margin_ledger`, top and bottom to
    /// `panel_margin_ledger_top`, in **both** styles.
    ///
    /// The sides are physical: `top` is the top of the panel whichever
    /// screen edge it is on. So on a top bar `top` is the gap to the screen
    /// edge and `bottom` the gap to the windows, and on a bottom bar it is
    /// the other way round. Turning these four numbers into layer-shell
    /// margins and an exclusive zone is `SurfaceGeometry::of`'s job in
    /// `main.rs`.
    ///
    /// This is space *outside* the panel. The padding inside the bar and
    /// inside an island is derived from the theme and has no knob.
    pub fn padding(&self, theme: &Theme) -> Padding {
        let sides = theme.sizes.panel_margin_ledger;
        let ends = theme.sizes.panel_margin_ledger_top;
        Padding {
            top: self.padding_top.unwrap_or(ends),
            right: self.padding_right.unwrap_or(sides),
            bottom: self.padding_bottom.unwrap_or(ends),
            left: self.padding_left.unwrap_or(sides),
        }
    }
}

/// The space around the panel, resolved against a theme — what
/// [`PanelConfig::padding`] returns. Named fields rather than a tuple, so a
/// call site can't mix up two sides by position.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Padding {
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    pub left: f32,
}

/// What the `[panel]` table says: the settings, plus a warning for every part
/// of it that could not be used (see the module doc comment for why those are
/// carried along instead of printed).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PanelSettings {
    pub config: PanelConfig,
    pub warnings: Vec<String>,
}

/// The bridge to `midgard-config`, which can load any type that implements
/// this trait.
///
/// Teaching note: a `Deserializer` is a source of data in some format. Here it
/// is first turned into a map of names and generic values, and that is then
/// walked by hand. The only thing left that can fail is `panel` not being a
/// table at all (`panel = 5`).
impl<'de> Deserialize<'de> for PanelSettings {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut table = Table::new();
        let mut warnings = Vec::new();
        for (name, value) in BTreeMap::<String, AnyValue>::deserialize(deserializer)? {
            match value.0 {
                Ok(value) => {
                    table.insert(name, value);
                }
                Err(error) => {
                    warnings.push(format!("{name} is not usable ({error}) — using default"));
                }
            }
        }
        let mut settings = Self::from_table(&table);
        settings.warnings.extend(warnings);
        Ok(settings)
    }
}

/// One value of the table, or why it can't be held at all.
///
/// TOML allows integers that don't fit in 64 bits, and [`Value`] has no room
/// for them. Keeping that error *inside* the value, instead of returning it,
/// is what stops one such number from discarding the whole table. (Inside
/// `[panel.window-title]` it costs that block, which is a single value here.)
struct AnyValue(Result<Value, String>);

impl<'de> Deserialize<'de> for AnyValue {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer);
        Ok(AnyValue(value.map_err(|error| error.to_string())))
    }
}

impl PanelSettings {
    /// Walk the `[panel]` table. Never fails: whatever can't be used gets its
    /// default and a warning.
    fn from_table(table: &Table) -> Self {
        let defaults = PanelConfig::default();
        let mut warnings = Vec::new();
        // Teaching note (reborrowing): every reader below needs `&mut` access
        // to the same list. Passing `warn` where a `&mut Vec` is expected
        // lends it out for that one call and hands it back afterwards.
        let warn = &mut warnings;

        if table.contains_key("margin") {
            warn.push(RETIRED_MARGIN.to_owned());
        }
        if table.contains_key("colors") {
            warn.push(RETIRED_COLORS.to_owned());
        }
        let config = PanelConfig {
            style: read_choice(table, "style", parse_style, warn).unwrap_or_default(),
            edge: read_choice(table, "edge", parse_edge, warn).unwrap_or_default(),
            // A bar less than a pixel high is not something the compositor
            // accepts: it ends the connection, and the panel with it.
            height: read_number(table, "height", |n| n.is_finite() && n >= 1.0, warn),
            padding_top: read_padding(table, "padding-top", warn),
            padding_right: read_padding(table, "padding-right", warn),
            padding_bottom: read_padding(table, "padding-bottom", warn),
            padding_left: read_padding(table, "padding-left", warn),
            left: read_module_list(table, "left", warn).unwrap_or(defaults.left),
            center: read_module_list(table, "center", warn).unwrap_or(defaults.center),
            right: read_module_list(table, "right", warn).unwrap_or(defaults.right),
            mark: read_choice(table, "mark", MarkSource::parse, warn).unwrap_or_default(),
            launcher: read_launcher(table, warn),
            claude_icon: read_choice(table, "claude-icon", ClaudeIcon::parse, warn)
                .unwrap_or_default(),
            ai_style: read_choice(table, "ai-style", AiStyle::parse, warn).unwrap_or_default(),
            strip_style: read_choice(table, "strip-style", StripStyle::parse, warn)
                .unwrap_or_default(),
            window_title: read_window_title(table, warn),
        };
        PanelSettings { config, warnings }
    }
}

/// The warning for a `margin` key carried over from an older config.
const RETIRED_MARGIN: &str = "margin is no longer read — write its number as both \
     padding-left and padding-right (padding-top and padding-bottom set the space above and \
     below the panel); delete margin to stop seeing this hint";

/// The warning for a `colors` table carried over from an older config.
const RETIRED_COLORS: &str = "colors is no longer read — the panel follows the Midgard theme. \
     To change its colors, write a theme file that `extends` a built-in one and select it in \
     theme.toml; delete the colors table to stop seeing this hint";

/// The table in `config.toml` that belongs to the panel.
const TABLE: &str = "panel";

/// The shared `config.toml` and what it said at start-up.
///
/// One value for both the first read and the watching, so the two cannot
/// disagree about which file it is.
#[derive(Debug, Clone)]
pub struct ConfigFile {
    file: Config,
    /// Kept unchanged for the life of the process: the watcher compares the
    /// file against it to find an edit made between the first read and the
    /// moment the watching began.
    loaded: Loaded<PanelSettings>,
}

impl ConfigFile {
    /// Read the settings from the Midgard config folder
    /// (`midgard_theme::paths::config_dir`: `$MIDGARD_CONFIG_DIR`, then
    /// `$XDG_CONFIG_HOME/midgard`, then `~/.config/midgard`), or from `dir`
    /// (`--config-dir`) in its place. Without a file there, the system's
    /// `/etc/xdg/midgard/config.toml` is tried.
    ///
    /// Never fails: see [`Self::startup_report`] for what went wrong.
    pub fn open(dir: Option<&Path>) -> Self {
        let file = match dir {
            Some(dir) => Config::in_dir(dir),
            None => Config::new(),
        };
        let loaded = file.load(TABLE);
        Self { file, loaded }
    }

    /// The settings found at start-up; the defaults when there was no file or
    /// a broken one.
    pub fn settings(&self) -> &PanelSettings {
        &self.loaded.settings
    }

    /// The stderr lines for everything that was wrong at start-up.
    pub fn startup_report(&self) -> Vec<String> {
        let error = self.loaded.error.as_ref();
        error
            .map(|error| refused_file_warning(error, "using the default settings"))
            .into_iter()
            .chain(new_warnings(&[], &self.loaded.settings.warnings))
            .collect()
    }

    /// Follow the `[panel]` table while the panel runs.
    ///
    /// The kernel *pushes* file changes (inotify), so an untouched file costs
    /// nothing: this is a signal, not a poll. `midgard-config` waits on a
    /// thread of its own and only speaks up when our own settings changed or
    /// the file has a new error.
    ///
    /// Teaching note (identity): iced calls `subscription()` after every
    /// message and compares the results with the ones already running.
    /// `run_with` tells them apart by the function and the *hash* of the
    /// value, so the [`Hash`] below — which file, nothing else — is what
    /// keeps one watcher alive for the whole life of the process.
    pub fn subscription(&self) -> Subscription<Event<PanelSettings>> {
        Subscription::run_with(self.clone(), events)
    }
}

impl Hash for ConfigFile {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.file.hash(state);
    }
}

/// The watcher as a `Stream`, the shape iced wants.
///
/// Teaching note (ownership): `unfold` passes its state from one step to the
/// next. Each step *moves* the watcher into the async block, waits, and hands
/// it back beside the event, so nothing is shared and nothing needs a lock.
/// Dropping the stream drops the watcher, which ends its thread.
fn events(source: &ConfigFile) -> impl Stream<Item = Event<PanelSettings>> {
    let watcher = source.file.watch(TABLE, &source.loaded);
    stream::unfold(watcher, |mut watcher| async move {
        let event = watcher.next().await?;
        Some((event, watcher))
    })
}

/// The stderr line for a `config.toml` that could not be used or followed:
/// what is wrong (the error names the file and the line), then what the panel
/// does.
pub fn refused_file_warning(error: &ConfigError, outcome: &str) -> String {
    format!("hlidskjalf: {error} — {outcome}")
}

/// The stderr lines for the warnings in `now` that `before` did not have yet.
/// A typo is reported once, not again on every later edit.
pub fn new_warnings(before: &[String], now: &[String]) -> Vec<String> {
    now.iter()
        .filter(|warning| !before.contains(warning))
        .map(|warning| format!("hlidskjalf: config.toml: [{TABLE}] {warning}"))
        .collect()
}

/// The start-up hint for a settings file from before the shared `config.toml`,
/// or `None` when there is none. `main` calls this once.
///
/// The file is looked for where that older panel would have read it, so
/// `cli_dir` (`--config-dir`) and `$SAOLA_CONFIG_DIR` still count here.
pub fn leftover_file_warning(cli_dir: Option<&Path>) -> Option<String> {
    let old_dir = old_config_dir(
        cli_dir,
        std::env::var_os("SAOLA_CONFIG_DIR"),
        std::env::var_os("XDG_CONFIG_HOME"),
        std::env::var_os("HOME"),
    )?;
    let new_dir = cli_dir
        .map(Path::to_path_buf)
        .or_else(midgard::theme::paths::config_dir)?;
    leftover_warning_in(&old_dir, &new_dir)
}

/// The testable core of [`leftover_file_warning`]. `panel.toml` was the last
/// name of the old file and `panel.kdl` the one before it.
fn leftover_warning_in(old_dir: &Path, new_dir: &Path) -> Option<String> {
    let old = ["panel.toml", "panel.kdl"]
        .map(|name| old_dir.join(name))
        .into_iter()
        .find(|path| path.is_file())?;
    Some(format!(
        "hlidskjalf: {} is no longer read — move its settings to the [{TABLE}] table of {} \
         ([window-title] becomes [{TABLE}.window-title]), then delete it to stop seeing this hint",
        old.display(),
        new_dir.join("config.toml").display()
    ))
}

/// The `--help` text, kept next to [`CliOverrides::parse`] so the two lists
/// of flags can't drift apart without the mismatch staring the editor in the
/// face (and a test cross-checks them). `main` prints this and exits before
/// any config is read or any Wayland connection is attempted.
pub const HELP: &str = "\
hlidskjalf — status bar for the Midgard desktop environment

Usage: hlidskjalf [FLAGS]

Flags override the matching settings in the [panel] table of
~/.config/midgard/config.toml; anything not flagged comes from the file
(or the built-in default when there is no file).

  --ledger             ledger layout: one full-width bar
  --islands            islands layout: floating ink pill clusters
  --top                anchor the panel to the top edge of the screen
  --bottom             anchor the panel to the bottom edge
  --config-dir <dir>   read config.toml from <dir> instead of
                       $MIDGARD_CONFIG_DIR or ~/.config/midgard; the
                       theme is not affected
                       (also spelled --config-dir=<dir>)
  -h, --help           print this help and exit
";

/// Command-line overrides for quick testing: `--ledger`, `--islands`,
/// `--top`, `--bottom`, `--config-dir <dir>`, plus `--help`. A flag beats the
/// corresponding `config.toml` knob, which beats the built-in default — so
/// `cargo run -- --islands` tries the Islands layout without editing (or
/// even having) a config file, and the next plain `cargo run` is back to
/// whatever the file says.
///
/// `None` means "this flag wasn't given, leave the config value alone". Only
/// the two mode-switch knobs and the config location are exposed — flags are
/// a testing convenience, not a second config surface; anything richer belongs
/// in `config.toml`.
///
/// (Historical note: Stage 14 removed the original v0.1 `--bottom` flag in
/// favor of `edge = "bottom"` in the config file. This brings it back with
/// different semantics — an *override on top of* the file rather than the
/// only knob there is.)
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CliOverrides {
    pub style: Option<PanelStyle>,
    pub edge: Option<Edge>,
    /// `--config-dir <dir>` (or `--config-dir=<dir>`): read `config.toml`
    /// from this directory instead of the Midgard config folder. Only the
    /// panel's settings move with it, not the theme; `$MIDGARD_CONFIG_DIR`
    /// moves both. Unlike `style`/`edge` above, this one is **not** applied
    /// by [`Self::apply`] (it isn't a `PanelConfig` field): it decides where
    /// the config *is*, so `main` hands it to [`ConfigFile::open`] before the
    /// file is ever read, and the live reload follows the same file. It is
    /// also the field that cost this struct its `Copy` (a `PathBuf` owns
    /// heap) — callers clone instead, which is just as cheap for a value this
    /// small and this rarely passed around.
    pub config_dir: Option<PathBuf>,
    /// `--help` (or `-h`): the user asked for the flag reference. Only
    /// *recorded* here — `parse` never prints [`HELP`] or exits itself,
    /// because it also runs in tests; `main` checks this field first thing
    /// and prints-and-returns before any config load or Wayland setup.
    pub help: bool,
}

impl CliOverrides {
    /// Parse override flags from an iterator of arguments (in `main`:
    /// `std::env::args().skip(1)` — `skip(1)` drops argv\[0\], the binary's
    /// own path, which is not a flag).
    ///
    /// Generic over `S: AsRef<str>` so tests can pass `["--islands"]`
    /// (`&str` literals) while `main` passes the `String`s that
    /// `std::env::args()` yields — both types view as `&str` through
    /// `AsRef`, and the function never needs ownership of the text.
    ///
    /// Resilience matches the config file's rules: an unrecognized argument
    /// warns on stderr and is ignored — a typo on the command line must
    /// never kill the bar, same as a typo'd knob in `config.toml` doesn't.
    /// If contradictory flags are given (`--ledger --islands`), the last
    /// one wins, like shadowing a shell variable.
    ///
    /// `--config-dir` is the one flag that takes a value, in either
    /// conventional spelling: `--config-dir /some/dir` (the value is the
    /// next argument) or `--config-dir=/some/dir`. A `--config-dir` with no
    /// usable value — last on the line, `--config-dir=` with nothing after
    /// the `=`, an empty string, or a following argument that is itself a
    /// flag (`--config-dir --islands` is almost certainly a forgotten
    /// value, so `--islands` is *not* swallowed as a directory named
    /// "--islands": the missing value warns and the flag then applies
    /// normally; a genuine directory whose name starts with `--` can still
    /// be given via the `=` form) — warns and is ignored, the same fate as
    /// any other unusable argument. The value gets the same `~/` expansion
    /// as `mark`'s `file:` form ([`expand_tilde`]) — a shell expands `~`
    /// itself, but a value arriving through an exec line or a `.desktop`
    /// file doesn't get that pass, and "expand the common case" costs
    /// nothing.
    pub fn parse<I, S>(args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut overrides = Self::default();
        // `--config-dir`'s two-token form is parsed with a one-step state
        // flag rather than an extra `.next()` inside the loop body: the
        // "value" that follows may turn out to be a flag itself (see the
        // doc comment), and this shape lets such an argument fall through
        // to the ordinary `match` below instead of being consumed as a
        // directory and lost.
        let mut awaiting_dir = false;
        for arg in args {
            let arg = arg.as_ref();
            if awaiting_dir {
                awaiting_dir = false;
                if !arg.is_empty() && !arg.starts_with("--") {
                    overrides.config_dir = Some(expand_tilde(arg));
                    continue;
                }
                eprintln!("hlidskjalf: --config-dir needs a directory argument — ignored");
                // Deliberately no `continue`: whatever this argument was,
                // it wasn't a directory, so it gets its normal treatment
                // below (a real flag applies; anything else warns as
                // unrecognized).
            }
            match arg {
                "--ledger" => overrides.style = Some(PanelStyle::Ledger),
                "--islands" => overrides.style = Some(PanelStyle::Islands),
                "--top" => overrides.edge = Some(Edge::Top),
                "--bottom" => overrides.edge = Some(Edge::Bottom),
                "--config-dir" => awaiting_dir = true,
                "--help" | "-h" => overrides.help = true,
                other => {
                    if let Some(dir) = other.strip_prefix("--config-dir=") {
                        if dir.is_empty() {
                            eprintln!(
                                "hlidskjalf: --config-dir= needs a directory argument — ignored"
                            );
                        } else {
                            overrides.config_dir = Some(expand_tilde(dir));
                        }
                    } else {
                        eprintln!("hlidskjalf: unrecognized argument \"{other}\" — ignored");
                    }
                }
            }
        }
        if awaiting_dir {
            eprintln!("hlidskjalf: --config-dir needs a directory argument — ignored");
        }
        overrides
    }

    /// Overwrite `config`'s fields with whichever overrides were actually
    /// given: only the `Some` fields touch anything.
    pub fn apply(&self, config: &mut PanelConfig) {
        if let Some(style) = self.style {
            config.style = style;
        }
        if let Some(edge) = self.edge {
            config.edge = edge;
        }
    }
}

fn parse_style(value: &str) -> Option<PanelStyle> {
    match value {
        "ledger" => Some(PanelStyle::Ledger),
        "islands" => Some(PanelStyle::Islands),
        _ => None,
    }
}

fn parse_edge(value: &str) -> Option<Edge> {
    match value {
        "top" => Some(Edge::Top),
        "bottom" => Some(Edge::Bottom),
        _ => None,
    }
}

/// A setting that is one string out of a known set: `style = "ledger"`.
/// `None` means "use the default": the key is absent, or it holds something
/// `parser` doesn't know, which leaves a warning.
fn read_choice<T>(
    table: &Table,
    name: &str,
    parser: fn(&str) -> Option<T>,
    warnings: &mut Vec<String>,
) -> Option<T> {
    let value = table.get(name)?;
    let choice = value.as_str().and_then(parser);
    if choice.is_none() {
        warnings.push(format!("unrecognized {name} {value} — using default"));
    }
    choice
}

/// `table.get(name)` as an `f32`, accepting either TOML integers
/// (`height = 40`) or floats (`height = 40.5`). Anything else (a string, a
/// boolean, an array), or a number `usable` refuses, warns and defaults.
///
/// TOML can also spell `nan`, which is why every caller asks for a finite
/// number: `nan` is not equal to itself, so settings holding one would look
/// changed on every read.
fn read_number(
    table: &Table,
    name: &str,
    usable: fn(f32) -> bool,
    warnings: &mut Vec<String>,
) -> Option<f32> {
    let value = table.get(name)?;
    let number = number_as_f32(value).filter(|number| usable(*number));
    if number.is_none() {
        warnings.push(format!("{name} {value} is not usable — using default"));
    }
    number
}

/// One `padding-*` key: any finite number from 0 up.
fn read_padding(table: &Table, name: &str, warnings: &mut Vec<String>) -> Option<f32> {
    read_number(table, name, |n| n.is_finite() && n >= 0.0, warnings)
}

fn number_as_f32(value: &Value) -> Option<f32> {
    if let Some(i) = value.as_integer() {
        return Some(i as f32);
    }
    value.as_float().map(|f| f as f32)
}

/// Reads a `left = ["mark", "mpris"]`-shaped key: an array of module-name
/// strings. `None` means the caller should substitute that region's default
/// list, and covers two cases — the key is absent, or its value isn't an
/// array at all (a typo like `left = "mark"`, which warns). `Some(vec)` is
/// returned even if every name inside turned out to be unknown: an empty
/// list is a legitimate "nothing in this region" choice, not a signal to
/// fall back to defaults — the two are different requests.
fn read_module_list(
    table: &Table,
    list_name: &str,
    warnings: &mut Vec<String>,
) -> Option<Vec<ModuleName>> {
    let value = table.get(list_name)?;
    let Some(entries) = value.as_array() else {
        warnings.push(format!(
            "{list_name} {value} is not an array of module names — using the default list"
        ));
        return None;
    };
    let mut modules = Vec::new();
    for entry in entries {
        // A non-string entry (`left = ["mark", 3]`) gets the same treatment
        // as an unrecognized name: warn about that one entry and skip it,
        // leaving the rest of the array intact.
        match entry.as_str().and_then(ModuleName::parse) {
            Some(module) => modules.push(module),
            None => warnings.push(format!("unknown module {entry} in {list_name} — skipped")),
        }
    }
    Some(modules)
}

/// Reads the `launcher = "…"` key. Unlike `mark` or `style`/`edge` (closed
/// sets of named values), a launcher is a free-form command line, so any
/// string is valid. Only one is special-cased: the literal `"none"`, which
/// disables the mark's click behavior rather than being passed to
/// `std::process::Command` as a (nonsensical) program name. An absent key
/// resolves to [`DEFAULT_LAUNCHER`] — the mark is clickable out of the box,
/// matching the style guide's "bare-icon menu" being a real menu trigger, not
/// a decoration.
fn read_launcher(table: &Table, warnings: &mut Vec<String>) -> Option<String> {
    let command = read_choice(table, "launcher", |text| Some(text.to_owned()), warnings)
        .unwrap_or_else(|| DEFAULT_LAUNCHER.to_owned());
    (command != "none").then_some(command)
}

/// Reads the `[panel.window-title]` table (`max-chars = 50`,
/// `overflow = "truncate"`) — the style guide §10 sketch's own block.
///
/// Knob-by-knob resilience as everywhere in this module: an absent block, a
/// block that only sets one of the two, a nonsense `overflow`, or a
/// `max-chars` that isn't a positive integer each fall back to that one
/// knob's default (warning where there is a typo to warn about) rather than
/// discarding the block.
fn read_window_title(table: &Table, warnings: &mut Vec<String>) -> WindowTitleConfig {
    let defaults = WindowTitleConfig::default();
    let Some(value) = table.get("window-title") else {
        return defaults;
    };
    let Some(block) = value.as_table() else {
        warnings.push(format!(
            "window-title {value} is not a table — using its defaults"
        ));
        return defaults;
    };

    WindowTitleConfig {
        max_chars: read_max_chars(block, warnings).unwrap_or(defaults.max_chars),
        overflow: read_choice(block, "overflow", TitleOverflow::parse, warnings)
            .unwrap_or(defaults.overflow),
    }
}

/// `max-chars` as a positive count. Unlike `height` and the paddings (which accept
/// floats, since a logical pixel can sensibly be fractional) this is a count
/// of characters, so only TOML integers qualify — and only positive ones: a
/// `max-chars = 0` would render every title as a bare `…`, and a negative
/// one means nothing. Both warn and default, the same per-knob rule every
/// other bad value gets.
fn read_max_chars(block: &Table, warnings: &mut Vec<String>) -> Option<usize> {
    let value = block.get("max-chars")?;
    match value.as_integer() {
        // `i64` → `usize`: the guard is what makes the conversion sound
        // (positive), and `try_from` is what makes it *portable* — on a
        // 32-bit target an `i64` can legitimately exceed `usize::MAX`, so an
        // absurd value is clamped rather than rejected. A `max-chars` of a
        // billion is a strange config, not a broken one, and it simply
        // never cuts.
        Some(count) if count > 0 => Some(usize::try_from(count).unwrap_or(usize::MAX)),
        _ => {
            warnings.push(format!(
                "max-chars {value} is not a positive integer — using default"
            ));
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::mpsc;
    use std::time::Duration;

    /// Parse the *contents* of a `[panel]` table (no header, so a nested
    /// table is `[window-title]` here) the way `midgard-config` does: through
    /// the `Deserialize` impl.
    fn settings(body: &str) -> PanelSettings {
        toml::from_str(body).expect("well-formed TOML")
    }

    fn parse(body: &str) -> PanelConfig {
        settings(body).config
    }

    /// A config folder of a test's own, removed on drop. Handed to
    /// [`ConfigFile::open`] as the `--config-dir`, so no test touches the
    /// process environment or the real `~/.config`.
    struct Folder(PathBuf);

    impl Folder {
        fn new() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir =
                std::env::temp_dir().join(format!("hlidskjalf-test-{}-{n}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn with(contents: &str) -> Self {
            let folder = Self::new();
            folder.save("config.toml", contents);
            folder
        }

        /// Save like most editors do: a new file, renamed into place.
        fn save(&self, name: &str, contents: &str) {
            let part = self.0.join("part");
            std::fs::write(&part, contents).unwrap();
            std::fs::rename(part, self.0.join(name)).unwrap();
        }

        fn open(&self) -> ConfigFile {
            ConfigFile::open(Some(&self.0))
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// An empty `[panel]` table yields exactly the built-in layout.
    #[test]
    fn default_config_parses() {
        let config = parse("");
        assert_eq!(config, PanelConfig::default());
    }

    /// The shipped `examples/config.toml` is documentation that has to parse:
    /// it is compiled in with `include_str!` and asserted to be exactly the
    /// built-in defaults, which is what its own header promises a reader.
    /// A knob renamed here without the example following it fails this test
    /// rather than shipping a file that warns on every boot.
    #[test]
    fn the_shipped_example_parses_to_the_defaults() {
        let folder = Folder::with(include_str!("../examples/config.toml"));
        let file = folder.open();
        assert_eq!(file.startup_report(), Vec::<String>::new());
        assert_eq!(file.settings(), &PanelSettings::default());
    }

    /// Every knob the style guide's panel sketch shows, set to non-default
    /// values, all lands correctly.
    #[test]
    fn full_config_parses() {
        let toml = r##"
            style = "islands"
            edge = "bottom"
            height = 40
            padding-top = 1
            padding-right = 2
            padding-bottom = 3
            padding-left = 4

            left   = ["mark", "window-title", "mpris"]
            center = ["clock", "niri-columns"]
            right  = ["volume", "network", "bluetooth", "battery", "claude", "antigravity", "tray"]

            mark = "builtin:notch"
            launcher = "wofi --show drun"
            claude-icon = "claude-code"
            ai-style = "tile"
            strip-style = "beard"

            [window-title]
            max-chars = 24
            overflow = "marquee"
        "##;
        let config = parse(toml);

        assert_eq!(config.style, PanelStyle::Islands);
        assert_eq!(config.edge, Edge::Bottom);
        assert_eq!(config.height, Some(40.0));
        assert_eq!(config.padding_top, Some(1.0));
        assert_eq!(config.padding_right, Some(2.0));
        assert_eq!(config.padding_bottom, Some(3.0));
        assert_eq!(config.padding_left, Some(4.0));
        assert_eq!(
            config.left,
            vec![ModuleName::Mark, ModuleName::WindowTitle, ModuleName::Mpris]
        );
        assert_eq!(
            config.center,
            vec![ModuleName::Clock, ModuleName::NiriColumns]
        );
        assert_eq!(
            config.right,
            vec![
                ModuleName::Volume,
                ModuleName::Network,
                ModuleName::Bluetooth,
                ModuleName::Battery,
                ModuleName::Claude,
                ModuleName::Antigravity,
                ModuleName::Tray,
            ]
        );
        assert_eq!(config.mark, MarkSource::BuiltinNotch);
        assert_eq!(config.launcher, Some("wofi --show drun".to_string()));
        assert_eq!(config.claude_icon, ClaudeIcon::ClaudeCode);
        assert_eq!(config.ai_style, AiStyle::Tile);
        assert_eq!(config.strip_style, StripStyle::Beard);
        assert_eq!(
            config.window_title,
            WindowTitleConfig {
                max_chars: 24,
                overflow: TitleOverflow::Marquee,
            }
        );
    }

    /// A config that only overrides a couple of knobs leaves the rest at
    /// their defaults — proves knob-by-knob fallback, not "any knob present
    /// disables all defaults".
    #[test]
    fn partial_config_parses() {
        let toml = r##"
            edge = "bottom"

            [window-title]
            max-chars = 24
        "##;
        let config = parse(toml);

        assert_eq!(config.edge, Edge::Bottom);
        assert_eq!(config.window_title.max_chars, 24);
        // Everything untouched by this document matches the default.
        assert_eq!(config.style, PanelConfig::default().style);
        assert_eq!(config.left, PanelConfig::default().left);
        assert_eq!(config.center, PanelConfig::default().center);
        assert_eq!(config.right, PanelConfig::default().right);
        assert_eq!(config.mark, PanelConfig::default().mark);
        assert_eq!(config.launcher, PanelConfig::default().launcher);
        assert_eq!(config.claude_icon, PanelConfig::default().claude_icon);
        assert_eq!(config.window_title.overflow, TitleOverflow::default());
    }

    // ---- The shared file ------------------------------------------------

    /// The settings come from `[panel]`, nested table included; what other
    /// apps wrote, and keys outside any table, are not ours.
    #[test]
    fn settings_come_from_the_panel_table_of_the_shared_file() {
        let folder = Folder::with(
            "style = \"islands\"\n\
             [lockscreen]\nedge = 5\n\
             [panel]\nedge = \"bottom\"\n\
             [panel.window-title]\nmax-chars = 24\n",
        );
        let file = folder.open();

        let config = &file.settings().config;
        assert_eq!(config.edge, Edge::Bottom);
        assert_eq!(config.window_title.max_chars, 24);
        assert_eq!(config.style, PanelStyle::Ledger);
        assert_eq!(file.startup_report(), Vec::<String>::new());
    }

    /// A file without `[panel]` is somebody else's settings, not a mistake.
    #[test]
    fn a_file_without_a_panel_table_gives_the_defaults_silently() {
        let folder = Folder::with("[lockscreen]\nblur = true\n");
        let file = folder.open();
        assert_eq!(file.settings(), &PanelSettings::default());
        assert_eq!(file.startup_report(), Vec::<String>::new());
    }

    /// A broken file starts the panel with the defaults and one line that
    /// names the file and the line in it.
    #[test]
    fn a_broken_file_starts_with_the_defaults_and_is_reported() {
        for contents in ["[panel]\nedge = = \"bottom\"\n", "\npanel = 5\n"] {
            let folder = Folder::with(contents);
            let file = folder.open();
            assert_eq!(file.settings(), &PanelSettings::default());

            let report = file.startup_report();
            assert_eq!(report.len(), 1, "{report:?}");
            let place = format!("{}:2:", folder.0.join("config.toml").display());
            assert!(report[0].starts_with("hlidskjalf: "), "{report:?}");
            assert!(report[0].contains(&place), "{report:?}");
            assert!(report[0].contains("using the default"), "{report:?}");
        }
    }

    /// Every kind of bad value costs only its own setting, and is reported by
    /// name.
    #[test]
    fn an_invalid_value_defaults_alone_and_is_reported() {
        for (line, name) in [
            ("style = \"cloud\"", "style"),
            ("style = 3", "style"),
            ("padding-left = \"wide\"", "padding-left"),
            ("padding-bottom = -1", "padding-bottom"),
            ("height = 0", "height"),
            ("height = -40", "height"),
            ("height = inf", "height"),
            ("left = \"mark\"", "left"),
            (
                "center = [\"clock\", \"niri-columns\", \"weather\"]",
                "weather",
            ),
            ("mark = \"builtin:bogus\"", "mark"),
            ("launcher = 7", "launcher"),
            ("claude-icon = \"clod\"", "claude-icon"),
            ("ai-style = \"dots\"", "ai-style"),
            ("ai-style = 1", "ai-style"),
            ("strip-style = \"dashes\"", "strip-style"),
            ("strip-style = 3", "strip-style"),
            ("window-title = 5", "window-title"),
            ("window-title.max-chars = 0", "max-chars"),
            ("height = 99999999999999999999", "height"),
            (
                "window-title.max-chars = 99999999999999999999",
                "window-title",
            ),
            ("window-title.overflow = \"scroll\"", "overflow"),
        ] {
            let folder = Folder::with(&format!("[panel]\n{line}\nedge = \"bottom\"\n"));
            let file = folder.open();
            let expected = PanelConfig {
                edge: Edge::Bottom,
                ..PanelConfig::default()
            };
            assert_eq!(file.settings().config, expected, "{line}");

            let report = file.startup_report();
            assert_eq!(report.len(), 1, "{line}: {report:?}");
            assert!(report[0].contains("config.toml: [panel]"), "{report:?}");
            assert!(report[0].contains(name), "{report:?}");
        }
    }

    /// Only what was not reported before is worth a line on a reload.
    #[test]
    fn a_warning_is_reported_once() {
        let before = settings("style = 3").warnings;
        let now = settings("style = 3\nedge = 4").warnings;
        assert_eq!(new_warnings(&before, &before), Vec::<String>::new());

        let new = new_warnings(&before, &now);
        assert_eq!(new.len(), 1, "{new:?}");
        assert!(new[0].contains("edge"), "{new:?}");
    }

    /// The live reload against a real file: a save arrives as new settings, a
    /// broken save arrives as an error without any settings (so the panel has
    /// nothing to replace its own with), and the next good save works again.
    ///
    /// The stream is drained on a thread, so that a missing event is a failed
    /// test instead of one that never ends.
    #[test]
    fn a_running_panel_hears_of_every_save() {
        let folder = Folder::with("[panel]\nedge = \"top\"\n");
        let file = folder.open();
        let (out, saved) = mpsc::channel();
        let mut stream = Box::pin(events(&file));
        std::thread::spawn(move || {
            use iced::futures::{executor::block_on, StreamExt};
            while let Some(event) = block_on(stream.next()) {
                if out.send(event).is_err() {
                    return;
                }
            }
        });
        let next = || {
            saved
                .recv_timeout(Duration::from_secs(10))
                .expect("a save must be reported")
        };

        folder.save("config.toml", "[panel]\nedge = \"bottom\"\n");
        match next() {
            Event::Changed(settings) => assert_eq!(settings.config.edge, Edge::Bottom),
            other => panic!("expected new settings, got {other:?}"),
        }

        folder.save("config.toml", "[panel]\nedge = = \"top\"\n");
        match next() {
            Event::Error(error) => {
                let line = refused_file_warning(&error, "keeping the current settings");
                assert!(line.contains("config.toml:2:"), "{line}");
                assert!(line.ends_with("keeping the current settings"), "{line}");
            }
            other => panic!("expected an error, got {other:?}"),
        }

        folder.save("config.toml", "[panel]\nstyle = \"islands\"\n");
        match next() {
            Event::Changed(settings) => {
                assert_eq!(settings.config.style, PanelStyle::Islands);
                assert_eq!(settings.config.edge, Edge::Top);
            }
            other => panic!("expected new settings, got {other:?}"),
        }

        // A typo that changes no setting still has to be reported.
        folder.save("config.toml", "[panel]\nstyle = \"islands\"\nedge = 5\n");
        match next() {
            Event::Changed(settings) => assert_eq!(settings.warnings.len(), 1),
            other => panic!("expected a warning, got {other:?}"),
        }
    }

    /// An old settings file is pointed out, with where its settings go now.
    /// `panel.toml` is the one named when both old names are there.
    #[test]
    fn a_leftover_settings_file_is_reported_with_its_new_location() {
        let old = Folder::new();
        let new = Path::new("/home/test-user/.config/midgard");
        assert_eq!(leftover_warning_in(&old.0, new), None);

        for name in ["panel.kdl", "panel.toml"] {
            old.save(name, "edge = \"bottom\"\n");
            let warning = leftover_warning_in(&old.0, new).expect("a leftover file");
            let path = old.0.join(name).display().to_string();
            assert!(warning.starts_with("hlidskjalf: "), "{warning}");
            assert!(warning.contains(&path), "{warning}");
            assert!(
                warning.contains("/home/test-user/.config/midgard/config.toml"),
                "{warning}"
            );
            assert!(warning.contains("[panel]"), "{warning}");
        }
    }

    /// ...and it is never a source of settings, not even in the folder that
    /// is being read.
    #[test]
    fn a_leftover_settings_file_is_not_read() {
        let folder = Folder::with("[panel]\n");
        folder.save("panel.toml", "edge = \"bottom\"\n");
        assert_eq!(folder.open().settings(), &PanelSettings::default());
    }

    /// An unknown module name in a list is skipped, but its known
    /// neighbors still load — the list-level resilience rule.
    #[test]
    fn unknown_module_is_skipped_with_the_rest_of_the_list_intact() {
        let toml = r##"
            right = ["volume", "weather", "battery"]
        "##;
        let config = parse(toml);

        assert_eq!(
            config.right,
            vec![ModuleName::Volume, ModuleName::Battery],
            "the unknown \"weather\" entry should be dropped, not the whole list"
        );
    }

    /// A list knob that isn't an array at all (`left = "mark"`, the
    /// commonest TOML typo for this schema) warns and leaves that region at
    /// its default — it must not read as an empty region, and it must not
    /// disturb the sibling regions.
    #[test]
    fn a_non_array_module_list_keeps_the_default_list() {
        let toml = r##"
            left = "mark"
            right = ["battery"]
        "##;
        let config = parse(toml);

        assert_eq!(
            config.left,
            PanelConfig::default().left,
            "a non-array list is a typo, not an empty region"
        );
        assert_eq!(
            config.right,
            vec![ModuleName::Battery],
            "the sibling region still loads"
        );
    }

    /// A non-string entry inside an otherwise fine array is skipped exactly
    /// like an unknown name — one bad entry, not a discarded list.
    #[test]
    fn a_non_string_list_entry_is_skipped_like_an_unknown_name() {
        let toml = r##"
            center = ["clock", 3, "niri-columns"]
        "##;
        let config = parse(toml);

        assert_eq!(
            config.center,
            vec![ModuleName::Clock, ModuleName::NiriColumns],
            "the integer entry should be dropped, not the whole list"
        );
    }

    /// A `window-title` key that holds something other than a table warns
    /// once and falls back to that block's defaults, without
    /// taking the rest of the document down.
    #[test]
    fn a_block_that_is_not_a_table_falls_back_to_its_defaults() {
        let toml = r##"
            edge = "bottom"
            window-title = 5
        "##;
        let config = parse(toml);

        assert_eq!(config.window_title, WindowTitleConfig::default());
        assert_eq!(
            config.edge,
            Edge::Bottom,
            "a mistyped block must not blank the knobs around it"
        );
    }

    /// An empty list is a real answer ("nothing in this region"), distinct
    /// from an absent list ("use the default region").
    #[test]
    fn an_explicitly_empty_list_stays_empty() {
        let toml = r##"
            left = []
        "##;
        let config = parse(toml);
        assert_eq!(config.left, Vec::new());
        // The un-mentioned regions still default.
        assert_eq!(config.right, PanelConfig::default().right);
    }

    /// The name → variant mapping that module lists compose regions from —
    /// this is the pure core `main.rs`'s per-region `row(...)` calls rely
    /// on to turn a `config.toml` array into the actual bar layout.
    #[test]
    fn module_list_maps_names_to_module_name_variants() {
        assert_eq!(ModuleName::parse("mark"), Some(ModuleName::Mark));
        assert_eq!(
            ModuleName::parse("window-title"),
            Some(ModuleName::WindowTitle)
        );
        assert_eq!(ModuleName::parse("mpris"), Some(ModuleName::Mpris));
        assert_eq!(ModuleName::parse("clock"), Some(ModuleName::Clock));
        assert_eq!(
            ModuleName::parse("niri-columns"),
            Some(ModuleName::NiriColumns)
        );
        assert_eq!(ModuleName::parse("volume"), Some(ModuleName::Volume));
        assert_eq!(ModuleName::parse("network"), Some(ModuleName::Network));
        assert_eq!(ModuleName::parse("bluetooth"), Some(ModuleName::Bluetooth));
        assert_eq!(ModuleName::parse("battery"), Some(ModuleName::Battery));
        assert_eq!(ModuleName::parse("claude"), Some(ModuleName::Claude));
        assert_eq!(
            ModuleName::parse("antigravity"),
            Some(ModuleName::Antigravity)
        );
        assert_eq!(ModuleName::parse("tray"), Some(ModuleName::Tray));
        assert_eq!(
            ModuleName::parse("notifications"),
            Some(ModuleName::Notifications)
        );
        // Every name in the style guide's own sketch now maps to a real
        // module, so the `None` arm's job is typos and names from a newer
        // `config.toml` than this build.
        assert_eq!(ModuleName::parse("weather"), None);
        assert_eq!(ModuleName::parse("not-a-real-module"), None);
    }

    #[test]
    fn mannaz_marks_parse() {
        for (value, mark) in [
            ("builtin:mannaz", MarkSource::BuiltinMannaz),
            ("builtin:mannaz-plain", MarkSource::BuiltinMannazPlain),
        ] {
            let config = parse(&format!("mark = \"{value}\""));
            assert_eq!(config.mark, mark, "{value}");
        }
    }

    /// An absent `mark` and an unrecognized one both draw the default.
    #[test]
    fn absent_or_unknown_mark_falls_back_to_woven_mannaz() {
        for toml in ["", "mark = \"builtin:bogus\""] {
            let config = parse(toml);
            assert_eq!(config.mark, MarkSource::BuiltinMannaz, "{toml:?}");
        }
        assert_eq!(PanelConfig::default().mark, MarkSource::BuiltinMannaz);
        assert_eq!(MarkSource::default(), MarkSource::BuiltinMannaz);
    }

    /// The wire forms that predate the Mannaz marks.
    #[test]
    fn mark_source_parses_all_four_forms() {
        assert_eq!(
            MarkSource::parse("builtin:horns"),
            Some(MarkSource::BuiltinHorns)
        );
        assert_eq!(
            MarkSource::parse("builtin:notch"),
            Some(MarkSource::BuiltinNotch)
        );
        assert_eq!(MarkSource::parse("none"), Some(MarkSource::None));
        assert_eq!(
            MarkSource::parse("file:/etc/saola/mark.svg"),
            Some(MarkSource::File(PathBuf::from("/etc/saola/mark.svg")))
        );
        assert_eq!(MarkSource::parse("bogus"), None);
    }

    /// `claude-icon`'s two wire forms, plus the resilience paths: absent →
    /// the Anthropic default, and an unrecognized value → warned and
    /// defaulted, same per-knob rule as every other closed-set key.
    #[test]
    fn claude_icon_parses_both_forms_and_defaults_on_nonsense() {
        assert_eq!(ClaudeIcon::parse("anthropic"), Some(ClaudeIcon::Anthropic));
        assert_eq!(
            ClaudeIcon::parse("claude-code"),
            Some(ClaudeIcon::ClaudeCode)
        );
        assert_eq!(ClaudeIcon::parse("sparkle"), None);

        let absent = parse("");
        assert_eq!(absent.claude_icon, ClaudeIcon::Anthropic);

        let typo = parse(r#"claude-icon = "clod""#);
        assert_eq!(typo.claude_icon, ClaudeIcon::Anthropic);
    }

    /// The three looks, and the default for a config that says nothing.
    #[test]
    fn ai_style_takes_tint_badge_and_tile() {
        for (toml, expected) in [
            ("", AiStyle::Tint),
            ("ai-style = \"tint\"", AiStyle::Tint),
            ("ai-style = \"badge\"", AiStyle::Badge),
            ("ai-style = \"tile\"", AiStyle::Tile),
        ] {
            assert_eq!(parse(toml).ai_style, expected, "{toml:?}");
        }
    }

    /// The three shapes, and the default for a config that says nothing.
    #[test]
    fn strip_style_takes_knotwork_twist_and_beard() {
        for (toml, expected) in [
            ("", StripStyle::Knotwork),
            ("strip-style = \"knotwork\"", StripStyle::Knotwork),
            ("strip-style = \"twist\"", StripStyle::Twist),
            ("strip-style = \"beard\"", StripStyle::Beard),
        ] {
            assert_eq!(parse(toml).strip_style, expected, "{toml:?}");
        }
    }

    /// The agents share one island, so only the first agent name in the three
    /// lists keeps a place. Every other module stays where it was.
    #[test]
    fn the_first_agent_name_holds_the_place_of_the_ai_island() {
        use ModuleName::{Antigravity, Battery, Claude, Clock, Mark, Tray};
        let regions = |left: &[ModuleName], center: &[ModuleName], right: &[ModuleName]| {
            PanelConfig {
                left: left.to_vec(),
                center: center.to_vec(),
                right: right.to_vec(),
                ..PanelConfig::default()
            }
            .regions()
        };

        assert_eq!(
            regions(&[Mark], &[Clock], &[Battery, Antigravity, Claude, Tray]),
            [vec![Mark], vec![Clock], vec![Battery, Antigravity, Tray]]
        );
        assert_eq!(
            regions(&[Mark, Claude], &[Clock], &[Antigravity, Battery]),
            [vec![Mark, Claude], vec![Clock], vec![Battery]]
        );
        assert_eq!(
            regions(&[Mark], &[Clock], &[Battery]),
            [vec![Mark], vec![Clock], vec![Battery]]
        );
    }

    #[test]
    fn a_module_is_listed_wherever_its_name_stands() {
        let config = parse("left = [\"claude\"]\ncenter = []\nright = [\"tray\"]");
        assert!(config.lists(ModuleName::Claude));
        assert!(config.lists(ModuleName::Tray));
        assert!(!config.lists(ModuleName::Antigravity));
    }

    /// `launcher`'s three shapes: absent → `DEFAULT_LAUNCHER`, `"none"` →
    /// disabled, anything else → passed through verbatim as the command
    /// line. Unlike `mark_source_parses_all_four_forms`, there is no
    /// "unrecognized value" case to test — a launcher is a free-form command
    /// line, not a closed set of named values.
    #[test]
    fn launcher_directive_parses_all_three_forms() {
        let absent = parse("");
        assert_eq!(absent.launcher, Some(DEFAULT_LAUNCHER.to_string()));

        let disabled = parse(r#"launcher = "none""#);
        assert_eq!(disabled.launcher, None);

        let custom = parse(r#"launcher = "wofi --show drun""#);
        assert_eq!(custom.launcher, Some("wofi --show drun".to_string()));
    }

    /// `[window-title]`'s two knobs, each independently optional — and an
    /// absent block is exactly the same as an empty one, per the style
    /// guide's defaults (50 characters, truncate).
    #[test]
    fn window_title_block_parses_both_knobs_independently() {
        let absent = parse("");
        assert_eq!(absent.window_title, WindowTitleConfig::default());
        assert_eq!(absent.window_title.max_chars, DEFAULT_TITLE_MAX_CHARS);
        assert_eq!(absent.window_title.overflow, TitleOverflow::Truncate);

        let empty = parse("[window-title]");
        assert_eq!(empty.window_title, WindowTitleConfig::default());

        let only_chars = parse("[window-title]\nmax-chars = 12");
        assert_eq!(only_chars.window_title.max_chars, 12);
        assert_eq!(only_chars.window_title.overflow, TitleOverflow::Truncate);

        let only_overflow = parse("[window-title]\noverflow = \"marquee\"");
        assert_eq!(
            only_overflow.window_title.max_chars,
            DEFAULT_TITLE_MAX_CHARS
        );
        assert_eq!(only_overflow.window_title.overflow, TitleOverflow::Marquee);
    }

    /// Both overflow modes are recognized now (the marquee's *animation* is a
    /// later step, but its config value is not), and anything else warns and
    /// defaults.
    #[test]
    fn title_overflow_parses_both_modes_and_defaults_on_nonsense() {
        assert_eq!(
            TitleOverflow::parse("truncate"),
            Some(TitleOverflow::Truncate)
        );
        assert_eq!(
            TitleOverflow::parse("marquee"),
            Some(TitleOverflow::Marquee)
        );
        assert_eq!(TitleOverflow::parse("scroll"), None);

        let typo = parse("[window-title]\noverflow = \"scroll\"");
        assert_eq!(typo.window_title.overflow, TitleOverflow::Truncate);
    }

    /// A `max-chars` that isn't a positive integer resets *that* knob only —
    /// the sibling `overflow` in the same block still loads.
    #[test]
    fn a_nonsense_max_chars_falls_back_without_taking_the_block_down() {
        for bad in ["0", "-5", "\"fifty\"", "12.5"] {
            let toml = format!("[window-title]\nmax-chars = {bad}\noverflow = \"marquee\"");
            let config = parse(&toml);
            assert_eq!(
                config.window_title.max_chars, DEFAULT_TITLE_MAX_CHARS,
                "max-chars {bad} should have defaulted"
            );
            assert_eq!(
                config.window_title.overflow,
                TitleOverflow::Marquee,
                "the sibling knob should survive max-chars {bad}"
            );
        }
    }

    /// `~/` expands against a given `$HOME`; an absolute path passes
    /// through unchanged. Exercises `expand_tilde_with_home` directly
    /// (rather than mutating the process's real `$HOME` through
    /// `MarkSource::parse`) so this test can't race any other test in the
    /// binary over shared process environment state.
    #[test]
    fn tilde_expands_against_a_given_home() {
        assert_eq!(
            expand_tilde_with_home("~/.icons/arch.svg", Some("/home/test-user".into())),
            PathBuf::from("/home/test-user/.icons/arch.svg")
        );
        assert_eq!(
            expand_tilde_with_home("~", Some("/home/test-user".into())),
            PathBuf::from("/home/test-user")
        );
        assert_eq!(
            expand_tilde_with_home("/etc/saola/mark.svg", Some("/home/test-user".into())),
            PathBuf::from("/etc/saola/mark.svg")
        );
    }

    /// `height` and the paddings resolve to the theme's tokens when the knob
    /// is absent — the "absent knob → today's behavior" rule, proven against
    /// the real `midgard::Theme` rather than a hand-copied
    /// number (which could drift from the token silently).
    #[test]
    fn absent_height_and_paddings_resolve_to_theme_defaults() {
        let theme = Theme::default();
        let config = PanelConfig::default();
        assert_eq!(config.height(&theme), theme.sizes.panel_bar);
        assert_eq!(
            config.padding(&theme),
            Padding {
                top: theme.sizes.panel_margin_ledger_top,
                right: theme.sizes.panel_margin_ledger,
                bottom: theme.sizes.panel_margin_ledger_top,
                left: theme.sizes.panel_margin_ledger,
            }
        );
    }

    /// An explicit knob wins over the theme default.
    #[test]
    fn explicit_height_overrides_the_theme() {
        let theme = Theme::default();
        let config = PanelConfig {
            height: Some(64.0),
            ..PanelConfig::default()
        };
        assert_eq!(config.height(&theme), 64.0);
    }

    /// Each padding setting lands on its own side, as an integer or a
    /// decimal, and the sides left out stay with the theme.
    #[test]
    fn each_padding_setting_works_alone() {
        let theme = Theme::default();
        let defaults = PanelConfig::default().padding(&theme);

        let top = parse("padding-top = 3").padding(&theme);
        assert_eq!(
            top,
            Padding {
                top: 3.0,
                ..defaults
            }
        );
        let right = parse("padding-right = 4.5").padding(&theme);
        assert_eq!(
            right,
            Padding {
                right: 4.5,
                ..defaults
            }
        );
        let bottom = parse("padding-bottom = 0").padding(&theme);
        assert_eq!(
            bottom,
            Padding {
                bottom: 0.0,
                ..defaults
            }
        );
        let left = parse("padding-left = 7").padding(&theme);
        assert_eq!(
            left,
            Padding {
                left: 7.0,
                ..defaults
            }
        );
    }

    /// A negative, non-finite or non-number padding costs only that side,
    /// and is reported by name.
    #[test]
    fn a_bad_padding_resets_only_that_setting() {
        for key in [
            "padding-top",
            "padding-right",
            "padding-bottom",
            "padding-left",
        ] {
            for bad in ["-1", "-0.5", "nan", "inf", "\"wide\"", "true"] {
                let other = if key == "padding-top" {
                    "padding-left"
                } else {
                    "padding-top"
                };
                let found = settings(&format!("{key} = {bad}\n{other} = 5"));
                let expected = parse(&format!("{other} = 5"));
                assert_eq!(found.config, expected, "{key} = {bad}");
                assert_eq!(found.warnings.len(), 1, "{:?}", found.warnings);
                assert!(found.warnings[0].contains(key), "{:?}", found.warnings);
            }
        }
    }

    /// `margin` changes nothing any more, and one hint says what to write.
    #[test]
    fn a_leftover_margin_is_ignored_and_reported_with_its_replacement() {
        for contents in ["margin = 26", "margin = \"wide\""] {
            let found = settings(contents);
            assert_eq!(found.config, PanelConfig::default(), "{contents}");
            assert_eq!(found.warnings.len(), 1, "{:?}", found.warnings);
            for name in ["margin", "padding-left", "padding-right"] {
                assert!(found.warnings[0].contains(name), "{:?}", found.warnings);
            }
        }
    }

    /// `height` takes a TOML integer or float, and anything else warns and
    /// defaults to the theme token.
    #[test]
    fn height_accepts_integers_and_floats_only() {
        assert_eq!(parse("height = 40.5").height, Some(40.5));
        assert_eq!(parse("height = 40").height, Some(40.0));
        assert_eq!(parse("height = true").height, None);
    }

    /// A leftover `[colors]` table changes nothing: the document parses to
    /// the same config as one without it.
    #[test]
    fn a_leftover_colors_table_changes_nothing() {
        let config = parse("[colors]\nink = \"#123456\"\n");
        assert_eq!(config, PanelConfig::default());
    }

    /// ...but a warning names the replacement. Any `colors` key counts,
    /// whatever it holds.
    #[test]
    fn a_leftover_colors_table_is_reported_with_its_replacement() {
        for contents in [
            "edge = \"top\"\n[colors]\naccent = \"#123456\"\n",
            "[colors]\n",
            "colors = \"terracotta\"\n",
        ] {
            let warnings = settings(contents).warnings;
            assert_eq!(warnings.len(), 1, "{contents:?}: {warnings:?}");
            assert!(warnings[0].contains("colors"), "{warnings:?}");
            assert!(warnings[0].contains("extends"), "{warnings:?}");
        }
    }

    /// Nothing to say about a table without it.
    #[test]
    fn a_table_without_colors_is_not_reported() {
        for contents in ["", "style = \"islands\"\n"] {
            assert_eq!(settings(contents).warnings, Vec::<String>::new());
        }
    }

    /// Each of the four flags lands in the matching override field, and the
    /// fields not named by any flag stay `None`.
    #[test]
    fn cli_flags_parse_to_the_matching_overrides() {
        assert_eq!(
            CliOverrides::parse(["--islands"]),
            CliOverrides {
                style: Some(PanelStyle::Islands),
                ..CliOverrides::default()
            }
        );
        assert_eq!(
            CliOverrides::parse(["--ledger", "--bottom"]),
            CliOverrides {
                style: Some(PanelStyle::Ledger),
                edge: Some(Edge::Bottom),
                ..CliOverrides::default()
            }
        );
        assert_eq!(
            CliOverrides::parse(["--top"]),
            CliOverrides {
                edge: Some(Edge::Top),
                ..CliOverrides::default()
            }
        );
        assert_eq!(
            CliOverrides::parse(std::iter::empty::<&str>()),
            CliOverrides::default()
        );
    }

    /// Both spellings of the help flag set `help`, alongside (not instead
    /// of) whatever other flags were given — `main` decides that help
    /// short-circuits everything else, not the parser.
    #[test]
    fn cli_help_flag_parses_in_both_spellings() {
        assert!(CliOverrides::parse(["--help"]).help);
        assert!(CliOverrides::parse(["-h"]).help);
        assert!(!CliOverrides::parse(["--islands"]).help);
        let mixed = CliOverrides::parse(["--islands", "--help"]);
        assert!(mixed.help);
        assert_eq!(mixed.style, Some(PanelStyle::Islands));
    }

    /// Every flag `parse` recognizes appears in the `--help` text — the
    /// guard that keeps [`HELP`] honest when a flag is added or renamed.
    #[test]
    fn help_text_names_every_recognized_flag() {
        for flag in [
            "--ledger",
            "--islands",
            "--top",
            "--bottom",
            "--config-dir",
            "--help",
            "-h",
        ] {
            assert!(HELP.contains(flag), "HELP is missing {flag}");
        }
        assert!(
            HELP.contains("~/.config/midgard/config.toml"),
            "HELP must name the config file the flags override"
        );
    }

    /// The usage line is what a user types, so it names the program.
    #[test]
    fn help_text_names_the_program() {
        assert!(HELP.starts_with("hlidskjalf — "), "{HELP}");
        assert!(HELP.contains("Usage: hlidskjalf [FLAGS]"), "{HELP}");
    }

    /// Contradictory flags don't error — the last one wins, like shadowing
    /// a shell variable.
    #[test]
    fn cli_last_flag_wins_on_conflict() {
        let overrides = CliOverrides::parse(["--ledger", "--islands", "--bottom", "--top"]);
        assert_eq!(overrides.style, Some(PanelStyle::Islands));
        assert_eq!(overrides.edge, Some(Edge::Top));
    }

    /// A typo'd argument is warned about and skipped; the recognizable
    /// flags around it still apply — the command-line mirror of the
    /// config file's unknown-module rule.
    #[test]
    fn cli_unknown_arguments_are_ignored() {
        let overrides = CliOverrides::parse(["--islands", "--sideways", "extra"]);
        assert_eq!(
            overrides,
            CliOverrides {
                style: Some(PanelStyle::Islands),
                ..CliOverrides::default()
            }
        );
    }

    /// `--config-dir`'s two spellings both land, alongside the other flags;
    /// the value-less forms warn and are ignored rather than eating a flag
    /// or crashing — the same resilience as every other argument.
    #[test]
    fn cli_config_dir_parses_both_forms_and_ignores_a_missing_value() {
        assert_eq!(
            CliOverrides::parse(["--config-dir", "/tmp/panel-test"]).config_dir,
            Some(PathBuf::from("/tmp/panel-test"))
        );
        assert_eq!(
            CliOverrides::parse(["--config-dir=/tmp/panel-test"]).config_dir,
            Some(PathBuf::from("/tmp/panel-test"))
        );
        // The value is consumed by the flag, not mistaken for a stray
        // argument — the sibling flags around it still apply.
        let mixed = CliOverrides::parse(["--islands", "--config-dir", "/tmp/x", "--bottom"]);
        assert_eq!(mixed.style, Some(PanelStyle::Islands));
        assert_eq!(mixed.edge, Some(Edge::Bottom));
        assert_eq!(mixed.config_dir, Some(PathBuf::from("/tmp/x")));

        // Trailing `--config-dir` with nothing after it, and the empty
        // `=` form: warned, ignored, nothing else disturbed.
        assert_eq!(CliOverrides::parse(["--config-dir"]).config_dir, None);
        let empty = CliOverrides::parse(["--config-dir=", "--top"]);
        assert_eq!(empty.config_dir, None);
        assert_eq!(empty.edge, Some(Edge::Top));

        // A flag where the value should be is a forgotten value, not a
        // directory named "--islands" — and the flag must not be swallowed
        // with it.
        let flag_eaten = CliOverrides::parse(["--config-dir", "--islands"]);
        assert_eq!(flag_eaten.config_dir, None);
        assert_eq!(
            flag_eaten.style,
            Some(PanelStyle::Islands),
            "the flag following a value-less --config-dir must still apply"
        );

        // An empty string as the two-token value is as unusable as
        // `--config-dir=`.
        assert_eq!(
            CliOverrides::parse(["--config-dir", ""]).config_dir,
            None,
            "an empty value must not resolve to a cwd-relative config.toml"
        );
    }

    /// Where an old settings file is looked for, rung by rung: the flag beats
    /// `$SAOLA_CONFIG_DIR` beats `$XDG_CONFIG_HOME/saola` beats
    /// `~/.config/saola` beats nothing. Exercises `old_config_dir`
    /// directly (env values as arguments) for the same no-races reason as
    /// `tilde_expands_against_a_given_home`.
    #[test]
    fn config_dir_resolves_most_specific_first() {
        let cli = Some(Path::new("/cli/dir"));
        let saola = || Some(std::ffi::OsString::from("/saola/dir"));
        let xdg = || Some(std::ffi::OsString::from("/xdg"));
        let home = || Some(std::ffi::OsString::from("/home/test-user"));

        assert_eq!(
            old_config_dir(cli, saola(), xdg(), home()),
            Some(PathBuf::from("/cli/dir")),
            "the flag beats everything"
        );
        assert_eq!(
            old_config_dir(None, saola(), xdg(), home()),
            Some(PathBuf::from("/saola/dir")),
            "$SAOLA_CONFIG_DIR beats the XDG chain"
        );
        assert_eq!(
            old_config_dir(None, None, xdg(), home()),
            Some(PathBuf::from("/xdg/saola")),
            "$XDG_CONFIG_HOME gets the saola/ namespace joined on"
        );
        assert_eq!(
            old_config_dir(None, None, None, home()),
            Some(PathBuf::from("/home/test-user/.config/saola")),
            "the spec's ~/.config fallback"
        );
        assert_eq!(old_config_dir(None, None, None, None), None);
    }

    /// An env var set to the empty string is unset, per the XDG spec's own
    /// rule — it falls through to the next rung, it doesn't name "". That
    /// includes `$HOME` itself: an empty `HOME` resolves to *no* config
    /// path, never to the cwd-relative `.config/saola`.
    #[test]
    fn empty_env_vars_fall_through_the_chain() {
        let empty = || Some(std::ffi::OsString::new());
        let home = Some(std::ffi::OsString::from("/home/test-user"));

        assert_eq!(
            old_config_dir(None, empty(), empty(), home),
            Some(PathBuf::from("/home/test-user/.config/saola"))
        );
        assert_eq!(old_config_dir(None, empty(), empty(), empty()), None);
    }

    /// `apply` overwrites exactly the fields a flag set — a config whose
    /// file said Islands keeps Islands when only `--bottom` is given, and a
    /// flag beats the file's value when both name the same knob.
    #[test]
    fn cli_apply_only_touches_set_fields() {
        let toml = "style = \"islands\"\nedge = \"top\"";
        let mut config = parse(toml);

        CliOverrides::parse(["--bottom"]).apply(&mut config);
        assert_eq!(config.style, PanelStyle::Islands, "file value kept");
        assert_eq!(config.edge, Edge::Bottom, "flag beat the file");

        CliOverrides::parse(["--ledger"]).apply(&mut config);
        assert_eq!(config.style, PanelStyle::Ledger);
        assert_eq!(config.edge, Edge::Bottom, "earlier override undisturbed");
    }

    /// The settings page `ivaldi` draws, which the package installs.
    const PAGE: &str = include_str!("../contrib/pages/panel.toml");

    /// The page's controls in file order, each as its TOML table.
    fn page_controls() -> Vec<Table> {
        let page: Table = toml::from_str(PAGE).expect("well-formed TOML");
        page["section"]
            .as_array()
            .expect("sections")
            .iter()
            .flat_map(|section| section["control"].as_array().expect("controls"))
            .map(|control| control.as_table().expect("a control").clone())
            .collect()
    }

    fn page_control(key: &str) -> Table {
        page_controls()
            .into_iter()
            .find(|control| control["key"].as_str() == Some(key))
            .unwrap_or_else(|| panic!("no control for {key}"))
    }

    fn choice_values(key: &str) -> Vec<String> {
        page_control(key)["choices"]
            .as_array()
            .expect("choices")
            .iter()
            .map(|choice| choice["value"].as_str().expect("a value").to_owned())
            .collect()
    }

    /// The `[panel]` settings after `ivaldi` saved `value` under `key`, which
    /// may name a key of a nested table (`window-title.max-chars`).
    fn saved(key: &str, value: Value) -> PanelSettings {
        let mut table = Table::new();
        match key.split_once('.') {
            Some((outer, inner)) => {
                let nested = Table::from_iter([(inner.to_owned(), value)]);
                table.insert(outer.to_owned(), Value::Table(nested));
            }
            None => {
                table.insert(key.to_owned(), value);
            }
        }
        PanelSettings::from_table(&table)
    }

    #[test]
    fn the_page_has_a_control_of_the_right_type_for_every_setting() {
        let page: Table = toml::from_str(PAGE).expect("well-formed TOML");
        assert_eq!(page["table"].as_str(), Some(TABLE));
        let controls = page_controls();
        let found: Vec<(&str, &str)> = controls
            .iter()
            .map(|c| (c["key"].as_str().unwrap(), c["type"].as_str().unwrap()))
            .collect();
        assert_eq!(
            found,
            [
                ("style", "choice"),
                ("edge", "choice"),
                ("height", "decimal"),
                ("padding-top", "decimal"),
                ("padding-right", "decimal"),
                ("padding-bottom", "decimal"),
                ("padding-left", "decimal"),
                ("left", "list"),
                ("center", "list"),
                ("right", "list"),
                ("mark", "choice"),
                ("launcher", "text"),
                ("window-title.max-chars", "integer"),
                ("window-title.overflow", "choice"),
                ("claude-icon", "choice"),
                ("ai-style", "choice"),
                ("strip-style", "choice"),
            ]
        );
    }

    /// Saving a control's `default` changes nothing, so the page shows what
    /// the panel does while the key is unset.
    #[test]
    fn the_page_defaults_are_the_built_in_defaults() {
        for control in page_controls() {
            let key = control["key"].as_str().unwrap();
            // The sizes follow the theme while unset, so they have no
            // default to show.
            if key == "height" || key.starts_with("padding-") {
                assert!(!control.contains_key("default"), "{key}");
                assert!(control.contains_key("unset-label"), "{key}");
                continue;
            }
            let settings = saved(key, control["default"].clone());
            assert_eq!(settings, PanelSettings::default(), "{key}");
        }
    }

    /// Each value the page offers is one the parser knows, and no two of a
    /// control mean the same thing.
    #[test]
    fn the_page_choices_are_accepted_and_distinct() {
        for control in page_controls() {
            let key = control["key"].as_str().unwrap();
            let kind = control["type"].as_str().unwrap();
            if kind != "choice" && kind != "list" {
                continue;
            }
            let mut seen: Vec<PanelConfig> = Vec::new();
            for value in choice_values(key) {
                let value = Value::String(value);
                let value = match kind {
                    "list" => Value::Array(vec![value]),
                    _ => value,
                };
                let settings = saved(key, value.clone());
                assert!(settings.warnings.is_empty(), "{key} = {value}");
                assert!(!seen.contains(&settings.config), "{key} = {value}");
                seen.push(settings.config);
            }
        }
    }

    #[test]
    fn the_page_offers_every_value() {
        let expected: [(&str, &[&str]); 7] = [
            ("style", &["ledger", "islands"]),
            ("edge", &["top", "bottom"]),
            (
                "mark",
                &[
                    "builtin:mannaz",
                    "builtin:mannaz-plain",
                    "builtin:horns",
                    "builtin:notch",
                    "none",
                ],
            ),
            ("window-title.overflow", &["truncate", "marquee"]),
            ("claude-icon", &["anthropic", "claude-code"]),
            ("ai-style", &["tint", "badge", "tile"]),
            ("strip-style", &["knotwork", "twist", "beard"]),
        ];
        for (key, values) in expected {
            assert_eq!(choice_values(key), values, "{key}");
        }
        // Every module is in one of the default lists, so together they name
        // all that a list can hold.
        let defaults = PanelConfig::default();
        let modules = [defaults.left, defaults.center, defaults.right].concat();
        for list in ["left", "center", "right"] {
            let names = choice_values(list);
            assert_eq!(names.len(), modules.len(), "{list}");
            for module in &modules {
                assert!(
                    names.iter().any(|n| ModuleName::parse(n) == Some(*module)),
                    "{list} does not offer {module:?}"
                );
            }
        }
        // `file:` paths are typed by hand.
        assert_eq!(page_control("mark")["custom"].as_bool(), Some(true));
    }

    /// The page's lowest numbers are the parser's: `min` is taken and anything
    /// below it is refused. The parser has no upper limit, so neither does the
    /// page.
    #[test]
    fn the_page_ranges_are_the_parsers() {
        for control in page_controls() {
            let key = control["key"].as_str().unwrap();
            let kind = control["type"].as_str().unwrap();
            if kind != "decimal" && kind != "integer" {
                continue;
            }
            assert!(!control.contains_key("max"), "{key}");
            let min = control["min"].as_integer().expect("an integer min");
            let lowest = saved(key, Value::Integer(min));
            assert!(lowest.warnings.is_empty(), "{key} = {min}");
            let below = match kind {
                "integer" => Value::Integer(min - 1),
                _ => Value::Float(min as f64 - 0.5),
            };
            assert!(!saved(key, below).warnings.is_empty(), "{key} below {min}");
        }
    }
}
