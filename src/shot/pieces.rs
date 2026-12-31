//! Cutting pieces out of the picture and erasing: the part that needs the pixels. The items and what a drag does with them are the
//! model's (`crate::annot`, pure).
//!
//! A piece is taken from the picture AS IT STANDS (the captured screen with the items drawn on it), never from the captured screen
//! alone: a copy of a censored area must hold the censored pixels. The spotlights' dim is left out, the piece is dimmed where it is put.
//!
//! What a cut leaves and what the eraser paints is the colour that surrounds the place, so on a plain background it simply disappears.

use std::collections::HashMap;
use std::sync::Arc;

use gpui_kit::*;

use super::annotate::Annot;
use super::finish::Source;
use crate::annot::model::{Bitmap, Color, FRect, Item, Kind, PtF};
use crate::annot::raster;
use crate::rect::Rect;
use crate::snip::frame::{Frame, Part, crop_parts};

impl Annot {
    /// The picture inside `rect` as it stands.
    fn composite(&self, sources: &[Source], rect: Rect) -> Option<Frame> {
        let parts: Vec<_> = sources.iter().map(Source::part).collect();
        let mut f = crop_parts(&parts, rect)?;
        let items: Vec<Item> = self.doc.items.iter().filter(|i| !matches!(i.kind, Kind::Spotlight(_))).cloned().collect();
        raster::render(&mut f, (rect.left, rect.top), &items, self.doc.connect_steps).then_some(f)
    }

    /// The pixels of the area `r` and the colour around it. The whole snip is put together and the piece cut from that: a censor
    /// averages over its whole rectangle, so a crop of the area alone would not hold what the user sees.
    fn take(&mut self, sources: &[Source], r: FRect) -> Option<(Arc<Bitmap>, Color)> {
        let sel = self.doc.sel;
        let rect = r.to_rect(&sel);
        let whole = self.composite(sources, sel)?;
        let o = FRect::of(rect).inflate(2.0);
        let across = (0..o.width() as i32).flat_map(|i| [(o.l + i as f32, o.t), (o.l + i as f32, o.b - 1.0)]);
        let down = (0..o.height() as i32).flat_map(|i| [(o.l, o.t + i as f32), (o.r - 1.0, o.t + i as f32)]);
        let around = common_colour(&whole, sel, across.chain(down))?;
        let part = Part { rect: sel, width: whole.width, height: whole.height, bgra: &whole.bgra, light: None };
        let f = crop_parts(&[part], rect)?;
        let bitmap = Bitmap::new(f.width, f.height, f.bgra);
        let image = image::RgbaImage::from_raw(bitmap.w, bitmap.h, bitmap.bgra.clone())?;
        self.images.insert(bitmap.id, Arc::new(RenderImage::new(vec![image::Frame::new(image)])));
        Some((bitmap, around))
    }

    /// An eraser stroke begins at `p`: it takes the colour of a ring around the brush there. Only the box of the ring is put
    /// together (this runs at every press).
    pub fn pick_erase_color(&mut self, sources: &[Source], p: PtF) {
        let r = self.doc.new_width() / 2.0 + 3.0;
        let rect = FRect::from_pts(p, p).inflate(r + 1.0).to_rect(&self.doc.sel);
        let Some(f) = self.composite(sources, rect) else { return };
        let ring = (0..64).map(|i| {
            let a = i as f32 / 64.0 * std::f32::consts::TAU;
            (p.0 + r * a.cos(), p.1 + r * a.sin())
        });
        if let Some(c) = common_colour(&f, rect, ring) {
            self.doc.erase_color = c;
        }
    }

    /// A drag inside the area is about to move it: the area becomes a piece.
    pub fn lift(&mut self, sources: &[Source], p: PtF) {
        let Some(r) = self.gesture.wants_lift(&self.doc, p) else { return };
        if let Some((bitmap, fill)) = self.take(sources, r) {
            self.gesture.lift(&mut self.doc, bitmap, fill);
        }
    }

    /// The area, else the selected piece, is remembered for pasting.
    pub fn copy_piece(&mut self, sources: &[Source]) {
        if let Some(r) = self.doc.area {
            if let Some((bitmap, _)) = self.take(sources, r) {
                self.doc.clip = Some((bitmap, (r.l, r.t)));
            }
        } else if let Some(piece) = self.doc.selected_piece() {
            self.doc.clip = Some(piece);
        }
    }

    pub fn cut(&mut self, sources: &[Source]) {
        if let Some(r) = self.doc.area {
            if let Some((bitmap, fill)) = self.take(sources, r) {
                self.doc.clip = Some((bitmap, (r.l, r.t)));
                self.doc.clear_area(r, fill);
            }
        } else if self.doc.selected_piece().is_some() {
            self.copy_piece(sources);
            self.doc.delete_selected();
        }
    }

    /// Delete: empties the area, else removes the selected item.
    pub fn delete(&mut self, sources: &[Source]) {
        match self.doc.area {
            Some(r) => {
                if let Some((_, fill)) = self.take(sources, r) {
                    self.doc.clear_area(r, fill);
                }
            }
            None => {
                self.doc.delete_selected();
            }
        }
    }
}

/// The colour most of the points have in `f`, the picture of `rect`; points outside are moved to its edge. Colours are counted in
/// coarse groups and the largest group is averaged, so that on a photo or a gradient no single odd pixel wins.
fn common_colour(f: &Frame, rect: Rect, points: impl Iterator<Item = PtF>) -> Option<Color> {
    let mut groups: HashMap<[u8; 3], (u32, [u32; 3])> = HashMap::new();
    for p in points {
        let x = (p.0.floor() as i32 - rect.left).clamp(0, rect.width() - 1) as usize;
        let y = (p.1.floor() as i32 - rect.top).clamp(0, rect.height() - 1) as usize;
        let i = (y * f.width as usize + x) * 4;
        let rgb = [f.bgra[i + 2], f.bgra[i + 1], f.bgra[i]];
        let g = groups.entry(rgb.map(|c| c >> 4)).or_default();
        g.0 += 1;
        for (sum, c) in g.1.iter_mut().zip(rgb) {
            *sum += u32::from(c);
        }
    }
    let (_, (n, sum)) = groups.into_iter().max_by_key(|(k, (n, _))| (*n, *k))?;
    let c = sum.map(|s| ((s + n / 2) / n) as u8);
    Some(Color(c[0], c[1], c[2]))
}

#[cfg(test)]
mod tests {
    // (explicit names: a glob would bring in the toolkit's `test` attribute)
    use super::{Annot, Color, FRect, Frame, Kind, Rect, Source, raster};
    use crate::annot::model::{CensorMode, Tool};

    const BACK: [u8; 4] = [200, 200, 200, 255];

    /// 100 x 100 of light grey with a red 10 x 10 square at (20, 20) whose left half is dark.
    fn sources() -> Vec<Source> {
        let mut f = Frame::filled(100, 100, BACK);
        for y in 20..30usize {
            for x in 20..30usize {
                let i = (y * 100 + x) * 4;
                f.bgra[i..i + 4].copy_from_slice(if x < 25 { &[0, 0, 40, 255] } else { &[0, 0, 255, 255] });
            }
        }
        vec![Source::from_frame(Rect::new(0, 0, 100, 100), f).unwrap()]
    }

    fn annot() -> Annot {
        Annot::new(Rect::new(0, 0, 100, 100), Rect::new(0, 0, 100, 100), 1.0)
    }

    fn export(a: &Annot, src: &[Source]) -> Frame {
        let parts: Vec<_> = src.iter().map(Source::part).collect();
        let mut f = super::crop_parts(&parts, a.doc.sel).unwrap();
        assert!(raster::render(&mut f, (0, 0), &a.doc.items, a.doc.connect_steps));
        f
    }

    const SQUARE: FRect = FRect { l: 20.0, t: 20.0, r: 30.0, b: 30.0 };

    #[test]
    fn a_cut_leaves_the_surrounding_colour_and_a_paste_puts_the_piece_elsewhere() {
        let (src, mut a) = (sources(), annot());
        a.doc.area = Some(SQUARE);
        a.cut(&src);
        assert_eq!(export(&a, &src).pixel(27, 27), BACK);
        assert!(a.doc.paste());
        let f = export(&a, &src);
        assert_eq!(f.pixel(36 + 7, 36 + 7), [0, 0, 255, 255], "16 px aside");
        assert_eq!(f.pixel(36 + 2, 36 + 2), [0, 0, 40, 255]);
        assert_eq!(f.pixel(22, 22), BACK);
        a.doc.undo();
        a.doc.undo();
        assert!(a.doc.items.is_empty(), "the cut and the paste are one step each");
    }

    #[test]
    fn a_piece_of_a_censored_area_holds_only_censored_pixels() {
        let (src, mut a) = (sources(), annot());
        a.doc.tool = Tool::Censor;
        let mut c = a.doc.new_item(Kind::Censor { r: SQUARE, mode: CensorMode::Solid });
        c.color = Color(0, 255, 0);
        a.doc.add(c);
        a.doc.area = Some(SQUARE);
        a.copy_piece(&src);
        let (bitmap, _) = a.doc.clip.clone().unwrap();
        assert!(bitmap.bgra.as_chunks::<4>().0.iter().all(|p| *p == [0, 255, 0, 255]));
    }

    #[test]
    fn a_censor_made_after_a_paste_hides_the_pasted_piece_in_the_file_and_in_the_preview() {
        let (src, mut a) = (sources(), annot());
        a.doc.area = Some(SQUARE);
        a.copy_piece(&src);
        a.doc.paste();
        a.doc.tool = Tool::Censor;
        let mut c = a.doc.new_item(Kind::Censor { r: FRect { l: 36.0, t: 36.0, r: 46.0, b: 46.0 }, mode: CensorMode::Solid });
        c.color = Color(0, 255, 0);
        let id = a.doc.add(c);
        assert_eq!(export(&a, &src).pixel(40, 40), [0, 255, 0, 255]);
        a.refresh_patches(&src);
        assert_eq!(&a.patch_bytes(id).unwrap()[0..4], &[0, 255, 0, 255]);
    }

    #[test]
    fn a_piece_pasted_over_an_erased_place_is_seen_and_the_eraser_covers_what_was_drawn() {
        let (src, mut a) = (sources(), annot());
        a.doc.area = Some(SQUARE);
        a.copy_piece(&src);
        a.doc.tool = Tool::Line;
        let line = a.doc.new_item(Kind::Line { a: (35.0, 40.0), b: (50.0, 40.0) });
        a.doc.add(line);
        a.doc.tool = Tool::Eraser;
        a.doc.size = 2;
        a.pick_erase_color(&src, (42.0, 80.0));
        assert_eq!(a.doc.erase_color, Color(200, 200, 200));
        let rub = a.doc.new_item(Kind::Erase(vec![(42.0, 40.0)]));
        a.doc.add(rub);
        assert_eq!(export(&a, &src).pixel(42, 40), BACK, "the line is rubbed out");
        a.doc.paste();
        assert_eq!(export(&a, &src).pixel(43, 43), [0, 0, 255, 255]);
    }

    #[test]
    fn dragging_the_area_moves_it_in_one_step_and_keeps_it_inside_the_snip() {
        let (src, mut a) = (sources(), annot());
        a.doc.tool = Tool::Area;
        for (p, down) in [((20.0, 20.0), true), ((30.0, 30.0), false)] {
            if down {
                a.gesture.press(&mut a.doc, p, false);
            } else {
                a.gesture.released(&mut a.doc, p, false);
            }
        }
        assert_eq!(a.doc.area, Some(SQUARE));
        a.gesture.press(&mut a.doc, (25.0, 25.0), false);
        a.lift(&src, (500.0, 500.0));
        a.gesture.moved(&mut a.doc, (500.0, 500.0), false);
        a.gesture.released(&mut a.doc, (500.0, 500.0), false);
        let f = export(&a, &src);
        assert_eq!(f.pixel(97, 97), [0, 0, 255, 255], "stopped at the corner");
        assert_eq!(f.pixel(27, 27), BACK);
        a.doc.undo();
        assert!(a.doc.items.is_empty());
    }

    #[test]
    fn a_piece_of_part_of_a_pixelated_area_holds_what_the_export_shows_there() {
        let (src, mut a) = (sources(), annot());
        a.doc.tool = Tool::Censor;
        let c = a.doc.new_item(Kind::Censor { r: SQUARE, mode: CensorMode::Pixelate });
        a.doc.add(c);
        let whole = export(&a, &src);
        a.doc.area = Some(FRect { l: 23.0, t: 18.0, r: 33.0, b: 23.0 });
        a.copy_piece(&src);
        let (bitmap, _) = a.doc.clip.clone().unwrap();
        for y in 0..5u32 {
            for x in 0..10u32 {
                let i = ((y * 10 + x) * 4) as usize;
                assert_eq!(bitmap.bgra[i..i + 4], whole.pixel(23 + x, 18 + y), "{x},{y}");
            }
        }
    }

    #[test]
    fn the_arrows_between_markers_are_erased_like_drawings_and_lie_over_a_censor() {
        let (src, mut a) = (sources(), annot());
        a.doc.connect_steps = true;
        let mut c = a.doc.new_item(Kind::Censor { r: FRect { l: 40.0, t: 60.0, r: 60.0, b: 80.0 }, mode: CensorMode::Solid });
        c.color = Color(0, 255, 0);
        a.doc.add(c);
        a.doc.tool = Tool::Number;
        for (n, x) in [(1, 15.0), (2, 85.0)] {
            let m = a.doc.new_item(Kind::Number { at: (x, 70.0), n, arrow: None, label: String::new(), label_ext: (0.0, 0.0) });
            a.doc.add(m);
        }
        let row = |f: &Frame| (40..60).filter(|x| f.pixel(*x, 70) != [0, 255, 0, 255]).count();
        assert!(row(&export(&a, &src)) > 0, "the arrow shows over the censor");
        a.doc.tool = Tool::Eraser;
        a.doc.size = 2;
        let rub = a.doc.new_item(Kind::Erase(vec![(50.0, 40.0), (50.0, 95.0)]));
        a.doc.add(rub);
        let f = export(&a, &src);
        assert!((45..55).all(|x| f.pixel(x, 70) == [255, 255, 255, 255]), "rubbed out");
    }
}
