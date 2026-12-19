//! Application state, and how keys, mouse, searches and animations change it.

use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use ratatui::crossterm::event::{
    KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::{Position, Rect};
use ratatui::widgets::ListState;

use crate::input::LineInput;
use crate::map::{Category, Flight, MAX_VIEW_ZOOM, MIN_ZOOM, Marker, Poi, View, to_world};
use crate::search::{self, Place};
use crate::tiles::TileManager;

#[cfg(test)]
mod tests;

/// Zoom change per wheel event (terminals often send several per notch).
const WHEEL_ZOOM_STEP: f64 = 0.1;
const KEY_ZOOM_STEP: f64 = 0.5;
/// How far the zoom target may run ahead of the current zoom.
const MAX_PENDING_ZOOM: f64 = 1.5;
/// Exponential easing rate (1/s) of animated zoom.
const ZOOM_EASE: f64 = 12.0;

/// Start-up view, also used by `r` (reset).
fn world_view() -> View {
    View::new(30.0, 10.0, 1.3)
}

/// Animated zoom towards `target`, keeping the pixel at (`px`,`py`) from the centre fixed.
#[derive(Clone, Copy)]
struct ZoomAnim {
    target: f64,
    px: f64,
    py: f64,
}

#[derive(PartialEq, Eq, Clone, Copy)]
pub enum Focus {
    Map,
    Search,
    Panel,
}

#[derive(Default)]
pub struct SearchState {
    pub input: LineInput,
    searched: String,
    pub results: Vec<Place>,
    pub selected: usize,
    pub status: String,
    pending: Option<Receiver<Result<Vec<Place>, String>>>,
    /// Jump straight to the first result (used for the command-line query).
    pub auto_jump: bool,
}

pub struct App {
    pub view: View,
    zoom_anim: Option<ZoomAnim>,
    flight: Option<Flight>,
    pub tiles: TileManager,
    pub filter: Option<Category>,
    pub show_panel: bool,
    pub show_help: bool,
    pub focus: Focus,
    pub panel: ListState,
    pub pois: Vec<Poi>,
    pub marker: Option<Marker>,
    pub search: SearchState,
    pub map_area: Rect,
    drag: Option<(u16, u16)>,
    pub quit: bool,
}

impl App {
    pub fn new() -> Self {
        App {
            view: world_view(),
            zoom_anim: None,
            flight: None,
            tiles: TileManager::new(6),
            filter: None,
            show_panel: false,
            show_help: false,
            focus: Focus::Map,
            panel: ListState::default(),
            pois: Vec::new(),
            marker: None,
            search: SearchState::default(),
            map_area: Rect::default(),
            drag: None,
            quit: false,
        }
    }

    /// Queue a smooth zoom by `delta` around the pixel (`px`,`py`) from the map centre.
    fn zoom_by(&mut self, delta: f64, px: f64, py: f64) {
        self.flight = None;
        let from = self.zoom_anim.map_or(self.view.zoom, |a| a.target);
        let now = self.view.zoom;
        let target = (from + delta)
            .clamp(now - MAX_PENDING_ZOOM, now + MAX_PENDING_ZOOM)
            .clamp(MIN_ZOOM, MAX_VIEW_ZOOM);
        self.zoom_anim = Some(ZoomAnim { target, px, py });
    }

    fn pan(&mut self, dx: f64, dy: f64) {
        self.flight = None;
        self.view.pan_px(dx, dy);
    }

    /// Fly smoothly to `view`, zooming out to travel if it is far away.
    fn fly_to(&mut self, view: View) {
        let viewport_px = (self.map_area.width as f64 * 2.0).max(64.0);
        self.zoom_anim = None;
        self.flight = Some(Flight::new(self.view, view, viewport_px));
    }

    pub fn animating(&self) -> bool {
        self.zoom_anim.is_some() || self.flight.is_some()
    }

    /// Advance running animations by `dt`. Returns true if the view changed.
    pub fn step_animations(&mut self, dt: Duration) -> bool {
        if let Some(flight) = &mut self.flight {
            let (view, done) = flight.step(dt.as_secs_f64());
            self.view = view;
            if done {
                self.flight = None;
            }
            return true;
        }
        let Some(anim) = self.zoom_anim else {
            return false;
        };
        let remaining = anim.target - self.view.zoom;
        let delta = if remaining.abs() < 0.01 {
            self.zoom_anim = None;
            remaining
        } else {
            remaining * (1.0 - (-dt.as_secs_f64() * ZOOM_EASE).exp())
        };
        self.view.zoom_around(delta, anim.px, anim.py);
        true
    }

    pub fn start_search(&mut self) {
        let query = self.search.input.text.trim().to_owned();
        if query.is_empty() {
            return;
        }
        let (tx, rx) = channel();
        self.search.searched = self.search.input.text.clone();
        self.search.status = format!("Searching for “{query}”…");
        self.search.results.clear();
        self.search.selected = 0;
        self.search.auto_jump = false;
        self.search.pending = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(search::search(&query).map_err(|e| format!("{e:#}")));
        });
    }

    /// Returns true when a pending search finished.
    pub fn poll_search(&mut self) -> bool {
        let Some(rx) = &self.search.pending else {
            return false;
        };
        let Ok(res) = rx.try_recv() else {
            return false;
        };
        self.search.pending = None;
        let auto_jump = std::mem::take(&mut self.search.auto_jump);
        match res {
            Ok(results) if results.is_empty() => self.search.status = "No results".into(),
            Ok(results) => {
                self.search.status.clear();
                self.search.results = results;
                if auto_jump {
                    self.jump_to_result();
                }
            }
            Err(e) => self.search.status = format!("Search failed: {e}"),
        }
        if auto_jump && self.search.results.is_empty() {
            // The command-line search runs with the box closed: open it to show the status.
            self.focus = Focus::Search;
        }
        true
    }

    fn jump_to_result(&mut self) {
        let Some(place) = self.search.results.get(self.search.selected).cloned() else {
            return;
        };
        self.fly_to(View::new(place.lat, place.lon, place.zoom));
        let (x, y) = to_world(place.lat, place.lon);
        let label = place.name.split(',').next().unwrap_or(&place.name).trim();
        self.marker = Some(Marker {
            x,
            y,
            label: label.to_owned(),
        });
        self.focus = Focus::Map;
    }

    fn cycle_filter(&mut self, forward: bool) {
        let all = Category::ALL;
        let idx = self.filter.and_then(|f| all.iter().position(|&c| c == f));
        self.filter = match (idx, forward) {
            (None, true) => Some(all[0]),
            (None, false) => Some(all[all.len() - 1]),
            (Some(i), true) => all.get(i + 1).copied(),
            (Some(0), false) => None,
            (Some(i), false) => Some(all[i - 1]),
        };
        self.panel.select(Some(0));
    }

    pub fn handle_key(&mut self, key: KeyEvent) {
        if key.kind != KeyEventKind::Press {
            return;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            self.quit = true;
            return;
        }
        if self.show_help {
            self.show_help = false;
            return;
        }
        match self.focus {
            Focus::Search => self.handle_search_key(key),
            Focus::Panel => self.handle_panel_key(key),
            Focus::Map => self.handle_map_key(key),
        }
    }

    fn handle_search_key(&mut self, key: KeyEvent) {
        let n = self.search.results.len();
        match key.code {
            KeyCode::Esc => self.focus = Focus::Map,
            KeyCode::Enter => {
                let same = self.search.input.text == self.search.searched;
                if n > 0 && same {
                    self.jump_to_result();
                } else if !same || self.search.pending.is_none() {
                    self.start_search();
                }
            }
            KeyCode::Down | KeyCode::Tab if n > 0 => {
                self.search.selected = (self.search.selected + 1) % n;
            }
            KeyCode::Up | KeyCode::BackTab if n > 0 => {
                self.search.selected = (self.search.selected + n - 1) % n;
            }
            _ => {
                self.search.input.handle(key);
            }
        }
    }

    fn handle_panel_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc | KeyCode::Tab => self.focus = Focus::Map,
            KeyCode::Down | KeyCode::Char('j') => self.panel.select_next(),
            KeyCode::Up | KeyCode::Char('k') => self.panel.select_previous(),
            KeyCode::PageDown => self.panel.scroll_down_by(10),
            KeyCode::PageUp => self.panel.scroll_up_by(10),
            KeyCode::Home | KeyCode::Char('g') => self.panel.select_first(),
            KeyCode::Enter => {
                let selected = self.panel.selected().and_then(|i| self.pois.get(i));
                if let Some(poi) = selected.cloned() {
                    self.fly_to(View {
                        x: poi.x,
                        y: poi.y,
                        zoom: self.view.zoom.max(17.0),
                    });
                    self.marker = Some(Marker {
                        x: poi.x,
                        y: poi.y,
                        label: poi.name,
                    });
                    self.panel.select(Some(0));
                }
            }
            KeyCode::Char('f') => self.cycle_filter(true),
            KeyCode::Char('F') => self.cycle_filter(false),
            KeyCode::Char('q') => self.quit = true,
            _ => {}
        }
    }

    fn handle_map_key(&mut self, key: KeyEvent) {
        let step_x = self.map_area.width as f64 * 2.0 / 6.0;
        let step_y = self.map_area.height as f64 * 4.0 / 6.0;
        match key.code {
            KeyCode::Char('q') => self.quit = true,
            KeyCode::Esc => self.marker = None,
            KeyCode::Left | KeyCode::Char('h') => self.pan(-step_x, 0.0),
            KeyCode::Right | KeyCode::Char('l') => self.pan(step_x, 0.0),
            KeyCode::Up | KeyCode::Char('k') => self.pan(0.0, -step_y),
            KeyCode::Down | KeyCode::Char('j') => self.pan(0.0, step_y),
            KeyCode::Char('+' | '=' | 'a') => self.zoom_by(KEY_ZOOM_STEP, 0.0, 0.0),
            KeyCode::Char('-' | '_' | 'z') => self.zoom_by(-KEY_ZOOM_STEP, 0.0, 0.0),
            KeyCode::Char('/' | 's') => self.focus = Focus::Search,
            KeyCode::Char('p') => self.show_panel = !self.show_panel,
            KeyCode::Tab => {
                self.show_panel = true;
                self.focus = Focus::Panel;
                if self.panel.selected().is_none() {
                    self.panel.select(Some(self.panel.offset()));
                }
            }
            KeyCode::Char('f') => self.cycle_filter(true),
            KeyCode::Char('F') => self.cycle_filter(false),
            KeyCode::Char('?') => self.show_help = true,
            KeyCode::Char('r') => self.fly_to(world_view()),
            _ => {}
        }
    }

    pub fn handle_mouse(&mut self, m: MouseEvent) {
        let pos = Position::new(m.column, m.row);
        if !self.map_area.contains(pos) {
            if self.show_panel {
                let focused = self.focus == Focus::Panel;
                let offset = self.panel.offset_mut();
                match m.kind {
                    MouseEventKind::ScrollDown if focused => self.panel.scroll_down_by(3),
                    MouseEventKind::ScrollUp if focused => self.panel.scroll_up_by(3),
                    MouseEventKind::ScrollDown => *offset += 3,
                    MouseEventKind::ScrollUp => *offset = offset.saturating_sub(3),
                    _ => {}
                }
            }
            return;
        }
        let area = self.map_area;
        // Offset of the cursor from the map centre, in braille pixels.
        let px = (m.column - area.x) as f64 * 2.0 + 1.0 - area.width as f64;
        let py = (m.row - area.y) as f64 * 4.0 + 2.0 - area.height as f64 * 2.0;
        match m.kind {
            MouseEventKind::ScrollUp => self.zoom_by(WHEEL_ZOOM_STEP, px, py),
            MouseEventKind::ScrollDown => self.zoom_by(-WHEEL_ZOOM_STEP, px, py),
            MouseEventKind::Down(MouseButton::Left) => self.drag = Some((m.column, m.row)),
            MouseEventKind::Drag(MouseButton::Left) => {
                if let Some((c, r)) = self.drag {
                    let dx = (c as f64 - m.column as f64) * 2.0;
                    let dy = (r as f64 - m.row as f64) * 4.0;
                    self.pan(dx, dy);
                }
                self.drag = Some((m.column, m.row));
            }
            MouseEventKind::Up(_) => self.drag = None,
            _ => {}
        }
    }
}
