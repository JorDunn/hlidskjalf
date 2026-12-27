# contrib/antigravity

Hook-side and bus-side scripts that feed the Antigravity (`agy`) sessions in
the panel's AI island (`src/modules/antigravity.rs`). Structural sibling of
`contrib/claude-code/` — read that directory first if this one is
unfamiliar; the differences from it are called out below and in each file's
own header comment.

## Status: shipped (stage 24b of `PLAN.md`'s Phase 3 complete)

| File | Status |
|---|---|
| `emit.sh` | shipped |
| `hooks.json.example` | shipped |
| `settings.json.example` | shipped |
| `statusline.sh` | shipped — verified against a real captured payload (agy 1.1.13, 2026-08-14) |

`contrib/antigravity/statusline.sh` needed a live agy statusline payload
capture before it could be written — agy's `quota` map is keyed by strings
the server supplies **at runtime**, and nothing in the `agy` binary's struct
tags revealed what those keys actually were (see
`.claude/handoffs/handoff_stage_23.md`). Jordan ran the capture on
2026-08-14; the real bucket keys are `gemini-weekly` and `3p-weekly` (see
below), and the script is now wired into `settings.json.example`'s chain.

## The bus schema

Session bus, object path `/io/nodetwo/Midgard/Antigravity1`, interface
`io.nodetwo.Midgard.Antigravity1` (must match `src/modules/antigravity.rs`'s
`ANTIGRAVITY_PATH`/`ANTIGRAVITY_INTERFACE` constants exactly — a separate
interface from `io.nodetwo.Midgard.ClaudeCode1` so the two agents' sessions can never
collide in one fold):

**Update the scripts and the panel at the same time.** These are broadcast
signals: if the two use different bus names, the panel shows nothing and neither
side reports an error. Hooks or a statusline that run the scripts straight from a
checkout change as soon as the checkout is updated, before the new panel is
installed.

- `StatusChanged(conversation_id: s, status: s, transcript_path: s)` — one
  per conversation, emitted both by `emit.sh` from agy's hooks and by
  `statusline.sh` from the statusline payload's `agent_state` (plus its
  `tool_confirmation_pending`/`pending_input_count` fields — see
  `statusline.sh`'s header for the precedence between them). Status
  vocabulary: `working | attention | done | idle | seen | ended` (plus
  `subagent` / `subagent-done`, kept for forward compatibility — nothing
  emits them today because agy has no subagent hook events).
- `ProcessChanged(conversation_id: s, pid: u, started: t)` — the agy process the
  conversation runs in, and its start time (field 22 of `/proc/<pid>/stat`, so
  that a reused PID is not mistaken for it). Both scripts send it before each
  status. The panel waits for that process to exit and then removes the
  conversation. A script that is not sure of the process does not send it, and an
  older panel skips it.
- `UsageChanged(gemini_weekly_pct: d, gemini_weekly_resets_at: t,
  threep_weekly_pct: d, threep_weekly_resets_at: t)` — account-wide quota,
  emitted by `statusline.sh`. **Both windows are weekly** — the earlier
  five-hour/seven-day guess was wrong; agy has no 5-hour window at all. The
  real bucket keys, confirmed by the 2026-08-14 capture, are `gemini-weekly`
  (wire slot 1) and `3p-weekly` (wire slot 2); the `dtdt` signature is
  unchanged (Jordan's call), so `src/modules/antigravity.rs`'s listener
  needed no update — only what the four numbers *mean* changed. Per bucket,
  `statusline.sh` converts `remaining_fraction` (0–1) into `used_pct = (1 -
  remaining_fraction) * 100`, and `reset_in_seconds` into an epoch
  `resets_at = now + reset_in_seconds` (the ISO-8601 `reset_time` sibling
  field is intentionally never parsed — see that script's header).
- `TokensChanged(conversation_id: s, input: t, output: t, context_size: t)`
  — per-session (unlike `UsageChanged`, so it carries the conversation id),
  emitted by `statusline.sh` from `.context_window.
  {total_input_tokens,total_output_tokens,context_window_size}`. No Claude
  Code equivalent: this is the one place agy is better instrumented, because
  the token counts arrive on the statusline itself rather than needing a
  transcript read (agy's `transcript.jsonl` carries no `usage` object at
  all — see `src/modules/antigravity.rs`'s `UsageTarget` doc comment).

## Install steps

The Arch package installs the scripts in `/usr/lib/hlidskjalf/antigravity/` and the two
examples in `/usr/share/doc/hlidskjalf/antigravity/`.

1. Install `jq` (`sudo pacman -S jq`). Without it, `statusline.sh` sends nothing, so there
   is no usage data. `emit.sh` works without it.
2. Add the hooks. If you have no hooks file, copy `hooks.json.example` to
   `~/.gemini/config/hooks.json` (all workspaces) or `<workspace>/.agents/hooks.json`
   (one workspace). If you have one, copy the `"hlidskjalf-antigravity"` key into it.
   If you copied an earlier version of the example, first remove its keys `//`,
   `//why-not-pretooluse-posttooluse`, `name`, `enabled` and `hooks` from the top level of
   your file, or agy still refuses the whole file. If the file holds nothing else, replace
   it with the new example.
   Hooks do **not** go in `~/.gemini/antigravity-cli/settings.json`.
3. Add the status line. From `settings.json.example`, merge only the `statusLine` key into
   `~/.gemini/antigravity-cli/settings.json`. The example also runs
   `$HOME/.gemini/antigravity-cli/statusline.sh`. Put your own status line command there,
   or, if you have none, set `command` to
   `/usr/lib/hlidskjalf/antigravity/statusline.sh` alone.

To use the scripts from a source checkout, take the files from `contrib/antigravity/` and
replace `/usr/lib/hlidskjalf` in each command with the path of your checkout's `contrib`
directory.

The hooks alone give `working`, `done` and `attention`. The status line adds the quota
gauges, the token counts and status updates between hook events. `busctl --user list`
must work, as for the Claude Code scripts.

Hooks or a status line that point to a directory that you moved or removed stop updating
the island, and the panel shows no error. Change the paths then. After an upgrade, restart
the panel: an ended session leaves the bar only when the scripts and the panel are both
new.

The package and the repo's tools never write under `~/.gemini/`.

## The hooks file

agy's hooks have their own file and their own shape. Each top-level key is a hook name. It
maps to an object with `enabled` and the event names. `PreInvocation` and `Stop` hold a
flat list of `{ "type", "command" }` entries. `PreToolUse` and `PostToolUse` use another
form, a `matcher` with its own `hooks` list. agy also documents a `timeout` in seconds for
an entry (default 30). See <https://antigravity.google/docs/hooks>.

The file holds no comments. agy 1.2.2 reads every top-level key as a hook, so it refuses
the whole file for a `//` list of comments or for a plain `name` string.

- `PreInvocation` runs `emit.sh working`.
- `Stop` runs `emit.sh done`. When the payload has a non-empty `error` field, `emit.sh`
  sends `attention` instead. Do not add a second `Stop` entry for this: the script
  already reads the field.
- `PreToolUse` is left out on purpose. Its answer must carry a `decision`, which takes
  part in agy's tool permissions, and a status script has no basis for one. Read agy's
  decision contract before you add it.
- `PostToolUse` is left out because it tells the panel nothing that `Stop` does not.

## A real bug in Jordan's existing agy statusline (found during stage 24, worth fixing regardless of stage 24b)

`~/.gemini/antigravity-cli/statusline.sh` is Jordan's current oh-my-posh
wrapper (not part of this repo — read-only reference here). Its embedded
Python normalizer (`normalize_payload`, statusline.sh:23-123) does:

```python
rate_limits = data.get("rate_limits", {})          # line 76 — agy never sends this key
...
five_hour = rate_limits.get("five_hour", {})        # line 81 — always {} as a result
...
if not five_hour and isinstance(quota, dict):       # line 87 — the one fallback attempt
    five_hour_pct = quota.get("percentage") or quota.get("used_percentage") or 0
    five_hour_resets = quota.get("resets_at") or (now + 18000)
```

Two independent misses, not one:

- **`rate_limits` doesn't exist in agy's real payload at all.** Stage 23's
  exhaustive scan of the `agy` binary's `json:` struct tags found zero
  occurrences of `rate_limits`, `five_hour`, `seven_day`, or `resets_at` as
  field names anywhere. This lookup is guaranteed to return `{}` on every
  invocation, on every version of agy that matches the binary scanned.
- **The fallback (`quota.get(...)`) also misses**, for a different reason:
  it assumes `quota` is a single flat dict with `percentage`/`used_percentage`
  and `resets_at` keys. The real shape (confirmed from the binary's `json:`
  tags) is `quota: map[string]{used_percentage, reset_time}` — a *map of
  named buckets*, not one dict, and the reset field is spelled `reset_time`,
  not `resets_at`. Even if `quota` were a flat dict, this fallback's key
  names would still miss.

Both misses fall through to the hardcoded defaults at
`statusline.sh:111-120`:

```python
"rate_limits": {
    "five_hour": five_hour if five_hour else {
        "used_percentage": 0,
        "resets_at": now + 18000
    },
    "seven_day": seven_day if seven_day else {
        "used_percentage": 0,
        "resets_at": now + 604800
    }
},
```

**The practical effect: every rate-limit number Jordan's oh-my-posh agy
statusline has ever shown him is fabricated** — always 0% used, always a
reset timer counting down from "now" (18000s / 5h and 604800s / 7d,
respectively), never real quota. This predates this stage and is unrelated
to the panel — it's a bug in Jordan's own script, surfaced here because
stage 24 was working in this file's neighbourhood and stage 23's recon into
the real payload shape is exactly what's needed to fix it.

**Now confirmed by the 2026-08-14 capture, with real numbers.** At capture
time Jordan's `gemini-weekly` bucket had `remaining_fraction: 0.078` — i.e.
he had **92.2% of that weekly quota already used** — and his `3p-weekly`
bucket was untouched (`remaining_fraction: 1`, 0% used). His existing
oh-my-posh statusline showed **0% used on both**, because of the two misses
above: it was never going to render anything but the hardcoded fallback,
regardless of how much quota remained. The panel's own `statusline.sh` (this
directory) reads `remaining_fraction`/`reset_in_seconds` correctly and would
have shown ~92.2% used with a real reset timer for the same payload — the
gap is entirely in Jordan's script, not in what agy sends. Fixing his script
is still out of scope for this repo (it's not part of `contrib/antigravity/`
and this repo's tooling never writes under `~/.gemini/`) — flagged here so
he can fix it himself, with the real bucket keys and field names now in
hand.

## No session-end event

agy's five hook events (`PreToolUse`, `PostToolUse`, `PreInvocation`,
`PostInvocation`, `Stop`) include nothing equivalent to Claude Code's
`SessionEnd`. `emit.sh ended` exists and works (a hand-rolled wrapper could
call it), but nothing agy fires ever does. The panel therefore goes by the agy
process (`ProcessChanged` above): when it exits or is killed, its conversations
leave the bar.

What still lingers:

- A conversation that you leave for another one in the same agy stays until that
  agy exits, because nothing says that it is over.
- A conversation stays until the panel restarts when the scripts are older than
  `ProcessChanged`, or run inside a container, where a PID means nothing to the
  panel.
