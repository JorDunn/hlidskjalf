//! The niri columns minimap — the spec's signature module.
//!
//! niri is a **scrollable strip**, not a grid, so there is no workspace grid
//! to draw and no taskbar to fill. The style guide (§9, "niri")
//! asks instead for a live minimap of the current strip: a braid with one
//! part per column of the focused workspace, the focused column's part longer
//! and brighter, columns past the limit shown as dark parts at each end.
//! That is the whole module.
//!
//! # Where the data comes from (changed 2026-08-01)
//!
//! Stage 11 built this module around its own `$NIRI_SOCKET` worker: this file
//! owned the connection, the event fold, and the dedupe. The focused-window
//! title module needs the same fold from the same socket, so all of that
//! moved into **`modules::niri`**, the shared niri bridge — read that file's
//! doc comment for the socket protocol, the fold, the reconnect contract, and
//! why the minimap's "title churn must not redraw the strip" property is
//! still enforced there (it is: the fold's `Placement` projection has no
//! title in it, so a retitle derives a byte-identical row and the bridge
//! stays silent).
//!
//! What is left here is everything the *minimap* owns: the rendered value
//! ([`Columns`]), the limit ([`build_parts`]), and the view. The drawing
//! itself is in `crate::braid`. The bridge builds a `Columns` with
//! [`Columns::from_parts`] and ships it as [`Message::Updated`]; `main.rs`
//! routes it to this module's state exactly as it routes every other module's
//! snapshot.
//!
//! Absent-service rule, as everywhere else: no `$NIRI_SOCKET` (not running
//! under niri) → `Columns::default()` → the module renders nothing and the
//! panel is unaffected.

use std::cell::RefCell;

use iced::widget::{svg, Space};
use iced::{Element, Subscription};
use midgard::style::container::DashState;
use midgard::Theme;

use crate::braid::{self, Look, Picture};
use crate::config::StripStyle;

/// The minimap's own message type (Stage 7's per-module refactor — see
/// `modules::clock::Message` for the full teaching note). `main.rs` nests it
/// as `Message::Columns(columns::Message)`.
///
/// The payload is the whole derived row of parts rather than a single changed
/// part: the bridge recomputes the row from its folded state after every
/// event anyway, and shipping the finished row keeps *all* the niri knowledge
/// on the worker side of the channel. The UI never learns what a workspace is.
#[derive(Debug, Clone)]
pub enum Message {
    Updated(Columns),
}

/// How many columns show in full. Columns outside this window become dark
/// parts (see [`build_parts`]).
///
/// This is a **count, not a size**, so no libmidgard token governs it (the
/// theme owns the braid's geometry: `sizes.braid_column` and friends). The
/// maintainer approved twelve with the braid's design. The number is even, so
/// a focused column in the middle of a long strip has six columns to its left
/// and five to its right.
const MAX_FULL_PARTS: usize = 12;

/// How many off-window columns are shown as dark parts at *each* end. They say
/// "the strip continues"; they are not a census, so two is plenty and a
/// forty-column workspace still cannot push the clock off the bar.
const MAX_STUBS_PER_END: usize = 2;

/// One part of the braid: which niri column it stands for, and how it is
/// drawn.
///
/// [`DashState`] is libmidgard's own enum (`style::braid::strand` takes it),
/// deliberately reused rather than mirrored locally — the theme is the
/// authority on what states a part can be in, and a parallel enum here would
/// be one more thing to keep in sync.
///
/// `column` is niri's **1-based** column index within the workspace. Nothing
/// reads it yet; it is carried because a future click-to-focus needs
/// exactly this number (it is the argument `Action::FocusColumn` takes), and
/// deriving it after the fact would mean re-deriving the whole strip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ColumnPart {
    /// niri's 1-based column index within the focused workspace.
    pub column: usize,
    /// How this part is drawn: at rest, longer and bright when focused, dark
    /// when it stands for an off-window column.
    pub state: DashState,
}

/// Minimap module state: the last row of parts the niri bridge pushed through
/// [`Message::Updated`].
///
/// `Default` is the boot state — an empty row — so the module renders nothing
/// until niri actually reports a workspace. That makes "not running under
/// niri", "niri restarted and we're reconnecting", "the focused workspace is
/// empty", and "the bridge hasn't reported yet" all render identically: as
/// nothing, exactly like the D-Bus modules' `present: false`.
///
/// `PartialEq` is load-bearing: the bridge compares each freshly derived row
/// against the last one it sent and suppresses duplicates (see
/// `modules::niri`'s doc comment on title spam). It is written by hand because
/// the kept drawing is not part of what the state *is*.
#[derive(Debug, Clone, Default)]
pub struct Columns {
    parts: Vec<ColumnPart>,
    /// The finished picture of `parts`, and the look it was drawn with.
    ///
    /// iced calls `view` again after every message, whatever it was about, and
    /// writing the SVG each time would be work for nothing. The row never
    /// changes in place (the bridge sends a whole new `Columns`), so only the
    /// look has to be compared.
    ///
    /// Teaching note (`RefCell`): `view` only has `&self`, so an ordinary field
    /// can't be filled in from there. A `RefCell` allows it, and checks at
    /// run time, instead of at compile time, that nobody else is reading the
    /// field at that moment. All of it happens on iced's one UI thread.
    drawing: RefCell<Option<(Look, Picture)>>,
}

impl PartialEq for Columns {
    fn eq(&self, other: &Self) -> bool {
        self.parts == other.parts
    }
}

impl Columns {
    /// Wraps a derived row of parts as this module's state — the bridge's way in
    /// (`modules::niri::run_session`), and the only one.
    ///
    /// `pub(super)` rather than `pub`: the field stays private so nothing
    /// outside `modules` can hand the minimap a row it didn't derive from
    /// real niri state, while the sibling bridge — the one thing that legally
    /// *does* derive rows — can still build one without the field being open
    /// to the whole crate.
    pub(super) fn from_parts(parts: Vec<ColumnPart>) -> Self {
        Self {
            parts,
            drawing: RefCell::default(),
        }
    }

    /// The strip of a workspace with `count` columns, for the tests of the
    /// whole panel.
    #[cfg(test)]
    pub fn showing(count: usize, focused: usize) -> Self {
        let columns: Vec<usize> = (1..=count).collect();
        Self::from_parts(build_parts(&columns, Some(focused)))
    }

    /// Whether this module would draw anything right now — the presence
    /// question `Panel::island_view` asks before spending an island pill on
    /// a module. Asks the same emptiness as `view`'s early return, so the
    /// two cannot drift apart. Empty means no `$NIRI_SOCKET` (or no columns
    /// yet): the strip pill simply doesn't exist until niri speaks.
    pub fn is_present(&self) -> bool {
        !self.parts.is_empty()
    }

    /// Renders the strip as one picture, or nothing at all when the row is
    /// empty (`Space::new()` with no size is a zero-area widget — the centre
    /// row simply closes up around it).
    ///
    /// `shape` is the `strip-style` setting; every color and size comes from
    /// the theme (see [`Look::new`]). The focused part is solid `text.primary`,
    /// the design language's one documented exception to "active = selected".
    pub fn view(&self, theme: &Theme, shape: StripStyle) -> Element<'_, Message> {
        if self.parts.is_empty() {
            return Space::new().into();
        }
        let Picture {
            handle,
            width,
            height,
        } = self.picture(Look::new(theme, shape));
        svg(handle).width(width).height(height).into()
    }

    /// The picture of the strip in `look`: the kept one when it still fits,
    /// otherwise a new one. Cloning a picture is cheap, because an iced
    /// `Handle` is a shared pointer to the SVG. As the handle stays the same,
    /// so does the renderer's own copy of the finished pixels.
    fn picture(&self, look: Look) -> Picture {
        let mut drawing = self.drawing.borrow_mut();
        match &*drawing {
            Some((drawn_in, picture)) if *drawn_in == look => picture.clone(),
            _ => {
                let states: Vec<DashState> = self.parts.iter().map(|part| part.state).collect();
                let picture = braid::draw(&states, &look);
                *drawing = Some((look, picture.clone()));
                picture
            }
        }
    }

    /// No subscription of this module's own: the niri socket is shared with
    /// `modules::window_title`, so a single `modules::niri::subscription()`
    /// in `Panel::subscription` feeds both (see that module's doc comment for
    /// why one bridge rather than two connections).
    ///
    /// The method is kept — returning `Subscription::none()` — for the same
    /// reason `mark.rs`'s does: every module answers the same four questions,
    /// so the batch in `main.rs` stays a uniform list instead of special-
    /// casing the modules whose signal arrives by another route.
    pub fn subscription(&self) -> Subscription<Message> {
        Subscription::none()
    }
}

/// Turns a sorted, deduplicated column list plus the focused column into the
/// row of parts, applying the limit.
///
/// The rule: at most [`MAX_FULL_PARTS`] full parts, as a window
/// centred on the focused column and clamped to the ends of the strip; up to
/// [`MAX_STUBS_PER_END`] columns immediately outside that window become
/// dark parts (stubs), and anything further out is not drawn at all.
///
/// **Why a budget rather than niri's own idea of "off-screen"** (worth
/// knowing before changing this): the style guide describes the stubs as
/// *off-screen* columns, and niri's `WindowLayout` does carry a
/// `tile_pos_in_workspace_view` field that sounds like the answer. It is an
/// `Option`, documented as "unset for some windows", and on niri 26.04 it
/// comes back `null` for every ordinary tiled window — so it cannot decide
/// visibility today. There is also no view-scroll-offset anywhere in the IPC
/// surface to compute it from. A fixed limit gives the same picture
/// (a bounded strip that goes dark at both ends and keeps the focused column
/// in view) from information that actually exists.
///
/// Pure: no theme, no state, no I/O. Sizes enter only at render time.
/// `pub(super)` for the same reason as [`Columns::from_parts`] — the bridge
/// derives the row, this module owns what a row may look like.
pub(super) fn build_parts(columns: &[usize], focused: Option<usize>) -> Vec<ColumnPart> {
    if columns.is_empty() {
        return Vec::new();
    }

    // Position *within the list*, which is what the window maths needs — as
    // opposed to `focused`, which is niri's column number.
    let focused_at = focused.and_then(|column| columns.iter().position(|&c| c == column));

    // Half-open range of the parts shown in full.
    let (start, end) = if columns.len() <= MAX_FULL_PARTS {
        (0, columns.len())
    } else {
        // Centre on the focus; with no focus (focused window floating or on
        // another workspace) show the head of the strip.
        let centre = focused_at.unwrap_or(0);
        let start = centre.saturating_sub(MAX_FULL_PARTS / 2);
        // Clamp the *end* into range first, then re-derive the start from it,
        // so a focus near the right edge slides the whole window left instead
        // of shrinking it. `columns.len() > MAX_FULL_PARTS` on this branch,
        // so `end >= MAX_FULL_PARTS` and the subtraction cannot underflow.
        let end = (start + MAX_FULL_PARTS).min(columns.len());
        (end - MAX_FULL_PARTS, end)
    };

    let leading_stubs = start.saturating_sub(MAX_STUBS_PER_END);
    let trailing_stubs = (end + MAX_STUBS_PER_END).min(columns.len());

    let mut parts = Vec::with_capacity(trailing_stubs - leading_stubs);
    parts.extend(
        columns[leading_stubs..start]
            .iter()
            .map(|&column| ColumnPart {
                column,
                state: DashState::Stub,
            }),
    );
    parts.extend(
        columns[start..end]
            .iter()
            .enumerate()
            .map(|(offset, &column)| ColumnPart {
                column,
                state: if focused_at == Some(start + offset) {
                    DashState::Focused
                } else {
                    DashState::Rest
                },
            }),
    );
    parts.extend(
        columns[end..trailing_stubs]
            .iter()
            .map(|&column| ColumnPart {
                column,
                state: DashState::Stub,
            }),
    );
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    // The fold's tests moved to `modules::niri` alongside the fold itself
    // (2026-08-01); what remains here is the limit, which is this
    // module's own.

    // -- the limit ---------------------------------------------------------

    #[test]
    fn short_strips_have_no_stubs() {
        let columns: Vec<usize> = (1..=MAX_FULL_PARTS).collect();
        let parts = build_parts(&columns, Some(1));
        assert_eq!(parts.len(), MAX_FULL_PARTS);
        assert!(!parts.iter().any(|part| part.state == DashState::Stub));
    }

    #[test]
    fn long_strips_stub_out_at_both_ends() {
        // 21 columns, focus dead centre: a full window either side, both
        // stub allowances used.
        let columns: Vec<usize> = (1..=21).collect();
        let parts = build_parts(&columns, Some(11));

        assert_eq!(parts.len(), MAX_FULL_PARTS + 2 * MAX_STUBS_PER_END);
        assert_eq!(
            parts.iter().map(|d| d.column).collect::<Vec<_>>(),
            (3..=18).collect::<Vec<_>>()
        );
        assert_eq!(parts[0].state, DashState::Stub);
        assert_eq!(parts[1].state, DashState::Stub);
        assert_eq!(
            parts[MAX_STUBS_PER_END + MAX_FULL_PARTS / 2].state,
            DashState::Focused
        );
        assert_eq!(parts[parts.len() - 1].state, DashState::Stub);
    }

    #[test]
    fn focus_at_the_left_edge_clamps_the_window() {
        let columns: Vec<usize> = (1..=21).collect();
        let parts = build_parts(&columns, Some(1));

        // No leading stubs — there is nothing to the left of column 1.
        assert_eq!(parts[0].column, 1);
        assert_eq!(parts[0].state, DashState::Focused);
        assert_eq!(parts.len(), MAX_FULL_PARTS + MAX_STUBS_PER_END);
        assert_eq!(parts[parts.len() - 1].state, DashState::Stub);
    }

    #[test]
    fn focus_at_the_right_edge_slides_the_window_instead_of_shrinking_it() {
        let columns: Vec<usize> = (1..=21).collect();
        let parts = build_parts(&columns, Some(21));

        assert_eq!(parts.len(), MAX_FULL_PARTS + MAX_STUBS_PER_END);
        let last = parts[parts.len() - 1];
        assert_eq!(last.column, 21);
        assert_eq!(last.state, DashState::Focused);
        // Still a full window of live parts, just pushed to the right end.
        assert_eq!(
            parts.iter().filter(|d| d.state != DashState::Stub).count(),
            MAX_FULL_PARTS
        );
    }

    #[test]
    fn a_long_strip_with_no_focus_shows_its_head() {
        let columns: Vec<usize> = (1..=21).collect();
        let parts = build_parts(&columns, None);

        assert_eq!(parts[0].column, 1);
        assert!(!parts.iter().any(|part| part.state == DashState::Focused));
        assert_eq!(parts.len(), MAX_FULL_PARTS + MAX_STUBS_PER_END);
    }

    #[test]
    fn a_focus_outside_the_column_list_is_not_drawn() {
        // Defensive: a focused window whose column we haven't folded yet.
        let parts = build_parts(&[1, 2, 3], Some(9));
        assert_eq!(parts.len(), 3);
        assert!(!parts.iter().any(|part| part.state == DashState::Focused));
    }

    /// The limit, in numbers: twelve columns show in full; from the thirteenth
    /// on, up to two dark parts at an end stand for the rest.
    #[test]
    fn twelve_columns_show_in_full_and_two_dark_ones_at_each_end() {
        let shown = |count: usize, focused: usize| {
            let parts = build_parts(&(1..=count).collect::<Vec<_>>(), Some(focused));
            let dark = parts.iter().filter(|p| p.state == DashState::Stub).count();
            (parts.len() - dark, dark)
        };
        assert_eq!(shown(1, 1), (1, 0));
        assert_eq!(shown(12, 5), (12, 0));
        assert_eq!(shown(13, 1), (12, 1));
        assert_eq!(shown(16, 9), (12, 4));
        assert_eq!(shown(40, 20), (12, 4));
    }

    /// The picture is kept while nothing it shows changes, and drawn again
    /// when the look or the row does. "Kept" means the very same text in
    /// memory, and not an equal one that was written again.
    #[test]
    fn the_strip_is_drawn_again_only_when_it_changes() {
        let theme = Theme::index(midgard::theme::Mode::Dark);
        let look = Look::new(&theme, StripStyle::Knotwork);
        let columns = Columns::from_parts(build_parts(&[1, 2, 3], Some(2)));

        let text = |picture: &Picture| match picture.handle.data() {
            iced::advanced::svg::Data::Bytes(bytes) => bytes.as_ptr(),
            iced::advanced::svg::Data::Path(_) => panic!("the braid is not a file"),
        };
        let first = columns.picture(look);
        assert_eq!(text(&columns.picture(look)), text(&first));

        let twist = columns.picture(Look::new(&theme, StripStyle::Twist));
        assert_ne!(twist.handle.id(), first.handle.id());
        let light = Theme::index(midgard::theme::Mode::Light);
        let light = columns.picture(Look::new(&light, StripStyle::Knotwork));
        assert_ne!(light.handle.id(), first.handle.id());

        let moved = Columns::from_parts(build_parts(&[1, 2, 3], Some(3)));
        assert_ne!(moved.picture(look).handle.id(), first.handle.id());
    }

    /// The state wrapper the bridge builds rows through — an empty row is the
    /// module's "nothing to draw" state, and a non-empty one is present.
    #[test]
    fn presence_follows_the_row_of_parts() {
        assert!(!Columns::default().is_present());
        assert!(Columns::from_parts(build_parts(&[1, 2], Some(1))).is_present());
    }
}
