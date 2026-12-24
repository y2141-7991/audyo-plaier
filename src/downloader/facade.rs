use std::path::PathBuf;

use crate::downloader::{
    client::{FormatResponse, Result, YoutubeClient, YtdlError},
    media_downloader::{Downloader, generate_filename},
};
use crate::lyrics::{lrclib, store};
use crate::paths::data_dir;

pub struct YoutubeFacade {
    client: YoutubeClient,
    downloader: Downloader,
}

impl YoutubeFacade {
    pub fn new() -> Self {
        Self {
            client: YoutubeClient::new(),
            downloader: Downloader::new(),
        }
    }
    /// Where downloaded tracks are saved.
    pub fn audio_dir() -> PathBuf {
        data_dir().join("audio")
    }
    pub async fn download_audio(&self, video_id: &str) -> Result<()> {
        // Some visitor sessions get a YouTube experiment that refuses the stream after
        // 1 MiB (403). Each attempt asks the player again with a fresh session.
        const ATTEMPTS: u32 = 3;
        let mut attempt = 0;
        let (video_info, output_path) = loop {
            attempt += 1;
            let video_info = self.client.get_video_info(video_id).await?;
            let output_path = Self::audio_dir().join(generate_filename(&video_info.title, "m4a"));
            let format =
                select_best_format(&video_info.formats).ok_or(YtdlError::NoSuitableFormat)?;
            let url = format.url.as_deref().ok_or(YtdlError::NoSuitableFormat)?;
            match self
                .downloader
                .download(
                    url,
                    format.content_length(),
                    &output_path,
                    self.client.user_agent(),
                )
                .await
            {
                Ok(()) => break (video_info, output_path),
                Err(e) if attempt < ATTEMPTS && e.is_forbidden() => continue,
                Err(e) => return Err(e),
            }
        };

        // Lyrics are optional: a failed search doesn't fail the download.
        let lyrics = lrclib::fetch(
            &video_info.title,
            Some(&video_info.author),
            video_info.length_seconds as u64,
        )
        .await;
        if let Some(raw) = lyrics {
            let _ = store::save(&output_path.display().to_string(), &raw);
        }
        Ok(())
    }
}

/// Prefers audio-only AAC (`audio/mp4`, e.g. itag 140), which rodio decodes and is what
/// the `.m4a` name promises, then a muxed MP4 with AAC audio. Opus/WebM is skipped:
/// symphonia has no Opus decoder.
fn select_best_format(formats: &[FormatResponse]) -> Option<&FormatResponse> {
    let with_url = || formats.iter().filter(|f| f.url.is_some());
    with_url()
        .filter(|f| f.is_aac_audio())
        .max_by_key(|f| f.bitrate())
        .or_else(|| {
            with_url()
                .filter(|f| f.is_progressive_audio())
                .max_by_key(|f| f.bitrate())
        })
}
