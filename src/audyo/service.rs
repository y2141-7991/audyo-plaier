use std::{fs::File, io::BufReader, time::Duration};

use rand::Rng;
use rodio::{Decoder, OutputStream, OutputStreamHandle, Sink, Source};

use crate::app::LoopMode;

pub struct AudioService {
    _stream: OutputStream,
    stream_handle: OutputStreamHandle,
    sink: Sink,
    pub audio_event: AudioEvent,
    pub length: usize,
    pub current_audio: Option<String>,
    pub current_playlist_index: usize,
    pub current_volume: f32,
    muted: bool,
    pub playlist: Vec<String>,
    pub loop_mode: LoopMode,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub enum AudioEvent {
    Play,
    #[default]
    Pause,
}

impl AudioService {
    pub fn new() -> Self {
        let (_stream, stream_handle) =
            OutputStream::try_default().expect("Can not init OutputStream");
        let sink = Sink::try_new(&stream_handle).expect("Can not init Sink and PlayError");
        sink.pause();
        let cur_vol = sink.volume();
        Self {
            _stream,
            stream_handle,
            sink,
            audio_event: AudioEvent::default(),
            length: 1,
            current_audio: None,
            current_volume: cur_vol,
            muted: false,
            current_playlist_index: 0,
            playlist: Vec::new(),
            loop_mode: LoopMode::Single,
        }
    }
    /// Fresh sink that carries over the user's volume and mute settings.
    fn new_sink(&self) -> Sink {
        let sink = Sink::try_new(&self.stream_handle).expect("Can not init Sink and PlayError");
        sink.set_volume(if self.muted { 0.0 } else { self.current_volume });
        sink
    }
    pub fn play(&mut self) {
        self.sink.play();
    }
    fn append_source_to_sink_from_file(&mut self, f: String) {
        let Ok(file) = File::open(&f) else {
            return;
        };
        let buf_reader = BufReader::new(file);
        let Ok(source) = Decoder::new(buf_reader) else {
            return;
        };
        self.length = source.total_duration().map_or(0, |d| d.as_secs() as usize);
        self.sink.append(source);
    }
    pub fn single_mode(&mut self) {
        if self.playlist.is_empty() {
            return;
        }
        let f = self.playlist[self.current_playlist_index].clone();
        match &self.current_audio {
            Some(cur) if *cur != f => self.switch_to(f),
            Some(_) => {
                if self.sink.empty() {
                    self.append_source_to_sink_from_file(f);
                }
            }
            None => {
                self.current_audio = Some(f.clone());
                self.append_source_to_sink_from_file(f);
            }
        }
    }
    /// Plays `f` on a fresh sink, replacing whatever was playing.
    fn switch_to(&mut self, f: String) {
        self.sink.stop();
        self.sink = self.new_sink();
        self.current_audio = Some(f.clone());
        self.audio_event = AudioEvent::Play;
        self.append_source_to_sink_from_file(f);
    }
    pub fn playlist_mode(&mut self) -> Option<usize> {
        if self.playlist.is_empty() {
            return None;
        }
        if self.sink.empty() {
            self.change_track_index();
            let f = self.playlist[self.current_playlist_index].clone();
            self.current_audio = Some(f.clone());
            self.append_source_to_sink_from_file(f);
            return Some(self.current_playlist_index);
        }
        let f = self.playlist[self.current_playlist_index].clone();
        if self.current_audio.as_ref().is_some_and(|cur| *cur != f) {
            self.switch_to(f);
        }
        None
    }
    fn change_track_index(&mut self) {
        let len = self.playlist.len();
        let current = self.current_playlist_index;
        self.current_playlist_index = match self.loop_mode {
            LoopMode::Single => current,
            LoopMode::Playlist => (current + 1) % len,
            // Any track but the current one.
            LoopMode::Shuffle if len > 1 => (current + rand::rng().random_range(1..len)) % len,
            LoopMode::Shuffle => 0,
        };
    }
    pub fn pause(&mut self) {
        self.sink.pause();
    }
    pub fn mute(&mut self) {
        self.muted = true;
        self.sink.set_volume(0.0);
    }
    pub fn unmute(&mut self) {
        self.muted = false;
        self.sink.set_volume(self.current_volume);
    }
    pub fn increase_vol(&mut self) {
        self.current_volume = (self.current_volume + 0.1).min(1.0);
        if !self.muted {
            self.sink.set_volume(self.current_volume);
        }
    }
    pub fn decrease_vol(&mut self) {
        self.current_volume = (self.current_volume - 0.1).max(0.0);
        if !self.muted {
            self.sink.set_volume(self.current_volume);
        }
    }
    pub fn get_current_position(&self) -> Duration {
        if self.length == 0 {
            return Duration::from_secs(self.sink.get_pos().as_secs());
        }
        Duration::from_secs(self.sink.get_pos().as_secs() % (self.length as u64))
    }
    /// Exact playback position, for syncing lyrics.
    pub fn position(&self) -> Duration {
        self.sink.get_pos()
    }
}
