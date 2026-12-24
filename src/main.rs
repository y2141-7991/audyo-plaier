use std::{error::Error, io, time::Duration};

use crossterm::{
    event::EnableBracketedPaste,
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use glob::glob;
use ratatui::{
    Terminal,
    backend::CrosstermBackend,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style, palette::tailwind},
    symbols::bar::NINE_LEVELS,
    text::Span,
    widgets::{Block, Borders, List, ListItem, Paragraph, Sparkline},
};
use ratatui::{
    text::Line,
    widgets::{Clear, Gauge, Padding, Wrap},
};

mod audyo;
use audyo::service::AudioService;

mod app;
use app::App;

use crate::app::{LyricsStatus, SearchStage, ToastKind};
use crate::audyo::service::AudioEvent;
use crate::downloader::media_downloader::generate_filename;
use crate::ui::lyrics::LyricsView;

mod downloader;
mod events;
mod lyrics;
mod paths;
mod ui;

const CUSTOM_LABEL_COLOR: Color = tailwind::WHITE;
const GAUGE3_COLOR: Color = tailwind::GRAY.c800;

#[derive(Debug, Clone)]
struct AudioFolder {
    path: String,
    files: Vec<String>,
}

impl AudioFolder {
    fn new() -> Self {
        Self {
            path: String::new(),
            files: Vec::new(),
        }
    }
    fn path(mut self, path: String) -> Self {
        self.path = path;
        self
    }
    fn load_mp3_file(&mut self) {
        let path = match glob(&self.path) {
            Ok(path) => path,
            Err(_) => {
                eprintln!("Invalid file path {}", &self.path);
                return;
            }
        };
        let mut files: Vec<_> = Vec::new();
        for entry in path {
            match entry {
                Ok(file) => {
                    let f = file.display().to_string();
                    files.push(f);
                }
                Err(e) => {
                    eprintln!("Glob error {}", e);
                    return;
                }
            };
        }
        self.files = files;
    }
}

#[derive(PartialEq, Debug)]
enum Focus {
    FolderList,
    Buttons,
    Popup,
}

impl<'a> App<'a> {
    fn next_folder(&mut self) {
        let i = match self.folder_state.selected() {
            Some(i) => (i + 1) % self.audio_folder.files.len(),
            None => 0,
        };
        self.folder_state.select(Some(i));
    }

    fn prev_folder(&mut self) {
        let i = match self.folder_state.selected() {
            Some(i) => {
                if i == 0 {
                    self.audio_folder.files.len() - 1
                } else {
                    i - 1
                }
            }
            None => 0,
        };
        self.folder_state.select(Some(i));
    }

    fn next_button(&mut self) {
        self.button_index = (self.button_index + 1) % self.buttons.len();
    }

    fn prev_button(&mut self) {
        self.button_index = if self.button_index == 0 {
            self.buttons.len() - 1
        } else {
            self.button_index - 1
        };
    }
}

impl App<'_> {
    fn render_main_page(&mut self, frame: &mut ratatui::Frame) {
        let horizontal =
            Layout::horizontal([Constraint::Percentage(25), Constraint::Percentage(75)])
                .split(frame.area());
        self.render_list_files(frame, horizontal[0]);

        let vertical = Layout::vertical([
            Constraint::Percentage(60),
            Constraint::Percentage(20),
            Constraint::Percentage(20),
        ])
        .split(horizontal[1]);

        self.render_donut(frame, vertical[0]);
        self.render_progress_bar(frame, vertical[1]);
        self.render_button(frame, vertical[2]);
        if self.focus == Focus::Popup {
            self.render_search_popup(frame);
        }
        if self.show_help {
            self.render_help_popup(frame);
        }
        self.render_toast(frame);
    }
    fn render_donut(&mut self, frame: &mut ratatui::Frame, area: Rect) {
        let track = if let Some(extract_track_name) = &self.audio_service.current_audio {
            let split_str = extract_track_name.split("/").collect::<Vec<_>>();
            split_str[split_str.len() - 1]
        } else {
            ""
        };
        let status = match self.audio_service.audio_event {
            AudioEvent::Pause => "◼ Paused",
            AudioEvent::Play => "▶ Now playing",
        };
        let block = Block::default()
            .borders(Borders::ALL)
            .title(format!(" {}: {}", status, track));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        // Lyrics take the donut's place when found; otherwise (or while loading) the donut stays.
        match &self.lyrics.status {
            LyricsStatus::Ready(lyrics) if self.show_lyrics => frame.render_widget(
                LyricsView {
                    lyrics,
                    position: self.audio_service.position(),
                    length: self.audio_service.length,
                },
                inner,
            ),
            _ => frame.render_widget(&self.donut, inner),
        }
    }
    fn render_list_files(&mut self, frame: &mut ratatui::Frame, area: Rect) {
        let folder_items: Vec<_> = self
            .audio_folder
            .files
            .iter()
            .map(|f| {
                let name = std::path::Path::new(f)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| f.clone());
                ListItem::new(name)
            })
            .collect();

        let block = Block::default()
            .borders(Borders::ALL)
            .title("Queue")
            .title_alignment(ratatui::layout::Alignment::Center);
        let hs = Style::default().fg(Color::Black).bg(Color::Green);

        let folder_list = List::new(folder_items)
            .block(block)
            .highlight_style(hs)
            .highlight_symbol(" >");
        frame.render_stateful_widget(folder_list, area, &mut self.folder_state);
        self.render_help_box(frame, area);
    }

    fn render_button(&mut self, frame: &mut ratatui::Frame, area: Rect) {
        self.buttons = vec![
            self.mute_sound.text(),
            self.volume.text(),
            "⏮️",
            "⏯️",
            "⏭️",
            self.loop_mode.text(),
        ];
        let button_chunks = Layout::horizontal([Constraint::Percentage(20); 6]).split(area);

        for (i, button) in self.buttons.iter().enumerate() {
            let is_selected = self.focus == Focus::Buttons && self.button_index == i;
            let style = if is_selected {
                Style::default()
                    .fg(Color::Black)
                    .bg(tailwind::CYAN.c100)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
            let block = Block::default()
                .borders(Borders::ALL)
                .padding(Padding::horizontal(1));
            let inner = block.inner(button_chunks[i]);
            let vertical = Layout::vertical([
                Constraint::Percentage(40),
                Constraint::Length(1),
                Constraint::Percentage(40),
            ])
            .split(inner);

            let p = Paragraph::new(*button)
                .style(style)
                .alignment(ratatui::layout::Alignment::Center);

            frame.render_widget(p, vertical[1]);
            frame.render_widget(block, button_chunks[i]);
        }
    }
    fn render_progress_bar(&mut self, frame: &mut ratatui::Frame, area: Rect) {
        let elapsed_time = formart_duration(self.audio_service.get_current_position());
        let total = formart_duration(Duration::new(self.audio_service.length as u64, 0));
        let ratio = if self.audio_service.length == 0 {
            0.0
        } else if (self.audio_service.get_current_position().as_secs_f64()
            / self.audio_service.length as f64)
            > 1.0
        {
            1.0
        } else {
            self.audio_service.get_current_position().as_secs_f64()
                / self.audio_service.length as f64
        };

        let span = Span::styled(
            format!("{}/{}", elapsed_time, total),
            Style::new().fg(CUSTOM_LABEL_COLOR),
        );
        let gauge = Gauge::default()
            .block(Block::default().title("Time").borders(Borders::ALL))
            .gauge_style(GAUGE3_COLOR)
            .ratio(ratio)
            .label(span);
        frame.render_widget(gauge, area);
    }

    fn render_search_popup(&mut self, frame: &mut ratatui::Frame) {
        let area = _popup(frame.area(), 60, 60);
        frame.render_widget(Clear, area);
        let block = Block::default()
            .borders(Borders::ALL)
            .title(" Search songs on YouTube Music, or paste a link ")
            .style(Style::default().fg(Color::Yellow));
        let inner = block.inner(area);
        frame.render_widget(block, area);

        let [input_area, body] =
            Layout::vertical([Constraint::Length(3), Constraint::Min(0)]).areas(inner);
        let input = Paragraph::new(self.text.value())
            .style(Style::default().fg(Color::White))
            .block(Block::default().borders(Borders::ALL));
        frame.render_widget(input, input_area);

        let hint = |text: &'static str| {
            Paragraph::new(text)
                .style(Style::default().fg(Color::DarkGray))
                .centered()
        };
        match &mut self.search {
            SearchStage::Input => {
                frame.set_cursor_position((
                    input_area.x + 1 + self.text.cursor_width(),
                    input_area.y + 1,
                ));
                frame.render_widget(hint("Enter: search · Esc: close"), body);
            }
            SearchStage::Searching { .. } => {
                frame.render_widget(hint("Searching… (Esc: cancel)"), body);
            }
            SearchStage::Results { songs, .. } if songs.is_empty() => {
                frame.render_widget(hint("No songs found · Esc: edit search"), body);
            }
            SearchStage::Results { songs, state } => {
                let [list_area, hint_area] =
                    Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(body);
                let downloaded: std::collections::HashSet<_> = self
                    .audio_folder
                    .files
                    .iter()
                    .filter_map(|f| std::path::Path::new(f).file_name())
                    .map(|n| n.to_string_lossy().into_owned())
                    .collect();
                let dim = Style::default().fg(Color::DarkGray);
                let items: Vec<ListItem> = songs
                    .iter()
                    .map(|song| {
                        let have = downloaded.contains(&generate_filename(&song.title, "m4a"));
                        let mut meta = song.artist.clone();
                        if !song.album.is_empty() {
                            meta.push_str(&format!(" · {}", song.album));
                        }
                        ListItem::new(Line::from(vec![
                            Span::styled(
                                if have { "✓ " } else { "  " },
                                Style::default().fg(Color::Green),
                            ),
                            Span::styled(
                                song.title.clone(),
                                Style::default()
                                    .fg(Color::White)
                                    .add_modifier(Modifier::BOLD),
                            ),
                            Span::styled(format!("  {meta}"), dim),
                            Span::styled(format!("  {}", song.duration), dim),
                        ]))
                    })
                    .collect();
                let list = List::new(items)
                    .highlight_style(Style::default().fg(Color::Black).bg(Color::Green))
                    .highlight_symbol(" >");
                frame.render_stateful_widget(list, list_area, state);
                frame.render_widget(
                    hint("j/k: select · Enter: download · Esc: edit search"),
                    hint_area,
                );
            }
        }
    }

    /// Message box in the top-right corner; errors in red.
    fn render_toast(&self, frame: &mut ratatui::Frame) {
        let Some(toast) = &self.toast else { return };
        let screen = frame.area();
        let (title, color) = match toast.kind {
            ToastKind::Info => (" Info ", Color::Cyan),
            ToastKind::Error => (" Error ", Color::Red),
        };
        // Borders and padding take 4 columns.
        let text_width = toast
            .text
            .lines()
            .map(|l| Line::from(l).width())
            .max()
            .unwrap_or(0) as u16;
        let width = (text_width + 4)
            .clamp(20, (screen.width / 2).max(20))
            .min(screen.width);
        let inner_width = width.saturating_sub(4).max(1);
        let rows: u16 = toast
            .text
            .lines()
            .map(|l| (Line::from(l).width() as u16).div_ceil(inner_width).max(1))
            .sum();
        let height = (rows + 2).min(screen.height);
        let area = Rect::new(screen.right() - width, screen.y, width, height);

        let paragraph = Paragraph::new(toast.text.as_str())
            .wrap(Wrap { trim: true })
            .style(Style::default().fg(Color::White))
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(color))
                    .title(title)
                    .padding(Padding::horizontal(1)),
            );
        frame.render_widget(Clear, area);
        frame.render_widget(paragraph, area);
    }
    fn render_help_popup(&mut self, frame: &mut ratatui::Frame) {
        let area = _popup(frame.area(), 25, 50);
        let help_lines = vec![
            Line::from(vec![Span::styled(
                "  NAVIGATION",
                Style::default().fg(Color::Yellow),
            )]),
            Line::from(vec![
                Span::styled("    Tab    ", Style::default().fg(Color::Cyan)),
                Span::raw("Switch focus"),
            ]),
            Line::from(vec![
                Span::styled("    j/↓    ", Style::default().fg(Color::Cyan)),
                Span::raw("Next track"),
            ]),
            Line::from(vec![
                Span::styled("    k/↑    ", Style::default().fg(Color::Cyan)),
                Span::raw("Previous track"),
            ]),
            Line::from(""),
            Line::from(vec![Span::styled(
                "  PLAYBACK",
                Style::default().fg(Color::Yellow),
            )]),
            Line::from(vec![
                Span::styled("    Space  ", Style::default().fg(Color::Cyan)),
                Span::raw("Activate button, change mode"),
            ]),
            Line::from(vec![
                Span::styled("    ↑/↓    ", Style::default().fg(Color::Cyan)),
                Span::raw("Up down volume of second button"),
            ]),
            Line::from(""),
            Line::from(vec![Span::styled(
                "  DOWNLOAD",
                Style::default().fg(Color::Yellow),
            )]),
            Line::from(vec![
                Span::styled("    s      ", Style::default().fg(Color::Cyan)),
                Span::raw("Search songs / paste link"),
            ]),
            Line::from(vec![
                Span::styled("    Enter  ", Style::default().fg(Color::Cyan)),
                Span::raw("Search, download selected"),
            ]),
            Line::from(vec![
                Span::styled("    j/k    ", Style::default().fg(Color::Cyan)),
                Span::raw("Select a result"),
            ]),
            Line::from(vec![
                Span::styled("    Esc    ", Style::default().fg(Color::Cyan)),
                Span::raw("Back, close"),
            ]),
            Line::from(""),
            Line::from(vec![Span::styled(
                "  OTHER",
                Style::default().fg(Color::Yellow),
            )]),
            Line::from(vec![
                Span::styled("    L      ", Style::default().fg(Color::Cyan)),
                Span::raw("Toggle lyrics"),
            ]),
            Line::from(vec![
                Span::styled("    r      ", Style::default().fg(Color::Cyan)),
                Span::raw("Reload folder"),
            ]),
            Line::from(vec![
                Span::styled("    q      ", Style::default().fg(Color::Cyan)),
                Span::raw("Quit"),
            ]),
            Line::from(vec![
                Span::styled("    /      ", Style::default().fg(Color::Cyan)),
                Span::raw("Close help"),
            ]),
        ];

        let help = Paragraph::new(help_lines).block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(Color::Cyan))
                .title(" 🎵 Help "),
        );
        frame.render_widget(Clear, area);
        frame.render_widget(help, area);
    }

    fn render_help_box(&mut self, frame: &mut ratatui::Frame, area: Rect) {
        let area = length_box(area, 10, 3);
        let block = Block::default()
            .borders(Borders::ALL)
            .style(Style::default().fg(Color::White));
        let paragraph = Paragraph::new("/: Help")
            .style(Style::default().fg(Color::White))
            .block(block)
            .centered();
        frame.render_widget(paragraph, area);
    }
}

fn _popup(area: Rect, per_x: u16, per_y: u16) -> Rect {
    let vertical =
        Layout::vertical([Constraint::Percentage(per_y)]).flex(ratatui::layout::Flex::Center);
    let horizontal =
        Layout::horizontal([Constraint::Percentage(per_x)]).flex(ratatui::layout::Flex::Center);
    let [area] = vertical.areas(area);
    let [area] = horizontal.areas(area);
    area
}
fn length_box(area: Rect, len_x: u16, len_y: u16) -> Rect {
    let vertical = Layout::vertical([Constraint::Length(len_y)]).flex(ratatui::layout::Flex::End);
    let horizontal =
        Layout::horizontal([Constraint::Length(len_x)]).flex(ratatui::layout::Flex::End);
    let [area] = vertical.areas(area);
    let [area] = horizontal.areas(area);
    area
}

fn formart_duration(d: Duration) -> String {
    let total_secs = d.as_secs();
    let minutes = total_secs / 60;
    let seconds = total_secs % 60;
    format!("{:02}:{:02}", minutes, seconds)
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, EnableBracketedPaste)?;
    let backend: CrosstermBackend<io::Stdout> = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;
    let mut app = App::new();
    app.load_folder();
    while !app.should_quit {
        app.audio_tick();
        terminal.draw(|f| {
            app.render_main_page(f);
        })?;

        app.handle_event().await?;
    }

    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;

    Ok(())
}
