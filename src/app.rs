use ratatui::widgets::ListState;
use std::collections::HashSet;
use std::path::Path;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use crate::audyo::service::AudioEvent;
use crate::downloader::music_search::Song;
use crate::lyrics::{Lyrics, lrclib, store};
use crate::ui::donut::Donut;
use crate::{AudioFolder, AudioService, Focus, downloader::facade::YoutubeFacade};

/// Number of buttons in the control row.
pub const BUTTON_COUNT: usize = 6;

pub struct App {
    pub folder_state: ListState,

    pub audio_service: AudioService,
    pub audio_folder: AudioFolder,
    pub button_index: usize,
    pub focus: Focus,
    pub tick_rate: Duration,
    pub should_quit: bool,
    pub text: TextInput,

    pub ytb_facade: Arc<YoutubeFacade>,
    pub volume: Volume,
    pub mute_sound: MuteSound,
    pub last_toggle_volume: Instant,
    pub tx: mpsc::Sender<SignalMessage>,
    rx: mpsc::Receiver<SignalMessage>,
    pub show_help: bool,
    pub donut: Donut,
    pub lyrics: LyricsState,
    pub show_lyrics: bool,
    pub search: SearchStage,
    pub toast: Option<Toast>,
}

/// What the search popup shows under the input.
pub enum SearchStage {
    Input,
    Searching { query: String },
    Results { songs: Vec<Song>, state: ListState },
}

pub enum ToastKind {
    Info,
    Error,
}

/// Short message shown in the top-right corner.
pub struct Toast {
    pub text: String,
    pub kind: ToastKind,
    shown_at: Instant,
}

pub enum LyricsStatus {
    Loading,
    Ready(Lyrics),
    NotFound,
}

pub struct LyricsState {
    /// Track the status belongs to.
    pub track: Option<String>,
    pub status: LyricsStatus,
    /// Tracks already searched without result this session.
    not_found: HashSet<String>,
}

pub struct TextInput {
    pub content: String,
    /// Position in chars, not bytes.
    cursor: usize,
}

impl TextInput {
    fn new() -> Self {
        Self {
            content: String::new(),
            cursor: 0,
        }
    }

    fn byte_at(&self, char_idx: usize) -> usize {
        self.content
            .char_indices()
            .nth(char_idx)
            .map_or(self.content.len(), |(b, _)| b)
    }

    fn char_len(&self) -> usize {
        self.content.chars().count()
    }

    pub fn insert(&mut self, c: char) {
        self.content.insert(self.byte_at(self.cursor), c);
        self.cursor += 1;
    }

    pub fn insert_str(&mut self, s: &str) {
        self.content.insert_str(self.byte_at(self.cursor), s);
        self.cursor += s.chars().count();
    }

    pub fn delete_back(&mut self) {
        if self.cursor > 0 {
            self.cursor -= 1;
            self.content.remove(self.byte_at(self.cursor));
        }
    }

    pub fn delete_forward(&mut self) {
        if self.cursor < self.char_len() {
            self.content.remove(self.byte_at(self.cursor));
        }
    }

    pub fn move_left(&mut self) {
        self.cursor = self.cursor.saturating_sub(1);
    }

    pub fn move_right(&mut self) {
        self.cursor = (self.cursor + 1).min(self.char_len());
    }

    pub fn move_start(&mut self) {
        self.cursor = 0;
    }

    pub fn move_end(&mut self) {
        self.cursor = self.char_len();
    }

    /// Screen columns before the cursor, for placing the terminal cursor.
    pub fn cursor_width(&self) -> u16 {
        ratatui::text::Span::raw(&self.content[..self.byte_at(self.cursor)]).width() as u16
    }

    pub fn clear(&mut self) {
        self.content.clear();
        self.cursor = 0;
    }

    pub fn value(&self) -> &str {
        &self.content
    }
}

impl App {
    pub fn new() -> Self {
        let audio_folder =
            AudioFolder::new().path(format!("{}/*", YoutubeFacade::audio_dir().display()));
        let mut folder_state = ListState::default();
        folder_state.select(Some(0));

        let (tx, rx) = mpsc::channel();

        Self {
            folder_state,
            audio_service: AudioService::new(),
            audio_folder,
            button_index: 0,
            focus: Focus::FolderList,
            tick_rate: Duration::from_millis(80),
            should_quit: false,
            text: TextInput::new(),
            ytb_facade: Arc::new(YoutubeFacade::new()),
            volume: Volume::Normal,
            mute_sound: MuteSound::Off,
            last_toggle_volume: Instant::now(),
            tx,
            rx,
            show_help: false,
            donut: Donut::default(),
            lyrics: LyricsState {
                track: None,
                status: LyricsStatus::NotFound,
                not_found: HashSet::new(),
            },
            show_lyrics: true,
            search: SearchStage::Input,
            toast: None,
        }
    }
    pub fn load_folder(&mut self) {
        self.audio_folder.load_mp3_file();
        self.audio_service.playlist = self.audio_folder.files.clone();
    }
    pub fn toggle_mode(&mut self) {
        self.audio_service.loop_mode = self.audio_service.loop_mode.next();
    }
    pub fn notify(&mut self, kind: ToastKind, text: impl Into<String>) {
        self.toast = Some(Toast {
            text: text.into(),
            kind,
            shown_at: Instant::now(),
        });
    }
    pub fn poll_msg(&mut self) {
        if let Some(toast) = &self.toast {
            let ttl = match toast.kind {
                ToastKind::Info => Duration::from_secs(4),
                ToastKind::Error => Duration::from_secs(8),
            };
            if toast.shown_at.elapsed() > ttl {
                self.toast = None;
            }
        }
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                SignalMessage::Downloaded(title) => {
                    self.load_folder();
                    self.notify(ToastKind::Info, format!("Downloaded \"{title}\""));
                }
                SignalMessage::DownloadFailed { title, error } => {
                    self.notify(
                        ToastKind::Error,
                        format!("Download failed: \"{title}\"\n{error}"),
                    );
                }
                SignalMessage::SearchResults { query, result } => {
                    // Drop results for a search the user has left or replaced.
                    if !matches!(&self.search, SearchStage::Searching { query: q } if *q == query) {
                        continue;
                    }
                    match result {
                        Ok(songs) => {
                            let mut state = ListState::default();
                            state.select((!songs.is_empty()).then_some(0));
                            self.search = SearchStage::Results { songs, state };
                        }
                        Err(error) => {
                            self.search = SearchStage::Input;
                            self.notify(ToastKind::Error, format!("Search failed\n{error}"));
                        }
                    }
                }
                SignalMessage::Lyrics { track, lyrics } => {
                    if lyrics.is_none() {
                        self.lyrics.not_found.insert(track.clone());
                    }
                    // Ignore results for a track the user has already skipped.
                    if self.lyrics.track.as_deref() == Some(track.as_str()) {
                        self.lyrics.status =
                            lyrics.map_or(LyricsStatus::NotFound, LyricsStatus::Ready);
                    }
                }
            }
        }
    }
    pub fn toggle_mute(&mut self) {
        if self.mute_sound == MuteSound::Off {
            self.audio_service.mute();
            self.mute_sound = MuteSound::On;
        } else {
            self.audio_service.unmute();
            self.mute_sound = MuteSound::Off;
        }
    }
    pub fn toggle_increase_vol(&mut self) {
        self.volume = Volume::Up;
        self.audio_service.increase_vol();
        self.last_toggle_volume = Instant::now();
    }
    pub fn toggle_decrease_vol(&mut self) {
        self.volume = Volume::Down;
        self.audio_service.decrease_vol();
        self.last_toggle_volume = Instant::now();
    }
    pub fn audio_tick(&mut self) {
        if self.audio_service.audio_event == AudioEvent::Play {
            self.donut.tick();
        }
        match self.audio_service.loop_mode {
            LoopMode::Single => self.audio_service.single_mode(),
            LoopMode::Playlist | LoopMode::Shuffle => {
                if let Some(idx) = self.audio_service.playlist_mode() {
                    self.folder_state.select(Some(idx));
                }
            }
        }
        self.sync_lyrics();
    }
    /// Loads lyrics from disk, or searches LRCLIB in the background, when the track changes.
    fn sync_lyrics(&mut self) {
        let current = &self.audio_service.current_audio;
        if *current == self.lyrics.track {
            return;
        }
        self.lyrics.track = current.clone();
        let Some(track) = current.clone() else {
            self.lyrics.status = LyricsStatus::NotFound;
            return;
        };
        if let Some(lyrics) = store::load(&track) {
            self.lyrics.status = LyricsStatus::Ready(lyrics);
            return;
        }
        if self.lyrics.not_found.contains(&track) {
            self.lyrics.status = LyricsStatus::NotFound;
            return;
        }
        self.lyrics.status = LyricsStatus::Loading;

        let tx = self.tx.clone();
        let length = self.audio_service.length as u64;
        tokio::spawn(async move {
            let title = Path::new(&track)
                .file_stem()
                .map_or_else(|| track.clone(), |s| s.to_string_lossy().into_owned());
            let raw = lrclib::fetch(&title, None, length).await;
            if let Some(raw) = &raw {
                let _ = store::save(&track, raw);
            }
            let lyrics = raw.as_deref().and_then(Lyrics::parse);
            let _ = tx.send(SignalMessage::Lyrics { track, lyrics });
        });
    }
}

#[derive(Debug, Copy, Clone, PartialEq)]
pub enum LoopMode {
    Single,
    Playlist,
    Shuffle,
}

impl LoopMode {
    pub fn next(&self) -> Self {
        match self {
            Self::Single => Self::Playlist,
            Self::Playlist => Self::Shuffle,
            Self::Shuffle => Self::Single,
        }
    }
    pub fn text(&self) -> &'static str {
        match self {
            Self::Single => "🔂",
            Self::Playlist => "🔁",
            Self::Shuffle => "🔀",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Volume {
    Up,
    Down,
    Normal,
}

impl Volume {
    pub fn text(&self) -> &'static str {
        match self {
            Self::Down => "⬇️",
            Self::Up => "⬆️",
            Self::Normal => "🔉",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MuteSound {
    On,
    Off,
}

impl MuteSound {
    pub fn text(&self) -> &'static str {
        match self {
            Self::On => "🔇",
            Self::Off => "🔉",
        }
    }
}

pub enum SignalMessage {
    Downloaded(String),
    DownloadFailed {
        title: String,
        error: String,
    },
    SearchResults {
        query: String,
        result: Result<Vec<Song>, String>,
    },
    Lyrics {
        track: String,
        lyrics: Option<Lyrics>,
    },
}
