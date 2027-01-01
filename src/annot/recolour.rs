//! Recolouring a background in a snip's pixels: which pixels match the one clicked, and how the soft edges of whatever stands on
//! that background follow it to the new colour. Pure.

// (nothing calls this until the Fill tool is wired up; remove this line then)
#![cfg_attr(not(test), allow(dead_code))]

use crate::annot::model::Color;
use crate::rect::Rect;

/// How far a channel may lie from the clicked pixel and still be the same colour. Small, because UI greys lie close together and
/// screenshots are lossless.
pub const TOLERANCE: u8 = 4;

/// How far from a filled pixel a soft edge is looked for.
const EDGE_REACH: i32 = 2;
/// How far from an edge pixel the colour it is blended with is looked for.
const INK_REACH: i32 = 3;
/// A channel in which the ink lies no further than this from the background says too little about how much ink covers a pixel.
const NARROW_SPAN: f32 = 32.0;

/// The pixels a fill changes.
pub struct Recoloured {
    /// Of the buffer: the smallest rectangle holding every changed pixel.
    pub area: Rect,
    /// `area`-sized B G R A: alpha 255 changed, 0 not (those keep the source's colour, so a smoothed zoom has no dark fringe).
    pub bgra: Vec<u8>,
}

/// The pixels that change when the background at `seed` of a `w` x `h` B G R A buffer becomes `to`: the area connected to the
/// seed, or with `within` every pixel of that colour inside it. `None` if nothing would change.
pub fn recolour(bgra: &[u8], w: u32, h: u32, seed: (i32, i32), within: Option<Rect>, to: Color) -> Option<Recoloured> {
    if bgra.len() != (w as usize).checked_mul(h as usize)?.checked_mul(4)? {
        return None;
    }
    let (width, height) = (i32::try_from(w).ok()?, i32::try_from(h).ok()?);
    let picture = Rect::new(0, 0, width, height);
    if !picture.contains(seed.0, seed.1) {
        return None;
    }
    let bounds = within.map_or(picture, |r| r.intersect(&picture));
    if bounds.is_empty() {
        return None;
    }

    let index = |x: i32, y: i32| y as usize * w as usize + x as usize;
    let pixel = |x: i32, y: i32| {
        let i = index(x, y) * 4;
        [bgra[i], bgra[i + 1], bgra[i + 2]]
    };
    let alike = |a: [u8; 3], b: [u8; 3]| (0..3).all(|c| a[c].abs_diff(b[c]) <= TOLERANCE);
    // (compared with the seed only, never with the neighbour, so that a gradient does not run away)
    let from = pixel(seed.0, seed.1);
    let to = [to.2, to.1, to.0];

    let mut matched = vec![false; w as usize * h as usize];
    if within.is_some() {
        for y in bounds.top..bounds.bottom {
            for x in bounds.left..bounds.right {
                matched[index(x, y)] = alike(pixel(x, y), from);
            }
        }
    } else {
        let mut todo = vec![seed];
        matched[index(seed.0, seed.1)] = true;
        while let Some((x, y)) = todo.pop() {
            for (x, y) in [(x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)] {
                if picture.contains(x, y) && !matched[index(x, y)] && alike(pixel(x, y), from) {
                    matched[index(x, y)] = true;
                    todo.push((x, y));
                }
            }
        }
    }

    // the pixels within `reach` of (x, y) in each direction, those inside the picture
    let around = |x: i32, y: i32, reach: i32| {
        let r = Rect::new(x - reach, y - reach, x + reach + 1, y + reach + 1).intersect(&picture);
        (r.top..r.bottom).flat_map(move |y| (r.left..r.right).map(move |x| (x, y)))
    };

    // the new colour of a pixel on the soft edge of the fill, `None` if it is not one
    let blended = |x: i32, y: i32| -> Option<[u8; 3]> {
        if !around(x, y, EDGE_REACH).any(|(x, y)| matched[index(x, y)]) {
            return None;
        }
        let p = pixel(x, y);
        // (in the background's colour but not connected to the seed: walled off, so it stays)
        if alike(p, from) {
            return None;
        }
        // the rim of another flat area, not an edge
        if around(x, y, 1).filter(|&n| n != (x, y) && alike(pixel(n.0, n.1), p)).count() >= 4 {
            return None;
        }
        // what the edge is blended with: the colour nearby that is furthest from the background
        let distance = |q: [u8; 3]| (0..3).map(|c| u16::from(q[c].abs_diff(from[c]))).sum::<u16>();
        let ink = around(x, y, INK_REACH).map(|(x, y)| pixel(x, y)).max_by_key(|&q| distance(q))?;
        let between = |c: usize| {
            let (low, high) = (from[c].min(ink[c]), from[c].max(ink[c]));
            (low.saturating_sub(TOLERANCE)..=high.saturating_add(TOLERANCE)).contains(&p[c])
        };
        if !(0..3).all(between) {
            return None;
        }
        // each channel on its own, because ClearType colours each on its own. Where the ink shares (nearly) the background's value,
        // as red ink on white does in red, the channel with the widest span tells the coverage instead, or the ink's colour is lost.
        let span = |c: usize| f32::from(ink[c]) - f32::from(from[c]);
        let coverage = |c: usize| if span(c) == 0.0 { 0.0 } else { ((f32::from(p[c]) - f32::from(from[c])) / span(c)).clamp(0.0, 1.0) };
        let widest = (0..3).max_by(|&a, &b| span(a).abs().total_cmp(&span(b).abs()))?;
        Some(std::array::from_fn(|c| {
            let a = coverage(if span(c).abs() <= NARROW_SPAN { widest } else { c });
            (f32::from(p[c]) + (1.0 - a) * (f32::from(to[c]) - f32::from(from[c]))).round().clamp(0.0, 255.0) as u8
        }))
    };

    // nothing further than the edge reach from a filled pixel can change, so the rest is not looked at
    let mut filled = Rect::default();
    for y in bounds.top..bounds.bottom {
        for x in bounds.left..bounds.right {
            if matched[index(x, y)] {
                filled = filled.union(&Rect::new(x, y, x + 1, y + 1));
            }
        }
    }
    if filled.is_empty() {
        return None;
    }
    let near = Rect::new(filled.left - EDGE_REACH, filled.top - EDGE_REACH, filled.right + EDGE_REACH, filled.bottom + EDGE_REACH)
        .intersect(&bounds);

    let mut out = Vec::with_capacity(near.width() as usize * near.height() as usize * 4);
    let mut area = Rect::default();
    for y in near.top..near.bottom {
        for x in near.left..near.right {
            let old = pixel(x, y);
            let new = if matched[index(x, y)] { Some(to) } else { blended(x, y) };
            let new = new.filter(|&n| n != old);
            if new.is_some() {
                area = area.union(&Rect::new(x, y, x + 1, y + 1));
            }
            let [b, g, r] = new.unwrap_or(old);
            out.extend_from_slice(&[b, g, r, if new.is_some() { 255 } else { 0 }]);
        }
    }
    if area.is_empty() {
        return None;
    }

    // cut down to the changed pixels, in place
    let row = area.width() as usize * 4;
    for y in 0..area.height() {
        let start = ((area.top - near.top + y) * near.width() + (area.left - near.left)) as usize * 4;
        out.copy_within(start..start + row, y as usize * row);
    }
    out.truncate(area.height() as usize * row);
    out.shrink_to_fit();
    Some(Recoloured { area, bgra: out })
}

#[cfg(test)]
mod tests {
    use super::{Color, Rect, Recoloured, recolour};
    use crate::annot::model::{Item, Kind};
    use crate::annot::raster;
    use crate::snip::frame::Frame;

    const PAGE: [u8; 3] = [245, 245, 245];
    const NEW: Color = Color(30, 40, 50);

    /// A picture of `PAGE` with the rectangles painted on it, colours as R G B.
    fn picture(w: i32, h: i32, marks: &[(Rect, [u8; 3])]) -> Vec<u8> {
        let mut b = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let c = marks.iter().rev().find(|(r, _)| r.contains(x, y)).map_or(PAGE, |(_, c)| *c);
                b.extend([c[2], c[1], c[0], 255]);
            }
        }
        b
    }

    /// The colour (R G B) a buffer pixel changed to, `None` if it did not.
    fn at(r: &Recoloured, x: i32, y: i32) -> Option<[u8; 3]> {
        if !r.area.contains(x, y) {
            return None;
        }
        let i = (((y - r.area.top) * r.area.width() + (x - r.area.left)) * 4) as usize;
        (r.bgra[i + 3] == 255).then(|| [r.bgra[i + 2], r.bgra[i + 1], r.bgra[i]])
    }

    /// A black ring (a letter "o") on the page, its hole showing the page.
    fn ring() -> Vec<u8> {
        picture(20, 20, &[(Rect::new(5, 5, 15, 15), [0, 0, 0]), (Rect::new(8, 8, 12, 12), PAGE)])
    }

    #[test]
    fn a_click_fills_only_the_connected_area() {
        let r = recolour(&ring(), 20, 20, (0, 0), None, NEW).unwrap();
        assert_eq!(at(&r, 19, 19), Some([30, 40, 50]));
        assert_eq!(at(&r, 6, 6), None, "the ring keeps its colour");
        assert_eq!(at(&r, 10, 10), None, "the hole is walled off");
    }

    #[test]
    fn a_box_replaces_the_colour_inside_it_holes_too() {
        let r = recolour(&ring(), 20, 20, (3, 3), Some(Rect::new(3, 3, 17, 17)), NEW).unwrap();
        assert_eq!(at(&r, 10, 10), Some([30, 40, 50]));
        assert_eq!(at(&r, 2, 2), None, "outside the box");
    }

    #[test]
    fn a_nearly_equal_neighbour_is_another_colour() {
        let b = picture(20, 10, &[(Rect::new(10, 0, 20, 10), [255, 255, 255])]);
        let r = recolour(&b, 20, 10, (0, 0), None, NEW).unwrap();
        assert_eq!(r.area, Rect::new(0, 0, 10, 10));
    }

    #[test]
    fn a_soft_edge_is_blended_into_the_new_colour() {
        // page | half page, half black | black
        let b = picture(12, 5, &[(Rect::new(4, 0, 5, 5), [122, 122, 122]), (Rect::new(5, 0, 12, 5), [0, 0, 0])]);
        let r = recolour(&b, 12, 5, (0, 0), None, Color(45, 45, 45)).unwrap();
        // 122 + half of (45 - 245)
        assert!(at(&r, 4, 2).unwrap()[0].abs_diff(23) <= 2, "{:?}", at(&r, 4, 2));
        assert_eq!(at(&r, 5, 2), None);
    }

    #[test]
    fn the_rim_of_another_flat_area_is_not_taken_for_a_soft_edge() {
        let b = picture(20, 20, &[(Rect::new(10, 0, 20, 20), [255, 255, 255]), (Rect::new(12, 8, 14, 12), [0, 0, 0])]);
        let r = recolour(&b, 20, 20, (0, 0), None, NEW).unwrap();
        assert_eq!(at(&r, 10, 10), None);
    }

    #[test]
    fn recoloured_text_looks_like_text_drawn_on_the_new_colour() {
        // (white to navy under mid-coloured small text: the case where a left-over fringe shows most)
        let text_on = |bg: [u8; 3]| {
            let mut f = Frame::filled(120, 24, [bg[2], bg[1], bg[0], 255]);
            let kind = Kind::Text { at: (4.0, 4.0), text: "good eel 8".into(), ext: (0.0, 0.0) };
            let item = Item { id: 1, kind, color: Color(110, 110, 120), width: 13.0 };
            assert!(raster::render(&mut f, (0, 0), &[item], false));
            f.bgra
        };
        let (old, want) = (text_on([255, 255, 255]), text_on([20, 30, 60]));
        let r = recolour(&old, 120, 24, (0, 0), Some(Rect::new(0, 0, 120, 24)), Color(20, 30, 60)).unwrap();
        for y in 0..24 {
            for x in 0..120 {
                let i = ((y * 120 + x) * 4) as usize;
                let got = at(&r, x, y).unwrap_or([old[i + 2], old[i + 1], old[i]]);
                for c in 0..3 {
                    assert!(got[c].abs_diff(want[i + 2 - c]) <= 24, "({x}, {y}): {got:?}");
                }
            }
        }
    }

    #[test]
    fn nothing_to_change_is_nothing() {
        assert!(recolour(&ring(), 20, 20, (0, 0), None, Color(245, 245, 245)).is_none());
        assert!(recolour(&ring(), 20, 20, (-1, 0), None, NEW).is_none(), "a start outside");
        assert!(recolour(&[0; 8], 20, 20, (0, 0), None, NEW).is_none(), "a buffer of the wrong size");
    }

    /// What the middle of a 1 px upright line of `line` on `ground` becomes when the ground turns `to`; `None` if it stays.
    fn line_on(ground: [u8; 3], line: [u8; 3], to: Color) -> Option<[u8; 3]> {
        let b = picture(11, 5, &[(Rect::new(0, 0, 11, 5), ground), (Rect::new(5, 0, 6, 5), line)]);
        at(&recolour(&b, 11, 5, (0, 0), None, to).unwrap(), 5, 2)
    }

    /// The same for the half-covered pixel between `ground` on the left and `ink` on the right.
    fn edge_of(ground: [u8; 3], half: [u8; 3], ink: [u8; 3], to: Color) -> [u8; 3] {
        let b = picture(12, 5, &[(Rect::new(0, 0, 4, 5), ground), (Rect::new(4, 0, 5, 5), half), (Rect::new(5, 0, 12, 5), ink)]);
        at(&recolour(&b, 12, 5, (0, 0), None, to).unwrap(), 4, 2).unwrap()
    }

    fn close(got: [u8; 3], want: [u8; 3]) {
        assert!((0..3).all(|c| got[c].abs_diff(want[c]) <= 2), "got {got:?}, want {want:?}");
    }

    const WHITE: [u8; 3] = [255, 255, 255];
    const NAVY: Color = Color(20, 30, 60);

    #[test]
    fn a_thin_red_line_keeps_its_red() {
        assert_eq!(line_on(WHITE, [255, 0, 0], NAVY), None);
    }

    #[test]
    fn a_soft_red_edge_keeps_its_red() {
        close(edge_of(WHITE, [255, 127, 127], [255, 0, 0], NAVY), [137, 15, 30]);
    }

    #[test]
    fn a_soft_blue_edge_keeps_its_blue() {
        close(edge_of(WHITE, [127, 127, 255], [0, 0, 255], NAVY), [10, 15, 157]);
        close(edge_of([0, 0, 255], [127, 127, 255], WHITE, Color(200, 0, 0)), [227, 127, 127]);
    }

    #[test]
    fn a_channel_the_ink_nearly_shares_with_the_background_follows_the_others() {
        close(edge_of(WHITE, [255, 127, 127], [254, 0, 0], NAVY), [137, 15, 30]);
    }

    #[test]
    fn a_thin_wall_keeps_the_inside_untouched() {
        // a 1 px outline: the inside corners lie within reach of the fill and are not a flat area's rim
        let b = picture(20, 20, &[(Rect::new(5, 5, 15, 15), [0, 0, 0]), (Rect::new(6, 6, 14, 14), PAGE)]);
        let r = recolour(&b, 20, 20, (0, 0), None, NEW).unwrap();
        for y in 6..14 {
            for x in 6..14 {
                assert_eq!(at(&r, x, y), None, "({x}, {y})");
            }
        }
    }
}
