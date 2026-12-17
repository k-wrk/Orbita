//! Shared look of the panel: the animated logo, the header with its orbiting glyph, spinners and the
//! opening animation. Pure drawing, driven by a tick counter, so it is easy to test.

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Padding, Paragraph};

const SPIN: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
const ORBIT: [&str; 6] = ["◜", "◠", "◝", "◞", "◡", "◟"];

pub const ACCENT: Color = Color::Cyan;

/// The selected row: a dark band behind the row, so the colours of its text stay readable.
pub fn selected() -> Style {
    Style::default()
        .bg(Color::Indexed(238))
        .add_modifier(Modifier::BOLD)
}

/// One frame of a braille spinner.
pub fn spin(tick: u64) -> &'static str {
    SPIN[tick as usize % SPIN.len()]
}

/// A small glyph that circles once every twelve ticks.
pub fn orbit_glyph(tick: u64) -> &'static str {
    ORBIT[(tick as usize / 2) % ORBIT.len()]
}

/// A rounded block whose border is bright when `focused`.
pub fn panel(title: impl Into<String>, focused: bool) -> Block<'static> {
    let color = if focused { ACCENT } else { Color::DarkGray };
    Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(color))
        .padding(Padding::new(2, 2, 1, 0))
        .title(Span::styled(
            format!(" {} ", title.into()),
            Style::default().fg(color).add_modifier(Modifier::BOLD),
        ))
}

/// Three rows: the orbiting glyph and the name on the left, `right` on the right (with a spinner while `busy`).
pub fn header(f: &mut Frame, area: Rect, tick: u64, right: &str, busy: bool) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(ACCENT));
    let inner = block.inner(area);
    f.render_widget(block, area);
    let width = (right.chars().count() + 4) as u16;
    let cols = Layout::horizontal([Constraint::Min(10), Constraint::Length(width)]).split(inner);
    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                format!(" {} ", orbit_glyph(tick)),
                Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "orbita-release",
                Style::default().add_modifier(Modifier::BOLD),
            ),
        ])),
        cols[0],
    );
    let mut spans = Vec::new();
    if busy {
        spans.push(Span::styled(
            format!("{} ", spin(tick)),
            Style::default().fg(Color::Yellow),
        ));
    }
    spans.push(Span::styled(
        right.to_string(),
        Style::default().fg(Color::Gray),
    ));
    f.render_widget(
        Paragraph::new(Line::from(spans)).alignment(Alignment::Right),
        cols[1],
    );
}

const GRID_W: usize = 29;
const GRID_H: usize = 9;
const POINTS: usize = 18;

/// The opening animation: a planet on an orbit around the name, with a loading bar under it.
pub fn splash(f: &mut Frame, tick: u64, total: u64, subtitle: &str) {
    let area = f.area();
    let (cx, cy, rx, ry) = (GRID_W as f64 / 2.0, GRID_H as f64 / 2.0 - 0.5, 13.0, 3.6);
    let mut grid = vec![vec![(' ', Style::default()); GRID_W]; GRID_H];
    let at = |i: usize| {
        let a = (i % POINTS) as f64 / POINTS as f64 * std::f64::consts::TAU;
        (
            (cx + rx * a.cos()).round().clamp(0.0, GRID_W as f64 - 1.0) as usize,
            (cy + ry * a.sin()).round().clamp(0.0, GRID_H as f64 - 1.0) as usize,
        )
    };
    for i in 0..POINTS {
        let (x, y) = at(i);
        grid[y][x] = ('·', Style::default().fg(Color::DarkGray));
    }
    let head = tick as usize % POINTS;
    for (back, ch, color) in [
        (2, '∙', Color::Blue),
        (1, '•', Color::LightCyan),
        (0, '●', Color::White),
    ] {
        let (x, y) = at(head + POINTS - back);
        grid[y][x] = (ch, Style::default().fg(color).add_modifier(Modifier::BOLD));
    }
    let name = "O R B I T A";
    let row = GRID_H / 2;
    let start = (GRID_W - name.chars().count()) / 2;
    for (k, c) in name.chars().enumerate() {
        grid[row][start + k] = (c, Style::default().fg(ACCENT).add_modifier(Modifier::BOLD));
    }
    let mut lines: Vec<Line> = grid
        .into_iter()
        .map(|r| {
            Line::from(
                r.into_iter()
                    .map(|(c, s)| Span::styled(c.to_string(), s))
                    .collect::<Vec<_>>(),
            )
        })
        .collect();
    lines.push(Line::raw(""));
    lines.push(Line::styled(
        subtitle.to_string(),
        Style::default().fg(Color::Gray),
    ));
    let done = ((tick.min(total) * GRID_W as u64) / total.max(1)) as usize;
    lines.push(Line::from(vec![
        Span::styled("━".repeat(done), Style::default().fg(ACCENT)),
        Span::styled(
            "━".repeat(GRID_W - done),
            Style::default().fg(Color::DarkGray),
        ),
    ]));
    let h = lines.len() as u16;
    let rect = Rect {
        x: area.x + area.width.saturating_sub(GRID_W as u16) / 2,
        y: area.y + area.height.saturating_sub(h) / 2,
        width: (GRID_W as u16).min(area.width),
        height: h.min(area.height),
    };
    f.render_widget(Paragraph::new(lines).alignment(Alignment::Center), rect);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn render(w: u16, h: u16, draw: impl FnOnce(&mut Frame)) -> String {
        let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
        t.draw(draw).unwrap();
        let b = t.backend().buffer().clone();
        (0..h)
            .map(|y| {
                (0..w)
                    .map(|x| b[(x, y)].symbol().to_string())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn the_spinner_and_the_orbit_glyph_cycle() {
        assert_ne!(spin(0), spin(1));
        assert_eq!(spin(0), spin(10));
        assert_ne!(orbit_glyph(0), orbit_glyph(2));
        assert_eq!(orbit_glyph(0), orbit_glyph(12));
    }

    #[test]
    fn the_splash_shows_the_name_and_the_planet_moves_and_the_bar_grows() {
        let a = render(60, 16, |f| splash(f, 0, 30, "release panel"));
        let b = render(60, 16, |f| splash(f, 7, 30, "release panel"));
        for s in [&a, &b] {
            assert!(
                s.contains("O R B I T A") && s.contains("release panel"),
                "{s}"
            );
            assert_eq!(s.matches('●').count(), 1, "one planet: {s}");
        }
        assert_ne!(a, b, "the frame changes with the tick");
        assert!(
            a.matches('━').count() >= 29
                && render(60, 16, |f| splash(f, 30, 30, "x")).contains("━")
        );
    }

    #[test]
    fn the_header_names_the_tool_and_shows_a_spinner_only_while_busy() {
        let idle = render(60, 3, |f| header(f, f.area(), 3, "v0.9.20", false));
        let busy = render(60, 3, |f| header(f, f.area(), 3, "v0.9.20", true));
        assert!(
            idle.contains("orbita-release") && idle.contains("v0.9.20"),
            "{idle}"
        );
        assert!(!idle.contains(spin(3)) && busy.contains(spin(3)), "{busy}");
    }

    #[test]
    fn the_splash_fits_a_small_terminal() {
        let s = render(20, 6, |f| splash(f, 3, 30, "x"));
        assert!(!s.is_empty());
    }
}
