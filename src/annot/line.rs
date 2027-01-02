//! The shape of a line or an arrow, pure: the way it takes (its course), its two ends and its dashes, as plain geometry in the picture's
//! pixels. The screen, the file, the hit test, the background fills and the small pictures of the line options all read it from here,
//! so that they cannot disagree.

use super::model::{Grip, PtF, Tool, arrow_shape, dist_to_segment};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Route {
    #[default]
    Straight,
    /// Horizontal and vertical segments only.
    Elbow,
    Curved,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Dash {
    #[default]
    Solid,
    Dashed,
    Dotted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum End {
    #[default]
    None,
    Arrow,
    OpenArrow,
    Triangle,
    Diamond,
    HollowDiamond,
    Circle,
    /// A short stroke across the line: a T.
    Bar,
}

impl Route {
    pub const ALL: [Route; 3] = [Route::Straight, Route::Elbow, Route::Curved];
}

impl Dash {
    pub const ALL: [Dash; 3] = [Dash::Solid, Dash::Dashed, Dash::Dotted];
}

impl End {
    pub const ALL: [End; 8] = [End::None, End::Arrow, End::OpenArrow, End::Triangle, End::Diamond, End::HollowDiamond, End::Circle, End::Bar];

    /// Its length along the line, in heads (the length of the filled arrow's).
    fn length(self) -> f32 {
        match self {
            End::None => 0.0,
            End::Arrow | End::Triangle => 1.0,
            End::OpenArrow => 0.95,
            End::Diamond | End::HollowDiamond => 1.35,
            End::Circle => 0.7,
            End::Bar => 0.4,
        }
    }

    /// How far before the tip the stroke stops, in heads. (A hollow end: where the line leaves its outline.)
    fn stop(self) -> f32 {
        match self {
            End::None | End::Triangle | End::HollowDiamond | End::Bar => 0.0,
            End::Arrow => 0.8,
            End::OpenArrow => 0.12,
            End::Diamond => 1.2,
            End::Circle => 0.5,
        }
    }
}

/// What can be chosen about a line besides its colour and size.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Look {
    pub route: Route,
    pub dash: Dash,
    pub start: End,
    pub end: End,
}

/// One choice of the line options.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Route(Route),
    Dash(Dash),
    Start(End),
    End(End),
}

impl Look {
    /// What `tool` starts with: the arrow has its head, the line has none.
    pub fn of(tool: Tool) -> Look {
        Look { end: if tool == Tool::Arrow { End::Arrow } else { End::None }, ..Look::default() }
    }

    pub fn with(self, choice: Choice) -> Look {
        match choice {
            Choice::Route(route) => Look { route, ..self },
            Choice::Dash(dash) => Look { dash, ..self },
            Choice::Start(start) => Look { start, ..self },
            Choice::End(end) => Look { end, ..self },
        }
    }

    pub fn has(self, choice: Choice) -> bool {
        self.with(choice) == self
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Shape {
    pub a: PtF,
    pub b: PtF,
    /// The points it runs through between its ends. An elbow reads only the first, for its middle segment; the others are kept for
    /// the day the route is changed back.
    pub bends: Vec<PtF>,
    pub look: Look,
}

/// Parts shorter than this (times the unit) get no handle to bend them.
const PART_MIN: f32 = 36.0;
/// How far a curve without bend points swings out, as a share of its length.
const BOW: f32 = 0.2;
/// Points closer than this are one point.
const SAME: f32 = 0.01;

fn dist(a: PtF, b: PtF) -> f32 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

fn mix(a: PtF, b: PtF, t: f32) -> PtF {
    (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
}

impl Shape {
    pub fn new(a: PtF, b: PtF, look: Look) -> Shape {
        Shape { a, b, bends: Vec::new(), look }
    }

    pub fn translate(&self, d: PtF) -> Shape {
        let mv = |p: PtF| (p.0 + d.0, p.1 + d.1);
        Shape { a: mv(self.a), b: mv(self.b), bends: self.bends.iter().map(|p| mv(*p)).collect(), look: self.look }
    }

    /// Whether an elbow leaves and arrives horizontally: its middle segment is then the vertical one.
    pub fn across(&self) -> bool {
        (self.b.0 - self.a.0).abs() >= (self.b.1 - self.a.1).abs()
    }

    /// The point a curve without bend points runs through: beside its middle, above it for a line drawn to the right.
    fn bow(&self) -> PtF {
        let (dx, dy) = (self.b.0 - self.a.0, self.b.1 - self.a.1);
        let m = mix(self.a, self.b, 0.5);
        (m.0 + dy * BOW, m.1 - dx * BOW)
    }

    fn elbow(&self) -> Vec<PtF> {
        let (a, b) = (self.a, self.b);
        let bend = self.bends.first();
        if self.across() {
            let x = bend.map_or((a.0 + b.0) / 2.0, |p| p.0);
            if (a.1 - b.1).abs() < 0.5 { vec![a, b] } else { vec![a, (x, a.1), (x, b.1), b] }
        } else {
            let y = bend.map_or((a.1 + b.1) / 2.0, |p| p.1);
            if (a.0 - b.0).abs() < 0.5 { vec![a, b] } else { vec![a, (a.0, y), (b.0, y), b] }
        }
    }

    /// The line's parts between the points it must pass: one more than there are bend points (a curve without any has its own).
    fn parts(&self) -> Vec<Vec<PtF>> {
        let mut knots = vec![self.a];
        knots.extend(&self.bends);
        if self.look.route == Route::Curved && self.bends.is_empty() {
            knots.push(self.bow());
        }
        knots.push(self.b);
        if self.look.route == Route::Curved { spline(&knots) } else { knots.windows(2).map(|w| w.to_vec()).collect() }
    }

    /// The points of the line from its start to its end; a curve as so many short pieces that no corner shows.
    pub fn course(&self) -> Vec<PtF> {
        let points = if self.look.route == Route::Elbow { self.elbow() } else { self.parts().concat() };
        let mut out: Vec<PtF> = Vec::with_capacity(points.len());
        for p in points {
            if out.last().is_none_or(|q| dist(*q, p) > SAME) {
                out.push(p);
            }
        }
        if out.len() < 2 { vec![self.a, self.b] } else { out }
    }

    /// What the line can be bent by, besides its two ends: the bend points, then a lighter handle in the middle of every part that is
    /// long enough, or an elbow's middle segment. `unit`: picture pixels of a logical pixel on the screen.
    pub fn handles(&self, unit: f32) -> Vec<(Grip, PtF)> {
        if self.look.route == Route::Elbow {
            return match self.elbow()[..] {
                [_, p, q, _] => vec![(Grip::Middle, mix(p, q, 0.5))],
                _ => Vec::new(),
            };
        }
        let mut out: Vec<(Grip, PtF)> = self.bends.iter().enumerate().map(|(i, p)| (Grip::Bend(i), *p)).collect();
        if self.look.route == Route::Curved && self.bends.is_empty() {
            if dist(self.a, self.b) >= PART_MIN * unit {
                out.push((Grip::NewBend(0), self.bow()));
            }
            return out;
        }
        for (i, part) in self.parts().iter().enumerate() {
            let part = Ruler::new(part);
            if part.length() >= PART_MIN * unit {
                out.push((Grip::NewBend(i), part.along(part.length() / 2.0)));
            }
        }
        out
    }

    /// The shape with one of its [`Shape::handles`] dragged to `p`.
    pub fn bent(&self, grip: Grip, p: PtF) -> Shape {
        let mut s = self.clone();
        match grip {
            Grip::NewBend(i) if i <= s.bends.len() => s.bends.insert(i, p),
            Grip::Bend(i) if i < s.bends.len() => s.bends[i] = p,
            Grip::Middle if s.bends.is_empty() => s.bends.push(p),
            Grip::Middle => s.bends[0] = p,
            _ => {}
        }
        s
    }

    /// Whether `p` is on the line or one of its ends, within `tol`.
    pub fn hit(&self, p: PtF, width: f32, tol: f32) -> bool {
        let reach = width / 2.0 + tol;
        self.course().windows(2).any(|w| dist_to_segment(p, w[0], w[1]) <= reach) || drawn(self, width).heads.iter().any(|h| h.near(p, reach))
    }
}

/// A centripetal Catmull-Rom spline: it passes through every point, and makes no loops where points lie close together. One polyline
/// for each pair of neighbours.
fn spline(knots: &[PtF]) -> Vec<Vec<PtF>> {
    // (points on top of each other have no direction between them: the curve sees one of them)
    let mut distinct: Vec<PtF> = Vec::new();
    let mut from = Vec::with_capacity(knots.len());
    for p in knots {
        if distinct.last().is_none_or(|q| dist(*q, *p) > SAME) {
            distinct.push(*p);
        }
        from.push(distinct.len() - 1);
    }
    from.windows(2).zip(knots.windows(2)).map(|(ix, pair)| if ix[0] == ix[1] { pair.to_vec() } else { spline_part(&distinct, ix[0]) }).collect()
}

/// The part from `p[i]` to `p[i + 1]`, neighbours in `p` being apart.
fn spline_part(p: &[PtF], i: usize) -> Vec<PtF> {
    let (p1, p2) = (p[i], p[i + 1]);
    // (beyond the ends: the neighbour mirrored)
    let p0 = if i > 0 { p[i - 1] } else { mix(p2, p1, 2.0) };
    let p3 = if i + 2 < p.len() { p[i + 2] } else { mix(p1, p2, 2.0) };
    let t1 = dist(p0, p1).sqrt();
    let t2 = t1 + dist(p1, p2).sqrt();
    let t3 = t2 + dist(p2, p3).sqrt();
    let at = |t: f32| {
        let a = mix(p0, p1, t / t1);
        let b = mix(p1, p2, (t - t1) / (t2 - t1));
        let c = mix(p2, p3, (t - t2) / (t3 - t2));
        mix(mix(a, b, t / t2), mix(b, c, (t - t1) / (t3 - t1)), (t - t1) / (t2 - t1))
    };
    let sample = |n: usize| -> Vec<PtF> { (0..=n).map(|k| if k == 0 { p1 } else if k == n { p2 } else { at(t1 + (t2 - t1) * k as f32 / n as f32) }).collect() };
    // (pieces of two pixels; longer ones only on a line longer than any screen is wide)
    sample(((length(&sample(8)) / 2.0).ceil() as usize).clamp(2, 2000))
}

fn length(points: &[PtF]) -> f32 {
    points.windows(2).map(|w| dist(w[0], w[1])).sum()
}

/// A polyline with the distance of each of its points from the beginning, so that places along it are found without walking it.
struct Ruler<'a> {
    points: &'a [PtF],
    at: Vec<f32>,
}

impl<'a> Ruler<'a> {
    fn new(points: &'a [PtF]) -> Ruler<'a> {
        let mut at = Vec::with_capacity(points.len());
        let mut sum = 0.0;
        for (i, p) in points.iter().enumerate() {
            if i > 0 {
                sum += dist(points[i - 1], *p);
            }
            at.push(sum);
        }
        Ruler { points, at }
    }

    fn length(&self) -> f32 {
        self.at[self.at.len() - 1]
    }

    /// The point `d` along the line (its end, when it is shorter).
    fn along(&self, d: f32) -> PtF {
        let i = self.at.partition_point(|at| *at < d);
        if i == 0 {
            return self.points[0];
        }
        if i == self.at.len() {
            return self.points[i - 1];
        }
        mix(self.points[i - 1], self.points[i], (d - self.at[i - 1]) / (self.at[i] - self.at[i - 1]))
    }

    /// The part between the distances `from` and `to`.
    fn piece(&self, from: f32, to: f32) -> Vec<PtF> {
        let (first, last) = (self.at.partition_point(|at| *at <= from), self.at.partition_point(|at| *at < to));
        let between = if first < last { &self.points[first..last] } else { &[] };
        [&[self.along(from)], between, &[self.along(to)]].concat()
    }
}

/// One end as it is painted. Closed outlines do not repeat their first point.
#[derive(Clone, Debug, PartialEq)]
pub enum Head {
    /// Filled, with a rim of [`rim`] around it that rounds its corners.
    Filled(Vec<PtF>),
    /// An outline of [`thin`] with nothing inside.
    Hollow(Vec<PtF>),
    /// Strokes of the line's own width: an open arrow's two, or a bar.
    Open(Vec<PtF>),
    Disc(PtF, f32),
}

/// The width of a filled end's rim, for a line of `width`.
pub fn rim(width: f32) -> f32 {
    width * 0.5
}

/// The width of a hollow end's outline, for a line of `width`.
pub fn thin(width: f32) -> f32 {
    (width * 0.6).max(1.2)
}

impl Head {
    /// Whether `p` is on the end or inside its outline, within `reach`.
    fn near(&self, p: PtF, reach: f32) -> bool {
        match self {
            Head::Disc(c, r) => dist(*c, p) <= r + reach,
            Head::Open(v) => v.windows(2).any(|w| dist_to_segment(p, w[0], w[1]) <= reach),
            Head::Filled(v) | Head::Hollow(v) => inside(v, p) || (0..v.len()).any(|i| dist_to_segment(p, v[i], v[(i + 1) % v.len()]) <= reach),
        }
    }
}

/// Whether `p` is inside the convex outline.
fn inside(outline: &[PtF], p: PtF) -> bool {
    let side = |i: usize| {
        let (a, b) = (outline[i], outline[(i + 1) % outline.len()]);
        (b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0)
    };
    (0..outline.len()).all(|i| side(i) >= 0.0) || (0..outline.len()).all(|i| side(i) <= 0.0)
}

/// How the stroke between the ends is painted.
#[derive(Clone, Debug, PartialEq)]
pub enum Pieces {
    /// The whole shaft, with round ends and corners.
    Solid,
    /// These parts of it, with flat ends and round corners.
    Dashes(Vec<Vec<PtF>>),
    /// Discs as wide as the line.
    Dots(Vec<PtF>),
}

/// What is painted of a line.
#[derive(Clone, Debug, PartialEq)]
pub struct Drawn {
    /// The course without what the ends cover.
    pub shaft: Vec<PtF>,
    pub pieces: Pieces,
    pub heads: Vec<Head>,
}

/// The line as it is painted with a stroke of `width`.
pub fn drawn(s: &Shape, width: f32) -> Drawn {
    // The plain arrow, as it always was: its pixels in the file must not change, and the general way rounds differently.
    if s.bends.is_empty() && s.look == Look::of(Tool::Arrow) {
        let h = arrow_shape(s.a, s.b, width);
        return Drawn { shaft: vec![s.a, h.shaft_end], pieces: Pieces::Solid, heads: vec![Head::Filled(vec![h.tip, h.left, h.right])] };
    }
    drawn_sized(s, width, width * 3.4 + 8.0, 1.0)
}

/// [`drawn`] with ends of another size (`head`: the filled arrow's length) and a pattern `pattern` times as long, for small pictures.
pub fn drawn_sized(s: &Shape, width: f32, head: f32, pattern: f32) -> Drawn {
    let course = s.course();
    let long = length(&course);
    if long <= SAME {
        return Drawn { shaft: course, pieces: Pieces::Solid, heads: Vec::new() };
    }
    // both ends together take no more than most of a short line
    let wanted = (s.look.start.length() + s.look.end.length()) * head;
    let head = if wanted > long * 0.75 { head * long * 0.75 / wanted } else { head };
    let curved = s.look.route == Route::Curved;
    // (the round end of a stroke, or a dot, reaches half a width further; a dash does not)
    let over = if s.look.dash == Dash::Dashed { 0.0 } else { width / 2.0 };
    let back: Vec<PtF> = course.iter().rev().copied().collect();
    let (start, from) = end_of(s.look.start, &course, head, curved, over);
    let (end, to) = end_of(s.look.end, &back, head, curved, over);
    let shaft = Ruler::new(&course).piece(from.min(long), (long - to).max(from).min(long));
    let pieces = pieces(&shaft, s.look.dash, width, pattern);
    Drawn { shaft, pieces, heads: start.into_iter().chain(end).collect() }
}

/// The end at the first point of `course`, and how far along it the stroke begins.
fn end_of(end: End, course: &[PtF], head: f32, curved: bool, over: f32) -> (Option<Head>, f32) {
    let long = end.length() * head;
    if end == End::None {
        return (None, 0.0);
    }
    let tip = course[0];
    // A curve bends within the length of its end: the end lies along the chord, or it would look tilted.
    let behind = if curved { chord(course, long) } else { course[1] };
    let d = dist(tip, behind);
    let u = ((tip.0 - behind.0) / d, (tip.1 - behind.1) / d);
    let at = |back: f32, side: f32| (tip.0 - u.0 * back - u.1 * side, tip.1 - u.1 * back + u.0 * side);
    let half = head * 0.48;
    let triangle = || vec![tip, at(long, half), at(long, -half)];
    let diamond = || vec![tip, at(long / 2.0, half * 0.9), at(long, 0.0), at(long / 2.0, -half * 0.9)];
    let shape = match end {
        End::Arrow => Head::Filled(triangle()),
        End::Triangle => Head::Hollow(triangle()),
        End::Diamond => Head::Filled(diamond()),
        End::HollowDiamond => Head::Hollow(diamond()),
        End::Circle => Head::Disc(at(long / 2.0, 0.0), long / 2.0),
        End::Bar => Head::Open(vec![at(0.0, half), at(0.0, -half)]),
        End::OpenArrow | End::None => Head::Open(vec![at(long, half), tip, at(long, -half)]),
    };
    let ruler = Ruler::new(course);
    let covers = |p: PtF| match &shape {
        Head::Disc(c, r) => dist(*c, p) <= *r,
        Head::Filled(v) | Head::Hollow(v) => inside(v, p),
        Head::Open(_) => true,
    };
    // where the line leaves the outline (it may do so at its side, when a bend is close to the tip)
    let leaves = || {
        const STEP: f32 = 0.25;
        let steps = (long * 1.2 / STEP).ceil() as usize;
        (0..=steps).rev().map(|k| k as f32 * STEP).find(|d| covers(ruler.along(*d))).unwrap_or(0.0) + STEP
    };
    let stop = end.stop() * head;
    let begins = if matches!(shape, Head::Hollow(_)) {
        leaves() + over
    } else if covers(ruler.along(stop)) {
        stop
    } else {
        leaves()
    };
    (Some(shape), begins)
}

/// The first point of the course that is `d` away from its beginning, as the crow flies.
fn chord(course: &[PtF], d: f32) -> PtF {
    for w in course.windows(2) {
        let (p, q) = (dist(course[0], w[0]), dist(course[0], w[1]));
        if q >= d && q > p {
            return mix(w[0], w[1], ((d - p) / (q - p)).clamp(0.0, 1.0));
        }
    }
    // (a loop that comes back to its beginning has no point that far: the next one tells the direction)
    let last = course[course.len() - 1];
    if dist(course[0], last) > SAME { last } else { course[1] }
}

/// The pattern runs on along the whole shaft, around its corners, and is stretched a little so that it begins and ends with a dash.
/// (The border of a rectangle is cut by the same, see `boxed`.)
pub(super) fn pieces(shaft: &[PtF], dash: Dash, width: f32, pattern: f32) -> Pieces {
    let shaft = Ruler::new(shaft);
    let long = shaft.length();
    match dash {
        Dash::Solid => Pieces::Solid,
        Dash::Dashed => {
            let (on, off) = ((width * 3.0 + 2.0) * pattern, (width * 2.0 + 2.0) * pattern);
            let n = ((long + off) / (on + off)).round().max(1.0);
            let k = long / (n * on + (n - 1.0) * off);
            Pieces::Dashes((0..n as usize).map(|i| i as f32 * (on + off) * k).map(|from| shaft.piece(from, from + on * k)).collect())
        }
        Dash::Dotted => {
            let n = (long / ((width * 2.0 + 1.5) * pattern)).round().max(1.0);
            Pieces::Dots((0..=n as usize).map(|i| shaft.along(long * i as f32 / n)).collect())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::annot::model::STROKES;

    fn shape(a: PtF, b: PtF, bends: &[PtF], route: Route) -> Shape {
        Shape { bends: bends.to_vec(), ..Shape::new(a, b, Look { route, ..Look::default() }) }
    }

    fn with(mut s: Shape, choices: &[Choice]) -> Shape {
        s.look = choices.iter().fold(s.look, |l, c| l.with(*c));
        s
    }

    fn close(a: PtF, b: PtF) -> bool {
        dist(a, b) < 0.05
    }

    #[test]
    fn an_arrow_starts_out_with_its_head_and_a_line_with_nothing() {
        assert_eq!(Look::of(Tool::Arrow), Look { route: Route::Straight, dash: Dash::Solid, start: End::None, end: End::Arrow });
        assert_eq!(Look::of(Tool::Line), Look { route: Route::Straight, dash: Dash::Solid, start: End::None, end: End::None });
        assert!(Look::of(Tool::Arrow).has(Choice::End(End::Arrow)) && !Look::of(Tool::Line).has(Choice::End(End::Arrow)));
    }

    #[test]
    fn a_straight_line_runs_through_its_bends() {
        assert_eq!(shape((0., 0.), (90., 0.), &[(30., 20.), (60., -20.)], Route::Straight).course(), [(0., 0.), (30., 20.), (60., -20.), (90., 0.)]);
    }

    #[test]
    fn an_elbow_goes_along_the_longer_distance_first_and_steps_halfway_or_where_it_was_put() {
        let s = shape((100., 100.), (300., 200.), &[], Route::Elbow);
        assert_eq!(s.course(), [(100., 100.), (200., 100.), (200., 200.), (300., 200.)]);
        assert_eq!(s.handles(1.0), [(Grip::Middle, (200., 150.))]);
        let moved = s.bent(Grip::Middle, (250., 130.));
        assert_eq!(moved.course(), [(100., 100.), (250., 100.), (250., 200.), (300., 200.)]);
        assert_eq!(moved.bent(Grip::Middle, (220., 130.)).bends.len(), 1, "moved again, not a second one");
        assert_eq!(shape((100., 100.), (150., 300.), &[], Route::Elbow).course(), [(100., 100.), (100., 200.), (150., 200.), (150., 300.)]);
        // on one line: straight, with nothing to drag, whatever it was bent to before
        let level = shape((100., 100.), (300., 100.), &[(250., 130.)], Route::Elbow);
        assert_eq!(level.course(), [(100., 100.), (300., 100.)]);
        assert!(level.handles(1.0).is_empty());
        // the middle segment at the very end: no segment without a length
        assert_eq!(s.bent(Grip::Middle, (300., 0.)).course(), [(100., 100.), (300., 100.), (300., 200.)]);
    }

    #[test]
    fn a_curve_passes_through_every_bend_without_a_corner_in_short_pieces() {
        let bends = [(120., 40.), (200., 180.), (260., 60.)];
        let c = shape((10., 100.), (400., 100.), &bends, Route::Curved).course();
        for p in [(10., 100.), bends[0], bends[1], bends[2], (400., 100.)] {
            assert!(c.iter().any(|q| close(*q, p)), "{p:?}");
        }
        for w in c.windows(3) {
            let turn = ((w[2].1 - w[1].1).atan2(w[2].0 - w[1].0) - (w[1].1 - w[0].1).atan2(w[1].0 - w[0].0)).abs();
            assert!(turn.min(std::f32::consts::TAU - turn) < 0.25, "a corner at {:?}", w[1]);
            assert!(dist(w[0], w[1]) <= 3.5, "{} px", dist(w[0], w[1]));
        }
    }

    #[test]
    fn a_curve_without_bends_bows_upwards_for_a_line_drawn_to_the_right() {
        let s = shape((0., 100.), (200., 100.), &[], Route::Curved);
        let top = s.course().iter().map(|p| p.1).fold(f32::MAX, f32::min);
        assert!((top - 60.).abs() < 1.0, "{top}");
        // its handle stands on it, and bending it there changes nothing yet
        let handles = s.handles(1.0);
        assert_eq!(handles, [(Grip::NewBend(0), (100., 60.))]);
        let bent = s.bent(handles[0].0, handles[0].1);
        assert_eq!((bent.course(), bent.bends.len()), (s.course(), 1));
    }

    #[test]
    fn a_line_has_a_lighter_handle_on_every_part_that_is_long_enough() {
        let s = shape((0., 0.), (200., 0.), &[(100., 50.), (110., 50.)], Route::Straight);
        let kinds: Vec<Grip> = s.handles(1.0).into_iter().map(|h| h.0).collect();
        assert_eq!(kinds, [Grip::Bend(0), Grip::Bend(1), Grip::NewBend(0), Grip::NewBend(2)], "none on the ten pixels in the middle");
        // four times closer the same ten pixels are forty on the screen
        assert_eq!(s.handles(0.25).len(), 5);
        let bent = s.bent(Grip::NewBend(2), (150., 90.));
        assert_eq!(bent.bends, [(100., 50.), (110., 50.), (150., 90.)]);
        assert!(shape((0., 0.), (30., 0.), &[], Route::Curved).handles(1.0).is_empty());
    }

    #[test]
    fn no_stroke_lies_inside_a_hollow_end() {
        // (the three sizes at 100 % and at 150 %)
        for (end, w) in [End::Triangle, End::HollowDiamond].into_iter().flat_map(|end| STROKES.into_iter().flat_map(move |w| [(end, w), (end, w * 1.5)])) {
            for dash in Dash::ALL {
                // (the last: a corner three pixels before the tip, so that the line comes in through the outline's side)
                for s in [
                    shape((0., 0.), (200., 0.), &[], Route::Straight),
                    shape((0., 0.), (200., 90.), &[(90., 5.)], Route::Curved),
                    shape((0., 0.), (200., 90.), &[(197., 0.)], Route::Elbow),
                ] {
                    let d = drawn(&with(s, &[Choice::End(end), Choice::Dash(dash)]), w);
                    let Head::Hollow(outline) = &d.heads[0] else { panic!() };
                    let tip = d.shaft[d.shaft.len() - 1];
                    let reach = if dash == Dash::Dashed { 0.0 } else { w / 2.0 };
                    let gap = (0..outline.len()).map(|i| dist_to_segment(tip, outline[i], outline[(i + 1) % outline.len()])).fold(f32::MAX, f32::min);
                    assert!(!d.shaft.windows(2).any(|w| inside(outline, mix(w[0], w[1], 0.5))), "{end:?} {dash:?}");
                    assert!(gap <= reach + 1.0, "{end:?} {dash:?}: {gap} px between the line and its end");
                }
            }
        }
    }

    #[test]
    fn the_head_of_a_curve_follows_its_chord_and_that_of_an_elbow_its_last_segment() {
        let s = with(shape((0., 200.), (200., 0.), &[(190., 120.)], Route::Curved), &[Choice::End(End::Arrow)]);
        let Head::Filled(v) = &drawn(&s, 4.0).heads[0] else { panic!() };
        let base = mix(v[1], v[2], 0.5);
        assert!(s.course().windows(2).any(|w| dist_to_segment(base, w[0], w[1]) < 0.2), "the middle of its base is on the curve");
        assert!(base.1 > 15.0, "it comes from below: {base:?}");
        let s = with(shape((0., 0.), (200., 90.), &[], Route::Elbow), &[Choice::End(End::Arrow)]);
        let Head::Filled(v) = &drawn(&s, 4.0).heads[0] else { panic!() };
        assert!(close(mix(v[1], v[2], 0.5), (200. - 21.6, 90.)));
    }

    #[test]
    fn a_bar_stands_across_the_line_exactly_at_its_ends() {
        let s = with(shape((0., 0.), (200., 0.), &[], Route::Straight), &[Choice::Start(End::Bar), Choice::End(End::Bar)]);
        let d = drawn(&s, 4.0);
        assert_eq!((d.shaft[0], d.shaft[1]), ((0., 0.), (200., 0.)), "the line runs up to them");
        for (h, x) in d.heads.iter().zip([0., 200.]) {
            let Head::Open(v) = h else { panic!() };
            assert!(close(mix(v[0], v[1], 0.5), (x, 0.)) && v.iter().all(|p| p.0 == x) && dist(v[0], v[1]) > 15.0, "{v:?}");
        }
    }

    #[test]
    fn two_ends_on_a_short_line_shrink_and_do_not_overlap() {
        let s = with(shape((0., 0.), (20., 0.), &[], Route::Straight), &[Choice::Start(End::Arrow), Choice::End(End::Arrow)]);
        let d = drawn(&s, 4.0);
        let base = |h: &Head| if let Head::Filled(v) = h { v[1].0 } else { panic!() };
        assert!(base(&d.heads[0]) + rim(4.0) / 2.0 < base(&d.heads[1]) - rim(4.0) / 2.0);
    }

    #[test]
    fn dashes_run_on_around_a_corner_evenly_and_keep_their_gaps_in_every_size() {
        for w in STROKES.into_iter().flat_map(|w| [w, w * 1.5]) {
            let s = with(shape((0., 0.), (300., 200.), &[], Route::Elbow), &[Choice::Dash(Dash::Dashed)]);
            let Pieces::Dashes(v) = drawn(&s, w).pieces else { panic!() };
            let first = length(&v[0]);
            assert!(v.iter().all(|d| (length(d) - first).abs() < 0.05), "all as long, also those around a corner");
            assert!(v.iter().any(|d| d.len() > 2), "one goes around a corner");
            assert!(close(v[0][0], (0., 0.)) && close(*v[v.len() - 1].last().unwrap(), (300., 200.)), "it begins and ends with a dash");
            assert!((first / (w * 3.0 + 2.0) - 1.0).abs() < 0.2);
            let s = with(s, &[Choice::Dash(Dash::Dotted)]);
            let Pieces::Dots(v) = drawn(&s, w).pieces else { panic!() };
            assert!(v.windows(2).all(|p| dist(p[0], p[1]) > w * 1.35), "a gap between the dots at {w}");
        }
    }

    #[test]
    fn a_bow_is_hit_on_its_line_and_its_ends_and_not_where_a_straight_line_would_run() {
        let s = with(shape((0., 200.), (300., 200.), &[(150., 20.)], Route::Curved), &[Choice::End(End::HollowDiamond)]);
        assert!(s.hit((150., 22.), 4.0, 6.0));
        assert!(!s.hit((150., 200.), 4.0, 6.0) && !s.hit((150., 120.), 4.0, 6.0));
        let Head::Hollow(v) = &drawn(&s, 4.0).heads[0] else { panic!() };
        assert!(s.hit(mix(v[0], v[2], 0.5), 4.0, 0.0), "inside the hollow end");
    }

    #[test]
    fn nothing_is_drawn_at_infinity_when_points_lie_on_each_other() {
        let p = (50., 50.);
        for bends in [vec![], vec![p], vec![p, p], vec![(80., 50.), (80., 50.)], vec![(80., 90.), p]] {
            for b in [p, (51., 50.), (200., 50.), (50., 50.4)] {
                for route in Route::ALL {
                    for dash in Dash::ALL {
                        for end in End::ALL {
                            let s = with(shape(p, b, &bends, route), &[Choice::Dash(dash), Choice::Start(end), Choice::End(end)]);
                            let d = drawn(&s, 4.0);
                            let mut all = d.shaft.clone();
                            match &d.pieces {
                                Pieces::Solid => {}
                                Pieces::Dashes(v) => all.extend(v.iter().flatten()),
                                Pieces::Dots(v) => all.extend(v),
                            }
                            for h in &d.heads {
                                match h {
                                    Head::Filled(v) | Head::Hollow(v) | Head::Open(v) => all.extend(v),
                                    Head::Disc(c, r) => all.extend([*c, (*r, *r)]),
                                }
                            }
                            all.extend(s.handles(1.0).iter().map(|h| h.1));
                            assert!(all.iter().all(|q| q.0.is_finite() && q.1.is_finite() && q.0.abs() < 1000. && q.1.abs() < 1000.), "{s:?}: {d:?}");
                        }
                    }
                }
            }
        }
    }
}
