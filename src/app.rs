use ratatui::widgets::ListState;
use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;
use std::{sync::mpsc, time::Instant};

use crate::audyo::service::AudioEvent;
use crate::downloader::music_search::Song;
use crate::lyrics::{Lyrics, lrclib, store};
use crate::ui::donut::Donut;
use crate::{AudioFolder, AudioService, Focus, downloader::facade::YoutubeFacade};

pub struct App<'a> {
    pub folder_state: ListState,

    pub audio_service: AudioService,
    pub audio_folder: AudioFolder,
    pub buttons: Vec<&'a str>,
    pub button_index: usize,
    pub focus: Focus,
    pub tick_rate: Duration,
    pub should_quit: bool,
    pub text: TextInput,

    pub ytb_facade: YoutubeFacade,
    pub loop_mode: LoopMode,
    pub volume: Volume,
    pub mute_sound: MuteSound,
    pub last_toggle_volume: Instant,
    pub tx: mpsc::Sender<SignalMessage>,
    rx: mpsc::Receiver<SignalMessage>,
    pub show_help: bool,
    pub sparkline_points: Signal<RandomSignal>,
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

impl App<'_> {
    pub fn new() -> Self {
        let ytb_facade = YoutubeFacade::new();

        let audio_folder = AudioFolder::new().path(format!(
            "{}/*",
            ytb_facade.output_dir.display().to_string().clone()
        ));
        let mut folder_state = ListState::default();
        folder_state.select(Some(0));

        let (tx, rx) = mpsc::channel();
        let audio_service = AudioService::new();

        let mut vec_signal = RandomSignal::new(0, 100);
        let sparkline_points = vec_signal.by_ref().take(200).collect::<Vec<_>>();

        Self {
            folder_state,
            audio_service: audio_service,
            audio_folder: audio_folder,
            buttons: vec![],
            button_index: 0,
            focus: Focus::FolderList,
            tick_rate: Duration::from_millis(80),
            should_quit: false,
            text: TextInput::new(),
            ytb_facade: ytb_facade,
            loop_mode: LoopMode::Single,
            volume: Volume::Normal,
            mute_sound: MuteSound::Off,
            last_toggle_volume: Instant::now(),
            tx: tx,
            rx: rx,
            show_help: false,
            sparkline_points: Signal {
                source: vec_signal,
                points: sparkline_points,
                tick_rate: 2,
            },
            donut: Donut::new(),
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
        self.loop_mode = self.loop_mode.next();
        self.audio_service.loop_mode = self.loop_mode;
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
                SignalMessage::UpdateIndex(index) => self.folder_state.select(Some(index)),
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
            self.mute_sound = self.mute_sound.on();
        } else {
            self.audio_service.unmute();
            self.mute_sound = self.mute_sound.off();
        }
    }
    pub fn toggle_increase_vol(&mut self) {
        self.volume = self.volume.up();
        self.audio_service.increase_vol();
        self.last_toggle_volume = Instant::now();
    }
    pub fn toggle_decrease_vol(&mut self) {
        self.volume = self.volume.down();
        self.audio_service.decrease_vol();
        self.last_toggle_volume = Instant::now();
    }
    pub fn audio_tick(&mut self) {
        if self.audio_service.audio_event == AudioEvent::Play {
            self.donut.tick();
        }
        match self.loop_mode {
            LoopMode::Single => {
                self.audio_service.single_mode();
            }
            LoopMode::Playlist | LoopMode::Shuffle => {
                let updated_idx = self.audio_service.playlist_mode();
                if let Some(idx) = updated_idx {
                    let _ = self.tx.send(SignalMessage::UpdateIndex(idx));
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

#[derive(Debug)]
pub enum Volume {
    Up,
    Down,
    Normal,
}

impl PartialEq for Volume {
    fn eq(&self, other: &Self) -> bool {
        matches!(
            (self, other),
            (Volume::Up, Volume::Up)
                | (Volume::Down, Volume::Down)
                | (Volume::Normal, Volume::Normal)
        )
    }
    fn ne(&self, other: &Self) -> bool {
        !self.eq(other)
    }
}
impl Volume {
    pub fn up(&self) -> Self {
        Self::Up
    }
    pub fn down(&self) -> Self {
        Self::Down
    }
    pub fn normal(&self) -> Self {
        Self::Normal
    }
    pub fn text(&self) -> &'static str {
        match self {
            Self::Down => "⬇️",
            Self::Up => "⬆️",
            Self::Normal => "🔉",
        }
    }
}

pub enum MuteSound {
    On,
    Off,
}
impl MuteSound {
    pub fn on(&self) -> Self {
        Self::On
    }
    pub fn off(&self) -> Self {
        Self::Off
    }
    pub fn text(&self) -> &'static str {
        match self {
            Self::On => "🔇",
            Self::Off => "🔉",
        }
    }
}

impl PartialEq for MuteSound {
    fn eq(&self, other: &Self) -> bool {
        matches!((self, other), (Self::Off, Self::Off) | (Self::On, Self::On))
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
    UpdateIndex(usize),
    Lyrics {
        track: String,
        lyrics: Option<Lyrics>,
    },
}

pub struct Signal<I: Iterator> {
    source: I,
    pub points: Vec<I::Item>,
    tick_rate: usize,
}
impl<I> Signal<I>
where
    I: Iterator,
{
    fn on_tick(&mut self) {
        self.points.drain(0..self.tick_rate);
        self.points
            .extend(self.source.by_ref().take(self.tick_rate));
    }
}

#[derive(Clone)]
pub struct RandomSignal {
    distribution: rand::distr::Uniform<u64>,
    rng: rand::rngs::ThreadRng,
}
impl RandomSignal {
    pub fn new(lower: u64, upper: u64) -> Self {
        Self {
            distribution: rand::distr::Uniform::new(lower, upper).expect("invalid range"),
            rng: rand::rng(),
        }
    }
}
impl Iterator for RandomSignal {
    type Item = u64;
    fn next(&mut self) -> Option<u64> {
        use rand::distr::Distribution;
        Some(self.distribution.sample(&mut self.rng))
    }
}
