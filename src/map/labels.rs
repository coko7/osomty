//! Text on the map: which labels are wanted, where they sit, and which ones win.

use std::collections::HashSet;

use ratatui::style::{Color, Style, Stylize};

use super::{Category, Placed, point_of};
use crate::canvas::{Canvas, Clip, clip_segment};
use crate::mvt::{Feature, GeomType};

pub const POI_PRIO: i64 = 5_000;
const ROAD_PRIO: i64 = 8_500;
const HOUSE_PRIO: i64 = 9_500;

pub enum LabelKind {
    Centered(String),
    Marker(char, String),
}

pub struct Candidate {
    pub prio: i64,
    pub x: f64,
    pub y: f64,
    pub kind: LabelKind,
    pub style: Style,
}

/// Colour of a place label, or `None` while it is hidden. Important places (low rank) come
/// first, and each one fades in, so that zooming in does not light up the whole screen at once.
pub fn poi_color(category: Category, rank: i64, zoom: f64, filtered: bool) -> Option<Color> {
    // Ranks up to 8 start at zoom 15, up to 32 at zoom 16, and up to 512 at zoom 17, where there
    // is room for all. A filter leaves few places, so they all start together.
    let delay = if filtered {
        0.0
    } else {
        (1.0 + (rank.max(1) as f64 / 8.0).log(4.0).max(0.0)).log2()
    };
    let shown = zoom - 15.0 - delay;
    if shown < 0.0 {
        return None;
    }
    let light = (0.5 + shown).min(1.0);
    let Color::Rgb(r, g, b) = category.color() else {
        return Some(category.color());
    };
    let dim = |c: u8| (c as f64 * light) as u8;
    Some(Color::Rgb(dim(r), dim(g), dim(b)))
}

pub fn collect_labels(p: &Placed, clip: &Clip, zoom: f64, out: &mut Vec<Candidate>) {
    let mut push = |f: &Feature, ext: u32, prio: i64, kind: LabelKind, style: Style| {
        let anchor = match f.kind {
            GeomType::Point => point_of(f).map(|&pt| p.project(ext, &[pt])[0]),
            _ => line_anchor(p, f, ext, clip),
        };
        let Some((x, y)) = anchor else { return };
        if clip.contains(x, y) {
            out.push(Candidate {
                prio,
                x,
                y,
                kind,
                style,
            });
        }
    };

    for (f, ext) in p.features("place") {
        let Some(name) = &f.props.name else { continue };
        let class = f.props.class.as_deref().unwrap_or("");
        let (base, min_z, max_z, style) = match class {
            "continent" => (0, 0.0, 3.0, Style::new().fg(Color::White).bold()),
            "country" => (1, 1.5, 8.0, Style::new().fg(Color::White).bold()),
            "city" => (2, 3.5, 15.0, Style::new().fg(Color::White).bold()),
            "state" | "province" => (3, 4.5, 8.0, Style::new().fg(Color::Rgb(170, 140, 170))),
            "town" => (4, 7.0, 16.0, Style::new().fg(Color::Rgb(220, 220, 220))),
            "village" => (6, 10.0, 17.0, Style::new().fg(Color::Rgb(190, 190, 190))),
            "suburb" => (7, 11.0, 16.0, Style::new().fg(Color::Rgb(160, 160, 190))),
            "island" | "islet" => (9, 8.0, 20.0, Style::new().fg(Color::Rgb(170, 200, 170))),
            _ => (8, 13.5, 17.5, Style::new().fg(Color::Rgb(140, 140, 165))),
        };
        if zoom < min_z || zoom > max_z {
            continue;
        }
        let prio = base * 1000 + f.props.rank.unwrap_or(99).min(999);
        push(f, ext, prio, LabelKind::Centered(name.clone()), style);
    }

    for (f, ext) in p.features("water_name") {
        if let Some(name) = &f.props.name {
            let style = Style::new().fg(Color::Rgb(110, 150, 220)).italic();
            push(f, ext, 4_500, LabelKind::Centered(name.clone()), style);
        }
    }

    if zoom >= 15.5 {
        for (f, ext) in p.features("transportation_name") {
            if let Some(name) = &f.props.name {
                let style = Style::new().fg(Color::Rgb(150, 150, 150)).italic();
                push(f, ext, ROAD_PRIO, LabelKind::Centered(name.clone()), style);
            }
        }
    }

    if zoom >= 18.0 {
        for (f, ext) in p.features("housenumber") {
            if let Some(num) = &f.props.housenumber {
                let style = Style::new().fg(Color::Rgb(100, 100, 110));
                push(f, ext, HOUSE_PRIO, LabelKind::Centered(num.clone()), style);
            }
        }
    }
}

/// Draw the labels by priority, skipping those that do not fit.
pub fn place_labels(canvas: &mut Canvas, mut cands: Vec<Candidate>) {
    cands.sort_by_key(|c| c.prio);
    let mut road_names = HashSet::new();
    for c in cands {
        match &c.kind {
            LabelKind::Centered(text) => {
                // Road names repeat across features and tiles; label each once.
                if c.prio >= ROAD_PRIO && c.prio < HOUSE_PRIO && road_names.contains(text) {
                    continue;
                }
                if canvas.label_centered(c.x, c.y, text, c.style) && c.prio >= ROAD_PRIO {
                    road_names.insert(text.clone());
                }
            }
            LabelKind::Marker(sym, name) => {
                canvas.label_marker(c.x, c.y, *sym, name, c.style);
            }
        }
    }
}

/// Label anchor of a line: halfway along the visible stretch of the part that shows most.
fn line_anchor(p: &Placed, f: &Feature, ext: u32, clip: &Clip) -> Option<(f64, f64)> {
    let length = |(a, b): &((f64, f64), (f64, f64))| (b.0 - a.0).hypot(b.1 - a.1);
    let visible = f.geom.iter().map(|part| {
        let segments: Vec<_> = p
            .project(ext, part)
            .windows(2)
            .filter_map(|w| clip_segment(w[0], w[1], clip))
            .collect();
        (segments.iter().map(length).sum::<f64>(), segments)
    });
    let (total, segments) = visible.max_by(|a, b| a.0.total_cmp(&b.0))?;
    let mut left = total / 2.0;
    for s in &segments {
        let len = length(s);
        if left < len {
            let (a, b) = s;
            let t = left / len;
            return Some((a.0 + t * (b.0 - a.0), a.1 + t * (b.1 - a.1)));
        }
        left -= len;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn places_appear_gradually() {
        let red = |rank, zoom, filtered| match poi_color(Category::Food, rank, zoom, filtered) {
            Some(Color::Rgb(r, ..)) => r,
            _ => 0,
        };
        assert_eq!(red(1, 14.9, false), 0);
        assert!(0 < red(1, 15.0, false) && red(1, 15.0, false) < red(1, 15.4, false));
        assert_eq!(red(1, 16.0, false), 255);
        // Less important places wait, unless a filter asks for them.
        assert_eq!(red(200, 16.0, false), 0);
        assert_eq!(red(200, 16.0, true), 255);
        assert_eq!(red(999, 18.5, false), 255);
    }

    #[test]
    fn line_label_sits_on_the_visible_part() {
        let placed = Placed {
            tile: Arc::default(),
            z: 14,
            ox: 0.0,
            oy: 0.0,
            size: 4096.0,
            exact: true,
        };
        let street = |points: &[[i32; 2]]| Feature {
            kind: GeomType::Line,
            geom: vec![points.to_vec()],
            props: Default::default(),
        };
        let clip = Canvas::new(50, 25).bounds(); // 100x100 pixels
        // The middle vertex is far off screen; 80 pixels of the street are visible.
        let long = street(&[[20, 50], [2000, 50], [4000, 50]]);
        assert_eq!(line_anchor(&placed, &long, 4096, &clip), Some((60.0, 50.0)));
        let hidden = street(&[[200, 50], [4000, 50]]);
        assert_eq!(line_anchor(&placed, &hidden, 4096, &clip), None);
    }
}
