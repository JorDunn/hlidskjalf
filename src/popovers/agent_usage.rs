//! The AI island's popover: the Claude Code sessions and rate limits, then the
//! Antigravity conversations and quotas — [`crate::popover::PopoverKind::
//! AgentUsage`]'s content.
//!
//! This file only stacks the two sections and sizes the surface. What a
//! section says, and where its numbers come from, is in
//! `popovers::claude_usage` and `popovers::antigravity_usage`. An agent that
//! is not in the module lists has no section.
//!
//! # The height
//!
//! A layer-shell surface must declare its size before anything is laid out
//! (see [`crate::popover::PopoverKind::height`]). Here most of it is known at
//! the click: how many sessions each agent has, and whether its limits are
//! known. So the surface is made that tall ([`height`]), up to a limit that
//! fits a small screen, and the content scrolls when there is more: many
//! sessions, or new ones that start while the popover is open.

use iced::widget::{column, container, rule, scrollable};
use iced::{Element, Fill};
use midgard::{style, Chrome, Theme};

use super::{antigravity_usage, claude_usage};
use crate::modules::antigravity::{Antigravity, Usage as AgyUsage};
use crate::modules::claude::Usage;

/// The most list rows the surface makes room for before the content scrolls.
const MAX_ROWS: f32 = 14.0;

/// The line drawn by [`separator`], in pixels.
const RULE: f32 = 1.0;

/// The tallest this popover gets.
pub fn max_height(theme: &Theme) -> f32 {
    theme.sizes.popover_padding * 2.0 + theme.sizes.list_row * MAX_ROWS
}

/// The height for each agent's number of sessions and last rate-limit
/// snapshot; `None` for an agent that is not in the module lists.
pub fn height(
    theme: &Theme,
    claude: Option<(usize, Option<Usage>)>,
    antigravity: Option<(usize, Option<AgyUsage>)>,
) -> f32 {
    let mut content = 0.0;
    if let Some((sessions, usage)) = claude {
        content += claude_usage::height(theme, sessions, usage);
    }
    if let Some((sessions, usage)) = antigravity {
        content += antigravity_usage::height(theme, sessions, usage);
    }
    if claude.is_some() && antigravity.is_some() {
        content += separator_height(theme);
    }
    (theme.sizes.popover_padding * 2.0 + content).min(max_height(theme))
}

/// The popover's content. `None` for an agent that is not in the module lists.
/// The Claude Code section takes two things: what the transcript read found,
/// and the last rate-limit snapshot.
pub fn view<'a>(
    theme: &Theme,
    claude: Option<(&'a claude_usage::ClaudeUsageState, Option<Usage>)>,
    antigravity: Option<&'a Antigravity>,
) -> Element<'a, crate::Message> {
    let mut sections: Vec<Element<'a, crate::Message>> = Vec::new();
    if let Some((state, usage)) = claude {
        sections.push(claude_usage::section(theme, state, usage));
    }
    if let Some(antigravity) = antigravity {
        if !sections.is_empty() {
            sections.push(separator(theme));
        }
        sections.push(antigravity_usage::section(theme, antigravity));
    }

    // The right padding is inside the scrollable and the rest outside it, so
    // the scrollbar, which floats at the scrollable's right edge, runs in the
    // padding instead of over the numbers.
    let padding = theme.sizes.popover_padding;
    container(
        scrollable(container(column(sections)).padding(iced::padding::right(padding)))
            .width(Fill)
            .height(Fill)
            .style(style::scrollable::rest(theme, Chrome::Shell)),
    )
    .style(style::container::popover(theme, Chrome::Shell))
    .padding(iced::padding::all(padding).right(0.0))
    .width(Fill)
    .height(Fill)
    .into()
}

/// A divider between two parts of the popover.
pub(super) fn separator<'a>(theme: &Theme) -> Element<'a, crate::Message> {
    container(rule::horizontal(RULE).style(style::rule::rest(theme, Chrome::Shell)))
        .padding(iced::padding::vertical(theme.sizes.popover_separator_gap))
        .width(Fill)
        .into()
}

/// How tall [`separator`] is.
pub(super) fn separator_height(theme: &Theme) -> f32 {
    theme.sizes.popover_separator_gap * 2.0 + RULE
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::antigravity::{self, Sessions};
    use crate::modules::claude::{UsageTarget, UsageWindow};
    use claude_usage::{ClaudeUsageState, SessionUsage};
    use iced_test::Simulator;
    use midgard::style::container::SessionStatus;

    const STATUSES: [(SessionStatus, &str); 5] = [
        (SessionStatus::Attention, "needs attention"),
        (SessionStatus::Working, "working"),
        (SessionStatus::Subagents, "subagents"),
        (SessionStatus::Done, "done"),
        (SessionStatus::Idle, "idle"),
    ];

    /// A loaded Claude Code state with one session per given status.
    fn claude(statuses: &[SessionStatus]) -> ClaudeUsageState {
        let mut state = ClaudeUsageState::opening();
        state.set_loaded(
            statuses
                .iter()
                .enumerate()
                .map(|(number, status)| SessionUsage {
                    target: UsageTarget {
                        id: format!("claude{number:02}-rest"),
                        status: *status,
                        transcript: None,
                    },
                    usage: None,
                })
                .collect(),
        );
        state
    }

    fn agy(statuses: &[SessionStatus]) -> Antigravity {
        let mut sessions = Sessions::default();
        for (number, status) in statuses.iter().enumerate() {
            sessions.seed(&format!("gemini{number:02}-rest"), *status, None);
        }
        let mut module = Antigravity::default();
        module.update(antigravity::Message::Updated(sessions));
        module
    }

    /// A rate-limit snapshot that never goes stale.
    fn limits() -> Usage {
        let window = UsageWindow {
            used_pct: 23.5,
            resets_at: u64::MAX,
        };
        Usage {
            five_hour: window,
            seven_day: window,
        }
    }

    fn agy_limits() -> antigravity::Message {
        let window = antigravity::UsageWindow {
            used_pct: 41.2,
            resets_at: u64::MAX,
        };
        antigravity::Message::UsageUpdated(antigravity::Usage {
            gemini_weekly: window,
            third_party_weekly: window,
        })
    }

    /// The popover, laid out on a surface of the given height.
    fn shown<'a>(
        height: f32,
        claude: Option<(&'a ClaudeUsageState, Option<Usage>)>,
        antigravity: Option<&'a Antigravity>,
    ) -> Simulator<'a, crate::Message> {
        let theme = Theme::default();
        Simulator::with_size(
            iced::Settings::default(),
            iced::Size::new(theme.sizes.popover_width, height),
            view(&theme, claude, antigravity),
        )
    }

    /// Where a text is, from the top of the popover.
    fn top(ui: &mut Simulator<'_, crate::Message>, text: &str) -> f32 {
        ui.find(text)
            .unwrap_or_else(|_| panic!("{text:?} is not in the popover"))
            .bounds()
            .y
    }

    #[test]
    fn claude_code_sessions_and_limits_come_before_the_antigravity_ones() {
        let claude = claude(&[SessionStatus::Done]);
        let mut agy = agy(&[SessionStatus::Idle]);
        agy.update(agy_limits());
        let mut ui = shown(1000.0, Some((&claude, Some(limits()))), Some(&agy));

        let tops = [
            "Claude Code",
            "claude00",
            "5-hour",
            "7-day",
            "Antigravity",
            "gemini00",
            "gemini weekly",
            "3p weekly",
        ]
        .map(|text| top(&mut ui, text));
        assert!(tops.is_sorted_by(|a, b| a < b), "{tops:?}");
    }

    #[test]
    fn every_row_names_its_status_in_words() {
        for (status, word) in STATUSES {
            let (claude, agy) = (claude(&[status]), agy(&[status]));
            assert!(shown(400.0, Some((&claude, None)), None).find(word).is_ok());
            assert!(shown(400.0, None, Some(&agy)).find(word).is_ok());
        }
    }

    #[test]
    fn an_agent_that_is_not_listed_is_left_out() {
        let (claude, agy) = (claude(&[SessionStatus::Done]), agy(&[SessionStatus::Done]));

        let mut only_claude = shown(1000.0, Some((&claude, None)), None);
        assert!(only_claude.find("Claude Code").is_ok());
        assert!(only_claude.find("Antigravity").is_err());

        let mut only_agy = shown(1000.0, None, Some(&agy));
        assert!(only_agy.find("Antigravity").is_ok());
        assert!(only_agy.find("Claude Code").is_err());
    }

    /// A listed agent without sessions says so, while the other one has some.
    #[test]
    fn a_listed_agent_without_sessions_says_so() {
        let (claude, agy) = (claude(&[]), agy(&[SessionStatus::Done]));
        let mut ui = shown(1000.0, Some((&claude, None)), Some(&agy));
        assert!(top(&mut ui, "Claude Code") < top(&mut ui, "No sessions"));
        assert!(top(&mut ui, "No sessions") < top(&mut ui, "Antigravity"));
    }

    /// The declared height is the height of the content: the last line ends at
    /// the bottom padding, so nothing is cut off and no blank rows are left.
    #[test]
    fn the_height_fits_the_content() {
        let theme = Theme::default();
        let row = theme.sizes.list_row;
        for (claudes, agys, with_limits, last_line) in [
            (1, 1, true, "3p weekly"),
            (3, 2, true, "3p weekly"),
            (0, 1, true, "3p weekly"),
            (2, 0, false, "No sessions"),
            (1, 2, false, "gemini01"),
        ] {
            let claude = claude(&vec![SessionStatus::Done; claudes]);
            let mut agy = agy(&vec![SessionStatus::Done; agys]);
            let claude_limits = with_limits.then(limits);
            if with_limits {
                agy.update(agy_limits());
            }
            let height = height(
                &theme,
                Some((claudes, claude_limits)),
                Some((agys, agy.usage())),
            );
            let mut ui = shown(height, Some((&claude, claude_limits)), Some(&agy));

            let last = ui.find(last_line).expect("the last line").bounds();
            // The text is centred in its row, so the row ends half the
            // difference further down.
            let end = last.y + last.height + (row - last.height) / 2.0;
            let bottom = height - theme.sizes.popover_padding;
            assert!(
                (end - bottom).abs() < 1.0,
                "{claudes}+{agys}: {end} {bottom}"
            );
        }
    }

    #[test]
    fn a_long_list_scrolls_instead_of_growing_off_the_screen() {
        let theme = Theme::default();
        let height = height(&theme, Some((20, None)), Some((2, None)));
        assert_eq!(height, max_height(&theme));

        let claude = claude(&[SessionStatus::Done; 20]);
        let agy = agy(&[SessionStatus::Done; 2]);
        let mut ui = shown(height, Some((&claude, None)), Some(&agy));
        let visible = |ui: &mut Simulator<'_, crate::Message>| {
            let found = ui.find("gemini01").expect("the last row exists");
            found.visible_bounds().is_some_and(|b| b.height > 0.0)
        };
        assert!(!visible(&mut ui));

        ui.point_at(iced::Point::new(100.0, 100.0));
        ui.simulate([iced::Event::Mouse(iced::mouse::Event::WheelScrolled {
            delta: iced::mouse::ScrollDelta::Pixels { x: 0.0, y: -5000.0 },
        })]);
        assert!(visible(&mut ui));
    }
}
