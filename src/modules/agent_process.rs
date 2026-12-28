//! Knowing when an agent session is over, by waiting for its process to exit.
//!
//! Not a bar module: a helper that `modules::claude` and `modules::antigravity`
//! share. Both agents can stop without saying so. Claude Code's `SessionEnd`
//! hook never runs when the process is killed, and Antigravity has no such hook
//! at all. So the contrib scripts also name the process a session runs in
//! ([`PROCESS_MEMBER`]), and a [`Tracker`] waits for that process.
//!
//! Teaching note (a pidfd is a signal, not a poll): `pidfd_open(2)` turns a
//! process into a file descriptor that becomes readable when the process exits.
//! Tokio hands that descriptor to the same epoll the D-Bus socket waits on, so
//! an idle panel stays asleep until the kernel wakes it. Nothing here ticks.
//!
//! # Which process, exactly
//!
//! A PID alone is not an identity: the kernel reuses it. A [`Process`] is a PID
//! plus the time that process started, as the script read it from
//! `/proc/<pid>/stat`. [`watch`] opens the pidfd first and compares the start
//! time second. In that order a match proves that the descriptor belongs to
//! the reported process, and a mismatch proves that the process is gone.
//!
//! # A session and its processes
//!
//! They are not one to one. One process can hold several sessions (`/clear`
//! starts a new one), and one session can move to a new process (a resume) or
//! be open in two at once. The [`Tracker`] therefore keeps (session, process)
//! pairs, and a session is over when the last process that reported it is gone.
//! A session that says `ended` loses its pairs at once ([`Tracker::forget`]).
//!
//! # Late signals
//!
//! A hook that was already running when its agent was killed still sends its
//! status, and that must not bring the session back for good. For a short while
//! ([`LATE`]) after a session is over, a status for it is ignored unless a
//! living process reports the session first, which is what a resume does.
//!
//! # Without a process
//!
//! An older script sends no process, and a script that is not sure of the
//! process sends none either. The same goes for a process that cannot be
//! watched. Those sessions behave as they did before this existed: they stay
//! until an `ended` status, or until the panel restarts.

use std::collections::HashMap;
use std::os::fd::{FromRawFd, OwnedFd, RawFd};
use std::pin::pin;
use std::time::{Duration, Instant};

use iced::futures::future::{self, BoxFuture, Either};
use iced::futures::stream::FuturesUnordered;
use iced::futures::{Stream, StreamExt};
use tokio::io::unix::AsyncFd;
use tokio::io::Interest;

/// `ProcessChanged(session_id: s, pid: u, started: t)`, on each agent's own
/// interface. A signal of its own rather than a fourth argument of
/// `StatusChanged`: a panel from before this signal skips a member it does not
/// know, but would reject a `StatusChanged` with a longer body.
///
/// `started` is field 22 of `/proc/<pid>/stat`: clock ticks since boot.
pub const PROCESS_MEMBER: &str = "ProcessChanged";

/// How long after the end of a session a status for it counts as late. The
/// scripts finish in milliseconds, so this is generous. No timer runs: the
/// clock is only read when a signal arrives.
const LATE: Duration = Duration::from_secs(10);

/// One process, for as long as it lives (see the module doc comment).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Process {
    pid: u32,
    started: u64,
}

/// What [`Tracker::next`] waited for.
pub enum Event {
    /// A message from the bus.
    Signal(zbus::Message),
    /// These sessions are over: their last process exited.
    Over(Vec<String>),
    /// The bus connection is gone.
    Closed,
}

/// The processes behind one agent's sessions. Each worker owns one.
pub struct Tracker {
    /// Which session was reported by which living process.
    links: Vec<(String, Process)>,
    /// The processes behind `exits`. Not the same as those in `links`: a
    /// process whose sessions all ended is still watched, and the next session
    /// in it must not open a second pidfd.
    watched: Vec<Process>,
    /// One future per process in `watched`, done when it exits.
    exits: FuturesUnordered<BoxFuture<'static, Process>>,
    /// Sessions that were over a moment ago, and since when.
    over: HashMap<String, Instant>,
    /// Whether "no such process" can be believed. The scripts name PIDs of the
    /// first PID namespace. A panel in another one (a sandbox) finds none of
    /// them, and must not take living agents for dead.
    sees_all_pids: bool,
}

impl Default for Tracker {
    fn default() -> Self {
        Self {
            links: Vec::new(),
            watched: Vec::new(),
            exits: FuturesUnordered::new(),
            over: HashMap::new(),
            sees_all_pids: in_the_first_pid_namespace(),
        }
    }
}

impl Tracker {
    /// Records that `process` runs this session, and starts to wait for its
    /// exit. Returns `true` when that process is already gone and no other one
    /// runs the session, so the session is over.
    pub fn report(&mut self, id: &str, process: Process, now: Instant) -> bool {
        if self.watched.contains(&process) {
            // Already waiting for it. This is the usual case: the Antigravity
            // status line reports several times a second.
            self.link(id, process);
            return false;
        }
        match watch(process) {
            Watch::Running(exit) => {
                self.watched.push(process);
                self.exits.push(exit);
                self.link(id, process);
                false
            }
            Watch::Gone if self.sees_all_pids => {
                let over = !self.has_process(id);
                if over {
                    self.mark_over(id, now);
                }
                over
            }
            Watch::Gone | Watch::Impossible => false,
        }
    }

    /// Forgets which processes ran a session, because it said that it ended.
    ///
    /// The process may well live on (`/clear`, `/resume`), and the session may
    /// be resumed in another one. A link that stayed would keep it on the bar
    /// after that other one is killed, or take it off with the old one.
    pub fn forget(&mut self, id: &str) {
        self.links.retain(|(linked, _)| linked != id);
    }

    /// Whether a status for this session comes from a script that outlived its
    /// agent, and must be ignored.
    pub fn is_late(&self, id: &str, now: Instant) -> bool {
        self.over
            .get(id)
            .is_some_and(|since| now.saturating_duration_since(*since) < LATE)
    }

    /// The next message from the bus or the next session that is over.
    ///
    /// Teaching note (dropping a future half way): `select` hands back whichever
    /// future is done first and drops the other. That is safe here because
    /// neither holds a result while it waits. The exits stay in `self.exits`,
    /// and an unread message stays in `signals`.
    pub async fn next<S>(&mut self, signals: &mut S) -> Event
    where
        S: Stream<Item = zbus::Result<zbus::Message>> + Unpin,
    {
        loop {
            // The exits come first: with both ready, a session is over before
            // the last words of its scripts are read.
            match future::select(pin!(self.next_over()), signals.next()).await {
                Either::Left((ids, _)) => return Event::Over(ids),
                Either::Right((Some(Ok(message)), _)) => return Event::Signal(message),
                // One bad frame is no reason to stop listening.
                Either::Right((Some(Err(_)), _)) => {}
                Either::Right((None, _)) => return Event::Closed,
            }
        }
    }

    /// Waits until a process exits that was the last one of some session, and
    /// returns those sessions.
    async fn next_over(&mut self) -> Vec<String> {
        loop {
            let Some(exited) = self.exits.next().await else {
                // Nothing to wait for. An empty set of futures is "finished",
                // so without this the caller's loop would spin.
                return future::pending().await;
            };
            self.watched.retain(|process| *process != exited);
            let mut ids = Vec::new();
            self.links.retain(|(id, process)| {
                let gone = *process == exited;
                if gone {
                    ids.push(id.clone());
                }
                !gone
            });
            ids.retain(|id| !self.has_process(id));
            if !ids.is_empty() {
                let now = Instant::now();
                for id in &ids {
                    self.mark_over(id, now);
                }
                return ids;
            }
        }
    }

    fn has_process(&self, id: &str) -> bool {
        self.links.iter().any(|(linked, _)| linked == id)
    }

    fn link(&mut self, id: &str, process: Process) {
        // A living process runs it (again), so nothing about it is late.
        self.over.remove(id);
        let known = |(linked, by): &(String, Process)| linked == id && *by == process;
        if !self.links.iter().any(known) {
            self.links.push((id.to_string(), process));
        }
    }

    fn mark_over(&mut self, id: &str, now: Instant) {
        // Old entries say nothing any more, so this is also where they go.
        self.over
            .retain(|_, since| now.saturating_duration_since(*since) < LATE);
        self.over.insert(id.to_string(), now);
    }
}

/// What came of an attempt to wait for a process.
enum Watch {
    /// It is alive, and this future is done when it exits.
    Running(BoxFuture<'static, Process>),
    /// It exited before this.
    Gone,
    /// The kernel refused for another reason (no more file descriptors, for
    /// example). Nothing is known, so nothing changes for the session.
    Impossible,
}

/// Starts to wait for a process. Must run inside the tokio runtime, as every
/// subscription does. It does not block: both system calls answer from memory.
fn watch(process: Process) -> Watch {
    let exit = match open_pidfd(process.pid) {
        Ok(exit) => exit,
        // "No such process": it exited, and its parent collected it.
        Err(error) if error.raw_os_error() == Some(libc::ESRCH) => return Watch::Gone,
        Err(_) => return Watch::Impossible,
    };
    // Only after the pidfd is open; see "Which process, exactly" above.
    match started_at(process.pid) {
        Ok(started) if started == process.started => {}
        Ok(_) => return Watch::Gone,
        // It exited between the two calls. Opening the file says `ENOENT`;
        // reading a file that was already open says `ESRCH`.
        Err(error)
            if error.kind() == std::io::ErrorKind::NotFound
                || error.raw_os_error() == Some(libc::ESRCH) =>
        {
            return Watch::Gone
        }
        Err(_) => return Watch::Impossible,
    }
    let Ok(exit) = AsyncFd::with_interest(exit, Interest::READABLE) else {
        return Watch::Impossible;
    };
    Watch::Running(Box::pin(async move {
        // The future owns the descriptor, which closes when the wait is over.
        if exit.readable().await.is_err() {
            // The runtime is shutting down. That is not an exit.
            future::pending::<()>().await;
        }
        process
    }))
}

/// `pidfd_open(2)`: a descriptor for a process, readable once it has exited.
fn open_pidfd(pid: u32) -> std::io::Result<OwnedFd> {
    // SAFETY: `pidfd_open` takes two integers and touches no memory of ours. The
    // casts give `syscall` the register-wide arguments it expects.
    let fd = unsafe {
        libc::syscall(
            libc::SYS_pidfd_open,
            libc::c_long::from(pid as libc::pid_t),
            0 as libc::c_long,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: the call succeeded, so `fd` is a new, open descriptor that nothing
    // else owns. The kernel sets close-on-exec on every pidfd.
    Ok(unsafe { OwnedFd::from_raw_fd(fd as RawFd) })
}

/// Whether this program sees the PIDs of the whole machine. The number is a
/// kernel constant; the scripts compare with the same one.
fn in_the_first_pid_namespace() -> bool {
    std::fs::read_link("/proc/self/ns/pid")
        .is_ok_and(|namespace| namespace.as_os_str() == "pid:[4026531836]")
}

/// When the process with this PID started, from `/proc/<pid>/stat`.
fn started_at(pid: u32) -> std::io::Result<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat"))?;
    // Field 2 is the process name in parentheses, and a name may contain spaces
    // and parentheses itself. So count from the last `)`: field 3 comes next,
    // and the start time is field 22.
    stat.rsplit_once(") ")
        .and_then(|(_, fields)| fields.split(' ').nth(19)?.parse().ok())
        .ok_or_else(|| std::io::ErrorKind::InvalidData.into())
}

/// Reads a `ProcessChanged` body, or `None` if it is not `sut`.
pub fn parse(message: &zbus::Message) -> Option<(String, Process)> {
    let (id, pid, started) = message.body().deserialize::<(String, u32, u64)>().ok()?;
    Some((id, Process { pid, started }))
}

/// Real processes and real wire frames, for the tests of this module and of the
/// two listeners.
#[cfg(test)]
pub(super) mod testing {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::fs::{symlink, PermissionsExt};
    use std::path::{Path, PathBuf};
    use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
    use std::sync::atomic::{AtomicU32, Ordering};

    use iced::futures::channel::mpsc;
    use iced::futures::StreamExt;

    use super::*;

    /// A stand-in for an agent: a shell under the agent's process name that
    /// runs commands the way both agents run hooks, through a second `sh`.
    pub struct FakeAgent {
        child: Child,
        commands: ChildStdin,
        replies: BufReader<ChildStdout>,
        dir: PathBuf,
    }

    impl FakeAgent {
        /// `setup` runs in the agent's own shell first. With `stub_bus`, a fake
        /// `busctl` writes what the scripts send to a file and nothing reaches
        /// a real bus.
        pub fn start(name: &str, setup: &str, stub_bus: bool) -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let dir = std::env::temp_dir().join(format!(
                "hlidskjalf-agent-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&dir).expect("a scratch directory");
            // The kernel names a process after the file it was started from.
            symlink("/bin/bash", dir.join(name)).expect("a link to bash");
            if stub_bus {
                let stub = dir.join("busctl");
                let sent = dir.join("sent");
                let script = format!("#!/bin/bash\necho \"$*\" >> '{}'\n", sent.display());
                std::fs::write(&stub, script).expect("the stub");
                std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755))
                    .expect("an executable stub");
            }
            let path = std::env::var("PATH").unwrap_or_default();
            let mut child = Command::new(dir.join(name))
                .arg("-c")
                .arg(format!(
                    "{setup}\nwhile read -r line; do sh -c \"$line; true\"; echo; echo ran; done"
                ))
                .env("PATH", format!("{}:{path}", dir.display()))
                // The tests may themselves run inside an agent session.
                .env_remove("CLAUDE_PID")
                .env_remove("CLAUDE_CODE_SESSION_ID")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .expect("a fake agent");
            Self {
                commands: child.stdin.take().expect("piped"),
                replies: BufReader::new(child.stdout.take().expect("piped")),
                child,
                dir,
            }
        }

        /// Runs one command line and waits until it is done.
        pub fn run(&mut self, command: &str) {
            writeln!(self.commands, "{command}").expect("a living agent");
            loop {
                let mut reply = String::new();
                let read = self.replies.read_line(&mut reply).expect("a reply");
                assert!(read > 0, "the fake agent died");
                if reply == "ran\n" {
                    return;
                }
            }
        }

        /// What the scripts sent so far: one `busctl` command line each.
        pub fn sent(&self) -> Vec<String> {
            std::fs::read_to_string(self.dir.join("sent"))
                .unwrap_or_default()
                .lines()
                .map(str::to_string)
                .collect()
        }

        pub fn process(&self) -> Process {
            let pid = self.child.id();
            let started = started_at(pid).expect("a living agent");
            Process { pid, started }
        }

        pub fn dir(&self) -> &Path {
            &self.dir
        }

        /// SIGKILL: no hook and no exit handler gets to run.
        pub fn kill(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    impl Drop for FakeAgent {
        fn drop(&mut self) {
            self.kill();
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    /// A plain living process.
    pub fn agent() -> FakeAgent {
        FakeAgent::start("agent", "", true)
    }

    pub fn signal<B>(path: &str, interface: &str, member: &str, body: &B) -> zbus::Message
    where
        B: serde::ser::Serialize + zbus::zvariant::DynamicType,
    {
        zbus::Message::signal(path, interface, member)
            .expect("valid signal coordinates")
            .build(body)
            .expect("serializable body")
    }

    /// The body of a `ProcessChanged` signal.
    pub fn process_body(id: &str, process: Process) -> (String, u32, u64) {
        (id.to_string(), process.pid, process.started)
    }

    /// The next message the worker ships that satisfies `wanted`.
    pub async fn next_where<M>(shipped: &mut mpsc::Receiver<M>, wanted: impl Fn(&M) -> bool) -> M {
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let message = shipped.next().await.expect("a running worker");
                if wanted(&message) {
                    return message;
                }
            }
        })
        .await
        .expect("the worker never shipped what the test waits for")
    }

    pub fn block_on<F: std::future::Future>(future: F) -> F::Output {
        tokio::runtime::Runtime::new()
            .expect("a tokio runtime")
            .block_on(future)
    }

    /// The scripts of one agent, from this checkout.
    pub fn script(agent: &str, name: &str) -> String {
        format!("{}/contrib/{agent}/{name}", env!("CARGO_MANIFEST_DIR"))
    }

    /// The live tests send real signals, and those must not reach the panel of
    /// whoever runs them.
    pub fn assert_private_bus() {
        let address = std::env::var("DBUS_SESSION_BUS_ADDRESS").unwrap_or_default();
        assert!(
            !address.is_empty() && !address.contains("/run/user/"),
            "run this test under dbus-run-session, never on a real session bus"
        );
    }
}

#[cfg(test)]
mod tests {
    use std::process::{Command, Stdio};

    use iced::futures::stream;

    use super::testing::{agent, block_on, script, FakeAgent};
    use super::*;

    /// Waits for the next sessions that are over; no bus involved.
    async fn over(tracker: &mut Tracker) -> Vec<String> {
        let mut signals = stream::pending();
        match tokio::time::timeout(Duration::from_secs(10), tracker.next(&mut signals)).await {
            Ok(Event::Over(ids)) => ids,
            Ok(_) => panic!("no signal was sent"),
            Err(_) => panic!("the exit went unnoticed"),
        }
    }

    // -- the tracker -------------------------------------------------------

    #[test]
    fn a_session_is_over_when_its_process_is_killed() {
        block_on(async {
            let mut tracker = Tracker::default();
            let mut agent = agent();
            assert!(!tracker.report("a", agent.process(), Instant::now()));
            agent.kill();
            assert_eq!(over(&mut tracker).await, ["a"]);
        });
    }

    #[test]
    fn a_quiet_process_ends_nothing() {
        block_on(async {
            let mut tracker = Tracker::default();
            let agent = agent();
            assert!(!tracker.report("a", agent.process(), Instant::now()));
            let mut signals = stream::pending();
            let wait = tokio::time::timeout(Duration::from_millis(200), tracker.next(&mut signals));
            assert!(wait.await.is_err(), "nothing happened, so nothing is over");
        });
    }

    #[test]
    fn a_process_that_exited_before_the_panel_heard_of_it_ends_its_session() {
        block_on(async {
            let mut tracker = Tracker::default();
            let mut agent = agent();
            let process = agent.process();
            agent.kill();
            assert!(tracker.report("a", process, Instant::now()));
            assert!(tracker.is_late("a", Instant::now()));
        });
    }

    #[test]
    fn a_reused_pid_is_not_mistaken_for_the_process_that_had_it() {
        block_on(async {
            let mut tracker = Tracker::default();
            let agent = agent();
            let earlier = Process {
                started: agent.process().started - 1,
                ..agent.process()
            };
            assert!(tracker.report("a", earlier, Instant::now()));
        });
    }

    #[test]
    fn all_sessions_of_a_process_are_over_with_it() {
        block_on(async {
            let mut tracker = Tracker::default();
            let mut agent = agent();
            for id in ["a", "b", "a"] {
                assert!(!tracker.report(id, agent.process(), Instant::now()));
            }
            agent.kill();
            assert_eq!(over(&mut tracker).await, ["a", "b"]);
        });
    }

    #[test]
    fn sessions_that_come_and_go_in_one_process_share_one_watch() {
        block_on(async {
            let mut tracker = Tracker::default();
            let mut agent = agent();
            // `/clear`, over and over: one session ends, the next one starts.
            for number in 0..5 {
                let id = number.to_string();
                assert!(!tracker.report(&id, agent.process(), Instant::now()));
                tracker.forget(&id);
            }
            assert_eq!(tracker.exits.len(), 1);

            tracker.report("last", agent.process(), Instant::now());
            assert_eq!(tracker.exits.len(), 1);
            agent.kill();
            assert_eq!(over(&mut tracker).await, ["last"]);
        });
    }

    #[test]
    fn a_resumed_session_outlives_its_first_process() {
        block_on(async {
            let mut tracker = Tracker::default();
            let (mut first, mut second) = (agent(), agent());
            let gone = first.process();
            tracker.report("a", gone, Instant::now());
            tracker.report("a", second.process(), Instant::now());
            // `b` only tells the test that the first exit was handled.
            tracker.report("b", gone, Instant::now());
            first.kill();
            assert_eq!(over(&mut tracker).await, ["b"]);

            // A straggler that still names the first process changes nothing.
            assert!(!tracker.report("a", gone, Instant::now()));
            assert!(!tracker.is_late("a", Instant::now()));

            second.kill();
            assert_eq!(over(&mut tracker).await, ["a"]);
        });
    }

    #[test]
    fn a_status_is_late_only_shortly_after_the_end_and_until_a_resume() {
        block_on(async {
            let mut tracker = Tracker::default();
            let (mut first, second) = (agent(), agent());
            let gone = first.process();
            first.kill();
            let now = Instant::now();
            assert!(!tracker.is_late("a", now));
            assert!(tracker.report("a", gone, now));
            assert!(tracker.is_late("a", now));
            assert!(!tracker.is_late("other", now));
            assert!(!tracker.is_late("a", now + LATE));

            assert!(!tracker.report("a", second.process(), now));
            assert!(!tracker.is_late("a", now), "a living process runs it");
        });
    }

    #[test]
    fn a_process_that_cannot_be_watched_leaves_the_session_alone() {
        block_on(async {
            let mut tracker = Tracker::default();
            // No process has PID 0, and the kernel refuses the number itself.
            let nonsense = Process { pid: 0, started: 0 };
            assert!(!tracker.report("a", nonsense, Instant::now()));
            assert!(!tracker.is_late("a", Instant::now()));
        });
    }

    #[test]
    fn a_panel_that_does_not_see_the_agents_takes_none_for_dead() {
        block_on(async {
            let mut tracker = Tracker {
                sees_all_pids: false,
                ..Tracker::default()
            };
            let mut agent = agent();
            let unseen = agent.process();
            agent.kill();
            assert!(!tracker.report("a", unseen, Instant::now()));
            assert!(!tracker.is_late("a", Instant::now()));
        });
    }

    // -- the scripts -------------------------------------------------------

    const HOOK: &str = r#"{"session_id":"s1","conversationId":"s1","transcript_path":"/t/s1","transcriptPath":"/t/s1"}"#;
    const STATUSLINE: &str =
        r#"{"conversation_id":"s1","transcript_path":"/t/s1","agent_state":"idle"}"#;

    /// (agent directory, script and argument, process name, payload, status)
    const SENDERS: [(&str, &str, &str, &str, &str); 3] = [
        ("claude-code", "emit.sh working", "claude", HOOK, "working"),
        ("antigravity", "emit.sh working", "agy", HOOK, "working"),
        ("antigravity", "statusline.sh", "agy", STATUSLINE, "idle"),
    ];

    fn command(directory: &str, call: &str, payload: &str) -> String {
        format!("printf '%s' '{payload}' | {}", script(directory, call))
    }

    fn sent_interface(directory: &str) -> &'static str {
        match directory {
            "claude-code" => "/io/nodetwo/Midgard/ClaudeCode1 io.nodetwo.Midgard.ClaudeCode1",
            _ => "/io/nodetwo/Midgard/Antigravity1 io.nodetwo.Midgard.Antigravity1",
        }
    }

    /// What a script must have sent, in order: the process if there is one to
    /// name, then the status with the body that older panels know.
    /// Inside a container's PID namespace, where the tests may run, the scripts
    /// name no process.
    fn expected(directory: &str, status: &str, process: Option<Process>) -> Vec<String> {
        let interface = sent_interface(directory);
        process
            .filter(|_| in_the_first_pid_namespace())
            .map(|Process { pid, started }| {
                format!("--user emit {interface} ProcessChanged sut s1 {pid} {started}")
            })
            .into_iter()
            .chain([format!(
                "--user emit {interface} StatusChanged sss s1 {status} /t/s1"
            )])
            .collect()
    }

    #[test]
    fn the_scripts_name_the_agent_and_not_the_shell_between() {
        for (directory, call, name, payload, status) in SENDERS {
            let mut agent = FakeAgent::start(name, "", true);
            agent.run(&command(directory, call, payload));
            assert_eq!(
                agent.sent(),
                expected(directory, status, Some(agent.process())),
                "{directory}/{call}"
            );
        }
    }

    #[test]
    fn the_claude_script_knows_an_agent_that_runs_under_its_version_number() {
        // Claude Code started by its versioned path is called `2.1.358`; only
        // the variable it sets for its hooks tells which process it is.
        let mut agent = FakeAgent::start("2.1.358", "export CLAUDE_PID=$$", true);
        agent.run(&command("claude-code", "emit.sh done", HOOK));
        assert_eq!(
            agent.sent(),
            expected("claude-code", "done", Some(agent.process()))
        );
    }

    #[test]
    fn the_scripts_name_no_process_when_no_agent_runs_them() {
        for (directory, call, _, payload, status) in SENDERS {
            // Only for its scratch directory with the stub, and as a living
            // process that is *not* above the script.
            let stranger = agent();
            // The inner shell waits until the outer one is gone, so that the
            // script has no agent above it even when an agent runs the tests.
            let mut orphan = Command::new("sh")
                .arg("-c")
                .arg(format!(
                    "(while kill -0 $$ 2>/dev/null; do sleep 0.01; done; {}) &",
                    command(directory, call, payload)
                ))
                .env(
                    "PATH",
                    format!(
                        "{}:{}",
                        stranger.dir().display(),
                        std::env::var("PATH").unwrap_or_default()
                    ),
                )
                .env("CLAUDE_PID", stranger.process().pid.to_string())
                .env_remove("CLAUDE_CODE_SESSION_ID")
                .stdout(Stdio::piped())
                .spawn()
                .expect("a shell");
            let output = orphan.stdout.take().expect("piped");
            orphan.wait().expect("the outer shell");
            // Ends when the script closes its end, so when it is done.
            std::io::read_to_string(output).expect("the script's output");
            assert_eq!(
                stranger.sent(),
                expected(directory, status, None),
                "{directory}/{call}"
            );
        }
    }

    #[test]
    fn an_ended_session_names_no_process() {
        for (directory, name) in [("claude-code", "claude"), ("antigravity", "agy")] {
            let mut agent = FakeAgent::start(name, "", true);
            agent.run(&command(directory, "emit.sh ended", HOOK));
            assert_eq!(agent.sent(), expected(directory, "ended", None));
        }
    }

    #[test]
    fn the_scripts_find_the_agent_with_the_same_code() {
        // Each script stands alone, so that a copied one keeps working. The
        // price is three copies of one function, which must not drift apart.
        let copies = [
            include_str!("../../contrib/claude-code/emit.sh"),
            include_str!("../../contrib/antigravity/emit.sh"),
            include_str!("../../contrib/antigravity/statusline.sh"),
        ]
        .map(|script| {
            let start = script.find("agent_process() {").expect("the function");
            let end = script[start..].find("\n}\n").expect("its end");
            &script[start..start + end]
        });
        assert_eq!(copies[0], copies[1]);
        assert_eq!(copies[0], copies[2]);
    }
}
