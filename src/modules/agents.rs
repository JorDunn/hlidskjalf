//! The AI island: one icon per agent session, in one island (islands style) or
//! one group (ledger style).
//!
//! `modules::claude` and `modules::antigravity` each listen to their own agent
//! and keep its list of sessions; neither has a view. This module draws both
//! lists as one row: the Claude Code sessions first, then the Antigravity
//! ones, each in the order they were first seen. The listeners stay apart on
//! purpose (two D-Bus interfaces, two folds), so one agent's sessions can never
//! end up in the other's list.
//!
//! It is the one bar module without a signal source of its own. `main.rs`'s
//! `Panel::agent_sessions` hands it the sessions to draw, because only the
//! panel knows which agents the module lists name and which Claude Code icon
//! is configured.
//!
//! # The three looks
//!
//! Each session is its agent's brand icon, and the icon says the session's
//! status in one of three ways ([`AiStyle`], the `ai-style` setting). All
//! colors and sizes are libmidgard's (style guide §3, "Agent icons").
//!
//! **This is the panel's documented exception to "three colors, never a
//! fourth"** (the semaphore rule in CLAUDE.md's "Design language", widened to
//! this island on 2026-12-25). Outside this island and the session dots in its
//! popover, the status colors appear nowhere.
//!
//! # The breath
//!
//! The two running states breathe and the three settled ones are steady:
//! **movement on the bar always means work in progress.** One clock drives
//! every icon, so sessions of both agents fade in step.
//!
//! Teaching note (the sanctioned exception to "nothing ticks faster than the
//! clock"): CLAUDE.md's rule is that every module maps to a signal and never
//! to a poll. Jordan sanctioned this animation on 2026-07-31, with a boundary:
//!
//! - It is **not a poll.** A poll asks a source "has anything changed?" on a
//!   schedule. This timer asks nothing and reads nothing; the sessions still
//!   arrive only by D-Bus signal. It only advances an opacity that is, by
//!   definition, a function of time.
//! - It is **gated.** The timer exists only while a running session is on
//!   screen (see [`Agents::subscription`]). With settled sessions, or none at
//!   all, the panel is fully idle.

use std::time::Duration;

use iced::time::Instant;
use iced::widget::{container, row};
use iced::{Element, Subscription};
use midgard::style::agent;
use midgard::style::container::SessionStatus;
use midgard::{motion, widget, Chrome, Theme};

use crate::config::AiStyle;
use crate::icons::{self, Icon};

/// This module's messages. Nested as `Message::Agents(agents::Message)` in the
/// panel's enum, like every other module's.
#[derive(Debug, Clone)]
pub enum Message {
    /// One frame of the breathing animation. Carries the tick's own
    /// [`Instant`], so the module never reads a clock of its own; that keeps
    /// [`Agents::update`] testable.
    Tick(Instant),
}

/// How often the breathing animation is redrawn while it is running.
///
/// A **frame budget, not a design token**, which is why it is a constant here
/// and not in libmidgard: the theme owns the breath's duration and depth
/// (`motion.breathe`), and how finely the panel samples that curve is the
/// panel's business. 100 ms is about a twenty-fourth of the 2400 ms cycle,
/// which is plenty for a small icon fading slowly.
const BREATH_TICK: Duration = Duration::from_millis(100);

/// One session as the island draws it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Session {
    /// The brand icon of the agent it belongs to.
    pub icon: Icon,
    pub status: SessionStatus,
}

/// The island's own state: only the phase of the breath. The sessions stay
/// with the two listeners.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Agents {
    /// When the current run of breathing started; `None` while nothing is
    /// animating.
    ///
    /// Teaching note (why a start time rather than an accumulator): adding up
    /// tick intervals would also add up the error of every late tick.
    /// Subtracting the start time computes each frame from scratch, so a late
    /// or dropped tick costs that one frame and nothing after it.
    breath_epoch: Option<Instant>,
    /// How long the current run has been going, as of the last tick. Turned
    /// into an opacity by `motion::breath` at render time, because that needs
    /// the theme.
    breath_elapsed: Duration,
}

impl Agents {
    pub fn update(&mut self, message: Message) {
        match message {
            Message::Tick(now) => {
                // The first tick of a run sets the start time, so no separate
                // "start the animation" message is needed.
                let epoch = *self.breath_epoch.get_or_insert(now);
                // `saturating_duration_since` rather than `now - epoch`: a
                // plain subtraction panics if the result would be negative.
                self.breath_elapsed = now.saturating_duration_since(epoch);
            }
        }
    }

    /// End the current run of breathing, so that the next one starts from the
    /// dim end instead of in the middle of a fade.
    pub fn rest(&mut self) {
        *self = Self::default();
    }

    /// What every look takes as its `breath`: the library's curve for a
    /// running status, 1.0 for a settled one.
    ///
    /// `motion::breath` follows `motion.breathe`, which the theme resolver has
    /// already swapped for the gentler curve under reduced motion, so there is
    /// nothing to check here.
    fn breath(&self, theme: &Theme, status: SessionStatus) -> f32 {
        if breathes(status) {
            motion::breath(theme, self.breath_elapsed)
        } else {
            1.0
        }
    }

    /// One icon per session, in the order given.
    ///
    /// The click belongs to the caller, as with every module: `main.rs` wraps
    /// this row in the button that opens the popover.
    pub fn view(
        &self,
        theme: &Theme,
        style: AiStyle,
        sessions: &[Session],
    ) -> Element<'static, Message> {
        // An icon in a look with a shape around it needs less air to its
        // neighbour than a bare one.
        let gap = match style {
            AiStyle::Tint => theme.sizes.island_gap,
            AiStyle::Badge => theme.sizes.pill_gap,
            AiStyle::Tile => theme.sizes.dash_gap,
        };
        // The function form of `row` (not the `row!` macro), because the
        // number of children is only known at runtime.
        row(sessions
            .iter()
            .map(|session| self.session_icon(theme, style, *session)))
        .spacing(gap)
        .align_y(iced::Center)
        .into()
    }

    /// One session in the chosen look.
    fn session_icon(
        &self,
        theme: &Theme,
        style: AiStyle,
        session: Session,
    ) -> Element<'static, Message> {
        const CX: Chrome = Chrome::Shell;
        let Session { icon, status } = session;
        let breath = self.breath(theme, status);
        // A closure, so that each arm only has to say the color.
        let mark = |color| icons::icon(icon, theme.sizes.icon_bar, color);

        match style {
            AiStyle::Tint => mark(agent::tint(theme, CX, status, breath)).into(),
            AiStyle::Badge => {
                let badge = widget::agent_badge(
                    theme,
                    CX,
                    status,
                    breath,
                    mark(agent::badge_icon(theme, CX)),
                );
                // The dot hangs over the icon's bottom-right corner, and the
                // library counts that overhang as part of the badge. Centred
                // as it is, the icon would sit above the other icons on the
                // bar, so the same overhang goes on top as well.
                let overhang = theme.sizes.agent_badge_dot / 2.0 + theme.geometry.stroke.ring;
                container(badge)
                    .padding(iced::padding::top(overhang))
                    .into()
            }
            AiStyle::Tile => widget::agent_tile(
                theme,
                CX,
                status,
                breath,
                mark(agent::tile_icon(theme, CX, status)),
            ),
        }
    }

    /// The animation timer while `running`, and nothing at all otherwise.
    /// `running` is the caller's answer to "is a running session on screen?"
    /// (`Panel::agents_running`).
    pub fn subscription(&self, running: bool) -> Subscription<Message> {
        if running {
            iced::time::every(BREATH_TICK).map(Message::Tick)
        } else {
            Subscription::none()
        }
    }
}

/// Whether a status animates: the two "still running" states breathe, the
/// three settled ones are steady.
///
/// A free function rather than a method because [`SessionStatus`] is
/// libmidgard's type, and only the crate that defines a type may add methods
/// to it. The `match` names every status (no `_` arm) on purpose: a sixth one
/// in the theme becomes a compile error here.
pub fn breathes(status: SessionStatus) -> bool {
    match status {
        SessionStatus::Working | SessionStatus::Subagents => true,
        SessionStatus::Attention | SessionStatus::Done | SessionStatus::Idle => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::advanced::subscription::into_recipes;
    use midgard::convert::ColorExt;
    use midgard::theme::{Mode, ResolveOptions, ThemeFile, INDEX_TOML};

    const RUNNING: [SessionStatus; 2] = [SessionStatus::Working, SessionStatus::Subagents];
    const SETTLED: [SessionStatus; 3] = [
        SessionStatus::Attention,
        SessionStatus::Done,
        SessionStatus::Idle,
    ];

    #[test]
    fn only_the_running_states_breathe() {
        assert!(RUNNING.into_iter().all(breathes));
        assert!(!SETTLED.into_iter().any(breathes));
    }

    #[test]
    fn the_timer_exists_only_while_something_runs() {
        let agents = Agents::default();
        assert_eq!(into_recipes(agents.subscription(false)).len(), 0);
        assert_eq!(into_recipes(agents.subscription(true)).len(), 1);
    }

    // -- the breath --------------------------------------------------------

    /// The built-in theme, resolved with reduced motion on or off.
    fn resolved_theme(reduce_motion: bool) -> Theme {
        let file = ThemeFile::from_toml_str(INDEX_TOML).expect("the built-in theme parses");
        Theme::resolve(
            &file,
            ResolveOptions {
                mode: Mode::Dark,
                reduce_motion,
            },
        )
        .expect("the built-in theme resolves")
    }

    /// An island whose breathing run is `elapsed` old.
    fn breathing_for(elapsed: Duration) -> Agents {
        let mut agents = Agents::default();
        let start = Instant::now();
        agents.update(Message::Tick(start));
        agents.update(Message::Tick(start + elapsed));
        agents
    }

    #[test]
    fn running_sessions_breathe_with_reduced_motion_on_and_off() {
        for reduce_motion in [false, true] {
            let theme = resolved_theme(reduce_motion);
            let half = Duration::from_millis(u64::from(theme.motion.breathe.period) / 2);
            for status in RUNNING {
                let dim = breathing_for(Duration::ZERO).breath(&theme, status);
                let bright = breathing_for(half).breath(&theme, status);
                assert!((dim - theme.motion.breathe.floor).abs() < 1e-6);
                assert!((bright - 1.0).abs() < 1e-6);
                assert!(
                    dim < bright,
                    "reduced motion {reduce_motion}: not breathing"
                );
            }
        }
    }

    #[test]
    fn reduced_motion_breathes_on_the_gentler_curve() {
        let normal = resolved_theme(false);
        let reduced = resolved_theme(true);
        let at = |theme: &Theme| breathing_for(Duration::ZERO).breath(theme, RUNNING[0]);
        assert!(at(&reduced) > at(&normal));
        assert!(reduced.motion.breathe.period > normal.motion.breathe.period);
    }

    #[test]
    fn settled_sessions_are_steady() {
        let agents = breathing_for(Duration::ZERO);
        for reduce_motion in [false, true] {
            let theme = resolved_theme(reduce_motion);
            for status in SETTLED {
                assert_eq!(agents.breath(&theme, status), 1.0);
            }
        }
    }

    /// Elapsed time is measured from the first tick, not added up per tick: a
    /// tick after several dropped ones still reports the real time.
    #[test]
    fn the_first_tick_starts_the_run() {
        let mut agents = Agents::default();
        let start = Instant::now();
        for millis in [0, 600, 5000] {
            let elapsed = Duration::from_millis(millis);
            agents.update(Message::Tick(start + elapsed));
            assert_eq!(agents.breath_elapsed, elapsed);
        }
    }

    #[test]
    fn a_run_after_a_rest_starts_dim() {
        let mut agents = breathing_for(Duration::from_millis(900));
        agents.rest();
        let restart = Instant::now() + Duration::from_secs(60);
        agents.update(Message::Tick(restart));
        assert_eq!(agents.breath_elapsed, Duration::ZERO);
    }

    // -- the three looks ---------------------------------------------------

    /// The pixels of one icon, drawn without a window on a ground of
    /// `surface.base`, at the start of a breath.
    fn drawn(theme: &Theme, style: AiStyle, status: SessionStatus) -> Vec<u8> {
        drawn_by(&Agents::default(), theme, style, status)
    }

    /// Like [`drawn`], with `agents` deciding how far into a breath it is.
    fn drawn_by(agents: &Agents, theme: &Theme, style: AiStyle, status: SessionStatus) -> Vec<u8> {
        let ground = theme.ground(Chrome::Shell).surface.base.into_iced();
        let session = Session {
            icon: Icon::Antigravity,
            status,
        };
        let element = container(agents.view(theme, style, &[session]))
            .center(iced::Fill)
            .style(move |_| iced::widget::container::Style::default().background(ground));
        crate::testing::pixels(iced::Size::new(40.0, 40.0), element)
    }

    fn count(pixels: &[u8], color: iced::Color) -> usize {
        let want = color.into_rgba8();
        pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|pixel| (0..3).all(|i| pixel[i].abs_diff(want[i]) <= 8))
            .count()
    }

    /// The setting picks the look. Told apart by what is drawn in the status
    /// color and what in the primary text color: the whole icon and nothing,
    /// a small dot and the icon, a tile and nothing.
    #[test]
    fn each_style_draws_its_own_look() {
        for theme in [Theme::index(Mode::Dark), Theme::classic(Mode::Dark)] {
            let status = SessionStatus::Attention;
            let color = agent::tint(&theme, Chrome::Shell, status, 1.0);
            let primary = agent::badge_icon(&theme, Chrome::Shell);

            let tint = drawn(&theme, AiStyle::Tint, status);
            let badge = drawn(&theme, AiStyle::Badge, status);
            let tile = drawn(&theme, AiStyle::Tile, status);

            assert!(count(&tint, color) > 0);
            assert_eq!(count(&tint, primary), 0);
            assert!(count(&badge, color) > 0);
            assert!(count(&badge, primary) > 0);
            assert!(count(&tile, color) > 2 * count(&tint, color));
            assert_eq!(count(&tile, primary), 0);
        }
    }

    /// The fade has to reach the picture. The tests of `breath` cannot see it
    /// get lost on the way there, and it can: iced ignores the alpha of an
    /// icon's color.
    #[test]
    fn every_look_draws_the_breath_of_a_running_session() {
        for theme in [Theme::index(Mode::Dark), Theme::classic(Mode::Dark)] {
            let half = Duration::from_millis(u64::from(theme.motion.breathe.period) / 2);
            for style in [AiStyle::Tint, AiStyle::Badge, AiStyle::Tile] {
                for status in RUNNING {
                    let full = agent::tint(&theme, Chrome::Shell, status, 1.0);
                    let at = |elapsed| {
                        count(
                            &drawn_by(&breathing_for(elapsed), &theme, style, status),
                            full,
                        )
                    };
                    assert_eq!(at(Duration::ZERO), 0, "{style:?} {status:?}: not dim");
                    assert!(at(half) > 0, "{style:?} {status:?}: not at full strength");
                }
                for status in SETTLED {
                    assert_eq!(
                        drawn_by(&breathing_for(Duration::ZERO), &theme, style, status),
                        drawn_by(&breathing_for(half), &theme, style, status),
                        "{style:?} {status:?}: a settled session moved"
                    );
                }
            }
        }
    }
}
