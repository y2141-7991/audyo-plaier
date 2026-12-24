use std::{sync::Arc, time::Duration};

use crossterm::event::{self, Event as CEvent, KeyCode, KeyEvent, KeyModifiers};
use ratatui::widgets::ListState;

use crate::{
    Focus,
    app::{App, BUTTON_COUNT, SearchStage, SignalMessage, ToastKind, Volume},
    audyo::service::AudioEvent,
    downloader::{
        client::{Result, extract_video_id},
        music_search::search_songs,
    },
};

// Positions in the control row, matching `render_button`.
const BUTTON_MUTE: usize = 0;
const BUTTON_VOLUME: usize = 1;
const BUTTON_PREV: usize = 2;
const BUTTON_PLAY: usize = 3;
const BUTTON_NEXT: usize = 4;
const BUTTON_LOOP: usize = 5;

impl App {
    pub async fn handle_event(&mut self) -> Result<()> {
        self.poll_msg();

        if self.volume != Volume::Normal
            && self.last_toggle_volume.elapsed() > Duration::from_millis(120)
        {
            self.volume = Volume::Normal;
        }
        if !event::poll(self.tick_rate)? {
            return Ok(());
        }

        let event = event::read()?;
        // The search popup takes every key, so typing can't trigger shortcuts.
        if self.focus == Focus::Popup {
            match event {
                CEvent::Key(key) => self.handle_popup_key(key),
                CEvent::Paste(pasted) if matches!(self.search, SearchStage::Input) => {
                    self.text.insert_str(pasted.trim());
                }
                _ => {}
            }
            return Ok(());
        }
        if let CEvent::Key(key) = event {
            self.handle_key(key);
        }
        Ok(())
    }
}

impl App {
    fn handle_key(&mut self, key: KeyEvent) {
        let on_buttons = self.focus == Focus::Buttons;
        match key.code {
            KeyCode::Char('q') => self.should_quit = true,
            KeyCode::Tab => {
                self.focus = if on_buttons {
                    Focus::FolderList
                } else {
                    Focus::Buttons
                }
            }
            KeyCode::Char('/') | KeyCode::F(1) => self.show_help = !self.show_help,
            KeyCode::Char('s') => self.focus = Focus::Popup,
            KeyCode::Char('L') => self.show_lyrics = !self.show_lyrics,
            KeyCode::Char('r') => self.load_folder(),
            KeyCode::Char('j') | KeyCode::Down if on_buttons => {
                if self.button_index == BUTTON_VOLUME {
                    self.toggle_decrease_vol();
                }
            }
            KeyCode::Char('k') | KeyCode::Up if on_buttons => {
                if self.button_index == BUTTON_VOLUME {
                    self.toggle_increase_vol();
                }
            }
            KeyCode::Char('j') | KeyCode::Down => self.move_selection(1),
            KeyCode::Char('k') | KeyCode::Up => self.move_selection(-1),
            KeyCode::Char('h') | KeyCode::Left if on_buttons => self.move_button(-1),
            KeyCode::Char('l') | KeyCode::Right if on_buttons => self.move_button(1),
            KeyCode::Char(' ') if on_buttons => self.press_button(),
            _ => {}
        }
    }

    fn press_button(&mut self) {
        let Some(i) = self.folder_state.selected() else {
            return;
        };
        match self.button_index {
            BUTTON_MUTE => self.toggle_mute(),
            BUTTON_PREV => self.play_track(i, -1),
            BUTTON_PLAY => {
                if self.audio_service.audio_event == AudioEvent::Play {
                    self.audio_service.audio_event = AudioEvent::Pause;
                    self.audio_service.pause();
                } else {
                    self.audio_service.audio_event = AudioEvent::Play;
                    self.audio_service.play();
                }
                self.audio_service.current_playlist_index = i;
            }
            BUTTON_NEXT => self.play_track(i, 1),
            BUTTON_LOOP => self.toggle_mode(),
            _ => {}
        }
    }

    /// Plays the track `delta` places from `from` in the queue, wrapping around.
    fn play_track(&mut self, from: usize, delta: isize) {
        let len = self.audio_folder.files.len();
        if len == 0 {
            return;
        }
        let index = (from as isize + delta).rem_euclid(len as isize) as usize;
        self.audio_service.current_playlist_index = index;
        self.audio_service.audio_event = AudioEvent::Play;
        self.audio_service.play();
        self.folder_state.select(Some(index));
    }

    fn move_selection(&mut self, delta: isize) {
        step(&mut self.folder_state, self.audio_folder.files.len(), delta);
    }

    fn move_button(&mut self, delta: isize) {
        self.button_index =
            (self.button_index as isize + delta).rem_euclid(BUTTON_COUNT as isize) as usize;
    }

    fn handle_popup_key(&mut self, key: KeyEvent) {
        let mut download = None;
        match &mut self.search {
            SearchStage::Input => match key.code {
                KeyCode::Esc => self.close_popup(),
                KeyCode::Enter => self.submit_search(),
                KeyCode::Backspace => self.text.delete_back(),
                KeyCode::Delete => self.text.delete_forward(),
                KeyCode::Left => self.text.move_left(),
                KeyCode::Right => self.text.move_right(),
                KeyCode::Home => self.text.move_start(),
                KeyCode::End => self.text.move_end(),
                KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.text.insert(c)
                }
                _ => {}
            },
            SearchStage::Searching { .. } => {
                if key.code == KeyCode::Esc {
                    self.search = SearchStage::Input;
                }
            }
            SearchStage::Results { songs, state } => match key.code {
                KeyCode::Char('j') | KeyCode::Down => step(state, songs.len(), 1),
                KeyCode::Char('k') | KeyCode::Up => step(state, songs.len(), -1),
                KeyCode::Esc => self.search = SearchStage::Input,
                KeyCode::Enter => {
                    download = state.selected().and_then(|i| songs.get(i)).cloned();
                }
                _ => {}
            },
        }
        if let Some(song) = download {
            self.close_popup();
            self.spawn_task_download(song.video_id, song.title);
        }
    }

    /// A YouTube link downloads right away; anything else searches YouTube Music songs.
    fn submit_search(&mut self) {
        let input = self.text.value().trim().to_string();
        if input.is_empty() {
            return;
        }
        if let Some(video_id) = extract_video_id(&input) {
            self.close_popup();
            self.spawn_task_download(video_id.clone(), video_id);
            return;
        }
        self.search = SearchStage::Searching {
            query: input.clone(),
        };
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let result = search_songs(&input).await.map_err(|e| e.short());
            let _ = tx.send(SignalMessage::SearchResults {
                query: input,
                result,
            });
        });
    }

    fn close_popup(&mut self) {
        self.focus = Focus::FolderList;
        self.search = SearchStage::Input;
        self.text.clear();
    }

    fn spawn_task_download(&mut self, video_id: String, title: String) {
        self.notify(ToastKind::Info, format!("Downloading \"{title}\"…"));
        let tx = self.tx.clone();
        let facade = Arc::clone(&self.ytb_facade);
        tokio::spawn(async move {
            let msg = match facade.download_audio(&video_id).await {
                Ok(()) => SignalMessage::Downloaded(title),
                Err(e) => SignalMessage::DownloadFailed {
                    title,
                    error: e.short(),
                },
            };
            let _ = tx.send(msg);
        });
    }
}

/// Moves the selection by `delta`, wrapping around like the queue does.
fn step(state: &mut ListState, len: usize, delta: isize) {
    if len == 0 {
        return;
    }
    let current = state.selected().unwrap_or(0) as isize;
    state.select(Some((current + delta).rem_euclid(len as isize) as usize));
}
