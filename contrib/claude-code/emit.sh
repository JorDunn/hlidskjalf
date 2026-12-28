#!/usr/bin/env bash
# contrib/claude-code/emit.sh — the hook-side half of the panel's Claude Code
# bus schema (see src/modules/claude.rs for the listening half).
#
# Wired in as a Claude Code hook `command` (see settings.hooks.json.example
# in this directory), this script fires a `StatusChanged` broadcast signal
# (and a `ProcessChanged` before it) on the *session* bus and exits — it holds
# nothing open, owns no bus name, and is not a daemon. Nothing runs between hook events; there is no process
# for the panel to lose track of, only signals that either arrive or
# don't (see claude.rs's module doc comment for why the panel side treats
# "no signal yet" as its normal quiet state rather than an error).
#
# Usage (from a Claude Code hook command):
#   emit.sh idle           # SessionStart    — session open, nothing happening yet
#   emit.sh working        # UserPromptSubmit
#   emit.sh subagent       # SubagentStart   — a subagent is spawning
#   emit.sh subagent-done  # SubagentStop    — a subagent finished (see note below)
#   emit.sh done           # Stop            — turn finished, output awaiting review
#   emit.sh attention      # StopFailure     — turn ended in failure, wants eyes
#   emit.sh attention      # Notification
#   emit.sh ended          # SessionEnd
#
# Seven statuses on the wire now, though only six are session-status
# semaphore dots (see libmidgard's MIDGARD-STYLE-GUIDE.md, "The session
# semaphore"):
#   working | subagent | subagent-done | attention | done | idle | ended
#
# `subagent-done` is NOT its own dot. The panel folds it conditionally: if
# the session is currently showing the `subagent` dot, it flips back to
# `working`; otherwise it's a no-op. That conditional fold is the fix for
# the sticking bug this schema used to have — a background subagent can
# outlive the turn that spawned it. Under the old two-status wiring
# (`SubagentStop -> working`, unconditional), the sequence "main loop
# finishes and Stop fires `done`, then minutes later the straggler
# subagent's SubagentStop fires `working`" left the dot stuck on `working`
# with no later writer around to correct it — the turn was already over, so
# nothing was coming to flip it back to `done`. Folding `subagent-done`
# only onto an existing `subagent` dot means a post-turn straggler has
# nothing to flip and is silently dropped instead of clobbering `done`.
#
# `idle` and `done` used to be the same status (the old 4-status schema had
# no "session just started, nothing happened yet" state distinct from
# "Claude just finished a turn") — they're now split: SessionStart emits
# `idle`, Stop emits `done`. If you're updating an old hooks config from
# before this split, its Stop -> `idle` wiring needs to become Stop -> `done`.
#
# SubagentStop -> subagent-done, note: this replaces the old, imprecise
# `SubagentStop -> working` wiring. With `subagent-done` folded onto the
# `subagent` dot conditionally (see above), the dot only ever moves
# subagent -> working, and a `SubagentStop` that fires after the turn has
# already ended (Stop already ran, or several parallel subagents finishing
# one at a time) is a no-op rather than a stray write. Backwards compat:
# the panel still accepts the old bare `working` status from an un-updated
# hooks config — same posture as the two-argument `ss` body fallback
# below (an older hook keeps working, just with the old imprecision).
#
# The bus schema this emits against (must match src/modules/claude.rs's
# CLAUDE_CODE_PATH/CLAUDE_CODE_INTERFACE/STATUS_MEMBER constants):
#   session bus, path /io/nodetwo/Midgard/ClaudeCode1,
#   interface io.nodetwo.Midgard.ClaudeCode1,
#   signal StatusChanged(session_id: s, status: s, transcript_path: s),
#   signal ProcessChanged(session_id: s, pid: u, started: t) — the process the
#     session runs in, sent before each status except `ended`, and not at all
#     when this script is not sure which process that is. An older panel skips
#     it, and the panel works without it: the session then stays on the bar
#     until `ended`.
#
# Update this script and the panel at the same time. These are broadcast
# signals: if the two use different bus names, the panel shows nothing and
# neither side reports an error. A setup that runs this script straight from
# a checkout changes as soon as the checkout is updated.
#
# The same interface carries another signal, UsageChanged (the account's
# rate-limit gauges, 2026-08-01) — emitted by statusline.sh in this
# directory, not by this script: only Claude Code's statusLine command ever
# receives the rate-limit numbers, so that's where they enter the bus.
#
# `transcript_path` (added 2026-08-01, for the panel's usage popover) is the
# hook payload's own `transcript_path` field — the session's JSONL file,
# which the panel reads *only* when the usage popover is opened (never on a
# timer; the "signal, never a poll" rule stands). Empty string when stdin
# had no payload to read it from; the panel treats that as "no usage data".
# The panel's listener accepts the old two-argument `ss` body too, so an
# un-updated hook keeps its status dots and only lacks usage.

set -euo pipefail

STATUS="${1:?usage: emit.sh <working|subagent|subagent-done|attention|done|idle|ended>}"

# --- which process runs this session --------------------------------------
#
# Prints "PID START" of the agent this script runs under, or nothing. The panel
# waits for that process, so the session leaves the bar when the agent is gone,
# however it ended (src/modules/agent_process.rs).
#
# $PPID will not do: the agent runs this command through a shell, and a command
# line with more than one command keeps that shell in between. It exits at once,
# and the panel would drop a live session. So walk up to the nearest process with
# the agent's name. $2 is a PID that also counts, for an agent that tells its own.
# A nested agent is the nearest one, so it wins over the agent around it. Only a
# nested agent with another name that does not tell its PID is missed: then this
# names the agent around it, and the session stays until that one exits.
#
# START is the start time from /proc/PID/stat; the two together stay unique when
# the kernel reuses a PID. Inside a container a PID means nothing to the panel,
# which is what the namespace test is for (that number is a kernel constant).
#
# The same function is in the other emitters; the panel's tests compare them.
agent_process() {
    local name="$1" told="${2:-}" pid="$PPID" stat="" comm="" fields=()
    [[ "$(readlink /proc/self/ns/pid 2>/dev/null)" == "pid:[4026531836]" ]] || return 0
    while [[ "$pid" =~ ^[0-9]+$ ]] && ((pid > 1)); do
        { stat="$(<"/proc/$pid/stat")"; } 2>/dev/null || return 0
        # "PID (NAME) STATE PPID ...": NAME may itself hold spaces and brackets.
        comm="${stat#*\(}"
        comm="${comm%\)*}"
        read -r -a fields <<<"${stat##*\) }"
        if [[ "$comm" == "$name" || "$pid" == "$told" ]]; then
            printf '%s %s' "$pid" "${fields[19]}"
            return 0
        fi
        pid="${fields[1]}"
    done
}

# First of all, before anything that takes time: the agent may be about to exit.
# CLAUDE_PID is Claude Code's own PID, which it sets for its hooks. A Claude Code
# started by its versioned path is named after that version, so only this finds it.
read -r AGENT_PID AGENT_START <<<"$(agent_process claude "${CLAUDE_PID:-}")" || true

# --- reading the hook payload ------------------------------------------
#
# Verified locally (this machine's installed Claude Code build, 2.1.220 —
# there is no bundled hooks.md to cite chapter and verse, so this was
# confirmed by inspecting the CLI binary's own hook-subprocess-spawning
# code, not guessed):
#
#   - `CLAUDE_CODE_SESSION_ID` (NOT `CLAUDE_SESSION_ID`) is set in the
#     environment of every hook subprocess Claude Code spawns. The similar-
#     looking `${CLAUDE_SESSION_ID}` token exists too, but it's a *command-
#     string* template substitution (like `${CLAUDE_PROJECT_DIR}`) applied
#     before some other kinds of commands run — it is not guaranteed to be
#     set as an env var, so this script does not rely on it.
#   - Every hook also receives a JSON object on stdin with (at minimum)
#     `session_id`, `transcript_path`, `cwd`, and `hook_event_name` fields
#     — the same session id, belt-and-suspenders, plus the transcript path
#     that has no env-var counterpart at all.
#
# stdin is now read whenever it is a pipe (which a hook invocation's always
# is — `transcript_path` only exists there); the `-t 0` guard keeps a bare
# interactive `emit.sh working` from blocking on a terminal that will never
# send JSON. The env var still wins for the session id since it needs no
# parsing to trust.
HOOK_JSON=""
if [[ ! -t 0 ]]; then
    HOOK_JSON="$(cat)" || true
fi

# Pull one string field's value out of the hook JSON: jq when available,
# else a permissive regex. Not a real parser, but Claude Code's hook
# payload is a flat object and both fields this script reads are
# quote-and-backslash-free in practice (a UUID, an absolute path under
# $HOME). The `|| true`s keep `set -e -o pipefail` from turning a no-match
# grep or malformed-stdin jq into a hard stop — a hook that fails loudly
# surfaces as noise mid-session.
json_field() {
    local field="$1" value=""
    if command -v jq >/dev/null 2>&1; then
        value="$(printf '%s' "$HOOK_JSON" | jq -r ".${field} // empty")" || true
    else
        value="$(printf '%s' "$HOOK_JSON" \
            | grep -o "\"${field}\"[[:space:]]*:[[:space:]]*\"[^\"]*\"" \
            | head -n1 \
            | sed -E 's/.*:[[:space:]]*"([^"]*)"/\1/')" || true
    fi
    printf '%s' "$value"
}

SESSION_ID="${CLAUDE_CODE_SESSION_ID:-}"
if [[ -z "$SESSION_ID" ]]; then
    SESSION_ID="$(json_field session_id)"
fi
TRANSCRIPT="$(json_field transcript_path)"

if [[ -z "$SESSION_ID" ]]; then
    # No session id from either source — nothing to key the panel's fold on.
    # Exit quietly rather than erroring: a missing status update is far
    # less disruptive than hook noise mid-session.
    exit 0
fi

# `--user` targets the session bus, matching claude.rs's `Connection::
# session()`. If the session bus is unreachable (a headless/non-graphical
# invocation, a stripped-down container) `busctl` fails — swallowed here
# for the same "don't disrupt Claude Code over a missing status pill"
# reason as the missing-session-id case above.
#
# The process goes first, so that a resumed session is known to live again before
# its status arrives. A session that ends needs no process.
if [[ "$STATUS" != "ended" && -n "$AGENT_PID" && -n "$AGENT_START" ]]; then
    busctl --user emit /io/nodetwo/Midgard/ClaudeCode1 io.nodetwo.Midgard.ClaudeCode1 ProcessChanged sut \
        "$SESSION_ID" "$AGENT_PID" "$AGENT_START" || true
fi
busctl --user emit /io/nodetwo/Midgard/ClaudeCode1 io.nodetwo.Midgard.ClaudeCode1 StatusChanged sss \
    "$SESSION_ID" "$STATUS" "$TRANSCRIPT" || true
