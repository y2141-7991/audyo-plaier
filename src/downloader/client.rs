use reqwest::Client;
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::LazyLock;
use thiserror::Error;

use crate::downloader::music_search;

/// The YouTube app identity the player is asked as. Plain data, so switching apps when
/// YouTube closes one means changing these values only.
struct ClientProfile {
    name: &'static str,
    /// Sent as `X-Youtube-Client-Name`.
    id: &'static str,
    version: &'static str,
    user_agent: &'static str,
    /// Extra fields of `context.client`.
    device: &'static [(&'static str, &'static str)],
}

/// YouTube's Apple Vision Pro app. As of Dec 2026 its player answers with plain stream
/// URLs that need no signature solving and no PO token, and googlevideo serves every
/// byte range of them. Same values as yt-dlp's `visionos` client
/// (`yt_dlp/extractor/youtube/_base.py`): update together when YouTube changes it.
const VISIONOS: ClientProfile = ClientProfile {
    name: "VISIONOS",
    id: "101",
    version: "1.02",
    user_agent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 15_7_3) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15",
    device: &[
        ("deviceMake", "Apple"),
        ("deviceModel", "RealityDevice17,1"),
        ("osName", "visionOS"),
        ("osVersion", "26.5.23O471"),
    ],
};

pub struct YoutubeClient {
    http: Client,
    profile: &'static ClientProfile,
}

impl YoutubeClient {
    const PLAYER_URL: &'static str = "https://www.youtube.com/youtubei/v1/player";
    const VISITOR_URL: &'static str =
        "https://music.youtube.com/youtubei/v1/music/get_search_suggestions";

    pub fn new() -> Self {
        let http = Client::builder()
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .expect("Failed to build HTTP client");
        Self {
            http,
            profile: &VISIONOS,
        }
    }
    /// The stream URLs only serve the client that asked for them: download with this.
    pub fn user_agent(&self) -> &'static str {
        self.profile.user_agent
    }
    fn player_payload(&self, video_id: &str, visitor_data: &str) -> Value {
        let p = self.profile;
        let mut client = json!({
            "hl": "en",
            "gl": "US",
            "clientName": p.name,
            "clientVersion": p.version,
            "userAgent": p.user_agent,
            "visitorData": visitor_data,
        });
        for (key, value) in p.device {
            client[*key] = json!(value);
        }
        json!({
            "videoId": video_id,
            "context": {"client": client},
            "contentCheckOk": true,
            "racyCheckOk": true,
        })
    }
    /// Asks the player with a fresh visitor session, which the client needs to get an answer.
    pub async fn get_video_info(&self, video_id: &str) -> Result<VideoInfo> {
        let visitor_data = self.fetch_visitor_data().await?;
        let response = self
            .http
            .post(Self::PLAYER_URL)
            .query(&[("prettyPrint", "false")])
            .header("User-Agent", self.profile.user_agent)
            .header("X-Youtube-Client-Name", self.profile.id)
            .header("X-Youtube-Client-Version", self.profile.version)
            .header("X-Goog-Visitor-Id", &visitor_data)
            .header("Origin", "https://www.youtube.com")
            .json(&self.player_payload(video_id, &visitor_data))
            .send()
            .await?;
        response.error_for_status_ref()?;
        parse_player_response(response.json().await?, video_id)
    }

    /// An anonymous visitor session, from the cheapest YouTube Music call that hands one out.
    async fn fetch_visitor_data(&self) -> Result<String> {
        let body = json!({
            "context": {"client": {
                "clientName": "WEB_REMIX",
                "clientVersion": music_search::CLIENT_VERSION,
                "hl": "en",
                "gl": "US",
            }},
            "input": "",
        });
        let response = self
            .http
            .post(Self::VISITOR_URL)
            .query(&[("prettyPrint", "false")])
            .header("Origin", "https://music.youtube.com")
            .header("User-Agent", music_search::BROWSER_UA)
            .json(&body)
            .send()
            .await?;
        response.error_for_status_ref()?;
        let value: Value = response.json().await?;
        value
            .pointer("/responseContext/visitorData")
            .and_then(Value::as_str)
            .filter(|v| !v.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| YtdlError::ParseError("no visitorData from YouTube Music".into()))
    }
}

fn parse_player_response(response: PlayerResponse, video_id: &str) -> Result<VideoInfo> {
    if let Some(status) = response.playability_status
        && status.status != "OK"
    {
        return Err(YtdlError::PlayabilityError {
            status: status.status,
            reason: status.reason.unwrap_or_default(),
        });
    }
    let details = response
        .video_details
        .ok_or_else(|| YtdlError::VideoNotFound(video_id.to_string()))?;
    let streaming = response.streaming_data.ok_or(YtdlError::NoSuitableFormat)?;
    let formats = streaming
        .formats
        .into_iter()
        .chain(streaming.adaptive_formats)
        .flatten()
        .collect();
    Ok(VideoInfo {
        title: details.title,
        author: details.author,
        length_seconds: details.length_seconds.parse().unwrap_or(0),
        formats,
    })
}

/// The 11-character video id of a YouTube or YouTube Music link.
pub fn extract_video_id(url: &str) -> Option<String> {
    static RE: LazyLock<regex_lite::Regex> = LazyLock::new(|| {
        regex_lite::Regex::new(
            r"(?:youtube\.com/(?:watch\?.*v=|embed/|v/|shorts/)|youtu\.be/)([a-zA-Z0-9_-]{11})",
        )
        .unwrap()
    });
    Some(RE.captures(url)?.get(1)?.as_str().to_string())
}

#[derive(Debug)]
pub struct VideoInfo {
    pub title: String,
    pub author: String,
    pub length_seconds: u32,
    pub formats: Vec<FormatResponse>,
}

#[derive(Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
struct PlayerResponse {
    playability_status: Option<PlayabilityStatus>,
    video_details: Option<VideoDetails>,
    streaming_data: Option<StreamingData>,
}

#[derive(Deserialize, Debug)]
struct PlayabilityStatus {
    status: String,
    reason: Option<String>,
}

#[derive(Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
struct VideoDetails {
    author: String,
    length_seconds: String,
    title: String,
}

#[derive(Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
struct StreamingData {
    formats: Option<Vec<FormatResponse>>,
    adaptive_formats: Option<Vec<FormatResponse>>,
}

#[derive(Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct FormatResponse {
    pub url: Option<String>,
    average_bitrate: Option<u32>,
    bitrate: Option<u32>,
    mime_type: Option<String>,
    content_length: Option<String>,
}

impl FormatResponse {
    /// Audio-only AAC in MP4, e.g. itag 140.
    pub fn is_aac_audio(&self) -> bool {
        self.mime_type
            .as_deref()
            .is_some_and(|m| m.starts_with("audio/mp4"))
    }

    /// Muxed `video/mp4` stream carrying an AAC audio track. YouTube no longer
    /// returns these to most clients.
    pub fn is_progressive_audio(&self) -> bool {
        self.mime_type
            .as_deref()
            .is_some_and(|m| m.starts_with("video/") && m.contains("mp4a"))
    }

    /// Size in bytes, which YouTube sends as a string.
    pub fn content_length(&self) -> Option<u64> {
        self.content_length.as_deref()?.parse().ok()
    }

    pub fn bitrate(&self) -> u32 {
        self.average_bitrate.or(self.bitrate).unwrap_or(0)
    }
}

#[derive(Error, Debug)]
pub enum YtdlError {
    #[error("HTTP request failed: {0}")]
    Request(#[from] reqwest::Error),

    #[error("JSON parsing failed: {0}")]
    Json(#[from] serde_json::Error),

    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),

    #[error("Video not found: {0}")]
    VideoNotFound(String),

    #[error("No suitable format found")]
    NoSuitableFormat,

    #[error("Playability error: {status} - {reason}")]
    PlayabilityError { status: String, reason: String },

    #[error("Download failed: {0}")]
    DownloadFailed(String),

    #[error("Parse error: {0}")]
    ParseError(String),
}

pub type Result<T> = std::result::Result<T, YtdlError>;

impl YtdlError {
    pub fn is_forbidden(&self) -> bool {
        matches!(self, Self::Request(e) if e.status() == Some(reqwest::StatusCode::FORBIDDEN))
    }

    /// One-line message for the UI, without the long signed stream URL.
    pub fn short(self) -> String {
        match self {
            Self::Request(e) if e.status() == Some(reqwest::StatusCode::FORBIDDEN) => {
                "YouTube refused the audio stream (403 Forbidden)".to_string()
            }
            Self::Request(e) => e.without_url().to_string(),
            e => e.to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::extract_video_id;

    #[test]
    fn video_id_from_links() {
        for url in [
            "https://www.youtube.com/watch?v=BSTsnWoslP4",
            "https://music.youtube.com/watch?v=BSTsnWoslP4&list=RDAMVM",
            "https://www.youtube.com/watch?list=PL1&v=BSTsnWoslP4",
            "https://youtu.be/BSTsnWoslP4?si=x",
            "https://www.youtube.com/embed/BSTsnWoslP4",
            "https://www.youtube.com/shorts/BSTsnWoslP4",
        ] {
            assert_eq!(
                extract_video_id(url).as_deref(),
                Some("BSTsnWoslP4"),
                "{url}"
            );
        }
        assert_eq!(extract_video_id("bohemian rhapsody"), None);
    }
}
