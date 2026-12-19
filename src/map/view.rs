//! Map position and web-mercator projection.

use std::f64::consts::PI;

pub const MIN_ZOOM: f64 = 0.0;
pub const MAX_VIEW_ZOOM: f64 = 19.5;
pub const TILE_PX: f64 = 256.0;
const MAX_LAT: f64 = 85.051_128_78;

/// Map position: centre in normalised mercator coordinates ([0,1) both axes) plus zoom.
#[derive(Clone, Copy, Debug)]
pub struct View {
    pub x: f64,
    pub y: f64,
    pub zoom: f64,
}

impl View {
    pub fn new(lat: f64, lon: f64, zoom: f64) -> Self {
        let (x, y) = to_world(lat, lon);
        View {
            x,
            y,
            zoom: zoom.clamp(MIN_ZOOM, MAX_VIEW_ZOOM),
        }
    }

    pub fn lat_lon(&self) -> (f64, f64) {
        to_lat_lon(self.x, self.y)
    }

    /// Size of the whole world in braille pixels at the current zoom.
    pub fn world_px(&self) -> f64 {
        TILE_PX * self.zoom.exp2()
    }

    pub fn pan_px(&mut self, dx: f64, dy: f64) {
        let ws = self.world_px();
        self.x = (self.x + dx / ws).rem_euclid(1.0);
        self.y = (self.y + dy / ws).clamp(0.0, 1.0);
    }

    /// Zoom by `delta` keeping the pixel at (`px`,`py`) (relative to the view centre) fixed.
    pub fn zoom_around(&mut self, delta: f64, px: f64, py: f64) {
        let before = self.world_px();
        self.zoom = (self.zoom + delta).clamp(MIN_ZOOM, MAX_VIEW_ZOOM);
        let after = self.world_px();
        self.x = (self.x + px / before - px / after).rem_euclid(1.0);
        self.y = (self.y + py / before - py / after).clamp(0.0, 1.0);
    }

    /// Screen pixel position of a world point, relative to the top-left of a w×h canvas.
    pub fn screen_pos(&self, wx: f64, wy: f64, w: f64, h: f64) -> (f64, f64) {
        let dx = (wx - self.x + 0.5).rem_euclid(1.0) - 0.5;
        let ws = self.world_px();
        (w / 2.0 + dx * ws, h / 2.0 + (wy - self.y) * ws)
    }
}

pub fn to_world(lat: f64, lon: f64) -> (f64, f64) {
    let lat = lat.clamp(-MAX_LAT, MAX_LAT).to_radians();
    let x = (lon + 180.0) / 360.0;
    let y = (1.0 - (lat.tan() + 1.0 / lat.cos()).ln() / PI) / 2.0;
    (x.rem_euclid(1.0), y)
}

pub fn to_lat_lon(x: f64, y: f64) -> (f64, f64) {
    let lon = x * 360.0 - 180.0;
    let lat = (PI * (1.0 - 2.0 * y)).sinh().atan().to_degrees();
    (lat, lon)
}
