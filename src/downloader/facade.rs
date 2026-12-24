use std::path::PathBuf;

use crate::downloader::{
    client::{Result, YoutubeClient, YtdlError},
    media_downloader::{Downloader, generate_filename},
};
use crate::lyrics::{lrclib, store};
use crate::paths::data_dir;

pub struct YoutubeFacade {
    client: YoutubeClient,
    downloader: Downloader,
    pub output_dir: PathBuf,
}

impl YoutubeFacade {
    pub fn new() -> Self {
        let ytb_client = YoutubeClient::default_visionos();
        let downloader = Downloader::new();
        let output_dir = data_dir().join("audio");

        Self {
            client: ytb_client,
            downloader: downloader,
            output_dir: output_dir,
        }
    }
    pub async fn download_audio(&self, video_id: &str) -> Result<()> {
        // Some visitor sessions get a YouTube experiment that refuses the stream after
        // 1 MiB (403). Each attempt asks the player again with a fresh session.
        const ATTEMPTS: u32 = 3;
        let mut attempt = 0;
        let (video_info, output_path) = loop {
            attempt += 1;
            let video_info = self.client.get_video_info(video_id).await?;
            let output_path = self
                .output_dir
                .join(generate_filename(&video_info.title, "m4a"));
            let format = select_best_format(video_info.formats.clone())
                .ok_or(YtdlError::NoSuitableFormat)?;
            match self
                .downloader
                .download(&format, &output_path, self.client.user_agent())
                .await
            {
                Ok(_) => break (video_info, output_path),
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
    pub fn extract_video_id_from_url(&self, url: &str) -> Option<String> {
        YoutubeClient::extract_video_id(url)
    }
}

/// Prefers audio-only AAC (`audio/mp4`, e.g. itag 140), which rodio decodes and is what
/// the `.m4a` name promises, then a muxed MP4 with AAC audio. Opus/WebM is skipped:
/// symphonia has no Opus decoder.
fn select_best_format(
    formats: Vec<crate::downloader::client::FormatResponse>,
) -> Option<crate::downloader::client::FormatResponse> {
    let mut aac = Vec::new();
    let mut progressive = Vec::new();
    for format in formats {
        if format.url.is_none() {
            continue;
        }
        if format.is_aac_audio() {
            aac.push(format);
        } else if format.is_progressive_audio() {
            progressive.push(format);
        }
    }
    aac.into_iter()
        .max_by_key(|f| f.bitrate())
        .or_else(|| progressive.into_iter().max_by_key(|f| f.bitrate()))
}
