use std::path::PathBuf;

/// Root folder for downloaded audio and lyrics.
pub fn data_dir() -> PathBuf {
    match dirs::home_dir() {
        Some(home) => home.join(".audyo_plaier"),
        None => PathBuf::from("./audyo_plaier"),
    }
}
