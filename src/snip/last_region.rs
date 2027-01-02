//! The region of the last finished snip, to be taken again. Only coordinates are kept, never the picture, in `last-region.toml` under
//! the LOCAL app data: `%APPDATA%` may roam to a computer with other monitors, and `settings.toml` is rewritten whole by the settings
//! window, which could lose the region or bring an old one back. A snip can be a process of its own, so memory alone would not do.
//!
//! The rectangles of the monitors it lies on are kept with it: only with these the same frame is possible again ([`LastRegion::usable`]).
//!
//! [`load`] and [`LastRegion::store`] touch the disk and are called from a thread of their own.

use std::io::Result;
use std::path::{Path, PathBuf};

use super::geom::{self, Monitor};
use crate::rect::Rect;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LastRegion {
    region: Rect,
    /// The monitors it touches, as they were.
    monitors: Vec<Rect>,
}

fn touched(region: &Rect, monitors: &[Monitor]) -> Vec<Rect> {
    monitors.iter().map(|m| m.rect).filter(|m| !m.intersect(region).is_empty()).collect()
}

impl LastRegion {
    pub fn of(region: Rect, monitors: &[Monitor]) -> LastRegion {
        LastRegion { region, monitors: touched(&region, monitors) }
    }

    /// The region, when the same frame can be taken on `monitors`: those it touches are where and as large as they were, in any order.
    /// It must also lie within the virtual screen: a drag is cut only to the box around all monitors, so a region can reach into space
    /// that is there only because of a monitor it does not touch. That also refuses the wild numbers of a damaged file.
    pub fn usable(&self, monitors: &[Monitor]) -> Option<Rect> {
        let (r, all) = (self.region, geom::virtual_screen(monitors));
        let inside = r.left >= all.left && r.top >= all.top && r.right <= all.right && r.bottom <= all.bottom;
        let sorted = |mut v: Vec<Rect>| {
            v.sort_unstable_by_key(|m| (m.left, m.top, m.right, m.bottom));
            v
        };
        let now = touched(&r, monitors);
        (!r.is_empty() && inside && !now.is_empty() && sorted(now) == sorted(self.monitors.clone())).then_some(r)
    }

    /// Keeps it for the next snip. A failure is no reason to disturb this one.
    pub fn store(&self) {
        let Some(path) = file() else { return };
        if let Err(e) = self.write(&path) {
            log::warn!("snip: the region could not be kept: {}: {e}", path.display());
        }
    }

    fn write(&self, path: &Path) -> Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        // (a name of this process's own: two snips that end together must not write into the same file)
        let part = path.with_extension(format!("{}.tmp", std::process::id()));
        let written = std::fs::write(&part, self.to_toml()).and_then(|()| std::fs::rename(&part, path));
        if written.is_err() {
            let _ = std::fs::remove_file(&part);
        }
        written
    }

    fn to_toml(&self) -> String {
        let list = |r: &Rect| toml::Value::from([r.left, r.top, r.right, r.bottom].map(i64::from).to_vec());
        let mut t = toml::Table::new();
        t.insert("region".into(), list(&self.region));
        t.insert("monitors".into(), toml::Value::Array(self.monitors.iter().map(list).collect()));
        t.to_string()
    }

    fn parse(text: &str) -> Option<LastRegion> {
        let table: toml::Table = text.parse().ok()?;
        let rect = |v: &toml::Value| {
            let n: Option<Vec<i32>> = v.as_array()?.iter().map(|n| i32::try_from(n.as_integer()?).ok()).collect();
            let [l, t, r, b] = n?[..] else { return None };
            Some(Rect::new(l, t, r, b)).filter(|r| !r.is_empty())
        };
        let region = rect(table.get("region")?)?;
        let monitors = table.get("monitors")?.as_array()?.iter().map(rect).collect::<Option<_>>()?;
        Some(LastRegion { region, monitors })
    }
}

fn file() -> Option<PathBuf> {
    crate::settings::local_dir().map(|d| d.join("last-region.toml"))
}

/// The region kept last. One that is missing or cannot be read is none.
pub fn load() -> Option<LastRegion> {
    read(&file()?)
}

fn read(path: &Path) -> Option<LastRegion> {
    LastRegion::parse(&std::fs::read_to_string(path).ok()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mon(l: i32, t: i32, r: i32, b: i32) -> Monitor {
        Monitor { rect: Rect::new(l, t, r, b), scale: 1.0 }
    }

    /// A primary monitor and a portrait one left of it and higher.
    fn two() -> Vec<Monitor> {
        vec![mon(0, 0, 1920, 1080), mon(-1440, -560, 0, 2000)]
    }

    #[test]
    fn it_is_there_again_with_negative_coordinates_and_replaced_by_the_next() {
        let dir = std::env::temp_dir().join(format!("hypersnip-last-region-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("last-region.toml");
        assert_eq!(read(&path), None, "no snip yet");
        let first = LastRegion::of(Rect::new(-1000, -300, -200, 400), &two());
        first.write(&path).unwrap();
        assert_eq!(read(&path), Some(first));
        let second = LastRegion::of(Rect::new(-90, 10, 400, 200), &two());
        second.write(&path).unwrap();
        assert_eq!(read(&path), Some(second));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "no temporary file stays");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_damaged_file_or_an_empty_region_is_none() {
        for text in [
            "",
            "region = [1, 2",
            "region = [1, 2, 3, 4]",
            "monitors = [[0, 0, 9, 9]]",
            "region = [1, 2, 3]\nmonitors = [[0, 0, 9, 9]]",
            "region = [1, 2, 3, \"4\"]\nmonitors = [[0, 0, 9, 9]]",
            "region = [1, 2, 3, 99999999999]\nmonitors = [[0, 0, 9, 9]]",
            "region = [5, 2, 5, 4]\nmonitors = [[0, 0, 9, 9]]",
            "region = [1, 2, 3, 4]\nmonitors = [[0, 0, 9, 9], 7]",
        ] {
            assert_eq!(LastRegion::parse(text), None, "{text}");
        }
        // (numbers that fit but are nowhere near a screen)
        let wild = LastRegion::parse("region = [-2147483648, -2147483648, 2147483647, 2147483647]\nmonitors = [[0, 0, 1920, 1080], [-1440, -560, 0, 2000]]").unwrap();
        assert_eq!(wild.usable(&two()), None);
    }

    #[test]
    fn the_same_monitors_in_any_order_give_the_same_region() {
        let r = Rect::new(-90, 10, 400, 200);
        let last = LastRegion::of(r, &two());
        assert_eq!(last.usable(&two()), Some(r));
        let mut turned = two();
        turned.reverse();
        assert_eq!(last.usable(&turned), Some(r));
    }

    #[test]
    fn a_resized_moved_or_missing_monitor_of_its_own_refuses_it() {
        let r = Rect::new(-1000, 10, -200, 400);
        let last = LastRegion::of(r, &two());
        let with = |m: Monitor| vec![mon(0, 0, 1920, 1080), m];
        assert_eq!(last.usable(&with(mon(-1440, -560, 0, 1900))), None, "resized");
        assert_eq!(last.usable(&with(mon(-1440, -500, 0, 2060))), None, "moved");
        assert_eq!(last.usable(&[mon(0, 0, 1920, 1080)]), None, "missing");
        assert_eq!(last.usable(&[]), None);
        // a monitor more that now lies under it
        let mut more = two();
        more.push(mon(-1440, 100, -1000, 300));
        assert_eq!(LastRegion::of(Rect::new(-1200, 10, -200, 400), &two()).usable(&more), None);
    }

    #[test]
    fn a_monitor_it_does_not_touch_does_not_matter() {
        let r = Rect::new(100, 200, 900, 700);
        let last = LastRegion::of(r, &two());
        assert_eq!(last.usable(&[mon(0, 0, 1920, 1080)]), Some(r), "removed");
        assert_eq!(last.usable(&[mon(0, 0, 1920, 1080), mon(1920, 0, 4480, 1440)]), Some(r), "another one");
    }

    #[test]
    fn a_region_across_two_monitors_and_a_gap_stays() {
        let gap = [mon(0, 0, 1000, 800), mon(1200, 0, 2200, 800)];
        let r = Rect::new(900, 100, 1300, 500);
        let last = LastRegion::of(r, &gap);
        assert_eq!(last.usable(&gap), Some(r));
        assert_eq!(last.usable(&gap[..1]), None);
    }

    #[test]
    fn a_region_that_reaches_into_space_that_is_gone_is_refused() {
        // (below the primary monitor there is space only as long as the taller one is there)
        let r = Rect::new(100, 900, 500, 1500);
        let last = LastRegion::of(r, &two());
        assert_eq!(last.usable(&two()), Some(r));
        assert_eq!(last.usable(&[mon(0, 0, 1920, 1080)]), None);
    }
}
