use std::{thread, time::Duration};

use crossterm::event::{self, Event as CEvent, KeyCode, KeyEvent, KeyModifiers};
use ratatui::widgets::ListState;
use tokio::runtime::Runtime;

use crate::{
    Focus,
    app::{App, SearchStage, SignalMessage, ToastKind, Volume},
    audyo::service::AudioEvent,
    downloader::{client::Result, facade::YoutubeFacade, music_search::search_songs},
};

impl App<'_> {
    pub async fn handle_event(&mut self) -> Result<()> {
        self.poll_msg();

        if self.volume != Volume::Normal
            && self.last_toggle_volume.elapsed() > Duration::from_millis(120)
        {
            self.volume = self.volume.normal();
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
        match event {
            CEvent::Key(key_event) => match key_event.code {
                KeyCode::Char('q') => self.should_quit = true,
                KeyCode::Tab => {
                    self.focus = if self.focus == Focus::Buttons {
                        Focus::FolderList
                    } else {
                        Focus::Buttons
                    }
                }
                KeyCode::Char('/') | KeyCode::F(1) => {
                    if !self.show_help {
                        self.show_help = true
                    } else {
                        self.show_help = false
                    }
                }
                KeyCode::Char('s') => self.focus = Focus::Popup,
                KeyCode::Char('L') => self.show_lyrics = !self.show_lyrics,
                KeyCode::Char('r') => {
                    self.load_folder();
                }

                KeyCode::Char('j') | KeyCode::Down => {
                    if self.focus == Focus::FolderList {
                        self.next_folder();
                    }
                    if self.focus == Focus::Buttons {
                        match self.button_index {
                            1 => {
                                self.toggle_decrease_vol();
                            }
                            _ => {}
                        }
                    }
                }
                KeyCode::Char('k') | KeyCode::Up => {
                    if self.focus == Focus::FolderList {
                        self.prev_folder();
                    }
                    if self.focus == Focus::Buttons {
                        match self.button_index {
                            1 => {
                                self.toggle_increase_vol();
                            }
                            _ => {}
                        }
                    }
                }

                KeyCode::Char('h') | KeyCode::Left => {
                    if self.focus == Focus::Buttons {
                        self.prev_button();
                    }
                }
                KeyCode::Char('l') | KeyCode::Right => {
                    if self.focus == Focus::Buttons {
                        self.next_button();
                    }
                }
                KeyCode::Char(' ') => {
                    if self.focus == Focus::Buttons {
                        if let Some(i) = self.folder_state.selected() {
                            match self.button_index {
                                3 => {
                                    match self.audio_service.audio_event {
                                        AudioEvent::Pause => {
                                            self.audio_service.audio_event = AudioEvent::Play;
                                            self.audio_service.play();
                                        }
                                        AudioEvent::Play => {
                                            self.audio_service.audio_event = AudioEvent::Pause;
                                            self.audio_service.pause();
                                        }
                                    }
                                    self.audio_service.current_playlist_index = i;
                                }
                                4 => {
                                    let next_audio = if i == self.audio_folder.files.len() - 1 {
                                        0
                                    } else {
                                        i + 1
                                    };
                                    self.audio_service.current_playlist_index = next_audio;
                                    self.audio_service.audio_event = AudioEvent::Play;
                                    self.audio_service.play();
                                    self.folder_state.select(Some(next_audio));
                                }
                                2 => {
                                    let prev_audio = if i == 0 {
                                        self.audio_folder.files.len() - 1
                                    } else {
                                        i - 1
                                    };
                                    self.audio_service.current_playlist_index = prev_audio;
                                    self.audio_service.audio_event = AudioEvent::Play;
                                    self.audio_service.play();
                                    self.folder_state.select(Some(prev_audio));
                                }
                                0 => self.toggle_mute(),
                                5 => self.toggle_mode(),
                                _ => {}
                            }
                        }
                    }
                }
                _ => {}
            },
            _ => {}
        }

        Ok(())
    }
}

impl App<'_> {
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
        if let Some(video_id) = self.ytb_facade.extract_video_id_from_url(&input) {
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
        thread::spawn(move || {
            let rt = Runtime::new().unwrap();
            rt.block_on(async move {
                let ytb_facade = YoutubeFacade::new();
                let msg = match ytb_facade.download_audio(&video_id).await {
                    Ok(()) => SignalMessage::Downloaded(title),
                    Err(e) => SignalMessage::DownloadFailed {
                        title,
                        error: e.short(),
                    },
                };
                let _ = tx.send(msg);
            });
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
