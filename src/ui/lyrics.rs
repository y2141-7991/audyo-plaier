use std::time::Duration;

use ratatui::{
    buffer::Buffer,
    layout::{Alignment, Rect},
    style::{Color, Modifier, Style},
    text::Line,
    widgets::{Paragraph, Widget, Wrap},
};

use crate::lyrics::{Lyrics, active_index};

pub struct LyricsView<'a> {
    pub lyrics: &'a Lyrics,
    pub position: Duration,
    /// Track length in seconds, 0 if unknown.
    pub length: usize,
}

impl Widget for LyricsView<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        match self.lyrics {
            Lyrics::Synced(lines) => render_synced(lines, self.position, area, buf),
            Lyrics::Plain(text) => {
                // Without timestamps, scroll in step with playback.
                let total = text.lines().count();
                let ratio = if self.length == 0 {
                    0.0
                } else {
                    (self.position.as_secs_f64() / self.length as f64).min(1.0)
                };
                let scroll = (total.saturating_sub(area.height as usize) as f64 * ratio) as u16;
                Paragraph::new(text.as_str())
                    .alignment(Alignment::Center)
                    .wrap(Wrap { trim: true })
                    .scroll((scroll, 0))
                    .render(area, buf);
            }
        }
    }
}

/// Keeps the current line in the vertical centre, dimming lines further away.
fn render_synced(
    lines: &[crate::lyrics::LyricLine],
    position: Duration,
    area: Rect,
    buf: &mut Buffer,
) {
    let active = active_index(lines, position);
    // Before the first line, centre on it without highlighting.
    let anchor = active.unwrap_or(0) as isize;
    let center = (area.height / 2) as isize;

    let rows: Vec<Line> = (0..area.height as isize)
        .map(|row| {
            let idx = anchor + row - center;
            let Some(line) = usize::try_from(idx).ok().and_then(|i| lines.get(i)) else {
                return Line::default();
            };
            let text = if line.text.is_empty() {
                "♪"
            } else {
                line.text.as_str()
            };
            let style = match (active, idx.abs_diff(anchor)) {
                (Some(_), 0) => Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
                (_, 0 | 1) => Style::default().fg(Color::Gray),
                _ => Style::default().fg(Color::DarkGray),
            };
            Line::styled(text, style)
        })
        .collect();

    Paragraph::new(rows)
        .alignment(Alignment::Center)
        .render(area, buf);
}
