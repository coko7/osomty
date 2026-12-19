//! Drawing: the map, the side panel, the status bar and the popups.

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Position, Rect};
use ratatui::style::{Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, List, ListItem, ListState, Paragraph, Wrap};
use unicode_width::UnicodeWidthStr;

use crate::app::{App, Focus};
use crate::canvas::Canvas;
use crate::map::{self, Category};

const ATTRIBUTION: &str = "© OpenStreetMap contributors · OpenFreeMap ";
pub const PANEL_WIDTH: u16 = 44;

pub fn ui(f: &mut Frame, app: &mut App) {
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
    // In a 1-row window the popup would start below the screen.
    let popup = Rect::new(area.x + (area.width - width) / 2, area.y + 1, width, height)
        .intersection(f.area());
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
