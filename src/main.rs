mod canvas;
mod input;
mod map;
mod mvt;
mod search;
mod tiles;

use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use anyhow::Result;
use ratatui::crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEvent, KeyEventKind,
    KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::crossterm::execute;
use ratatui::layout::{Alignment, Constraint, Layout, Position, Rect};
use ratatui::style::{Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, List, ListItem, ListState, Paragraph, Wrap};
use ratatui::{DefaultTerminal, Frame};

use crate::canvas::Canvas;
use crate::input::LineInput;
use crate::map::{Category, Flight, MAX_VIEW_ZOOM, MIN_ZOOM, Marker, Poi, View, to_world};
use crate::search::Place;
use crate::tiles::TileManager;
use unicode_width::UnicodeWidthStr;

const ATTRIBUTION: &str = "© OpenStreetMap contributors · OpenFreeMap ";
const PANEL_WIDTH: u16 = 44;
/// Zoom change per wheel event (terminals often send several per notch).
const WHEEL_ZOOM_STEP: f64 = 0.1;
const KEY_ZOOM_STEP: f64 = 0.5;
/// How far the zoom target may run ahead of the current zoom.
const MAX_PENDING_ZOOM: f64 = 1.5;
/// Exponential easing rate (1/s) of animated zoom.
const ZOOM_EASE: f64 = 12.0;
const FRAME: Duration = Duration::from_millis(16);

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
enum Focus {
    Map,
    Search,
    Panel,
}

#[derive(Default)]
struct SearchState {
    input: LineInput,
    searched: String,
    results: Vec<Place>,
    selected: usize,
    status: String,
    pending: Option<Receiver<Result<Vec<Place>, String>>>,
    /// Jump straight to the first result (used for the command-line query).
    auto_jump: bool,
}

struct App {
    view: View,
    zoom_anim: Option<ZoomAnim>,
    flight: Option<Flight>,
    tiles: TileManager,
    filter: Option<Category>,
    show_panel: bool,
    show_help: bool,
    focus: Focus,
    panel: ListState,
    pois: Vec<Poi>,
    marker: Option<Marker>,
    search: SearchState,
    map_area: Rect,
    drag: Option<(u16, u16)>,
    quit: bool,
}

impl App {
    fn new() -> Self {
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

    fn animating(&self) -> bool {
        self.zoom_anim.is_some() || self.flight.is_some()
    }

    /// Advance running animations by `dt`. Returns true if the view changed.
    fn step_animations(&mut self, dt: Duration) -> bool {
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

    fn start_search(&mut self) {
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
    fn poll_search(&mut self) -> bool {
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

    fn handle_key(&mut self, key: KeyEvent) {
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

    fn handle_mouse(&mut self, m: MouseEvent) {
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

fn main() -> Result<()> {
    let mut app = App::new();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!(
            "Usage: osomty [LAT LON [ZOOM] | PLACE NAME]\n\nBrowse OpenStreetMap in the terminal. Press ? in the app for keys."
        );
        return Ok(());
    }
    if let Some(view) = parse_view(&args) {
        app.view = view;
    } else if !args.is_empty() {
        app.search.input.set(args.join(" "));
        app.start_search();
        app.search.auto_jump = true;
    }

    let mut terminal = ratatui::init();
    execute!(std::io::stdout(), EnableMouseCapture)?;
    let result = run(&mut terminal, &mut app);
    let _ = execute!(std::io::stdout(), DisableMouseCapture);
    ratatui::restore();
    result
}

/// View for the arguments `LAT LON [ZOOM]`. Anything else is a place name.
fn parse_view(args: &[String]) -> Option<View> {
    let (coords, rest) = args.split_at_checked(2)?;
    let zoom = match rest {
        [] => 16.0,
        [zoom] => zoom.parse().ok().filter(|z: &f64| z.is_finite())?,
        _ => return None,
    };
    let (lat, lon) = search::parse_coords(&coords.join(" "))?;
    Some(View::new(lat, lon, zoom))
}

fn run(terminal: &mut DefaultTerminal, app: &mut App) -> Result<()> {
    let mut dirty = true;
    let mut last = Instant::now();
    while !app.quit {
        let now = Instant::now();
        dirty |= app.step_animations(now - last);
        last = now;
        if dirty {
            terminal.draw(|f| ui(f, app))?;
            dirty = false;
        }
        let timeout = if app.animating() {
            FRAME
        } else {
            Duration::from_millis(50)
        };
        if event::poll(timeout)? {
            // Drain everything queued so fast scrolling/dragging renders once.
            loop {
                match event::read()? {
                    Event::Key(k) => app.handle_key(k),
                    Event::Mouse(m) => app.handle_mouse(m),
                    _ => {}
                }
                if !event::poll(Duration::ZERO)? {
                    break;
                }
            }
            dirty = true;
        }
        dirty |= app.tiles.poll();
        dirty |= app.poll_search();
    }
    Ok(())
}

fn ui(f: &mut Frame, app: &mut App) {
    let [main, status] =
        Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(f.area());
    let (map_area, panel_area) = if app.show_panel && main.width > PANEL_WIDTH + 20 {
        let [m, p] =
            Layout::horizontal([Constraint::Min(20), Constraint::Length(PANEL_WIDTH)]).areas(main);
        (m, Some(p))
    } else {
        (main, None)
    };
    app.map_area = map_area;
    if panel_area.is_none() && app.focus == Focus::Panel {
        // No room for the panel: it must not swallow the map keys.
        app.focus = Focus::Map;
    }

    let selected = app.panel.selected().filter(|_| app.focus == Focus::Panel);
    let mut canvas = Canvas::new(map_area.width, map_area.height);
    app.pois = map::draw(
        &mut canvas,
        &app.view,
        &mut app.tiles,
        app.filter,
        app.marker.as_ref(),
        selected,
    );
    canvas.render(map_area, f.buffer_mut());

    if let Some(area) = panel_area {
        render_panel(f, app, area);
    }
    render_status(f, app, status);
    if app.focus == Focus::Search {
        render_search(f, app, map_area);
    }
    if app.show_help {
        render_help(f, map_area);
    }
}

fn render_panel(f: &mut Frame, app: &mut App, area: Rect) {
    let filter = app.filter.map_or("all".into(), |c| c.name().to_string());
    let title = format!(" Nearby ({}) · {filter} ", app.pois.len());
    let focused = app.focus == Focus::Panel;
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .title(title)
        .border_style(if focused {
            Style::new().cyan()
        } else {
            Style::new().dark_gray()
        });

    let items: Vec<ListItem> = if app.pois.is_empty() {
        let hint = if app.view.zoom < 14.0 {
            "Zoom in (z ≥ 14) to list places"
        } else {
            "No named places here"
        };
        vec![ListItem::new(Line::from(hint).dark_gray())]
    } else {
        app.pois
            .iter()
            .map(|p| {
                ListItem::new(Line::from(vec![
                    Span::styled(
                        format!("{} ", p.category.symbol()),
                        Style::new().fg(p.category.color()),
                    ),
                    Span::raw(p.name.clone()),
                    Span::styled(format!("  {}", p.kind), Style::new().dark_gray()),
                ]))
            })
            .collect()
    };
    if let Some(sel) = app.panel.selected()
        && sel >= app.pois.len()
    {
        app.panel
            .select((!app.pois.is_empty()).then(|| app.pois.len() - 1));
    }
    let list = List::new(items)
        .block(block)
        .highlight_style(Style::new().add_modifier(Modifier::REVERSED));
    if focused {
        f.render_stateful_widget(list, area, &mut app.panel);
    } else {
        let rows = area.height.saturating_sub(2) as usize;
        let offset = app.panel.offset().min(app.pois.len().saturating_sub(rows));
        *app.panel.offset_mut() = offset;
        let mut state = ListState::default().with_offset(offset);
        f.render_stateful_widget(list, area, &mut state);
    }
}

fn render_status(f: &mut Frame, app: &App, area: Rect) {
    let (lat, lon) = app.view.lat_lon();
    let mut spans = vec![
        Span::styled(format!(" {lat:.5}, {lon:.5} "), Style::new().bold()),
        Span::raw(format!(" z{:.1} ", app.view.zoom)),
    ];
    let loading = app.tiles.loading();
    if loading > 0 {
        spans.push(Span::styled(
            format!(" ⟳ {loading} tiles "),
            Style::new().yellow(),
        ));
    } else if let Some(err) = &app.tiles.last_error {
        spans.push(Span::styled(format!(" ⚠ {err} "), Style::new().red()));
    }
    if let Some(c) = app.filter {
        spans.push(Span::styled(
            format!(" filter: {} ", c.name()),
            Style::new().fg(c.color()),
        ));
    }
    spans.push(Span::styled(
        " ?:help /:search p:places f:filter q:quit",
        Style::new().dark_gray(),
    ));
    let [left, right] = Layout::horizontal([
        Constraint::Min(0),
        Constraint::Length(ATTRIBUTION.chars().count() as u16),
    ])
    .areas(area);
    f.render_widget(Paragraph::new(Line::from(spans)).on_black(), left);
    f.render_widget(
        Paragraph::new(ATTRIBUTION)
            .dark_gray()
            .on_black()
            .alignment(Alignment::Right),
        right,
    );
}

fn render_search(f: &mut Frame, app: &App, area: Rect) {
    let s = &app.search;
    let width = area.width.saturating_sub(4).min(80);
    let rows = if s.results.is_empty() {
        1
    } else {
        s.results.len() as u16
    };
    let height = (rows + 4).min(area.height);
    let popup = Rect::new(area.x + (area.width - width) / 2, area.y + 1, width, height);
    f.render_widget(Clear, popup);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .title(" Search place or “lat, lon” ")
        .title_bottom(Line::from(" Enter: search/go · ↑↓: select · Esc: close ").right_aligned())
        .border_style(Style::new().cyan());
    let inner = block.inner(popup);
    f.render_widget(block, popup);
    if inner.height == 0 {
        return;
    }

    let input = Line::from(vec![
        Span::raw("› ").cyan(),
        Span::raw(s.input.text.as_str()),
    ]);
    f.render_widget(Paragraph::new(input), Rect { height: 1, ..inner });
    let cursor_col = s.input.before_cursor().width() as u16;
    f.set_cursor_position(Position::new(
        (inner.x + 2 + cursor_col).min(inner.right().saturating_sub(1)),
        inner.y,
    ));

    let body = Rect {
        y: inner.y + 2,
        height: inner.height.saturating_sub(2),
        ..inner
    };
    if s.results.is_empty() {
        f.render_widget(
            Paragraph::new(s.status.as_str())
                .dark_gray()
                .wrap(Wrap { trim: true }),
            body,
        );
        return;
    }
    let items: Vec<ListItem> = s
        .results
        .iter()
        .map(|p| {
            ListItem::new(Line::from(vec![
                Span::raw(p.name.clone()),
                Span::styled(format!("  {}", p.kind), Style::new().dark_gray()),
            ]))
        })
        .collect();
    let mut state = ListState::default().with_selected(Some(s.selected));
    f.render_stateful_widget(
        List::new(items).highlight_style(Style::new().reversed()),
        body,
        &mut state,
    );
}

fn render_help(f: &mut Frame, area: Rect) {
    let key = |k: &str, d: &str| {
        Line::from(vec![
            Span::styled(format!("{k:>16}  "), Style::new().cyan()),
            Span::raw(d.to_string()),
        ])
    };
    let mut lines = vec![
        key("←↑↓→ / hjkl", "pan"),
        key("+ - / a z", "zoom in / out"),
        key("mouse", "drag to pan, wheel to zoom"),
        key("/ or s", "search a place (Nominatim)"),
        key("p", "toggle nearby places panel"),
        key("Tab", "focus panel (Enter: go to place)"),
        key("f / F", "filter place category"),
        key("Esc", "clear marker / close"),
        key("r", "reset to world view"),
        key("q", "quit"),
        Line::raw(""),
        Line::from("Shop & restaurant names appear from zoom 15.").dark_gray(),
        Line::raw(""),
    ];
    // Two per line, so that everything fits in an 80x24 terminal.
    for pair in Category::ALL.chunks(2) {
        let mut spans = vec![Span::raw(" ".repeat(15))];
        for c in pair {
            spans.push(Span::styled(
                format!("{}  ", c.symbol()),
                Style::new().fg(c.color()),
            ));
            spans.push(Span::raw(format!("{:<12}", c.name())));
        }
        lines.push(Line::from(spans));
    }
    let height = (lines.len() as u16 + 2).min(area.height);
    let width = 52.min(area.width);
    let popup = Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    );
    f.render_widget(Clear, popup);
    f.render_widget(
        Paragraph::new(lines).block(
            Block::bordered()
                .border_type(BorderType::Rounded)
                .title(" osomty — keys ")
                .border_style(Style::new().cyan()),
        ),
        popup,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mvt::{Feature, GeomType, Layer, Props, Tile};
    use crate::tiles::TileId;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    /// App over one hand-made tile, without network. Each shop has a distance (in pixels,
    /// right and down) from the map centre.
    fn app_with_shops(shops: &[(&str, i32)]) -> App {
        let shop = |&(name, px): &(&str, i32)| Feature {
            kind: GeomType::Point,
            geom: vec![vec![[2048 + px * 8; 2]]],
            props: Props {
                name: Some(name.into()),
                class: Some("shop".into()),
                ..Default::default()
            },
        };
        let layer = Layer {
            name: "poi".into(),
            extent: 4096,
            features: shops.iter().map(shop).collect(),
        };
        let id = TileId {
            z: 14,
            x: 8298,
            y: 5636,
        };
        let mut app = App::new();
        app.tiles = TileManager::with_tile(
            id,
            Tile {
                layers: vec![layer],
            },
        );
        app.view = View {
            x: 8298.5 / 16384.0,
            y: 5636.5 / 16384.0,
            zoom: 15.0,
        };
        app
    }

    /// Draw one frame and return the text from column `from` on.
    fn draw(app: &mut App, (w, h): (u16, u16), from: u16) -> String {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| ui(f, app)).unwrap();
        let buf = term.backend().buffer();
        let line = |y| (from..w).map(move |x| buf[(x, y)].symbol()).collect();
        (0..h).map(line).collect::<Vec<String>>().join("\n")
    }

    fn press(app: &mut App, code: KeyCode) {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    #[test]
    fn map_highlights_the_place_selected_in_the_panel() {
        let mut app = app_with_shops(&[("Alpha", 0), ("Beta", 40)]);
        press(&mut app, KeyCode::Tab);
        assert!(draw(&mut app, (120, 40), 0).contains("◉ Alpha"));
        app.pan(40.0, 40.0);
        let screen = draw(&mut app, (120, 40), 0);
        assert!(screen.contains("◉ Beta") && !screen.contains("◉ Alpha"));
        // Going past the end keeps the last place highlighted.
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Down);
        assert!(draw(&mut app, (120, 40), 0).contains("◉ Alpha"));
    }

    #[test]
    fn wheel_scrolls_the_panel_without_focus() {
        let names: Vec<String> = (0..60).map(|i| format!("Shop{i:02}")).collect();
        let shops: Vec<_> = names.iter().map(String::as_str).zip(0..).collect();
        let mut app = app_with_shops(&shops);
        app.show_panel = true;
        let wheel = |app: &mut App, kind| {
            app.handle_mouse(MouseEvent {
                kind,
                column: 100,
                row: 10,
                modifiers: KeyModifiers::NONE,
            });
            draw(app, (120, 40), 120 - PANEL_WIDTH)
        };
        assert!(draw(&mut app, (120, 40), 120 - PANEL_WIDTH).contains("Shop00"));
        let panel = wheel(&mut app, MouseEventKind::ScrollDown);
        assert!(!panel.contains("Shop02") && panel.contains("Shop03"));
        for _ in 0..30 {
            wheel(&mut app, MouseEventKind::ScrollDown);
        }
        // Stops with a full page, and scrolls back at once.
        assert_eq!(app.panel.offset(), 60 - 37);
        wheel(&mut app, MouseEventKind::ScrollUp);
        assert_eq!(app.panel.offset(), 60 - 37 - 3);
    }

    #[test]
    fn hidden_panel_does_not_take_the_keys() {
        let mut app = app_with_shops(&[("Alpha", 0)]);
        press(&mut app, KeyCode::Tab);
        draw(&mut app, (60, 24), 0);
        assert!(app.focus == Focus::Map);
    }

    #[test]
    fn failed_command_line_search_shows_why() {
        let mut app = app_with_shops(&[]);
        let (tx, rx) = channel();
        app.search.pending = Some(rx);
        app.search.auto_jump = true;
        tx.send(Err("offline".into())).unwrap();
        assert!(app.poll_search());
        assert!(draw(&mut app, (120, 40), 0).contains("Search failed: offline"));
        assert!(!app.search.auto_jump);
    }

    #[test]
    fn enter_does_not_repeat_a_running_search() {
        let mut app = app_with_shops(&[]);
        app.focus = Focus::Search;
        app.search.input.set("1 2".into()); // coordinates need no network
        press(&mut app, KeyCode::Enter);
        let (tx, rx) = channel();
        app.search.pending = Some(rx);
        press(&mut app, KeyCode::Enter);
        assert!(tx.send(Ok(vec![])).is_ok(), "the search was replaced");
        press(&mut app, KeyCode::Char('3'));
        press(&mut app, KeyCode::Enter);
        assert!(tx.send(Ok(vec![])).is_err(), "new text must search again");
    }

    #[test]
    fn help_fits_a_standard_terminal() {
        let mut app = app_with_shops(&[]);
        app.show_help = true;
        let screen = draw(&mut app, (80, 24), 0);
        for c in Category::ALL {
            assert!(screen.contains(c.name()), "{} is cut off", c.name());
        }
    }

    #[test]
    fn command_line_coordinates() {
        let zoom = |args: &[&str]| {
            let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
            parse_view(&args).map(|v| v.zoom)
        };
        assert_eq!(zoom(&["48.8530,", "2.3499"]), Some(16.0));
        assert_eq!(zoom(&["48.8530", "2.3499", "18"]), Some(18.0));
        for place in [&["Paris"][..], &["-122.4", "37.8"], &["48", "2", "nan"]] {
            assert_eq!(zoom(place), None, "{place:?}");
        }
    }

    /// Renders a few views to text. Needs network: `cargo test -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn render_snapshots() {
        let mut app = App::new();
        for (lat, lon, zoom) in [
            (30.0, 10.0, 1.3),
            (48.8566, 2.3522, 11.0),
            (48.8530, 2.3499, 17.0),
        ] {
            app.view = View::new(lat, lon, zoom);
            let mut term = Terminal::new(TestBackend::new(120, 40)).unwrap();
            let start = std::time::Instant::now();
            loop {
                term.draw(|f| ui(f, &mut app)).unwrap();
                app.tiles.poll();
                if app.tiles.loading() == 0 && start.elapsed() > Duration::from_millis(300) {
                    break;
                }
                assert!(
                    start.elapsed() < Duration::from_secs(60),
                    "tiles did not load"
                );
                std::thread::sleep(Duration::from_millis(100));
            }
            let t = std::time::Instant::now();
            term.draw(|f| ui(f, &mut app)).unwrap();
            let buf = term.backend().buffer();
            let filled = buf
                .content
                .iter()
                .filter(|c| c.bg != ratatui::style::Color::Reset)
                .count();
            println!(
                "--- z{zoom} rendered in {:?}, {} pois, {filled} filled cells",
                t.elapsed(),
                app.pois.len()
            );
            for y in 0..buf.area.height {
                let line: String = (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect();
                println!("{line}");
            }
        }
    }
}
