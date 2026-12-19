mod app;
mod canvas;
mod input;
mod map;
mod mvt;
mod search;
mod tiles;
mod ui;

use std::time::{Duration, Instant};

use anyhow::Result;
use ratatui::DefaultTerminal;
use ratatui::crossterm::event::{self, DisableMouseCapture, EnableMouseCapture, Event};
use ratatui::crossterm::execute;

use crate::app::App;
use crate::map::View;
use crate::ui::ui;

const FRAME: Duration = Duration::from_millis(16);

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

    // After a crash ratatui restores the terminal, but it does not know about the mouse mode.
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = execute!(std::io::stdout(), DisableMouseCapture);
        hook(info);
    }));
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
