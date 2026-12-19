//! Map rendering: tiles on screen and OpenMapTiles styling.

mod category;
mod flight;
mod labels;
mod view;

use std::collections::HashSet;
use std::sync::Arc;

use ratatui::style::{Color, Modifier, Style};

pub use category::Category;
pub use flight::Flight;
use labels::{Candidate, LabelKind, POI_PRIO, collect_labels, place_labels, poi_color};
pub use view::{MAX_VIEW_ZOOM, MIN_ZOOM, View, to_world};

use crate::canvas::{Canvas, Clip};
use crate::mvt::{Feature, GeomType, Tile};
use crate::tiles::{MAX_ZOOM, TileId, TileManager};

const WATER: Color = Color::Rgb(16, 36, 72);
const WATER_LINE: Color = Color::Rgb(70, 120, 210);
const PARK: Color = Color::Rgb(22, 46, 26);
const WOOD: Color = Color::Rgb(20, 40, 24);
const BUILDING: Color = Color::Rgb(46, 46, 54);
const BOUNDARY_COUNTRY: Color = Color::Rgb(200, 120, 200);
const BOUNDARY_STATE: Color = Color::Rgb(120, 85, 120);

/// A named point of interest currently on screen.
#[derive(Clone, Debug)]
pub struct Poi {
    pub name: String,
    pub kind: String,
    pub category: Category,
    pub x: f64,
    pub y: f64,
    pub dist_px: f64,
}

/// A highlighted location (search result or visited POI).
pub struct Marker {
    pub x: f64,
    pub y: f64,
    pub label: String,
}

struct Placed {
    tile: Arc<Tile>,
    z: u8,
    ox: f64,
    oy: f64,
    size: f64,
    exact: bool,
}

impl Placed {
    fn project(&self, extent: u32, pts: &[[i32; 2]]) -> Vec<(f64, f64)> {
        let s = self.size / extent as f64;
        pts.iter()
            .map(|p| (self.ox + p[0] as f64 * s, self.oy + p[1] as f64 * s))
            .collect()
    }

    fn clip(&self, screen: Clip) -> Option<Clip> {
        Clip {
            x0: self.ox,
            y0: self.oy,
            x1: self.ox + self.size,
            y1: self.oy + self.size,
        }
        .intersect(screen)
    }

    fn features<'a>(&'a self, layer: &str) -> impl Iterator<Item = (&'a Feature, u32)> + 'a {
        self.tile
            .layer(layer)
            .into_iter()
            .flat_map(|l| l.features.iter().map(move |f| (f, l.extent)))
    }
}

/// Render the map into `canvas`, request missing tiles, and return visible POIs (nearest first).
/// `selected` is the index of the POI to highlight in that list; past the end means the last one.
pub fn draw(
    canvas: &mut Canvas,
    view: &View,
    tiles: &mut TileManager,
    filter: Option<Category>,
    marker: Option<&Marker>,
    selected: Option<usize>,
) -> Vec<Poi> {
    let (w, h) = (canvas.width_px(), canvas.height_px());
    let screen = canvas.bounds();
    let ws = view.world_px();
    let left = view.x - w / 2.0 / ws;
    let top = view.y - h / 2.0 / ws;
    let zoom = view.zoom;

    let placed = collect_tiles(view, tiles, left, top, w, h);

    // Area fills.
    for p in &placed {
        let Some(clip) = p.clip(screen) else { continue };
        if zoom >= 8.0 {
            for (f, ext) in p.features("landcover") {
                if matches!(f.props.class.as_deref(), Some("wood" | "forest")) {
                    fill(canvas, p, f, ext, &clip, WOOD);
                }
            }
            for (f, ext) in p.features("park") {
                fill(canvas, p, f, ext, &clip, PARK);
            }
        }
        for (f, ext) in p.features("water") {
            fill(canvas, p, f, ext, &clip, WATER);
        }
        if zoom >= 15.0 {
            for (f, ext) in p.features("building") {
                fill(canvas, p, f, ext, &clip, BUILDING);
            }
        }
    }

    // Lines.
    for p in &placed {
        let Some(clip) = p.clip(screen) else { continue };
        for (f, ext) in p.features("water") {
            stroke(canvas, p, f, ext, &clip, WATER_LINE);
        }
        for (f, ext) in p.features("waterway") {
            stroke(canvas, p, f, ext, &clip, WATER_LINE);
        }
        for major in [false, true] {
            for (f, ext) in p.features("transportation") {
                if let Some((color, is_major)) = road_style(f.props.class.as_deref(), zoom)
                    && is_major == major
                {
                    stroke(canvas, p, f, ext, &clip, color);
                }
            }
        }
        for (f, ext) in p.features("boundary") {
            if f.props.maritime {
                continue;
            }
            let color = match f.props.admin_level {
                Some(2) => BOUNDARY_COUNTRY,
                Some(3 | 4) if zoom >= 4.0 => BOUNDARY_STATE,
                _ => continue,
            };
            stroke(canvas, p, f, ext, &clip, color);
        }
    }

    // Labels: gather candidates from exact-zoom tiles, then place by priority.
    let mut cands = Vec::new();
    let mut pois = Vec::new();
    for p in placed.iter().filter(|p| p.exact) {
        let Some(clip) = p.clip(screen) else { continue };
        collect_labels(p, &clip, zoom, &mut cands);
        if zoom >= 14.0 {
            for (f, ext) in p.features("poi") {
                let (Some(name), Some(&pt)) = (&f.props.name, point_of(f)) else {
                    continue;
                };
                let (x, y) = p.project(ext, &[pt])[0];
                if !clip.contains(x, y) {
                    continue;
                }
                let class = f.props.class.as_deref().unwrap_or("");
                let subclass = f.props.subclass.as_deref().unwrap_or(class);
                let category = Category::of(class, subclass);
                if filter.is_some_and(|c| c != category) {
                    continue;
                }
                let rank = f.props.rank.unwrap_or(99).min(999);
                if let Some(color) = poi_color(category, rank, zoom, filter.is_some()) {
                    cands.push(Candidate {
                        prio: POI_PRIO + rank,
                        x,
                        y,
                        kind: LabelKind::Marker(category.symbol(), name.clone()),
                        style: Style::new().fg(color),
                    });
                }
                pois.push(Poi {
                    name: name.clone(),
                    kind: subclass.replace('_', " "),
                    category,
                    x: left + x / ws,
                    y: top + y / ws,
                    dist_px: ((x - w / 2.0).powi(2) + (y - h / 2.0).powi(2)).sqrt(),
                });
            }
        }
    }

    pois.sort_by(|a, b| a.dist_px.total_cmp(&b.dist_px));
    pois.dedup_by(|a, b| a.name == b.name && (a.dist_px - b.dist_px).abs() < 1.0);

    let marker_style = Style::default()
        .fg(Color::Rgb(255, 60, 60))
        .add_modifier(Modifier::BOLD | Modifier::REVERSED);
    let selected = selected.and_then(|i| pois.get(i).or(pois.last()));
    let highlighted = [
        marker.map(|m| (m.x, m.y, &m.label)),
        selected.map(|p| (p.x, p.y, &p.name)),
    ];
    for (wx, wy, label) in highlighted.into_iter().flatten() {
        let (x, y) = view.screen_pos(wx, wy, w, h);
        if screen.contains(x, y) {
            canvas.label_marker(x, y, '◉', label, marker_style);
        }
    }

    place_labels(canvas, cands);

    pois
}

/// Visible tiles at the best available zoom, falling back to cached ancestors while loading.
fn collect_tiles(
    view: &View,
    tiles: &mut TileManager,
    left: f64,
    top: f64,
    w: f64,
    h: f64,
) -> Vec<Placed> {
    let ws = view.world_px();
    let tz = (view.zoom.floor() as i64).clamp(0, MAX_ZOOM as i64) as u8;
    let n = 1i64 << tz;
    let nf = n as f64;
    let tx0 = (left * nf).floor() as i64;
    let tx1 = ((left + w / ws) * nf).floor() as i64;
    let ty0 = ((top * nf).floor() as i64).max(0);
    let ty1 = (((top + h / ws) * nf).floor() as i64).min(n - 1);

    let placed_at = |z: u8, tx: i64, ty: i64, tile: Arc<Tile>, exact: bool| {
        let size = ws / (1i64 << z) as f64;
        Placed {
            tile,
            z,
            ox: tx as f64 * size - left * ws,
            oy: ty as f64 * size - top * ws,
            size,
            exact,
        }
    };

    let mut placed = Vec::new();
    let mut wanted = Vec::new();
    let mut seen = HashSet::new();
    let (cx, cy) = (view.x * nf, view.y * nf);
    for ty in ty0..=ty1 {
        for tx in tx0..=tx1 {
            let id = TileId {
                z: tz,
                x: tx.rem_euclid(n) as u32,
                y: ty as u32,
            };
            if let Some(tile) = tiles.get(id) {
                placed.push(placed_at(tz, tx, ty, tile, true));
                continue;
            }
            let d = (tx as f64 + 0.5 - cx).powi(2) + (ty as f64 + 0.5 - cy).powi(2);
            wanted.push((d, id));
            for k in 1..=tz {
                let z = tz - k;
                let (ax, ay) = (tx.div_euclid(1 << k), ty >> k);
                let aid = TileId {
                    z,
                    x: ax.rem_euclid(1 << z) as u32,
                    y: ay as u32,
                };
                if let Some(tile) = tiles.get(aid) {
                    if seen.insert((z, ax, ay)) {
                        placed.push(placed_at(z, ax, ay, tile, false));
                    }
                    break;
                }
            }
        }
    }
    wanted.sort_by(|a, b| a.0.total_cmp(&b.0));
    tiles.request(&wanted.into_iter().map(|(_, id)| id).collect::<Vec<_>>());
    placed.sort_by_key(|p| p.z);
    placed
}

fn road_style(class: Option<&str>, zoom: f64) -> Option<(Color, bool)> {
    let (color, major, min_zoom) = match class? {
        "motorway" => (Color::Rgb(235, 150, 60), true, 0.0),
        "trunk" | "primary" => (Color::Rgb(225, 205, 110), true, 5.0),
        "secondary" | "tertiary" => (Color::Rgb(200, 200, 200), false, 9.0),
        "minor" => (Color::Rgb(140, 140, 140), false, 13.0),
        "service" | "track" => (Color::Rgb(100, 100, 100), false, 15.0),
        "path" | "pedestrian" => (Color::Rgb(125, 110, 85), false, 16.0),
        "rail" | "transit" => (Color::Rgb(150, 100, 160), false, 10.0),
        "ferry" => (Color::Rgb(70, 110, 190), false, 8.0),
        _ => return None,
    };
    (zoom >= min_zoom).then_some((color, major))
}

fn fill(canvas: &mut Canvas, p: &Placed, f: &Feature, ext: u32, clip: &Clip, color: Color) {
    if f.kind == GeomType::Polygon {
        let rings: Vec<_> = f.geom.iter().map(|r| p.project(ext, r)).collect();
        canvas.fill_polygon(&rings, clip, color);
    }
}

fn stroke(canvas: &mut Canvas, p: &Placed, f: &Feature, ext: u32, clip: &Clip, color: Color) {
    if matches!(f.kind, GeomType::Line | GeomType::Polygon) {
        for part in &f.geom {
            canvas.polyline(&p.project(ext, part), clip, color);
        }
    }
}

fn point_of(f: &Feature) -> Option<&[i32; 2]> {
    f.geom.first().and_then(|g| g.first())
}
