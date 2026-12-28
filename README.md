# hlidskjalf

Hlidskjalf is the panel of **Midgard**, a Linux desktop environment written in Rust,
targeting the **niri** Wayland compositor via wlr-layer-shell. It is themed entirely from
[libmidgard](https://github.com/MidgardDesktop/libmidgard) — the one place the Midgard look is
defined; this panel hardcodes no color or size of its own. Its command and package name
is `hlidskjalf`; `midgard-panel` is an alias for the command. Releases up to 0.3.0 were
called `saola-panel`; see [Coming from saola-panel](#coming-from-saola-panel).

Two layout styles, one renderer: **ledger** (one floating bar, left / center / right) and
**islands** (separate solid clusters floating over the wallpaper). Both read the same
module lists and compose the same per-module views — see
[Configuring it](#configuring-it). Colors and shapes come from the selected
[theme](#themes).

<!-- screenshot: ledger style — one floating bar at the top edge, mark+media left,
     clock+niri-column-braid centered, AI island/tray/volume/network/battery
     right, wallpaper visible only outside the bar -->

<!-- screenshot: islands style — separate clusters over wallpaper, same module content as
     ledger, no connecting bar between them -->

## Running it

```bash
cargo build
cargo test
cargo run
```

`cargo install --path .` installs `hlidskjalf` only. The `midgard-panel` alias is a
symlink that the Arch package adds; for a cargo install, make it yourself with
`ln -s hlidskjalf ~/.cargo/bin/midgard-panel`.

The panel reads its settings from the `[panel]` table of `~/.config/midgard/config.toml`
(see [Configuring it](#configuring-it)). Everything about its layout — style, edge,
padding, height, module lists, mark — comes from there. Colors and shapes come from the
[theme](#themes). Changes apply **live**: the panel follows the file (inotify) and
re-applies it on save — no restart needed, also when the file or its folder did not
exist at start-up. A save that doesn't parse keeps the running settings (with a warning
on stderr) rather than resetting the bar mid-edit; deleting the file reverts to the
defaults.

For quick manual testing without editing the config file, five CLI flags override the
file for that one run only: `--ledger` / `--islands`, `--top` / `--bottom`, and
`--config-dir <dir>` (also spelled `--config-dir=<dir>`) — the last reads `config.toml`
from a different directory entirely, so you can iterate on a scratch config
(`cargo run -- --config-dir /tmp/panel-test`) while your real session's panel keeps
running against the default, with live-reload following the override. They exist purely
as a development convenience (see `main.rs`/`config::CliOverrides`) — `config.toml` is
the real interface.

### Installing on Arch

Every GitHub release carries a ready-to-use `PKGBUILD` as a release asset —
`.github/workflows/pkgbuild-release.yml` fills the version and the tarball's real
sha256 into the `contrib/aur/PKGBUILD` template when the release is published. To
install, download it into an empty directory and run `makepkg -si`. The package is
not on the AUR (yet); when that changes, the same template is what gets pushed
there — so change `contrib/aur/`, not a downloaded copy.

### Running under systemd

The usual way to start the panel is a `spawn-at-startup "hlidskjalf"` line in niri's
config, and nothing more is required. For niri sessions managed by systemd
(`niri-session` starts `graphical-session.target` and imports `WAYLAND_DISPLAY` /
`NIRI_SOCKET` into the user environment), `contrib/systemd/midgard-panel.service` is a
user unit that adds crash auto-restart, journal logging, and clean teardown when the
session ends. The Arch package installs it to `/usr/lib/systemd/user/`, so
`systemctl --user enable --now midgard-panel.service` works out of the box; for a cargo
install, copy it to `~/.config/systemd/user/`, point `ExecStart` at your binary
(e.g. `%h/.cargo/bin/hlidskjalf`), and `systemctl --user daemon-reload` first.

### Coming from saola-panel

The panel was renamed from `saola-panel`. Nothing starts it under the old name any more,
so change these by hand:

- **niri config:** change `spawn-at-startup "saola-panel"` to
  `spawn-at-startup "hlidskjalf"` (or `"midgard-panel"`).
- **systemd:** if you enabled the old unit, disable it before you remove the old package,
  then enable the new one:

  ```bash
  systemctl --user disable --now saola-panel.service   # --now also stops the old panel
  # install the new package, then:
  systemctl --user daemon-reload
  systemctl --user enable --now midgard-panel.service
  ```

- **Arch package:** `makepkg -si` with the new `PKGBUILD` asks whether to remove
  `saola-panel`. Answer yes. The default answer is no, so do not use `--noconfirm`.
- **cargo install:** run `cargo uninstall saola-panel`, then install again.

Settings stay where they are, in the `[panel]` table of `config.toml`, and the D-Bus
names do not contain the program name.

### Build dependencies

- **System `libpulse`** (headers + pkg-config) — `libpulse-sys` links against it for the
  volume module. Missing it fails the build, not just the run.
- **niri** is *not* a build dependency — `niri-ipc`'s types compile with no compositor
  present. The niri-columns module simply renders nothing if `$NIRI_SOCKET` is unset at
  runtime.

## Configuring it

The settings are the `[panel]` table of `~/.config/midgard/config.toml`, the file all
Midgard apps share. Each app has its own table in it. The first of these that has a
`config.toml` is read; files are not merged:

1. The Midgard config folder: `--config-dir <dir>` (a per-run override, for testing),
   else `$MIDGARD_CONFIG_DIR`, else `$XDG_CONFIG_HOME/midgard`, else `~/.config/midgard`
2. `midgard/config.toml` in each folder of `$XDG_CONFIG_DIRS` (default `/etc/xdg`)

A variable set to the empty string counts as unset. Every setting is optional.
[`examples/config.toml`](examples/config.toml) documents every key at its built-in
default. When you copy it into your config unchanged, nothing changes. Read it before you
edit your own copy.

### The settings page

The panel ships a page file, [`contrib/pages/panel.toml`](contrib/pages/panel.toml), for
[ivaldi](https://github.com/MidgardDesktop/ivaldi), the Midgard settings app. With an
ivaldi that reads page files, you can change the `[panel]` settings in a window, and the
running panel follows each change.

The Arch package installs the file in `/usr/share/midgard/pages`. After `cargo install`,
copy it there yourself, from the source checkout:

```bash
install -Dm644 contrib/pages/panel.toml ~/.local/share/midgard/pages/panel.toml
```

`cargo test` compares the page with the keys, values and defaults that the panel reads.
To check the file against
[the page file format](https://github.com/MidgardDesktop/ivaldi/blob/dev/docs/PAGE-FORMAT.md):

```bash
ivaldi check-page contrib/pages/panel.toml
```

### Moving from `panel.toml`

Older versions read `~/.config/saola/panel.toml` (and before that `panel.kdl`). The panel
no longer reads either. While one is still there, it prints one line on stderr at start-up
that names the file and the new location. To move your settings:

1. Put the contents of `panel.toml` under a `[panel]` header in
   `~/.config/midgard/config.toml`. A `panel.kdl` has the same setting names, but its
   values have to be rewritten as TOML first.
2. Rename `[window-title]` to `[panel.window-title]`.
3. Delete the old file.

`$SAOLA_CONFIG_DIR` no longer chooses the config folder; set `$MIDGARD_CONFIG_DIR` instead.
It moves the theme files as well.

The resilience contract, because a status bar must never fail to start over a config
typo:

| Situation | Result |
|---|---|
| No `config.toml`, or no `[panel]` table in it | Built-in defaults, silent |
| File present, not valid TOML | One line on stderr with the file, the line number and the error. At start-up the panel uses the defaults; a running panel keeps its settings |
| One knob's value is nonsense (bad `style`/`edge`/`mark` string, a `height` below 1, a negative padding) | A warning naming that knob; **only that field** defaults, the rest of the table still applies |
| An unknown module name in a list | A warning naming it; **that entry** is dropped, the rest of the list loads |
| A list present but explicitly empty (`left = []`) | That region is really empty — distinct from the key being absent, which uses the region's default list |

Keys of `[panel]`: `style` (`"ledger"` / `"islands"`), `edge` (`"top"` / `"bottom"`),
`padding-top`, `padding-right`, `padding-bottom`, `padding-left`, `height`, the `left` /
`center` / `right` module-list arrays, `mark`
(`"builtin:mannaz"` (default) / `"builtin:mannaz-plain"` / `"builtin:horns"` /
`"builtin:notch"` / `"file:<path>"` / `"none"`), `launcher`,
`claude-icon`, `ai-style` (`"tint"` (default) / `"badge"` / `"tile"`), `strip-style`
(`"knotwork"` (default) / `"twist"` / `"beard"`), and a `[panel.window-title]` table
(`max-chars`, `overflow`):

```toml
[panel]
style = "ledger"
edge = "top"
padding-top = 18
padding-right = 20
padding-bottom = 18
padding-left = 20
height = 48

left   = ["mark", "window-title"]
center = ["clock", "niri-columns"]
right  = ["mpris", "volume", "network", "bluetooth", "battery", "claude", "antigravity", "tray", "notifications"]

mark = "builtin:mannaz"
launcher = "fuzzel"
claude-icon = "anthropic"
ai-style = "tint"
strip-style = "knotwork"

[panel.window-title]
max-chars = 50
overflow = "truncate"
```

See [`examples/config.toml`](examples/config.toml) for the full key set and every default
value.

### The AI island

The panel shows your Claude Code and Antigravity sessions in one island, or in one group
in ledger style. Each open session is one icon: first the Claude Code sessions, then the
Antigravity ones, each in the order they started to report. An icon goes away when its
session ends, also when the agent was killed. Without sessions there is no island. Sessions
that are working, or have subagents at work, fade in and out together.

`ai-style` sets how an icon shows what its session is doing:

| `ai-style` | Look |
|---|---|
| `"tint"` (default) | The icon in the status color |
| `"badge"` | A plain icon with a small status dot on its corner |
| `"tile"` | The icon on a square filled with the status color |

The names `claude` and `antigravity` in the module lists choose which agents appear. The
island takes the place of the first of the two; in the right region it always comes first.
`claude-icon` picks the icon of the Claude Code sessions.

Click anywhere on the island to open one popover: the Claude Code sessions and limits, then
the Antigravity ones. Each row says the status in words. An agent that is not in the module
lists is left out. A long list scrolls.

### The column strip

The `niri-columns` module shows the columns of the focused niri workspace as a braid, with
one part for each column. The part of the focused column is longer and brighter. Up to 12
columns show in full, around the focused one. When there are more, up to two dark parts at
each end stand for the rest.

`strip-style` picks the shape:

| `strip-style` | Shape |
|---|---|
| `"knotwork"` (default) | Two strands with straight edges; the focused loop is filled |
| `"twist"` | The same, with rounded strands |
| `"beard"` | A plait of three strands; the focused part has thicker strands |

### Space around the panel

The four `padding-*` settings set the space around the bar, or around the row of islands,
in logical pixels. They do not change the space inside an island. The sides are the
physical ones, wherever the panel is:

| Setting | Bar at the top | Bar at the bottom | Default |
|---|---|---|---|
| `padding-top` | gap to the screen edge | gap to the windows | from the theme, 18 today |
| `padding-bottom` | gap to the windows | gap to the screen edge | from the theme, 18 today |
| `padding-left`, `padding-right` | gap to that screen edge | the same | from the theme, 20 today |

Each takes 0 or more. A setting you leave out follows the theme. The space reserved for
the panel is its height plus `padding-top` and `padding-bottom`, so tiled windows start
right after the window-side gap. Popovers keep that gap from the panel and line up with
`padding-right`.

`margin` is no longer read. To keep what it did, write its number as both `padding-left`
and `padding-right`.

## Themes

The panel follows the shared Midgard theme. It starts in **Index** (monochrome, square)
unless you select another theme in `~/.config/midgard/theme.toml`:

```toml
schema = 2
theme = "classic"  # "index", "classic", or the id of your own theme
mode = "auto"      # "auto", "light" or "dark"
```

`classic` is the earlier Saola look: an ink shell, ivory controls, one terracotta accent
and rounded shapes.

A change to `theme.toml`, to the selected theme file or to the system's light or dark
mode restyles the running panel. One exception: a theme with a different UI font needs a
panel restart.

`theme.toml` sits next to `config.toml`, and `$MIDGARD_CONFIG_DIR`, then
`$XDG_CONFIG_HOME/midgard`, replace the folder for both. `--config-dir` does not move the
theme.

### Your own colors

The panel has no color settings of its own. A `colors` table left over from an older config
is ignored, with a hint on stderr. To change colors, write a theme file that `extends` a
built-in theme. For example, `~/.config/midgard/themes/my-classic.toml` changes the
colors of Classic. The `ink`, `ivory` and `terracotta` entries take the place of the old
`ink`, `paper` and `accent` keys:

```toml
schema = 2
id = "my-classic"          # must match the file name
name = "My Classic"
extends = "classic"

[palette]                  # Classic's named colors; leave out the ones you keep
ink = "#101418"
ivory = "#F4F1EA"
terracotta = "#2F6F8F"
accent-light = "#8FC7E3"   # accent text on ink
accent-dark = "#1F4F68"    # accent text on ivory
```

Then set `theme = "my-classic"` in `theme.toml`. A few Classic values, such as the hover
shade of an ivory control, are fixed hex colors and do not follow `[palette]`. A theme
that does not load is reported on stderr, and the panel keeps its current theme (Index at
start-up). The style guide
([§10](https://github.com/MidgardDesktop/libmidgard/blob/libmidgard-v2.6.0/design/MIDGARD-STYLE-GUIDE.md#10-configuration)) describes the file format.

## Modules

Every module maps to a **signal, never a poll** (CLAUDE.md's binding rule) — the table
below names each one's source, because "which of these costs me battery" (spec §6) is
the question this should let you answer at a glance.

| Module | Signal source | Notes |
|---|---|---|
| Mark | none (static glyph) | No signal source at all — its `Message` is an uninhabited enum. Which glyph draws comes from the `mark` setting. |
| Clock | 1-minute-aligned timer | The one deliberate exception to "signal, not poll" — CLAUDE.md names it explicitly as the panel's slowest permitted tick. |
| Media (`mpris`) | MPRIS, session D-Bus (`org.mpris.MediaPlayer2.*`) | Tracks however many players come and go; picks the most-recently-active playing (else paused) one. |
| niri columns | niri IPC (`$NIRI_SOCKET`, event-stream) | Not D-Bus — newline-delimited JSON over a Unix socket. Renders nothing without niri. |
| Volume | PulseAudio client protocol over `pipewire-pulse`, via `libpulse-binding` | The one **thread bridge** in this codebase — a dedicated OS thread owns libpulse's C mainloop; every other D-Bus module is an async task. |
| Network (Wi-Fi) | iwd, system D-Bus (`net.connman.iwd`) | Jordan runs iwd, not NetworkManager — this panel never speaks NetworkManager, overriding the style guide's own NetworkManager mention. |
| Battery | UPower, system D-Bus (`org.freedesktop.UPower`) | Hidden on a machine with no battery. |
| Claude Code (in the AI island) | custom broadcast signal, session D-Bus (`io.nodetwo.Midgard.ClaudeCode1`) | No service to poll — a hook script fires one signal and exits. See [Claude Code integration](#claude-code-integration) below. |
| Antigravity (`agy`, in the AI island) | custom broadcast signal, session D-Bus (`io.nodetwo.Midgard.Antigravity1`) | Same shape as Claude Code, fed by both hooks and agy's own statusline. See [Antigravity integration](#antigravity-integration) below. |
| Tray (SNI) | StatusNotifierItem/Watcher, session D-Bus (`org.kde.StatusNotifierWatcher`) | The panel **serves** the watcher if nothing else on the session does, rather than only consuming one — the first module to own a bus name. |
| Notifications | `io.nodetwo.Midgard.Notifications1` properties, session D-Bus | Bell glyph plus count; the notification centre and popups are `saola-notifications`' own surfaces, not this panel's. See [Notifications integration](#notifications-integration) below and [`contrib/notifications/README.md`](contrib/notifications/README.md). |

Popover content (quick settings, tray context menus) is not a bar module — it reads the
bar modules' own state (`Volume`, `Media`, the tray registry) directly; see
`src/popovers/`.

## Claude Code integration

The [AI island](#the-ai-island) tracks Claude Code sessions. It does not watch Claude
Code's process to find them. Claude Code tells the panel, through two scripts that you
name in its settings.

### Set it up

The Arch package installs:

| What | Where |
|---|---|
| Scripts | `/usr/lib/hlidskjalf/claude-code/emit.sh` and `statusline.sh` |
| Settings example | `/usr/share/doc/hlidskjalf/claude-code/settings.hooks.json.example` |

1. Install `jq` (`sudo pacman -S jq`). The usage data (the rate limits in the popover)
   needs it: without `jq` the status line script sends nothing. The statuses work without
   it.
2. Merge the `"hooks"` key of the settings example into `~/.claude/settings.json`. If you
   already have hooks for one of these events, add the new entry to that event's list and
   keep yours. If you have no settings file yet, copy the whole example to that path; it
   also does step 3.
3. Merge the `"statusLine"` key. The script prints nothing, so your status line is empty.
   If you already have a status line command, do not replace it. Run both, and put your
   own command where `YOUR_COMMAND` is:

   ```json
   "statusLine": {
     "type": "command",
     "command": "payload=$(cat); printf '%s' \"$payload\" | /usr/lib/hlidskjalf/claude-code/statusline.sh; printf '%s' \"$payload\" | YOUR_COMMAND"
   }
   ```

4. Start a new Claude Code session and send a prompt. Its icon appears in the island,
   fades in and out while Claude Code works, and turns to the attention color on a
   permission prompt.

The hooks send these statuses:

| Hook | `emit.sh` argument | In the popover |
|---|---|---|
| `SessionStart` | `idle` | idle |
| `UserPromptSubmit` | `working` | working |
| `SubagentStart` | `subagent` | subagents |
| `SubagentStop` | `subagent-done` | back to working, if it said subagents; otherwise no change |
| `Stop` | `done` | done |
| `StopFailure`, `Notification` | `attention` | needs attention |
| `SessionEnd` | `ended` | the session goes away |

### From a source checkout

Use the same steps with the files in `contrib/claude-code/`. In the settings, replace
`/usr/lib/hlidskjalf` in each command with the path of your checkout's `contrib`
directory, for example `/path/to/hlidskjalf/contrib/claude-code/emit.sh idle`.

### When the island stops updating

- Hooks or a status line that point to a directory that you moved or removed (such as an
  old `saola-panel` checkout) stop updating the island. The panel shows no error. Change
  the paths in `~/.claude/settings.json`.
- The scripts and the panel must both be new for an ended session to leave the bar. The
  package installs both together, but a running panel stays old until you restart it. With
  the systemd unit, run `systemctl --user restart midgard-panel.service`; otherwise log
  out and in. With a checkout, update the panel and the scripts together.

### What the scripts send

- **Bus**: session bus · **path** `/io/nodetwo/Midgard/ClaudeCode1` · **interface**
  `io.nodetwo.Midgard.ClaudeCode1`, with three signals:
  - `StatusChanged(session_id: s, status: s, transcript_path: s)`, where `status` ∈
    `working | subagent | subagent-done | attention | done | idle | ended`. The popover
    reads the token totals from the transcript file, once each time it opens.
  - `ProcessChanged(session_id: s, pid: u, started: t)`: the Claude Code process that runs
    the session, and its start time from `/proc/<pid>/stat`. The panel waits for that
    process to exit and then removes the session. The script sends it before each status,
    or not at all when it is not sure of the process.
  - `UsageChanged(five_hour_pct: d, five_hour_resets_at: t, seven_day_pct: d,
    seven_day_resets_at: t)`: the account's rate limits, for the popover.
- These are broadcast signals: if the scripts and the panel use different bus names, the
  island stays empty and neither side reports an error. Hooks that run the scripts
  straight from a checkout change as soon as the checkout is updated, before the new panel
  is installed. A script without `ProcessChanged` still works, and so does a panel that
  does not know it; killed sessions then stay on the bar, as they always did.
- [`contrib/claude-code/emit.sh`](contrib/claude-code/emit.sh) is the hook-side emitter
  of `StatusChanged` and `ProcessChanged`: a short script around `busctl --user emit` that
  reads the session id from `$CLAUDE_CODE_SESSION_ID` (falling back to the hook's stdin JSON) and exits. It never
  fails loudly — every error path exits 0 quietly, since a missing status update is far
  less disruptive than a hook that errors mid-session.
- [`contrib/claude-code/statusline.sh`](contrib/claude-code/statusline.sh) sends
  `UsageChanged`. It runs as Claude Code's status line command, the only place that gets
  the rate-limit numbers.

## Antigravity integration

The [AI island](#the-ai-island) also tracks the sessions of `agy`, Google's Antigravity
CLI, after the Claude Code ones. It uses its own D-Bus interface
(`io.nodetwo.Midgard.Antigravity1`), so the sessions of the two agents never mix.
[`contrib/antigravity/README.md`](contrib/antigravity/README.md) describes what the
scripts send and how the hooks file is built.

### Set it up

The Arch package installs:

| What | Where |
|---|---|
| Scripts | `/usr/lib/hlidskjalf/antigravity/emit.sh` and `statusline.sh` |
| Hooks example | `/usr/share/doc/hlidskjalf/antigravity/hooks.json.example` |
| Status line example | `/usr/share/doc/hlidskjalf/antigravity/settings.json.example` |

1. Install `jq` (`sudo pacman -S jq`). The usage data (quota and token counts) needs it:
   without `jq` the status line script sends nothing. The hooks work without it.
2. Add the hooks. agy keeps them in their own file, not in
   `~/.gemini/antigravity-cli/settings.json`. Use `~/.gemini/config/hooks.json` for all
   workspaces, or `.agents/hooks.json` for one workspace. If you have no hooks file, copy
   the example:

   ```bash
   mkdir -p ~/.gemini/config
   cp -i /usr/share/doc/hlidskjalf/antigravity/hooks.json.example ~/.gemini/config/hooks.json
   ```

   If you have one, copy the `"hlidskjalf-antigravity"` key of the example into it, next
   to your own hooks. If you copied an earlier version of the example, first remove its
   keys `//`, `//why-not-pretooluse-posttooluse`, `name`, `enabled` and `hooks` from the
   top level of your file, or agy still refuses the whole file. If the file holds nothing
   else, replace it with the new example.
3. Add the status line. From the status line example, merge only the `statusLine` key into
   `~/.gemini/antigravity-cli/settings.json`; leave out the other key. The example runs a
   second script after the panel's one. If you have no status line command of your own,
   use this instead:

   ```json
   "statusLine": {
     "type": "command",
     "command": "/usr/lib/hlidskjalf/antigravity/statusline.sh"
   }
   ```

   If you have one, use the command of the example, and put your command in place of
   `$HOME/.gemini/antigravity-cli/statusline.sh`. The panel's script prints nothing.

The status line gives the popover its quota gauges, token counts and a context-window
gauge for each session, which the Claude Code part does not have. It also updates the
statuses between hook events.

### From a source checkout

Use the same steps with the files in `contrib/antigravity/`. In the hooks file and in
`settings.json`, replace `/usr/lib/hlidskjalf` in each command with the path of your
checkout's `contrib` directory, for example
`/path/to/hlidskjalf/contrib/antigravity/emit.sh working`.

### When the island stops updating

- Hooks or a status line that point to a directory that you moved or removed (such as an
  old `saola-panel` checkout) stop updating the island. The panel shows no error. Change
  the paths in your hooks file and in `settings.json`.
- The scripts and the panel must both be new for an ended session to leave the bar.
  Restart the panel after an upgrade. With a checkout, update the panel and the scripts
  together.

## Notifications integration

The bell sits in the right region, as the rightmost pill — directly above where the
notification centre opens. It is a readout plus two remote calls against
`saola-notifications`' bar-facing D-Bus interface (`io.nodetwo.Midgard.Notifications1`).
It hosts no notification surface of its own: the daemon owns the notification centre and
every popup. Left click sends `ToggleCentre()`; right click toggles Do Not Disturb
(`SetDnd`). The bell renders nothing when the daemon isn't running, and re-attaches on
its own when the daemon starts.

[`contrib/notifications/README.md`](contrib/notifications/README.md) is the source of
truth for the panel-side rendering rules and the smoke test. It points at the daemon's
own frozen-contract file. It does not restate that file. `saola-notifications` is a
separate repository — this repo does not build, install, or configure it.

## Design language (binding)

The bar is a **shell surface** (`Chrome::Shell`) and follows the theme, including its
light or dark mode. Every color and size comes from
[libmidgard](https://github.com/MidgardDesktop/libmidgard); the code hardcodes none. Three color
roles, one rule: a `control.rest` fill is at rest, an `interaction.active` fill is on,
selected or live — applied at the *element* scale on the bar (bare icon and text directly
on the ground, not a whole pill flood). The clock is the ledger bar's only pill. Shape
follows the theme: square in Index, rounded in Classic.

The full spec is the
[Midgard style guide](https://github.com/MidgardDesktop/libmidgard/blob/libmidgard-v2.6.0/design/MIDGARD-STYLE-GUIDE.md).
The link is pinned to the same tag as the `libmidgard` dependency: update it with every
pin bump. CLAUDE.md holds this repo's binding rules and its overrides of the guide (iwd
instead of NetworkManager; no notification popups or centre; no network-management UI).

## Known quirks and deliberate gaps

Carried forward from the Phase 2 stage handoffs — read as "known, not forgotten," not
bugs:

- **Three islands, not four — by decision, not by gap.** The style guide's Islands
  layout has a surface of its own for notifications. This panel instead folds the
  notification bell into the existing right island, as its own standalone group. The
  tray gets its own pill the same way. The panel adds no fourth `IslandKind`. See
  [Notifications integration](#notifications-integration) above.
- **Popover horizontal placement is a flat approximation.** Every popover (quick
  settings, every tray menu regardless of which tray icon triggered it) anchors at the
  same inset (`padding-right`) from the screen edge, not under the icon that opened it —
  iced 0.14 cannot measure a laid-out widget's screen position, so there's no way to compute a
  per-trigger anchor. Accepted for v0.2 per PLAN.md's own text.
- **The tray menu's popover height is a fixed row budget (12 rows), not a per-menu
  measurement**, because a layer-shell surface must declare its size before the
  compositor creates it — before the async fetch that would say how many rows there
  actually are has even started. A menu with more rows than the budget loses rows off
  the bottom; a real fix needs either a scrollable row list or resizing the surface after
  the fetch lands.
- **Icon-asset migration debt.** `libmidgard` now ships icons (`midgard::icon`). The
  panel uses them for the Mannaz marks only; the rest still come from its own copies in
  `src/icons.rs` and `assets/icons/`. Moving them over is not done yet.
- **Quick settings' 2×2 grid (Wi-Fi, Bluetooth, Do Not Disturb, Airplane Mode) is
  entirely placeholder** — styled, disabled, no backend. Bluetooth has no module in this
  phase's plan. Do Not Disturb already has a working control elsewhere: a right click on
  the notification bell (see [Notifications integration](#notifications-integration)
  above). So this grid entry stays a disabled placeholder, and does not add a second,
  competing control. A Wi-Fi power toggle was explicitly declined (iwd status display
  only, per CLAUDE.md).
- **A session can only be cleared when the panel knows its process.** The hook scripts tell
  it which process that is. A session stays on the bar until the panel restarts when it
  ends without `ended` and the script sent no process: a script from before
  `ProcessChanged`, or an agent inside a container. There is no time limit instead,
  because a session that waits for you all day is still a session.
- **An Antigravity conversation that you leave for another one in the same `agy` stays until
  that `agy` exits.** None of agy's hooks says that a conversation is over, so the end of
  its process is the only sign.
- **The tray's `NeedsAttention` state** renders as a 2px `interaction.active` ring around
  the icon — precedent-following (the same idiom `card_urgent` uses) but genuinely
  unreviewed against any design mockup. Trivial to change if it doesn't read right live.
- **The mute toggle in quick settings is on (`interaction.active`) when muted** — a
  deliberate reading of the generic switch's "on" state, distinct from the bar's own mute
  *readout*, which deliberately never uses `interaction.active` (a level readout isn't a
  control that's switched on). Documented at length in `popovers/quick_settings.rs` in
  case it reads as inconsistent; if Jordan disagrees, the fix is a one-line widget swap.
- **Small in-popover gaps still reuse near-fit tokens** (`island_gap` for the tray menu's
  separator spacing, `pill_gap` for its row insets) rather than inventing local values —
  flagged in `popovers/tray_menu.rs`'s own doc comment. The popover *content padding*
  flagged alongside them is resolved: both popovers now pad with the dedicated
  `sizes.popover_padding` token instead of the `panel_margin_ledger` screen-margin token.
- **A real SNI application's icon has never been seen on screen** — the wire protocol
  (icon-name lookup, `IconPixmap` byte-shuffle, `Activate`, dbusmenu) is proven end to
  end over a real D-Bus session in this repo's test suite, but no Wayland session was
  available while building it, so nothing tray-related has been visually confirmed
  rendering.

## Contributing

Unless you explicitly state otherwise, any contribution intentionally submitted for
inclusion in this work by you, as defined in the Apache-2.0 license, shall be dual
licensed as below, without any additional terms or conditions.

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option.
