# hlidskjalf — agent instructions

Hlidskjalf is the panel of Midgard, a Linux desktop environment built in Rust: the program
and the package are `hlidskjalf`, and `midgard-panel` is a symlink alias. D-Bus names and
the `[panel]` settings table use the function, never the program name. It is the first real
consumer of the design-system crate [libmidgard](https://github.com/JorDunn/libmidgard), imported as
`midgard`. Target compositor: **niri** (wlr-layer-shell). Stack: stable iced 0.14 +
iced_layershell 0.19.x + zbus 5.

The design source of truth is the
[Midgard style guide](https://github.com/JorDunn/libmidgard/blob/libmidgard-v2.1.0/design/MIDGARD-STYLE-GUIDE.md)
— geometry, components, surfaces, motion, and the panel config sketch all come from it.
The link is pinned to the same tag as the dependency: **update it with every pin bump.**
One rule of this repo overrides the guide: Wi-Fi is iwd, not the NetworkManager the guide
names.

## Commands

```bash
cargo build
cargo test
cargo clippy --all-targets -- -D warnings   # CI gate — keep it green
cargo fmt --check                            # CI gate
cargo run                                    # bar anchored top (needs a Wayland session)
cargo run -- --bottom                        # bar anchored bottom
```

## Architecture

Single binary crate. `src/main.rs` owns the `Panel` state, the single flat `Message`
enum, update/view, and the layer-shell setup (anchor top|left|right, height
`sizes.panel_bar`, exclusive zone; `--bottom` flips the anchor). Each bar module lives in
`src/modules/<name>.rs` and exposes: a state struct, `view(&Theme) -> Element`, and
`subscription() -> Subscription<Message>`. Layout is ledger-style: one padded row,
left / center (clock) / right (status pills) — keep this outer layout swappable so the
Islands style (floating pill clusters) can be added later as a mode.

D-Bus modules (battery = UPower, Wi-Fi = iwd, media = MPRIS, tray = SNI, Claude Code =
`io.nodetwo.Midgard.ClaudeCode1` signals, Antigravity =
`io.nodetwo.Midgard.Antigravity1` signals, notifications =
`io.nodetwo.Midgard.Notifications1` properties) use async zbus proxies/streams feeding
iced subscriptions via stream channels — never blocking calls on the UI thread.
Non-D-Bus signal sources have their own bridges: libpulse (volume) runs on a dedicated
thread pushing snapshots through an unbounded channel
("thread bridge", handoff 10); niri IPC reads JSON lines from `$NIRI_SOCKET` through the
shared bridge in `modules/niri.rs`, which feeds both the columns minimap and the
window-title module with independent dedupes. **Every module maps to a signal, never a
poll** — nothing in the panel ticks faster than the clock. Two sanctioned exceptions,
both gated subscriptions rather than standing timers: the session-status semaphore's
dots breathe while a `working`/`subagent` dot is on screen (decided 2026-07-31 for the
Claude Code module and inherited unchanged by the Antigravity module on 2026-08-14 — one
exception, now fed by two modules' subscriptions, not two exceptions), and the
window-title module's opt-in marquee (style guide §6, 2026-08-01) ticks only while
marquee mode is configured *and* an overflowing title is actually showing — a stock
config never runs it. A module whose service is absent (no battery, no iwd, no pulse, no
`$NIRI_SOCKET`) renders nothing and must not take the panel down.
Jordan runs **iwd, not NetworkManager** — never write NetworkManager code.

Phase 2 (the history is stages 7–22 in PLAN.md) grew this into the full-spec panel: per-module
message enums nested in the panel enum, SVG icon infra (Lucide, stroke 2.75), mark +
MPRIS + volume + niri-columns + Claude Code + tray (full dbusmenu) modules,
multi-window daemon architecture (`SurfaceRole` registry), TOML config
(the `[panel]` table of `~/.config/midgard/config.toml`, read and followed through
`midgard-config`; see `src/config.rs`), Islands layout (three solid-ink islands; the
notifications bell rides in the right island as its own standalone group, not a fourth
island), and popover infrastructure (one open at a time) with quick settings.

## Design language (binding — the theme crate is the authority)

- The bar is a **shell surface** (`Chrome::Shell`). It may follow the light or dark mode
  through `Chrome::Shell`.
- **Zero hardcoded colors or sizes.** Every value comes from the `midgard` theme
  (`theme.sizes`: bar height `panel_bar` 48, pill height `panel_pill` 40, ledger margin
  20, bar icons 16; bar font 13 in `theme.typography`) and every widget style from
  `midgard::style` helpers. If a needed style doesn't exist, add it to libmidgard (its
  CLAUDE.md governs that repo) — don't restyle locally.
- **Three colors, never a fourth**, named by theme role: the ground (`surface.base`), the
  rest role (`control.rest`, with the `text` roles on the ground) and the live role
  (`interaction.active`). The one rule: `control.rest` fill = at rest,
  `interaction.active` fill = on/selected/live. A module's "active" state (charging,
  connected-and-transferring…) is `interaction.active` per this rule — never a new color,
  no green/red status colors. The one scoped exception (decided 2026-07-31, worded to
  cover a second agent on 2026-08-14): the five session-status semaphore colors from
  libmidgard (style guide §3, "The session semaphore"), used *only* by the Claude Code and
  Antigravity modules' per-session status dots — never by any control or fill. Widening
  the exception to a second agent did not reopen it: it is still exactly one readout type,
  five hues, now fed by two modules instead of one. The rule stands everywhere else.
- On the bar, that rule applies at the *element* scale, not the pill scale (concept 4b):
  status modules are bare `text.primary` icon + text directly on the
  ground; `interaction.active` marks live states as a small accent (glyph, dot,
  `interaction.accent_text` text), never a whole-pill flood; **in ledger style** the clock
  is the bar's only pill, full stop (amended 2026-08-01: media is a status-cluster glyph —
  details live in the quick-settings media row — and the left region carries the
  focused-window-title text; see the guide's §7 subsections). At most one solid active
  element per surface.
- **Islands style (listing 2a) differs in surface treatment, not in the rule**: the island
  pill is itself the surface (solid `surface.base`, same treatment and screen-edge margins
  as the ledger bar — decided 2026-08-01; the translucent scrim is retired for the resting
  panel), so nothing nests a second surface inside it — the clock is plain `text.primary`
  text on the island, never a pill. In the centre island the column strip's focused dash
  is the one solid `text.primary` element; that dash is a documented exception to
  "`interaction.active` = selected" (`interaction.active` never appears on the strip).
  Layout stays out of module code, but a module's surface treatment may legitimately
  differ per style (decided 2026-07-31) — `modules::clock` is the only one that does.
- Text/dividers on the bar use the `theme.ground(Chrome::Shell)` roles; quiet states
  (disconnected, idle) use `text.secondary`/`text.disabled`, not custom grays.
- **Shape follows the theme**: square in Index, rounded in Classic. Focus is the 2 px
  `interaction.focus` ring.

## Conventions

- The `libmidgard` dependency (imported as `midgard`, with the `live` feature) and the
  `midgard-config` dependency (with the `watch` feature) are pinned to **one** release tag
  (currently `tag = "libmidgard-v2.1.0"`, with a matching `version`). With two tags, cargo
  builds `midgard-theme` twice; `cargo tree -d` shows it.
  Bumping it is a deliberate, reviewed change — never switch to `branch = "main"`. Every
  bump also updates the style guide link in `CLAUDE.md`, `README.md` and `AGENTS.md`.
- Work is planned as GitHub issues (see [`docs/DISPATCH.md`](docs/DISPATCH.md)), not in
  `PLAN.md`. `PLAN.md` stays as the history of the earlier stages; don't add to it.
- Copy the established module pattern for new modules (read an existing one first).
  From stage 7 on, each module owns its `pub enum Message`, nested as a variant of the
  panel's outer enum (`Message::Battery(battery::Message)`).
- Jordan is newer to Rust: comment the non-obvious (async ownership, proxy macros,
  stream bridging) as teaching notes; prefer explicit code over clever abstraction.
- Out of scope (don't build speculatively): **notification popups and the centre**
  (saola-notifications owns them; the bar indicator is `modules::notifications`) and
  **network management UI** (iwd status display only; the QS Wi-Fi toggle is opt-in
  per stage 17).

## Releases

- **Commit messages must follow Conventional Commits** (`feat:`, `fix:`, `feat!:` for
  breaking) — release-plz derives the semver bump and changelog from them. Pre-1.0, a
  breaking change bumps the minor version, and so does a plain `feat:`
  (`features_always_increment_minor` in `release-plz.toml`).
- This crate is not on crates.io, so the release-pr CI job feeds release-plz a checkout
  of the latest `v*` tag as its released baseline
  (`--registry-manifest-path`); without it, version detection asks crates.io and
  concludes "already up-to-date" forever. Tags are plain `v{version}`, set via
  `git_tag_name`. Releases up to 0.3.0 were tagged `saola-panel-v{version}`; until
  v0.4.0 is out, the workflow aliases the last of those as a local `v0.3.0` tag.
- The `libmidgard` and `midgard-config` git dependencies carry both `tag` and `version`,
  and all of them must move together (cargo errors if they disagree).
- Never bump the version in Cargo.toml or edit CHANGELOG.md by hand — the release-plz
  release PR does both. Config: `release-plz.toml`; workflow:
  `.github/workflows/release-plz.yml` (needs the `RELEASE_PLZ_TOKEN` repo secret for CI
  to run on release PRs).
- Changelog-invisible commits use `chore:`/`ci:`/`docs:`/`test:` types.
- **Arch PKGBUILD**: `.github/workflows/pkgbuild-release.yml` attaches a finished
  PKGBUILD (version + real sha256 filled into the `contrib/aur/PKGBUILD` template) to
  every published GitHub release as an asset. Deliberately **not pushed to the AUR**
  for now — if that changes, add KSXGitHub/github-actions-deploy-aur back to the
  workflow. Because release events created with the default workflow token don't
  trigger workflows, automatic firing depends on `RELEASE_PLZ_TOKEN` being set;
  `workflow_dispatch` with the tag name is the manual fallback. The PKGBUILD only
  builds from a tag with **no active `[patch]`** on libmidgard — a path override
  can't resolve on a user's machine.
