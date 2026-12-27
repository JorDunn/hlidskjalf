//! The Claude Code sessions: what each live session is doing, fed by hooks
//! broadcasting D-Bus signals.
//!
//! This module listens and keeps the list. It has no view of its own: the
//! sessions appear in the AI island beside the other agent's, drawn by
//! `modules::agents`, and as rows in the island's popover.
//!
//! Every other zbus module so far (`battery`, `network`, `media`) talks to a
//! *service*: something sitting on the bus, advertising properties, that we
//! ask questions of via a generated proxy. Claude Code has no such thing —
//! there is no `io.nodetwo.Midgard.ClaudeCode1` process to connect to, no object to
//! proxy, no property to read. `contrib/claude-code/emit.sh` (run from a
//! Claude Code hook, see that file) fires a one-shot `busctl --user emit`
//! and exits; nothing stays resident on the bus, on either end.
//!
//! Teaching note (signals without a service — the proxy macro doesn't fit):
//! `#[zbus::proxy]` generates a struct built around *destination + path*,
//! because it exists to make method calls and read properties — both of
//! which require a specific object to talk to. A broadcast signal from a
//! process that appears for one D-Bus call and disappears again has no
//! stable destination to proxy (`busctl emit`'s sender is a transient unique
//! name, different every time, and this module deliberately never filters
//! on it — see [`CLAUDE_CODE_INTERFACE`]'s doc comment). What we actually
//! want is "hand me every message matching this shape, whoever sent it,"
//! which is exactly [`zbus::MatchRule`] plus
//! [`zbus::MessageStream::for_match_rule`]: a `MatchRule` is registered with
//! the bus and the returned stream yields every message matching it,
//! filtered bus-side. There is no "connect" step that can fail because the
//! service is missing — a `MatchRule` on the session bus is always valid to
//! register, whether or not anything will ever send a matching signal. That
//! is *why* absence is silent here in a way it isn't for `battery`/
//! `network`: those modules render nothing because a proxy call failed;
//! this one renders nothing because the stream has simply never yielded a
//! message. Same visible outcome, different reason underneath.
//!
//! # The bus schema (this module's half of the contract)
//!
//! - Session bus (`Connection::session()`, like `media.rs` — a per-user
//!   hook process, not a system service).
//! - Object path `/io/nodetwo/Midgard/ClaudeCode1` ([`CLAUDE_CODE_PATH`]).
//! - Interface `io.nodetwo.Midgard.ClaudeCode1` ([`CLAUDE_CODE_INTERFACE`]).
//! - Signal `StatusChanged(session_id: s, status: s, transcript_path: s)`
//!   ([`STATUS_MEMBER`]), `status` one of `"working"`, `"subagent"`,
//!   `"subagent-done"`, `"attention"`, `"done"`, `"idle"`, `"ended"` (see
//!   [`fold`]).
//!   `transcript_path` (2026-08-01, for the usage popover) is the session's
//!   JSONL transcript file, or `""` when the hook had none to report; the
//!   worker also still accepts the original two-argument `ss` body, so an
//!   un-updated `emit.sh` keeps its dots and merely lacks usage data. The
//!   transcript is *stored*, never watched — it is read exactly once per
//!   usage-popover open (`popovers::claude_usage`), which is a click, not a
//!   poll.
//! - Signal `ProcessChanged(session_id: s, pid: u, started: t)`
//!   ([`PROCESS_MEMBER`]): the process that session runs in, sent before each
//!   status. It never adds a session, it only says when one is over.
//! - Signal `UsageChanged(five_hour_pct: d, five_hour_resets_at: t,
//!   seven_day_pct: d, seven_day_resets_at: t)` ([`USAGE_MEMBER`]; added
//!   2026-08-01) — the account's rate-limit gauges, emitted by
//!   `contrib/claude-code/statusline.sh` (Claude Code's `statusLine`
//!   command, the only place Claude Code exposes these numbers — hooks
//!   never receive them). Deliberately **no `session_id`**: rate limits
//!   are account-wide, not per-session, so this signal does not
//!   participate in the per-session fold at all. The module keeps exactly
//!   one [`Usage`] snapshot and the newest signal wins — the emitter is
//!   stateless and re-broadcasts on every statusline refresh, and an
//!   idempotent "overwrite with the latest" fold is what makes that
//!   harmless. Shown only in the usage popover ([`popovers::
//!   claude_usage`]); the bar never renders it.
//!
//! # The fold (state, not a snapshot — same shape as `columns.rs`)
//!
//! A `StatusChanged` signal is a delta ("this one session's status just
//! became X"), not the whole picture, so the worker keeps a [`Sessions`]
//! list and [`fold`]s each event into it, then ships the *whole* list on
//! every event. `columns.rs`'s module doc comment covers the general shape
//! of this pattern in more depth; the one new wrinkle here is that
//! `"ended"` doesn't update an entry, it deletes one — a session that ended
//! has nothing left to report, which is the same "not tracked" state as a
//! session this module has never heard from.
//!
//! Teaching note (why a `Vec`, not a `HashMap`): the icons are *positional* —
//! Jordan reads "the third one went red" — so the row has to be stable
//! across status changes. A `HashMap` has no order at all (its iteration
//! order is deliberately randomized per process), so a status change would
//! be free to shuffle the whole row. [`Sessions`] is therefore a plain
//! `Vec` in **first-seen order**: a status change rewrites an entry in
//! place and never moves it, and only the end of a session removes one. Linear
//! scan by id is the lookup, which is the right call at this size — Jordan
//! runs a handful of sessions, not thousands, and a `Vec` scan of ten
//! entries beats a hash of one string.
//!
//! # A session that ends without saying so
//!
//! `"ended"` comes from the `SessionEnd` hook, and that hook never runs when
//! the process is killed or its terminal is torn down. So the script also names
//! the process a session runs in (`ProcessChanged`), and the worker removes the
//! session when that process exits. `modules::agent_process` has the details,
//! late signals and resumed sessions included.
//!
//! There is deliberately no sweep that drops old entries: it would need a timer
//! that ticks whether or not anything changed, which is the poll CLAUDE.md
//! forbids, and a session that waits a day for Jordan is still a session. A
//! session whose script names no process (an older script, or one that is not
//! sure) stays until `"ended"` or a panel restart.

use std::path::PathBuf;
use std::time::Instant;

use iced::futures::channel::mpsc;
use iced::futures::{SinkExt, Stream};
use iced::Subscription;
use midgard::style::container::SessionStatus;
use zbus::{Connection, MatchRule, MessageStream};

use super::agent_process::{self, Event, Tracker, PROCESS_MEMBER};

/// The Claude Code module's own message type (Stage 7's per-module refactor
/// — see `modules::clock::Message` for the full teaching note). `main.rs`
/// nests this as `Message::ClaudeCode(claude::Message)` and delegates the
/// whole thing to [`ClaudeCode::update`] rather than matching the inner
/// variants itself.
#[derive(Debug, Clone)]
pub enum Message {
    /// A fresh session list from the D-Bus worker (the full folded picture,
    /// not a delta — see the module doc comment).
    Updated(Sessions),
    /// A fresh rate-limit snapshot from the same worker — a `UsageChanged`
    /// signal's body, already parsed. Unlike [`Message::Updated`] this *is*
    /// the whole picture on its own (one account-wide snapshot, no fold),
    /// so applying it is a plain overwrite: newest signal wins.
    UsageUpdated(Usage),
}

/// The object path `emit.sh` targets and this module listens on. Not a
/// service path in the UPower/iwd sense (nothing is *hosted* there) — it's
/// just the fixed address a broadcast signal claims to have come from.
const CLAUDE_CODE_PATH: &str = "/io/nodetwo/Midgard/ClaudeCode1";

/// The signal's interface. Versioned (`1`) per the D-Bus convention of
/// baking a revision number into a custom interface name, so a future
/// breaking change to the signal's argument shape can ship as `...1` +
/// `...2` coexisting rather than an in-place break.
///
/// Teaching note (no `.sender(...)` on the match rule built from this):
/// `busctl --user emit` doesn't request a well-known bus name before
/// emitting — it sends the signal from whatever transient unique name
/// (`:1.234`, different every invocation) the session bus hands its
/// short-lived connection. There is no stable sender to filter on, by
/// design (PLAN.md: "no bus-name ownership on either side") — the
/// interface + path + member triple is the whole identity of this signal.
const CLAUDE_CODE_INTERFACE: &str = "io.nodetwo.Midgard.ClaudeCode1";

/// The per-session status signal: `StatusChanged(session_id: s, status: s,
/// transcript_path: s)`.
const STATUS_MEMBER: &str = "StatusChanged";

/// The account-wide rate-limit signal: `UsageChanged(five_hour_pct: d,
/// five_hour_resets_at: t, seven_day_pct: d, seven_day_resets_at: t)`.
/// See the module doc comment's schema section for why it carries no
/// `session_id`.
const USAGE_MEMBER: &str = "UsageChanged";

/// One tracked session: the id the hook reports it under, and its last
/// known state.
///
/// [`SessionStatus`] is libmidgard's own enum (its agent looks and its status
/// dot take it), deliberately reused rather than mirrored locally — exactly as
/// `columns.rs` reuses `DashState`. The theme is the authority on what
/// states a session can be in, and a parallel enum here would be one
/// more thing to keep in sync.
///
/// `"ended"` has no variant in it — it doesn't produce a status, it removes
/// the entry entirely (see [`fold`]), so by the time anything reads a
/// `SessionStatus` out of [`Sessions`], "ended" has already happened and
/// left no trace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    /// The hook's `$CLAUDE_SESSION_ID` (a UUID). Never displayed on the bar
    /// — it is the key the fold rewrites entries by (the usage popover shows
    /// a shortened form of it as a row label).
    id: String,
    /// What that session is doing, as of its last `StatusChanged`.
    status: SessionStatus,
    /// The session's JSONL transcript file, from the signal's third
    /// argument. `None` until a signal actually carries one (a legacy
    /// two-argument emitter, or an empty-string payload) — and a later
    /// empty payload never *clears* a known path (see [`Sessions::set`]):
    /// the transcript's location never changes within a session, so the
    /// last known value is always the best one.
    transcript: Option<PathBuf>,
}

/// One session's usage-popover coordinates — what [`ClaudeCode::
/// usage_targets`] hands `popovers::claude_usage`'s fetch task: enough to
/// label a row (id + dot) and to find the transcript whose token totals the
/// row shows. Owned values, deliberately (the fetch runs as a detached
/// `Task` and can't borrow the panel).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageTarget {
    pub id: String,
    pub status: SessionStatus,
    pub transcript: Option<PathBuf>,
}

/// One account-wide rate-limit snapshot — a `UsageChanged` signal's body,
/// as of the moment Claude Code's statusline last refreshed. Two windows,
/// same shape each; `Copy` because it is four numbers, and handing the
/// popover its own copy is simpler than lending it a borrow across a
/// `view` boundary.
///
/// No timestamp field of its own: freshness is judged from
/// [`UsageWindow::resets_at`] (a reset in the past means the snapshot
/// predates it — see `popovers::claude_usage`), which is what lets the
/// stale case be detected at render time without this module ever reading
/// a clock.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Usage {
    pub five_hour: UsageWindow,
    pub seven_day: UsageWindow,
}

/// One rate-limit window's gauge: how much of it is used, and when it
/// resets.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UsageWindow {
    /// Used share of the window, `0.0..=100.0` as Claude Code reports it
    /// (already a percentage, not a fraction).
    pub used_pct: f64,
    /// Unix epoch seconds of the window's next reset.
    pub resets_at: u64,
}

/// Every session this module currently knows about, in **first-seen order**
/// (see the module doc comment for why order is load-bearing and why this
/// is a `Vec` rather than a map).
///
/// A newtype rather than a bare `Vec<Session>` so the ordering invariant
/// has somewhere to be documented and enforced: [`Sessions::set`] is the
/// only way to add or update an entry, and it appends rather than
/// reordering.
///
/// `PartialEq` is load-bearing, not a convenience derive: the worker
/// compares each freshly folded list against the last one it sent and
/// suppresses duplicates (same dedupe as `columns.rs`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sessions {
    entries: Vec<Session>,
}

impl Sessions {
    /// Sets one session's status: rewrites the existing entry **in place**
    /// (keeping its position in the row) or appends a new one at the end.
    /// A `Some` transcript updates the stored path; `None` (a legacy `ss`
    /// signal, or an empty-string payload) leaves whatever was already
    /// known — see [`Session::transcript`].
    fn set(&mut self, id: String, status: SessionStatus, transcript: Option<PathBuf>) {
        match self.entries.iter_mut().find(|session| session.id == id) {
            Some(session) => {
                session.status = status;
                if transcript.is_some() {
                    session.transcript = transcript;
                }
            }
            None => self.entries.push(Session {
                id,
                status,
                transcript,
            }),
        }
    }

    /// Drops a session entirely — its icon disappears and everything to its
    /// right shifts left. Removing an id that isn't tracked is a no-op.
    fn remove(&mut self, id: &str) {
        self.entries.retain(|session| session.id != id);
    }

    /// Seeds one entry directly: test-only, for tests in other modules that
    /// need a populated list (the fields are private).
    #[cfg(test)]
    pub(crate) fn seed(&mut self, id: &str, status: SessionStatus) {
        self.set(id.to_string(), status, None);
    }

    /// The tracked status of a session, if any — [`fold`]'s
    /// `"subagent-done"` arm reads this to decide whether the stray
    /// post-turn signal should do anything at all, without reaching past
    /// `Sessions` into `entries` itself.
    fn status_of(&self, id: &str) -> Option<SessionStatus> {
        self.entries
            .iter()
            .find(|session| session.id == id)
            .map(|session| session.status)
    }
}

/// Claude Code module state: the last session list and the last rate-limit
/// snapshot the worker pushed.
///
/// Unlike `Battery`/`Network`, there's no separate `present` flag: an empty
/// session list already means "render nothing," whatever the reason (no
/// signal ever received, or every session ended cleanly). *Settled* sessions
/// still render: a "done" or "idle" icon is information Jordan asked for.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ClaudeCode {
    /// The row, in first-seen order.
    sessions: Sessions,
    /// The last rate-limit snapshot the worker pushed, if any ever arrived
    /// — deliberately separate from the per-session map (rate limits are
    /// account-wide; see the module doc comment's schema section). `None`
    /// until the first `UsageChanged` signal, which is the same "no signal
    /// yet renders nothing" contract the session list follows: a Claude
    /// Code config with no statusline wired simply never populates this.
    usage: Option<Usage>,
}

impl ClaudeCode {
    /// Folds one of this module's messages into its state. `main.rs`'s
    /// `Panel::update` unwraps the outer `Message::ClaudeCode(..)` and
    /// hands the inner value straight here, so all of this module's
    /// update logic lives in this file rather than being spread across
    /// match arms in `main.rs` (the per-module refactor's whole point).
    pub fn update(&mut self, message: Message) {
        match message {
            Message::Updated(sessions) => {
                self.sessions = sessions;
            }
            // Newest snapshot wins, unconditionally — the emitter is
            // stateless and rebroadcasts on every statusline refresh, so
            // this arm has to be an idempotent overwrite (see the module
            // doc comment's schema section).
            Message::UsageUpdated(usage) => self.usage = Some(usage),
        }
    }

    /// The status of every tracked session, in first-seen order: what
    /// `modules::agents` draws. Empty means this agent has nothing on the bar.
    pub fn statuses(&self) -> impl Iterator<Item = SessionStatus> + '_ {
        self.sessions.entries.iter().map(|session| session.status)
    }

    /// The last rate-limit snapshot, for the usage popover — a copy, not a
    /// borrow, for the same detached-render reason as [`Self::
    /// usage_targets`]'s owned values. `None` means no `UsageChanged`
    /// signal has ever arrived (no statusline wired, or no API response
    /// yet this session) and the popover simply omits its gauges.
    pub fn usage(&self) -> Option<Usage> {
        self.usage
    }

    /// One usage-popover row request per tracked session, in row order:
    /// the id, its current dot, and the transcript file to sum usage from
    /// (`None` renders as that row's quiet "no usage data" state). Snapshot
    /// semantics — `popovers::claude_usage`'s fetch task owns the returned
    /// values, so a session list that changes while the read is in flight
    /// simply makes the popover show the moment the click happened, which
    /// is what a click-driven readout should do.
    pub fn usage_targets(&self) -> Vec<UsageTarget> {
        self.sessions
            .entries
            .iter()
            .map(|session| UsageTarget {
                id: session.id.clone(),
                status: session.status,
                transcript: session.transcript.clone(),
            })
            .collect()
    }

    /// The signal feed. `Subscription::run` keys on the *function pointer*, so
    /// the worker is started once and survives every recomputation of
    /// `Panel::subscription`, and the two agents' workers are two different
    /// subscriptions although their bodies are nearly the same.
    pub fn subscription(&self) -> Subscription<Message> {
        Subscription::run(claude_code_stream)
    }
}

/// Folds one `StatusChanged` event into the session list.
///
/// `"ended"` removes the entry outright rather than setting it to some
/// "ended" variant — a session with no entry and a session that reported
/// `"ended"` must render identically (as nothing), and deleting the entry
/// is what makes that true for free instead of needing the view to filter
/// out an `Ended` state on every render.
///
/// An unrecognized `status` string (a future hook revision, a typo in a
/// hand-edited `settings.json` command) is ignored — the entry, if any,
/// keeps its last *known* value rather than being overwritten with
/// something this module can't render, and an unknown session isn't
/// conjured into existence by a status nobody can draw. Pure function of
/// its arguments (no D-Bus, no clock), which is what makes it
/// unit-testable below without a bus.
///
/// The wire's vocabulary is frozen with `contrib/claude-code/emit.sh`:
/// `working` (Claude is generating), `subagent` (subagents are running
/// under this session), `subagent-done` (one subagent finished — see below),
/// `attention` (blocked on Jordan), `done` (finished, awaiting review — the
/// `Stop` hook), `idle` (session open, nothing happening — the
/// `SessionStart` hook), `ended` (gone).
///
/// `"subagent-done"` is folded *conditionally*, unlike every other status:
/// it only rewrites the entry when the session's current status is
/// [`SessionStatus::Subagents`], flipping it back to [`SessionStatus::
/// Working`]; against any other current status (or no tracked session at
/// all) it is a no-op — the entry, if any, keeps whatever it already had.
/// This is the fix for a stuck-amber dot: `SubagentStop` fires whenever a
/// background subagent completes, which can happen *after* the turn's own
/// `Stop` has already reported `"done"` — a long-running `Task` call can
/// easily outlive the main loop that spawned it. Under the old scheme
/// (`SubagentStop` emitting plain `"working"`, folded unconditionally like
/// every other status) that late signal would stomp a `Done`/`Idle`/
/// `Attention` dot back to amber with nothing left to ever correct it — the
/// last-writer-wins fold has no way to tell "the turn is still running" from
/// "a stray straggler finished minutes later." Gating the rewrite on the
/// *current* status recovers the one case where the old unconditional fold
/// was actually right — a subagent finishing **mid-turn**, while the dot is
/// still violet, must still flip it back to amber so Jordan sees the main
/// loop resume — while making every post-turn case (dot already blue, green,
/// or red) inert. See `contrib/claude-code/emit.sh` and
/// `settings.hooks.json.example` for the hook-side half of this schema
/// change; an un-updated hook config emitting the old `SubagentStop ->
/// "working"` still folds unconditionally via the `"working"` arm below, so
/// nothing breaks for a config that hasn't picked up `"subagent-done"` yet.
///
/// `transcript` is the signal's third argument with `""` already mapped to
/// `None` by the caller — the empty string is the emitter's "I had no
/// payload to read", not a real path. The `"subagent-done"` rewrite goes
/// through [`Sessions::set`] exactly like every other status so a transcript
/// path arriving on this signal is captured the same way — there's no
/// reason for this one arm to skip the usage-popover bookkeeping the others
/// get for free.
fn fold(sessions: &mut Sessions, session_id: String, status: &str, transcript: Option<PathBuf>) {
    match status {
        "working" => sessions.set(session_id, SessionStatus::Working, transcript),
        "subagent" => sessions.set(session_id, SessionStatus::Subagents, transcript),
        "subagent-done" => {
            if sessions.status_of(&session_id) == Some(SessionStatus::Subagents) {
                sessions.set(session_id, SessionStatus::Working, transcript);
            }
        }
        "attention" => sessions.set(session_id, SessionStatus::Attention, transcript),
        "done" => sessions.set(session_id, SessionStatus::Done, transcript),
        "idle" => sessions.set(session_id, SessionStatus::Idle, transcript),
        "ended" => sessions.remove(&session_id),
        _ => {}
    }
}

/// Parses a `UsageChanged` message's body into a [`Usage`] snapshot, or
/// `None` for anything that doesn't match the declared `dtdt` signature (a
/// hand-typed `busctl` call with the wrong types) — the same skip-don't-die
/// posture as the `StatusChanged` body parse in [`watch_claude_code`].
///
/// A free function taking the [`zbus::Message`] itself (rather than four
/// loose floats and ints) so the tests below can exercise the *real* parse,
/// wrong-body rejection included, against messages built with
/// [`zbus::Message::signal`] — no bus required: a `Message` is just a
/// serialized frame, and building one is pure.
fn parse_usage(message: &zbus::Message) -> Option<Usage> {
    let (five_hour_pct, five_hour_resets_at, seven_day_pct, seven_day_resets_at) =
        message.body().deserialize::<(f64, u64, f64, u64)>().ok()?;
    Some(Usage {
        five_hour: UsageWindow {
            used_pct: five_hour_pct,
            resets_at: five_hour_resets_at,
        },
        seven_day: UsageWindow {
            used_pct: seven_day_pct,
            resets_at: seven_day_resets_at,
        },
    })
}

/// Builds the async stream the subscription runs. See `battery.rs`'s
/// `battery_stream` for the full bridge teaching note (the channel, the
/// runtime it runs on). Every failure path here — no session bus, the
/// match rule failing to register, the message stream ending — funnels
/// into "send the hidden/default state, worker ends quietly," same
/// contract as every other module: the panel never goes down because
/// Claude Code hooks aren't wired up (or haven't fired yet).
fn claude_code_stream() -> impl Stream<Item = Message> {
    iced::stream::channel(8, async |mut sender: mpsc::Sender<Message>| {
        if watch_claude_code(&mut sender).await.is_err() {
            let _ = sender.send(Message::Updated(Sessions::default())).await;
        }
    })
}

/// The worker proper: register the match rule, then fold and re-ship the
/// session list on every matching signal, forever.
///
/// Unlike `columns.rs`'s niri socket, there's no reconnect-with-backoff
/// loop here — a lost session-bus connection is a rare, session-ending
/// event (on par with the desktop session itself dying), not something
/// this module retries through, matching `battery`/`network`/`media`'s
/// "one connection attempt, worker ends quietly on loss" shape rather than
/// `columns`' "keep trying" one.
async fn watch_claude_code(sender: &mut mpsc::Sender<Message>) -> zbus::Result<()> {
    // Session bus: Claude Code hooks are per-user processes (`emit.sh` runs
    // as Jordan, from Jordan's terminal), not a system service — same
    // reasoning as `media.rs`'s MPRIS players.
    let connection = Connection::session().await?;

    // Teaching note (`MatchRule`, not a proxy): see the module doc comment
    // for why a proxy doesn't fit here. `msg_type(Signal)` restricts the
    // rule to signals (as opposed to method calls/returns/errors, which
    // share the same bus but are irrelevant here); `path` + `interface`
    // narrow it to this module's broadcasts. No `.sender(...)` — see
    // `CLAUDE_CODE_INTERFACE`'s doc comment.
    //
    // Deliberately no `.member(...)`, because the interface carries more than
    // one signal: one interface-wide rule feeding
    // one worker that dispatches on the member name reads better here than
    // several parallel rule/stream/loop stacks that would differ only in their
    // body types — and a match rule is the bus-side filter anyway, so the
    // only messages reaching the dispatch below are this interface's own.
    let rule = MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .path(CLAUDE_CODE_PATH)?
        .interface(CLAUDE_CODE_INTERFACE)?
        .build();

    // `for_match_rule` registers the rule with the bus and returns a
    // `Stream` of every message matching it — filtered bus-side, so this
    // task is never woken for a signal it doesn't care about. `Some(8)`
    // matches every other worker's channel capacity in this crate; nothing
    // about this signal's volume calls for a different number.
    let mut signals = MessageStream::for_match_rule(rule, &connection, Some(8)).await?;

    follow(&mut signals, sender).await;
    Ok(())
}

/// The worker's loop: folds every signal, and every session that is over, into
/// the list and ships it. Takes the signals as any stream, so the tests can run
/// this very loop without a bus. Returns when the stream or the receiving side
/// is gone.
async fn follow<S>(signals: &mut S, sender: &mut mpsc::Sender<Message>)
where
    S: Stream<Item = zbus::Result<zbus::Message>> + Unpin,
{
    // The processes behind the sessions, so that a session leaves the row when
    // its process exits (see `modules::agent_process`).
    let mut processes = Tracker::default();
    let mut sessions = Sessions::default();
    // Dedupe against the last sent value — cheap, and it means a hook
    // double-firing (or a session re-reporting the status it already has)
    // doesn't wake the UI for a no-op. Not load-bearing the way
    // `columns.rs`'s dedupe is (there's no property-cache warm-fire or
    // title-spam source here to suppress) — just free correctness reusing
    // a pattern this crate already has.
    let mut last_sent: Option<Sessions> = None;
    // The usage snapshot's own dedupe, and here it *is* load-bearing:
    // `statusline.sh` re-emits on every statusline refresh (throttled to
    // roughly 300 ms while Claude is generating), and the numbers only
    // actually move once per API response — so most of those signals are
    // exact repeats this suppression keeps off the UI thread.
    let mut last_usage: Option<Usage> = None;

    loop {
        let message = match processes.next(signals).await {
            // A frame that failed to arrive cleanly never gets this far, and
            // the match rule already guarantees the interface and the path, so
            // the member name is the only thing left to look at.
            Event::Signal(message) => message,
            Event::Over(ids) => {
                for id in ids {
                    sessions.remove(&id);
                }
                if !ship(&sessions, &mut last_sent, sender).await {
                    return;
                }
                continue;
            }
            // The session bus connection itself is gone. Rare, and not
            // retried; the worker ends quietly like `battery`'s and
            // `network`'s. Sessions on screen at that moment stay there until
            // the panel restarts.
            Event::Closed => return,
        };

        // Dispatch on the member name — the one branch point the widened
        // match rule buys. An unknown member (a future signal this build
        // predates) is skipped, same posture as an unknown status string in
        // `fold`.
        let header = message.header();
        let member = header.member().map(|member| member.as_str());

        if member == Some(USAGE_MEMBER) {
            let Some(usage) = parse_usage(&message) else {
                continue;
            };
            if last_usage == Some(usage) {
                continue;
            }
            if sender.send(Message::UsageUpdated(usage)).await.is_err() {
                return;
            }
            last_usage = Some(usage);
            continue;
        }

        if member == Some(PROCESS_MEMBER) {
            let Some((session_id, process)) = agent_process::parse(&message) else {
                continue;
            };
            if processes.report(&session_id, process, Instant::now()) {
                sessions.remove(&session_id);
                if !ship(&sessions, &mut last_sent, sender).await {
                    return;
                }
            }
            continue;
        }
        if member != Some(STATUS_MEMBER) {
            continue;
        }

        // The signal's signature is `sss` (`session_id`, `status`,
        // `transcript_path`) per the bus schema — with the original
        // two-argument `ss` still accepted so a not-yet-updated `emit.sh`
        // keeps its status dots (it merely reports no transcript). Any
        // other body (a hand-typed `busctl` call with the wrong types) is
        // skipped the same way a malformed niri event line is in
        // `columns.rs`: keep the session alive rather than tearing the
        // whole worker down over one bad payload.
        let body = message.body();
        let (session_id, status, transcript) = match body.deserialize::<(String, String, String)>()
        {
            Ok((session_id, status, transcript)) => (session_id, status, transcript),
            Err(_) => match body.deserialize::<(String, String)>() {
                Ok((session_id, status)) => (session_id, status, String::new()),
                Err(_) => continue,
            },
        };
        if processes.is_late(&session_id, Instant::now()) {
            continue;
        }
        if status == "ended" {
            processes.forget(&session_id);
        }
        // `""` is the emitter's "no payload to read", not a path.
        let transcript = (!transcript.is_empty()).then(|| PathBuf::from(transcript));

        fold(&mut sessions, session_id, &status, transcript);

        if !ship(&sessions, &mut last_sent, sender).await {
            return;
        }
    }
}

/// Sends the list to the panel unless it is the one sent last. Returns `false`
/// when the receiving side is gone (subscription dropped).
async fn ship(
    sessions: &Sessions,
    last_sent: &mut Option<Sessions>,
    sender: &mut mpsc::Sender<Message>,
) -> bool {
    if last_sent.as_ref() == Some(sessions) {
        return true;
    }
    if sender
        .send(Message::Updated(sessions.clone()))
        .await
        .is_err()
    {
        return false;
    }
    *last_sent = Some(sessions.clone());
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// These are broadcast signals: a name that differs by one character
    /// fails silently, so both halves are pinned here.
    #[test]
    fn the_signals_are_heard_on_the_midgard_names() {
        assert_eq!(CLAUDE_CODE_PATH, "/io/nodetwo/Midgard/ClaudeCode1");
        assert_eq!(CLAUDE_CODE_INTERFACE, "io.nodetwo.Midgard.ClaudeCode1");
    }

    #[test]
    fn every_contrib_script_emit_uses_the_names_the_panel_listens_on() {
        let expected = format!("busctl --user emit {CLAUDE_CODE_PATH} {CLAUDE_CODE_INTERFACE} ");
        for script in [
            include_str!("../../contrib/claude-code/emit.sh"),
            include_str!("../../contrib/claude-code/statusline.sh"),
        ] {
            let emits = script.matches("busctl --user emit ").count();
            assert!(emits > 0, "the script emits nothing");
            assert_eq!(script.matches(&expected).count(), emits);
        }
    }

    /// Transcript-less fold — the shape every pre-usage-popover test in
    /// this module was written against, kept as a shim so those tests read
    /// as the status-fold tests they are. The transcript argument's own
    /// behavior is covered separately below.
    fn fold(sessions: &mut Sessions, session_id: String, status: &str) {
        super::fold(sessions, session_id, status, None);
    }

    /// The statuses in the row, in order — what the dots actually look
    /// like, minus the ids nobody sees.
    fn statuses(sessions: &Sessions) -> Vec<SessionStatus> {
        sessions
            .entries
            .iter()
            .map(|session| session.status)
            .collect()
    }

    /// The ids in the row, in order — the ordering assertions' subject.
    fn ids(sessions: &Sessions) -> Vec<&str> {
        sessions
            .entries
            .iter()
            .map(|session| session.id.as_str())
            .collect()
    }

    // -- the fold ----------------------------------------------------------

    #[test]
    fn fold_maps_every_wire_status_to_its_dot() {
        // The frozen wire vocabulary, one string per theme variant.
        for (wire, expected) in [
            ("working", SessionStatus::Working),
            ("subagent", SessionStatus::Subagents),
            ("attention", SessionStatus::Attention),
            ("done", SessionStatus::Done),
            ("idle", SessionStatus::Idle),
        ] {
            let mut sessions = Sessions::default();
            fold(&mut sessions, "a".to_string(), wire);
            assert_eq!(statuses(&sessions), vec![expected], "wire status {wire:?}");
        }
    }

    #[test]
    fn fold_rewrites_a_known_session_in_place() {
        let mut sessions = Sessions::default();
        fold(&mut sessions, "a".to_string(), "idle");
        fold(&mut sessions, "a".to_string(), "working");
        fold(&mut sessions, "a".to_string(), "done");

        // One session, not three — the id is the key.
        assert_eq!(ids(&sessions), vec!["a"]);
        assert_eq!(statuses(&sessions), vec![SessionStatus::Done]);
    }

    #[test]
    fn fold_ended_removes_the_session() {
        let mut sessions = Sessions::default();
        fold(&mut sessions, "a".to_string(), "working");
        assert_eq!(ids(&sessions), vec!["a"]);

        fold(&mut sessions, "a".to_string(), "ended");
        assert!(sessions.entries.is_empty());
    }

    #[test]
    fn fold_ending_an_unknown_session_is_a_no_op() {
        let mut sessions = Sessions::default();
        fold(&mut sessions, "never-seen".to_string(), "ended");
        assert!(sessions.entries.is_empty());
    }

    #[test]
    fn fold_ignores_unrecognized_status_strings() {
        let mut sessions = Sessions::default();
        // A future hook revision (or a typo) sending a status this module
        // doesn't know: the session is left untracked rather than getting
        // a guessed-at dot color.
        fold(&mut sessions, "a".to_string(), "compacting");
        assert!(sessions.entries.is_empty());

        // Same, but for an already-tracked session: the last known-good
        // status survives rather than being clobbered.
        fold(&mut sessions, "a".to_string(), "working");
        fold(&mut sessions, "a".to_string(), "compacting");
        assert_eq!(statuses(&sessions), vec![SessionStatus::Working]);
    }

    #[test]
    fn fold_subagent_done_while_subagents_flips_to_working() {
        // The mid-turn case this status still has to get right: a subagent
        // finishes while the dot is violet, and the main loop resumes.
        let mut sessions = Sessions::default();
        fold(&mut sessions, "a".to_string(), "subagent");
        fold(&mut sessions, "a".to_string(), "subagent-done");
        assert_eq!(statuses(&sessions), vec![SessionStatus::Working]);
    }

    #[test]
    fn fold_subagent_done_while_done_is_a_no_op() {
        // The stuck-dot case this status exists to fix: a background
        // subagent outlives the turn's own `Stop`, so `SubagentStop` fires
        // after the dot has already gone blue. The stray signal must not
        // stomp it back to amber.
        let mut sessions = Sessions::default();
        fold(&mut sessions, "a".to_string(), "working");
        fold(&mut sessions, "a".to_string(), "done");
        fold(&mut sessions, "a".to_string(), "subagent-done");
        assert_eq!(statuses(&sessions), vec![SessionStatus::Done]);
    }

    #[test]
    fn fold_subagent_done_while_idle_or_attention_is_a_no_op() {
        let mut sessions = Sessions::default();
        fold(&mut sessions, "a".to_string(), "idle");
        fold(&mut sessions, "a".to_string(), "subagent-done");
        assert_eq!(statuses(&sessions), vec![SessionStatus::Idle]);

        let mut sessions = Sessions::default();
        fold(&mut sessions, "a".to_string(), "attention");
        fold(&mut sessions, "a".to_string(), "subagent-done");
        assert_eq!(statuses(&sessions), vec![SessionStatus::Attention]);
    }

    #[test]
    fn fold_subagent_done_for_an_unknown_session_creates_no_entry() {
        let mut sessions = Sessions::default();
        fold(&mut sessions, "never-seen".to_string(), "subagent-done");
        assert!(sessions.entries.is_empty());
    }

    #[test]
    fn fold_legacy_subagent_stop_working_still_flips_the_dot() {
        // Backwards compatibility: an un-updated hook config still emits
        // plain `"working"` from `SubagentStop` (the pre-schema-change
        // wiring), and that must keep folding unconditionally through the
        // `"working"` arm — same as any other `"working"` signal, whatever
        // the session's current status.
        let mut sessions = Sessions::default();
        fold(&mut sessions, "a".to_string(), "subagent");
        fold(&mut sessions, "a".to_string(), "working");
        assert_eq!(statuses(&sessions), vec![SessionStatus::Working]);
    }

    // -- the transcript path -----------------------------------------------

    #[test]
    fn a_signal_with_a_transcript_records_it() {
        let mut sessions = Sessions::default();
        super::fold(
            &mut sessions,
            "a".to_string(),
            "working",
            Some(PathBuf::from("/t/a.jsonl")),
        );
        assert_eq!(
            sessions.entries[0].transcript,
            Some(PathBuf::from("/t/a.jsonl"))
        );
    }

    #[test]
    fn a_transcriptless_signal_keeps_the_known_path() {
        // A legacy `ss` emitter (or an empty-payload hook run) reporting a
        // later status must not erase the path an earlier signal delivered
        // — the transcript's location never changes within a session.
        let mut sessions = Sessions::default();
        super::fold(
            &mut sessions,
            "a".to_string(),
            "working",
            Some(PathBuf::from("/t/a.jsonl")),
        );
        super::fold(&mut sessions, "a".to_string(), "done", None);
        assert_eq!(statuses(&sessions), vec![SessionStatus::Done]);
        assert_eq!(
            sessions.entries[0].transcript,
            Some(PathBuf::from("/t/a.jsonl"))
        );
    }

    #[test]
    fn fold_subagent_done_still_records_a_transcript_when_it_rewrites() {
        // The Subagents -> Working rewrite goes through `Sessions::set` like
        // every other status, so a transcript path riding along on this
        // signal must still be captured, not dropped because this arm is
        // conditional.
        let mut sessions = Sessions::default();
        super::fold(&mut sessions, "a".to_string(), "subagent", None);
        super::fold(
            &mut sessions,
            "a".to_string(),
            "subagent-done",
            Some(PathBuf::from("/t/a.jsonl")),
        );
        assert_eq!(statuses(&sessions), vec![SessionStatus::Working]);
        assert_eq!(
            sessions.entries[0].transcript,
            Some(PathBuf::from("/t/a.jsonl"))
        );
    }

    #[test]
    fn usage_targets_snapshot_the_row_in_order() {
        let mut claude = ClaudeCode::default();
        let mut sessions = Sessions::default();
        super::fold(
            &mut sessions,
            "a".to_string(),
            "working",
            Some(PathBuf::from("/t/a.jsonl")),
        );
        super::fold(&mut sessions, "b".to_string(), "idle", None);
        claude.update(Message::Updated(sessions));

        let targets = claude.usage_targets();
        assert_eq!(targets.len(), 2);
        assert_eq!(targets[0].id, "a");
        assert_eq!(targets[0].status, SessionStatus::Working);
        assert_eq!(targets[0].transcript, Some(PathBuf::from("/t/a.jsonl")));
        assert_eq!(targets[1].id, "b");
        assert_eq!(targets[1].transcript, None);
    }

    // -- the usage snapshot ------------------------------------------------

    /// A `UsageChanged` frame with the given body, built without a bus —
    /// see [`parse_usage`]'s doc comment for why this is possible.
    fn usage_signal<B>(body: &B) -> zbus::Message
    where
        B: serde::ser::Serialize + zbus::zvariant::DynamicType,
    {
        zbus::Message::signal(CLAUDE_CODE_PATH, CLAUDE_CODE_INTERFACE, USAGE_MEMBER)
            .expect("valid signal coordinates")
            .build(body)
            .expect("serializable body")
    }

    #[test]
    fn parse_usage_reads_the_dtdt_body() {
        let message = usage_signal(&(23.5f64, 1_738_425_600u64, 41.2f64, 1_738_857_600u64));
        let usage = parse_usage(&message).expect("a well-formed body");
        assert_eq!(usage.five_hour.used_pct, 23.5);
        assert_eq!(usage.five_hour.resets_at, 1_738_425_600);
        assert_eq!(usage.seven_day.used_pct, 41.2);
        assert_eq!(usage.seven_day.resets_at, 1_738_857_600);
    }

    #[test]
    fn parse_usage_rejects_a_mistyped_body() {
        // A hand-typed `busctl` call with the wrong signature — strings
        // where numbers belong, or too few arguments — parses to `None`
        // (skipped by the worker), never to a garbage snapshot.
        assert_eq!(parse_usage(&usage_signal(&("23.5", "soon"))), None);
        assert_eq!(parse_usage(&usage_signal(&(23.5f64, 1u64))), None);
    }

    #[test]
    fn a_usage_update_overwrites_the_snapshot() {
        let mut claude = ClaudeCode::default();
        assert_eq!(claude.usage(), None);

        let first = Usage {
            five_hour: UsageWindow {
                used_pct: 10.0,
                resets_at: 100,
            },
            seven_day: UsageWindow {
                used_pct: 20.0,
                resets_at: 200,
            },
        };
        claude.update(Message::UsageUpdated(first));
        assert_eq!(claude.usage(), Some(first));

        // Newest wins — the fold is a plain overwrite, no merging.
        let second = Usage {
            five_hour: UsageWindow {
                used_pct: 12.5,
                resets_at: 150,
            },
            ..first
        };
        claude.update(Message::UsageUpdated(second));
        assert_eq!(claude.usage(), Some(second));
    }

    #[test]
    fn usage_alone_does_not_put_the_module_on_the_bar() {
        // Rate limits are popover data: a snapshot with no tracked
        // sessions must not conjure the island (or its trigger) into
        // existence.
        let mut claude = ClaudeCode::default();
        claude.update(Message::UsageUpdated(Usage {
            five_hour: UsageWindow {
                used_pct: 50.0,
                resets_at: 100,
            },
            seven_day: UsageWindow {
                used_pct: 50.0,
                resets_at: 200,
            },
        }));
        assert!(claude.statuses().next().is_none());
    }

    // -- ordering ----------------------------------------------------------

    #[test]
    fn sessions_render_in_first_seen_order() {
        let mut sessions = Sessions::default();
        fold(&mut sessions, "c".to_string(), "idle");
        fold(&mut sessions, "a".to_string(), "idle");
        fold(&mut sessions, "b".to_string(), "idle");

        // Insertion order, emphatically *not* sorted by id.
        assert_eq!(ids(&sessions), vec!["c", "a", "b"]);
    }

    #[test]
    fn a_status_change_never_reorders_the_row() {
        let mut sessions = Sessions::default();
        fold(&mut sessions, "a".to_string(), "idle");
        fold(&mut sessions, "b".to_string(), "idle");
        fold(&mut sessions, "c".to_string(), "idle");

        // The middle session cycles through every other state; its dot must
        // stay the middle dot throughout, because Jordan reads the row
        // positionally ("the second one needs me").
        for status in ["working", "subagent", "attention", "done", "idle"] {
            fold(&mut sessions, "b".to_string(), status);
            assert_eq!(ids(&sessions), vec!["a", "b", "c"], "after {status:?}");
        }
    }

    #[test]
    fn ending_a_session_closes_the_row_up_around_it() {
        let mut sessions = Sessions::default();
        fold(&mut sessions, "a".to_string(), "working");
        fold(&mut sessions, "b".to_string(), "attention");
        fold(&mut sessions, "c".to_string(), "done");

        fold(&mut sessions, "b".to_string(), "ended");
        assert_eq!(ids(&sessions), vec!["a", "c"]);
        assert_eq!(
            statuses(&sessions),
            vec![SessionStatus::Working, SessionStatus::Done]
        );

        // A session that comes back after ending is a *new* arrival: it
        // goes to the end of the row, not back to the middle.
        fold(&mut sessions, "b".to_string(), "idle");
        assert_eq!(ids(&sessions), vec!["a", "c", "b"]);
    }

    // -- presence ----------------------------------------------------------

    #[test]
    fn settled_sessions_still_render() {
        // The behavioral break from the old aggregate pill: `done` and
        // `idle` used to reduce to "show nothing". They are dots now.
        let mut claude = ClaudeCode::default();
        assert!(claude.statuses().next().is_none());

        let mut sessions = Sessions::default();
        fold(&mut sessions, "a".to_string(), "idle");
        fold(&mut sessions, "b".to_string(), "done");
        claude.update(Message::Updated(sessions));
        assert!(claude.statuses().next().is_some());
    }

    #[test]
    fn an_empty_row_renders_nothing() {
        let mut claude = ClaudeCode::default();
        let mut sessions = Sessions::default();
        fold(&mut sessions, "a".to_string(), "working");
        claude.update(Message::Updated(sessions.clone()));
        assert!(claude.statuses().next().is_some());

        fold(&mut sessions, "a".to_string(), "ended");
        claude.update(Message::Updated(sessions));
        assert!(claude.statuses().next().is_none());
    }

    // -- the worker, with real processes -----------------------------------

    use crate::modules::agent_process::testing::{
        self, agent, assert_private_bus, block_on, next_where, process_body, FakeAgent,
    };

    /// The running worker loop, with the test in the place of the bus.
    struct Worker {
        bus: mpsc::UnboundedSender<zbus::Result<zbus::Message>>,
        shipped: mpsc::Receiver<Message>,
    }

    impl Worker {
        fn start() -> Self {
            let (bus, mut signals) = mpsc::unbounded();
            let (mut sender, shipped) = mpsc::channel(8);
            tokio::spawn(async move { follow(&mut signals, &mut sender).await });
            Self { bus, shipped }
        }

        fn send<B>(&self, member: &str, body: &B)
        where
            B: serde::ser::Serialize + zbus::zvariant::DynamicType,
        {
            let message = testing::signal(CLAUDE_CODE_PATH, CLAUDE_CODE_INTERFACE, member, body);
            self.bus
                .unbounded_send(Ok(message))
                .expect("a running worker");
        }

        fn status(&self, id: &str, status: &str) {
            self.send(STATUS_MEMBER, &(id, status, ""));
        }

        fn process(&self, id: &str, agent: &FakeAgent) {
            self.send(PROCESS_MEMBER, &process_body(id, agent.process()));
        }

        /// Waits until the row holds exactly these sessions.
        async fn row(&mut self, wanted: &[&str]) {
            next_where(
                &mut self.shipped,
                |message| matches!(message, Message::Updated(sessions) if ids(sessions) == wanted),
            )
            .await;
        }
    }

    #[test]
    fn a_killed_session_leaves_and_a_quiet_one_stays() {
        block_on(async {
            let mut worker = Worker::start();
            let (mut killed, quiet) = (agent(), agent());
            worker.process("killed", &killed);
            worker.status("killed", "working");
            worker.process("quiet", &quiet);
            worker.status("quiet", "attention");
            worker.row(&["killed", "quiet"]).await;

            killed.kill();
            worker.row(&["quiet"]).await;
        });
    }

    #[test]
    fn a_session_without_a_process_stays_as_before() {
        // An older script sends `sss`, or even `ss`, and nothing else.
        block_on(async {
            let mut worker = Worker::start();
            let mut other = agent();
            worker.status("old", "working");
            worker.send(STATUS_MEMBER, &("older", "idle"));
            worker.process("new", &other);
            worker.status("new", "idle");
            worker.row(&["old", "older", "new"]).await;

            other.kill();
            worker.row(&["old", "older"]).await;
            worker.status("old", "ended");
            worker.row(&["older"]).await;
        });
    }

    #[test]
    fn a_status_that_outlived_its_agent_does_not_bring_the_session_back() {
        block_on(async {
            let mut worker = Worker::start();
            let (mut first, second) = (agent(), agent());
            worker.process("a", &first);
            worker.status("a", "working");
            worker.row(&["a"]).await;
            first.kill();
            worker.row(&[]).await;

            // The straggler, and a session that shows it was dealt with.
            worker.status("a", "done");
            worker.status("b", "idle");
            worker.row(&["b"]).await;

            // A resume names the new process first.
            worker.process("a", &second);
            worker.status("a", "idle");
            worker.row(&["b", "a"]).await;
        });
    }

    #[test]
    fn a_session_whose_process_is_already_gone_never_stays() {
        block_on(async {
            let mut worker = Worker::start();
            let mut gone = agent();
            let body = process_body("a", gone.process());
            gone.kill();
            // The status first, as if the two signals had overtaken each other.
            worker.status("a", "working");
            worker.row(&["a"]).await;
            worker.send(PROCESS_MEMBER, &body);
            worker.row(&[]).await;
        });
    }

    #[test]
    fn a_session_resumed_after_ended_leaves_with_its_new_process() {
        // `/clear` and `/resume` end a session while its process lives on.
        block_on(async {
            let mut worker = Worker::start();
            let (first, mut second) = (agent(), agent());
            worker.process("a", &first);
            worker.status("a", "idle");
            worker.row(&["a"]).await;
            worker.status("a", "ended");
            worker.row(&[]).await;

            worker.process("a", &second);
            worker.status("a", "working");
            worker.row(&["a"]).await;
            second.kill();
            worker.row(&[]).await;
        });
    }

    #[test]
    fn a_session_that_goes_on_without_a_process_survives_its_old_one() {
        block_on(async {
            let mut worker = Worker::start();
            let mut old = agent();
            worker.process("a", &old);
            worker.status("a", "idle");
            worker.row(&["a"]).await;
            worker.status("a", "ended");
            worker.row(&[]).await;

            // It goes on where the script names no process. `b` shows when the
            // exit of the old process was handled.
            worker.status("a", "working");
            worker.process("b", &old);
            worker.status("b", "idle");
            worker.row(&["a", "b"]).await;
            old.kill();
            worker.row(&["a"]).await;

            // Its signals still count.
            worker.status("a", "ended");
            worker.row(&[]).await;
        });
    }

    #[test]
    fn a_signal_from_a_newer_script_is_skipped() {
        block_on(async {
            let mut worker = Worker::start();
            worker.send("SomethingNew", &("a", 1u32));
            worker.send(PROCESS_MEMBER, &("a", "not a pid"));
            worker.status("b", "idle");
            worker.row(&["b"]).await;
        });
    }

    // The shipped script, the real `busctl` and the real subscription worker:
    //
    //     dbus-run-session -- cargo test --bin hlidskjalf -- --ignored a_killed_session_leaves_over
    #[test]
    #[ignore = "needs a private session bus — see the comment above"]
    fn a_killed_session_leaves_over_a_real_bus() {
        assert_private_bus();
        block_on(async {
            let (mut sender, mut shipped) = mpsc::channel(8);
            tokio::spawn(async move { watch_claude_code(&mut sender).await });
            let shown = |wanted: usize| move |message: &Message| matches!(message, Message::Updated(sessions) if ids(sessions).len() == wanted);

            // The agent runs before the panel listens, so it reports until the
            // panel has heard it, as a session does with its later signals.
            let mut agent = FakeAgent::start("claude", "", false);
            let script = testing::script("claude-code", "emit.sh idle");
            let report = format!(r#"printf '%s' '{{"session_id":"a"}}' | {script}"#);
            loop {
                agent.run(&report);
                let heard = next_where(&mut shipped, shown(1));
                let wait = std::time::Duration::from_millis(200);
                if tokio::time::timeout(wait, heard).await.is_ok() {
                    break;
                }
            }

            agent.kill();
            next_where(&mut shipped, shown(0)).await;
        });
    }
}
