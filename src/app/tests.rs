use super::*;
use crate::mvt::{Feature, GeomType, Layer, Props, Tile};
use crate::tiles::TileId;
use crate::ui::{PANEL_WIDTH, ui};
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
fn popups_survive_tiny_windows() {
    let place = Place {
        name: "Paris".into(),
        kind: "city".into(),
        lat: 48.85,
        lon: 2.35,
        zoom: 11.0,
    };
    for (w, h) in [1, 3, 5, 80]
        .into_iter()
        .flat_map(|w| (1..=16).map(move |h| (w, h)))
    {
        let mut app = app_with_shops(&[]);
        app.focus = Focus::Search;
        draw(&mut app, (w, h), 0);
        app.search.results = vec![place.clone(); 10];
        app.show_help = true;
        draw(&mut app, (w, h), 0);
    }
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
