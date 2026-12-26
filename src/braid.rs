//! Drawing the niri column strip as a braid (style guide §9, "The braid").
//!
//! [`draw`] turns the parts of the strip, one per niri column, into one
//! picture. It knows nothing about niri or iced's widgets: `modules::columns`
//! decides which columns are parts, keeps the finished picture and puts it on
//! the bar.
//!
//! The picture is an SVG, written as text and handed to iced's `svg` widget,
//! which the panel already uses for its icons. The renderer rasterizes it once
//! at the screen's real scale and keeps the result, so the strands are crisp at
//! scale 1.5 and an unchanged strip costs nothing. Unlike an icon it is drawn
//! without a tint, because it holds more than one color.
//!
//! # How a crossing is drawn
//!
//! The strands are painted in layers. First every strand, in full. Then, at
//! each crossing, a wider line in the ground color along the strand that
//! passes *over*, which cuts the other one short on both sides; and last the
//! over strand again, on top of that cut. The second painting is longer than
//! the cut, so no end of the cut shows as a seam in the strand.

use std::f32::consts::FRAC_PI_2;
use std::fmt::Write;

use iced::widget::svg::Handle;
use iced::Color;
use midgard::convert::ColorExt;
use midgard::style::braid::strand;
use midgard::style::container::DashState;
use midgard::{Chrome, Theme};

use crate::config::StripStyle;

/// A point of the picture, in logical pixels. `y` grows downward, as in SVG.
type Point = (f32, f32);

/// Everything besides the parts that decides how the braid looks: the shape
/// from the settings, and the colors and sizes from the theme.
///
/// `PartialEq` is what lets `modules::columns` see that a finished picture
/// is still good.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    shape: StripStyle,
    /// `surface.base`, which the bar and the islands are filled with.
    ground: Color,
    focused: Color,
    rest: Color,
    stub: Color,
    height: f32,
    /// How far the outer strands swing from the middle: half `braid_span`.
    swing: f32,
    line: f32,
    line_focused: f32,
    column: f32,
    column_focused: f32,
    column_beard: f32,
    gap: f32,
}

impl Look {
    pub fn new(theme: &Theme, shape: StripStyle) -> Self {
        const CX: Chrome = Chrome::Shell;
        let sizes = &theme.sizes;
        Self {
            shape,
            ground: Color {
                a: 1.0,
                ..theme.ground(CX).surface.base.into_iced()
            },
            focused: strand(theme, CX, DashState::Focused),
            rest: strand(theme, CX, DashState::Rest),
            stub: strand(theme, CX, DashState::Stub),
            height: sizes.braid_height,
            swing: sizes.braid_span / 2.0,
            line: sizes.braid_strand,
            line_focused: sizes.braid_strand_focused,
            column: sizes.braid_column,
            column_focused: sizes.braid_column_focused,
            column_beard: sizes.braid_column_beard,
            gap: sizes.braid_crossing_gap,
        }
    }

    fn color(&self, state: DashState) -> Color {
        match state {
            DashState::Focused => self.focused,
            DashState::Rest => self.rest,
            DashState::Stub => self.stub,
        }
    }

    /// How long a part is.
    fn length(&self, state: DashState) -> f32 {
        match (state, self.shape) {
            (DashState::Focused, _) => self.column_focused,
            (_, StripStyle::Beard) => self.column_beard,
            (_, StripStyle::Knotwork | StripStyle::Twist) => self.column,
        }
    }

    /// How thick the strands of a part are. Only `beard` makes the focused
    /// ones thicker; the other shapes fill the loop instead.
    fn thickness(&self, state: DashState) -> f32 {
        match (state, self.shape) {
            (DashState::Focused, StripStyle::Beard) => self.line_focused,
            _ => self.line,
        }
    }
}

/// The finished picture and its size in logical pixels.
#[derive(Debug, Clone)]
pub struct Picture {
    pub handle: Handle,
    pub width: f32,
    pub height: f32,
}

/// Draw the braid with one part per entry of `parts`, left to right. There has
/// to be at least one.
pub fn draw(parts: &[DashState], look: &Look) -> Picture {
    let length: f32 = parts.iter().map(|part| look.length(*part)).sum();
    // Room for the rounded ends, which reach half a line past the braid.
    let cap = look.line.max(look.line_focused) / 2.0;
    // An even size, because the renderer scales from whole pixels to whole
    // pixels: at scale 1.5 an odd one would be stretched a little.
    let width = round_up_to_even(length + 2.0 * cap);
    let height = round_up_to_even(look.height);

    // Where each part starts, plus the end of the last one.
    let mut edges = vec![(width - length) / 2.0];
    for part in parts {
        edges.push(edges[edges.len() - 1] + look.length(*part));
    }
    let mut braid = Braid {
        parts,
        look,
        edges,
        middle: height / 2.0,
        svg: String::new(),
    };
    match look.shape {
        StripStyle::Knotwork | StripStyle::Twist => braid.two_strands(),
        StripStyle::Beard => braid.three_strands(),
    }

    // The picture brings its own ground. It is the color that is behind it
    // anyway, but with it every pixel is opaque, and that matters: the wgpu
    // renderer darkens the half-covered pixels at the edge of a shape in an
    // SVG that has no tint, which would show on a light ground.
    let svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width}\" height=\"{height}\" \
         viewBox=\"0 0 {width} {height}\"><rect width=\"{width}\" height=\"{height}\" \
         fill=\"{}\"/>{}</svg>",
        hex(look.ground),
        braid.svg
    );
    Picture {
        handle: Handle::from_memory(svg.into_bytes()),
        width,
        height,
    }
}

fn round_up_to_even(length: f32) -> f32 {
    (length / 2.0).ceil() * 2.0
}

fn hex(color: Color) -> String {
    let [r, g, b, _] = color.into_rgba8();
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// The braid while it is being drawn.
struct Braid<'a> {
    parts: &'a [DashState],
    look: &'a Look,
    /// Where each part starts, plus the end of the last one.
    edges: Vec<f32>,
    /// The height of the braid's middle line.
    middle: f32,
    /// The shapes drawn so far, bottom layer first.
    svg: String,
}

impl Braid<'_> {
    /// Add a line through `points`. Its ends are cut off straight, so that a
    /// color stops exactly where its part does.
    fn line(&mut self, points: &[Point], color: Color, thickness: f32) {
        self.shape("polyline", points, "none", color, thickness);
    }

    fn shape(&mut self, tag: &str, points: &[Point], fill: &str, stroke: Color, thickness: f32) {
        let _ = write!(self.svg, "<{tag} points=\"");
        for (x, y) in points {
            // Writing into a `String` cannot fail.
            let _ = write!(self.svg, "{x:.2},{y:.2} ");
        }
        let _ = write!(
            self.svg,
            "\" fill=\"{fill}\" stroke=\"{}\" stroke-width=\"{thickness}\" \
             stroke-linejoin=\"round\"/>",
            hex(stroke)
        );
    }

    // -- `knotwork` and `twist` --------------------------------------------

    /// Two strands that swap sides where two columns meet, so each column is
    /// one closed loop between two crossings.
    fn two_strands(&mut self) {
        let look = *self.look;
        for (i, part) in self.parts.iter().enumerate() {
            let color = look.color(*part);
            // Once around the loop, starting at its left end.
            let mut ring = self.quarter(i, Side::Left, Half::Upper);
            ring.extend(self.quarter(i, Side::Right, Half::Upper).iter().rev());
            ring.extend(self.quarter(i, Side::Right, Half::Lower));
            ring.extend(self.quarter(i, Side::Left, Half::Lower).iter().rev());
            self.shape("polygon", &ring, "none", color, look.line);
        }

        for i in 1..self.parts.len() {
            // The strand that rises from left to right is the one on top, at
            // every crossing. That is what makes it a twist.
            let left = self.quarter(i - 1, Side::Right, Half::Lower);
            let right = self.quarter(i, Side::Left, Half::Upper);
            let joined = |left: &[Point], right: &[Point]| {
                let mut points: Vec<Point> = left.iter().rev().copied().collect();
                points.extend(right);
                points
            };
            // Half of the way to the middle of the loops is well past the
            // other strand, and short of the end of the second painting.
            let cut = joined(&first_part(&left, 0.5), &first_part(&right, 0.5));
            self.line(&cut, look.ground, look.line + 2.0 * look.gap);

            let [before, after] = [i - 1, i].map(|part| look.color(self.parts[part]));
            // The left color runs on a little under the right one, so that the
            // ground does not shine through where they meet.
            let start = first_part(&right, UNDERLAP);
            self.line(&joined(&left, &start), before, look.line);
            self.line(&right, after, look.line);
        }

        for (i, part) in self.parts.iter().enumerate() {
            if *part == DashState::Focused {
                self.fill_loop(i);
            }
        }
    }

    /// Fill the loop of part `i`, with a rim of ground between the filling and
    /// the strands. No token gives that rim. One and a half crossing gaps is
    /// close to the approved mockup, and keeps the filling clear of the cuts
    /// at both crossings.
    fn fill_loop(&mut self, i: usize) {
        let inset = self.look.line / 2.0 + 1.5 * self.look.gap;
        let climb = self.climb(i);
        // The part of the climb that is more than `inset` from the middle
        // line, moved toward it by that much.
        let mut rim: Vec<Point> = Vec::new();
        for pair in climb.windows(2) {
            let [(x0, y0), (x1, y1)] = [pair[0], pair[1]];
            if y1 <= inset {
                continue;
            }
            if y0 <= inset {
                rim.push((x0 + (x1 - x0) * (inset - y0) / (y1 - y0), 0.0));
            }
            rim.push((x1, y1 - inset));
        }
        let (start, end) = (self.edges[i], self.edges[i + 1]);
        let middle = self.middle;
        let mut points: Vec<Point> = Vec::new();
        points.extend(rim.iter().map(|(x, y)| (start + x, middle - y)));
        points.extend(rim.iter().rev().map(|(x, y)| (end - x, middle - y)));
        points.extend(rim.iter().map(|(x, y)| (end - x, middle + y)));
        points.extend(rim.iter().rev().map(|(x, y)| (start + x, middle + y)));
        let color = self.look.color(self.parts[i]);
        self.shape("polygon", &points, &hex(color), color, 0.0);
    }

    /// One strand of part `i` from its crossing on `side` to the middle of the
    /// part.
    fn quarter(&self, i: usize, side: Side, half: Half) -> Vec<Point> {
        let place = |(x, y): Point| {
            let x = match side {
                Side::Left => self.edges[i] + x,
                Side::Right => self.edges[i + 1] - x,
            };
            let y = match half {
                Half::Upper => self.middle - y,
                Half::Lower => self.middle + y,
            };
            (x, y)
        };
        self.climb(i).into_iter().map(place).collect()
    }

    /// How a strand of part `i` leaves the middle line: points from the
    /// crossing, at `(0, 0)`, to the middle of the part, `swing` away from it.
    fn climb(&self, i: usize) -> Vec<Point> {
        let look = self.look;
        let half = look.length(self.parts[i]) / 2.0;
        match look.shape {
            // Always as steep as in an ordinary column, so a strand runs
            // straight through a crossing with the focused column. That one is
            // longer, and its strands level off when they reach the top.
            StripStyle::Knotwork => {
                let top = (look.column / 2.0).min(half);
                vec![(0.0, 0.0), (top, look.swing), (half, look.swing)]
            }
            _ => curve(0.0, 1.0)
                .map(|t| (half * t, look.swing * (t * FRAC_PI_2).sin()))
                .collect(),
        }
    }

    // -- `beard` -----------------------------------------------------------

    /// Three strands in a plait. Each swings from one side to the other and
    /// back, a third of a turn behind the one before it. Two of them cross six
    /// times in a turn, at even distances, by turns below and above the middle
    /// line; the third is at the far side then.
    ///
    /// Everything here is measured in crossings, counted from the left end:
    /// `at = 2.5` is halfway between the second crossing and the third. An
    /// ordinary column is two crossings long and the focused one three, so two
    /// parts always meet at a crossing, and the strands of the longer part
    /// keep the same slope.
    fn three_strands(&mut self) {
        let look = *self.look;
        let mut starts = vec![0];
        for part in self.parts {
            starts.push(starts[starts.len() - 1] + crossings(*part));
        }
        let end = starts[self.parts.len()];
        let plait = Plait { starts, end };

        // The strands, part by part. Each part but the focused one runs on a
        // little under the next, so no seam shows where the colors change;
        // the focused one is drawn last because its strands are thicker.
        let focused = self
            .parts
            .iter()
            .position(|part| *part == DashState::Focused);
        let last = self.parts.len() - 1;
        let before = 0..focused.unwrap_or(last + 1);
        let after = focused.map_or(last + 1..last + 1, |i| i + 1..last + 1);
        let order = before
            .map(|i| (i, 0.0, UNDERLAP))
            .chain(after.rev().map(|i| (i, UNDERLAP, 0.0)))
            .chain(focused.map(|i| (i, 0.0, 0.0)));
        for (i, back, on) in order {
            let from = (plait.starts[i] as f32 - back).max(0.0);
            let to = (plait.starts[i + 1] as f32 + on).min(end as f32);
            for strand in 0..3 {
                let points = self.strand(&plait, strand, from, to);
                let part = self.parts[i];
                self.line(&points, look.color(part), look.thickness(part));
            }
        }

        for crossing in 1..end {
            // The strand coming from the outside passes over, on both sides.
            // Below the middle line (the even crossings) that is the rising
            // one, above it the falling one.
            let over = (0..3)
                .find(|strand| turn(*strand, crossing) == if crossing % 2 == 0 { 150 } else { 330 })
                .unwrap_or(0);
            let at = crossing as f32;
            let [left, right] = [crossing - 1, crossing].map(|at| self.parts[plait.part(at)]);

            // Where the focused part begins or ends, one of the two strands is
            // thick on one side only. The cut is then wide enough for both.
            let thickness = look.thickness(left).max(look.thickness(right));
            let cut = self.strand(&plait, over, at - CUT, at + CUT);
            self.line(&cut, look.ground, thickness + 2.0 * look.gap);

            // As above, the thicker side is drawn last and has the exact end.
            let mut halves = [
                (left, at - REPAINT, at + UNDERLAP),
                (right, at, at + REPAINT),
            ];
            if left == DashState::Focused && right != left {
                halves = [
                    (right, at - UNDERLAP, at + REPAINT),
                    (left, at - REPAINT, at),
                ];
            }
            for (part, from, to) in halves {
                let points = self.strand(&plait, over, from, to);
                self.line(&points, look.color(part), look.thickness(part));
            }
        }

        // At both ends the three strands run together, tied off with a dot.
        for (x, part) in [(self.edges[0], 0), (self.edges[last + 1], last)] {
            let _ = write!(
                self.svg,
                "<circle cx=\"{x:.2}\" cy=\"{:.2}\" r=\"{:.2}\" fill=\"{}\"/>",
                self.middle,
                look.line_focused / 2.0,
                hex(look.color(self.parts[part]))
            );
        }
    }

    /// The points of one strand between two places in the plait.
    fn strand(&self, plait: &Plait, strand: i32, from: f32, to: f32) -> Vec<Point> {
        curve(from, to)
            .map(|at| {
                let i = plait.part(at as i32);
                let start = plait.starts[i];
                let along = (at - start as f32) / (plait.starts[i + 1] - start) as f32;
                let x = self.edges[i] + along * (self.edges[i + 1] - self.edges[i]);

                // At each end the strands run together. The square root keeps
                // them apart until close to the end, which leaves room for the
                // gaps of the last crossing.
                let from_end = at.min(plait.end as f32 - at).clamp(0.0, 1.0);
                let swing = self.look.swing * (from_end * FRAC_PI_2).sin().sqrt();
                let turn = (TURN_AT_START + 120 * strand) as f32 + at * TURN_PER_CROSSING as f32;
                (x, self.middle + swing * turn.to_radians().sin())
            })
            .collect()
    }
}

/// Which end of a part.
#[derive(Clone, Copy)]
enum Side {
    Left,
    Right,
}

/// Which side of the middle line.
#[derive(Clone, Copy)]
enum Half {
    Upper,
    Lower,
}

/// Where the parts of a plait start, counted in crossings.
struct Plait {
    /// The start of each part, plus the end of the last one.
    starts: Vec<i32>,
    end: i32,
}

impl Plait {
    /// The part that the stretch after crossing `at` belongs to. The end of
    /// the plait belongs to the last part.
    fn part(&self, at: i32) -> usize {
        let after = self.starts.partition_point(|start| *start <= at);
        after.clamp(1, self.starts.len() - 1) - 1
    }
}

/// How many crossings long a part of the plait is.
fn crossings(part: DashState) -> i32 {
    match part {
        DashState::Focused => 3,
        DashState::Rest | DashState::Stub => 2,
    }
}

/// How far a strand is in its swing at a crossing, in degrees from 0 to 359.
fn turn(strand: i32, crossing: i32) -> i32 {
    (TURN_AT_START + 120 * strand + TURN_PER_CROSSING * crossing) % 360
}

/// The plait starts at a crossing: at 30 degrees the first strand is where the
/// second one, 120 degrees further, is too.
const TURN_AT_START: i32 = 30;
const TURN_PER_CROSSING: i32 = 60;

/// How far, in crossings, the cut for the over strand goes to each side. It
/// has to pass the whole width of the other strand.
const CUT: f32 = 0.5;
/// How far the over strand is painted again, to each side: past the cut.
const REPAINT: f32 = 0.6;
/// How far a color runs on under the next one: in crossings for the plait, in
/// quarters of a loop for the two strands.
const UNDERLAP: f32 = 0.05;

/// Numbers from `from` to `to`, close enough together that a line through the
/// points looks like a curve: the steps are a fraction of a pixel long.
fn curve(from: f32, to: f32) -> impl Iterator<Item = f32> {
    const STEPS: u8 = 16;
    let steps = ((to - from).abs() * f32::from(STEPS)).ceil().max(1.0) as usize;
    (0..=steps).map(move |step| from + (to - from) * step as f32 / steps as f32)
}

/// The first `share` of a line, from 0 to 1, measured along x.
fn first_part(points: &[Point], share: f32) -> Vec<Point> {
    let (Some(first), Some(last)) = (points.first(), points.last()) else {
        return Vec::new();
    };
    let limit = first.0 + (last.0 - first.0) * share;
    let mut part = vec![*first];
    for pair in points.windows(2) {
        let [(x0, y0), (x1, y1)] = [pair[0], pair[1]];
        // Whether `x1` is past the limit, whichever way the line runs.
        if (x1 - limit) * (x1 - x0) > 0.0 {
            part.push((limit, y0 + (y1 - y0) * (limit - x0) / (x1 - x0)));
            break;
        }
        part.push((x1, y1));
    }
    part
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::PI;

    use iced::widget::{container, svg};
    use midgard::theme::Mode;
    use DashState::{Focused, Rest, Stub};

    const SHAPES: [StripStyle; 3] = [StripStyle::Knotwork, StripStyle::Twist, StripStyle::Beard];

    /// Themes with a dark ground, a light one, and see-through text tiers.
    fn themes() -> [Theme; 3] {
        [
            Theme::index(Mode::Dark),
            Theme::index(Mode::Light),
            Theme::classic(Mode::Dark),
        ]
    }

    /// A picture of a braid, as rows of colors, two pixels per logical pixel.
    struct Shot {
        look: Look,
        width: usize,
        pixels: Vec<[u8; 4]>,
    }

    impl Shot {
        fn of(theme: &Theme, shape: StripStyle, parts: &[DashState]) -> Self {
            let look = Look::new(theme, shape);
            let picture = draw(parts, &look);
            let size = iced::Size::new(picture.width, picture.height);
            let element = container(
                svg(picture.handle)
                    .width(picture.width)
                    .height(picture.height),
            );
            let bytes = crate::testing::pixels::<()>(size, element);
            Self {
                look,
                width: (picture.width * 2.0) as usize,
                pixels: bytes.as_chunks::<4>().0.to_vec(),
            }
        }

        fn is(&self, index: usize, color: Color) -> bool {
            let want = color.into_rgba8();
            (0..3).all(|i| self.pixels[index][i].abs_diff(want[i]) <= 2)
        }

        fn count(&self, color: Color) -> usize {
            (0..self.pixels.len())
                .filter(|&i| self.is(i, color))
                .count()
        }

        /// The ground pixels that a walk over the ground from the top left
        /// corner does not reach: the inside of closed loops.
        fn enclosed_ground(&self) -> usize {
            let mut seen = vec![false; self.pixels.len()];
            let mut next = vec![0];
            while let Some(i) = next.pop() {
                if seen[i] || !self.is(i, self.look.ground) {
                    continue;
                }
                seen[i] = true;
                let x = i % self.width;
                if x > 0 {
                    next.push(i - 1);
                }
                if x + 1 < self.width {
                    next.push(i + 1);
                }
                if i >= self.width {
                    next.push(i - self.width);
                }
                if i + self.width < self.pixels.len() {
                    next.push(i + self.width);
                }
            }
            self.count(self.look.ground) - seen.iter().filter(|&&seen| seen).count()
        }
    }

    /// Focused, other columns and columns past the limit each have their own
    /// color, and a color is there only when a part has that state.
    #[test]
    fn the_three_levels_have_three_colors() {
        for theme in themes() {
            for shape in SHAPES {
                let all = Shot::of(&theme, shape, &[Stub, Rest, Focused, Rest, Stub]);
                assert!(all.count(all.look.focused) > 0, "{shape:?}");
                assert!(all.count(all.look.rest) > 0, "{shape:?}");
                assert!(all.count(all.look.stub) > 0, "{shape:?}");

                let no_focus = Shot::of(&theme, shape, &[Rest, Rest]);
                assert_eq!(no_focus.count(no_focus.look.focused), 0, "{shape:?}");
            }
        }
    }

    /// One column on its own is finished: its outline is closed at both ends,
    /// so the ground inside it is cut off from the ground around it.
    #[test]
    fn a_single_column_is_closed_at_both_ends() {
        for shape in SHAPES {
            for part in [Focused, Rest] {
                let shot = Shot::of(&Theme::index(Mode::Dark), shape, &[part]);
                assert!(shot.enclosed_ground() > 20, "{shape:?} {part:?}");
            }
        }
    }

    /// Where two columns meet, one strand runs through and the other stops
    /// short of it on both sides: on the under strand's path there is ground
    /// on both sides of the crossing, and on the over strand's path none.
    #[test]
    fn one_strand_passes_over_the_other() {
        for shape in SHAPES {
            let shot = Shot::of(&Theme::index(Mode::Dark), shape, &[Rest, Rest]);
            let look = shot.look;
            // How steep the strands are at the crossing, and how far below the
            // middle line it is. (The derivatives of the curves in `climb` and
            // `strand`.)
            let (rise, below) = match shape {
                StripStyle::Knotwork => (2.0 * look.swing / look.column, 0.0),
                StripStyle::Twist => (PI * look.swing / look.column, 0.0),
                StripStyle::Beard => (
                    look.swing * (PI / 6.0).cos() * (PI / 3.0) / (look.column_beard / 2.0),
                    look.swing / 2.0,
                ),
            };
            let rows = shot.pixels.len() / shot.width;
            let ground_at = |along: f32, slope: f32| {
                let x = shot.width as f32 / 2.0 + along * 2.0;
                let y = rows as f32 / 2.0 + (below + along * slope) * 2.0;
                shot.is(y as usize * shot.width + x as usize, look.ground)
            };
            // The middle of the gap: this far from the over strand's middle,
            // measured along the under strand and then along x.
            let angle = rise.atan();
            let away = (look.line + look.gap) / 2.0 / (2.0 * angle).sin() * angle.cos();
            for along in [-away, away] {
                assert!(ground_at(along, rise), "{shape:?}: the under strand stops");
                assert!(!ground_at(along, -rise), "{shape:?}: the over one runs on");
            }
            assert!(!ground_at(0.0, rise), "{shape:?}: the strands cross");
        }
    }

    /// The focused column stands out by more than its color and length: its
    /// loop is filled, or in `beard` its strands are thicker.
    #[test]
    fn the_focused_column_is_filled_or_thicker() {
        let theme = Theme::index(Mode::Dark);
        let lit = |shape| {
            let shot = Shot::of(&theme, shape, &[Rest, Focused, Rest]);
            // The pixel in the very middle of the picture.
            let rows = shot.pixels.len() / shot.width;
            shot.is(rows / 2 * shot.width + shot.width / 2, shot.look.focused)
        };
        assert!(lit(StripStyle::Knotwork));
        assert!(lit(StripStyle::Twist));

        // In `beard` the strands are thicker instead: with the same thickness
        // as the others there is less of the focused color.
        let shot = |theme: &Theme| Shot::of(theme, StripStyle::Beard, &[Rest, Focused, Rest]);
        let thick = shot(&theme);
        let mut even = theme.clone();
        even.sizes.braid_strand_focused = even.sizes.braid_strand;
        let thin = shot(&even);
        assert!(thick.count(thick.look.focused) > thin.count(thin.look.focused));
    }

    /// Every part adds its length, and the focused one is longer.
    #[test]
    fn the_braid_grows_with_the_columns() {
        let theme = Theme::index(Mode::Dark);
        for shape in SHAPES {
            let look = Look::new(&theme, shape);
            let width = |parts: &[DashState]| draw(parts, &look).width;
            // The picture's width is rounded up to an even number.
            let near = |a: f32, b: f32| (a - b).abs() <= 2.0;
            let column = look.length(Rest);
            assert!(near(width(&[Rest; 7]) - width(&[Rest; 3]), 4.0 * column));
            assert!(near(
                width(&[Rest, Focused]) - width(&[Rest, Rest]),
                look.column_focused - column
            ));
            assert!(look.column_focused > column);
            assert_eq!(draw(&[Rest], &look).height, look.height);
        }
    }

    /// The renderer scales a picture from whole pixels to whole pixels, so at
    /// scale 1.5 only an even size is drawn at exactly that scale.
    #[test]
    fn the_picture_has_an_even_size() {
        for shape in SHAPES {
            let look = Look::new(&Theme::index(Mode::Dark), shape);
            for count in 1..=16 {
                let picture = draw(&vec![Rest; count], &look);
                assert_eq!(picture.width % 2.0, 0.0);
                assert_eq!(picture.height % 2.0, 0.0);
            }
        }
    }
}
