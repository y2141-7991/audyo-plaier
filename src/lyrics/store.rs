//! Lyrics live in `~/.audyo_plaier/lyrics/<audio file stem>.lrc`, outside the
//! audio folder so they never show up in the queue.

use std::path::{Path, PathBuf};

use crate::paths::data_dir;

use super::Lyrics;

fn lyrics_dir() -> PathBuf {
    data_dir().join("lyrics")
}

fn path_for(audio_path: &str) -> Option<PathBuf> {
    let stem = Path::new(audio_path).file_stem()?;
    // Not `with_extension`: titles like "Song v1.2" would lose their ".2".
    Some(lyrics_dir().join(format!("{}.lrc", stem.to_string_lossy())))
}

pub fn load(audio_path: &str) -> Option<Lyrics> {
    let raw = std::fs::read_to_string(path_for(audio_path)?).ok()?;
    Lyrics::parse(&raw)
}

pub fn save(audio_path: &str, raw: &str) -> std::io::Result<()> {
    let Some(path) = path_for(audio_path) else {
        return Ok(());
    };
    std::fs::create_dir_all(lyrics_dir())?;
    std::fs::write(path, raw)
}
