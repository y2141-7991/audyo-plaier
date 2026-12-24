use async_trait::async_trait;
use reqwest::{
    Client,
    header::{HeaderMap, HeaderValue},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;
use thiserror::Error;

use crate::downloader::music_search;

#[derive(Clone, Debug)]
struct ClientConfig {
    client_name: String,
    client_version: String,
    user_agent: String,
    language: String,
    country: String,
    extra_config: Value,
}

#[async_trait]
trait ClientStrategy: Send + Sync {
    fn config(&self) -> &ClientConfig;
    fn build_payload(&self, video_id: &str) -> Value;
    fn build_headers(&self, base_url: &'static str) -> HeaderMap;
    fn client_name(&self) -> &str;
    fn client_number(&self) -> u32;
    /// Clients whose player answers only for a visitor session.
    fn needs_visitor_data(&self) -> bool {
        false
    }
}

pub struct AndroidClient {
    client_config: ClientConfig,
}

impl AndroidClient {
    fn new() -> Self {
        Self {
            client_config: ClientConfig {
                client_name: "ANDROID".to_string(),
                client_version: "20.10.38".to_string(),
                user_agent: "com.google.android.youtube/20.10.38 (Linux; Android 13)".to_string(),
                language: "en".to_string(),
                country: "US".to_string(),
                extra_config: json!({
                    "androidSdkVersion": 33,
                    "osName": "Android",
                    "osVersion": "13",
                    "platform": "MOBILE",
                    "deviceMake": "Google",
                    "deviceModel": "Pixel 7"
                }),
            },
        }
    }
}

impl Default for AndroidClient {
    fn default() -> Self {
        Self::new()
    }
}

impl ClientStrategy for AndroidClient {
    fn config(&self) -> &ClientConfig {
        &self.client_config
    }
    fn build_payload(&self, video_id: &str) -> Value {
        json!({
            "videoId": video_id,
            "context": {
                "client": {
                    "hl": self.client_config.language,
                    "gl": self.client_config.country,
                    "clientName": self.client_config.client_name,
                    "clientVersion": self.client_config.client_version,
                    "androidSdkVersion": self.client_config.extra_config["androidSdkVersion"],
                    "osName": self.client_config.extra_config["osName"],
                    "osVersion": self.client_config.extra_config["osVersion"],
                    "platform": self.client_config.extra_config["platform"],
                    "deviceMake": self.client_config.extra_config["deviceMake"],
                    "deviceModel": self.client_config.extra_config["deviceMake"],
                    "userAgent": self.client_config.user_agent,
                },
                "user": {
                    "lockedSafetyMode": false
                },
                "request": {
                    "useSsl": true
                }
            },
            "playbackContext": {
                "contentPlaybackContext": {
                    "signatureTimestamp": 20438
                }
            }
        })
    }
    fn build_headers(&self, base_url: &'static str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(
            "User-Agent",
            HeaderValue::from_str(&self.client_config.user_agent).unwrap(),
        );
        headers.insert("Accept", HeaderValue::from_static("*/*"));
        headers.insert("Content-Type", HeaderValue::from_static("application/json"));
        headers.insert("X-Youtube-Client-Name", HeaderValue::from_static("3"));
        headers.insert(
            "X-Youtube-Client-Version",
            HeaderValue::from_str(&self.client_config.client_version).unwrap(),
        );
        headers.insert("Origin", HeaderValue::from_static(base_url));
        headers.insert(
            "Referer",
            HeaderValue::from_static("https://www.youtube.com/"),
        );
        headers
    }
    fn client_name(&self) -> &str {
        "ANDROID"
    }
    fn client_number(&self) -> u32 {
        3
    }
}

/// YouTube's Apple Vision Pro app. As of Dec 2026 its player answers with plain stream
/// URLs that need no signature solving and no PO token, and googlevideo serves every
/// byte range of them (the Android client's get cut off after 1 MiB). Same values as
/// yt-dlp's `visionos` client: update together when YouTube changes it.
pub struct VisionOsClient {
    client_config: ClientConfig,
}

impl VisionOsClient {
    fn new() -> Self {
        Self {
            client_config: ClientConfig {
                client_name: "VISIONOS".to_string(),
                client_version: "1.02".to_string(),
                user_agent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 15_7_3) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15".to_string(),
                language: "en".to_string(),
                country: "US".to_string(),
                extra_config: json!({
                    "deviceMake": "Apple",
                    "deviceModel": "RealityDevice17,1",
                    "osName": "visionOS",
                    "osVersion": "26.5.23O471"
                }),
            },
        }
    }
}

impl ClientStrategy for VisionOsClient {
    fn config(&self) -> &ClientConfig {
        &self.client_config
    }
    fn build_payload(&self, video_id: &str) -> Value {
        let c = &self.client_config;
        json!({
            "videoId": video_id,
            "context": {
                "client": {
                    "hl": c.language,
                    "gl": c.country,
                    "clientName": c.client_name,
                    "clientVersion": c.client_version,
                    "deviceMake": c.extra_config["deviceMake"],
                    "deviceModel": c.extra_config["deviceModel"],
                    "osName": c.extra_config["osName"],
                    "osVersion": c.extra_config["osVersion"],
                    "userAgent": c.user_agent,
                }
            },
            "contentCheckOk": true,
            "racyCheckOk": true
        })
    }
    fn build_headers(&self, base_url: &'static str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(
            "User-Agent",
            HeaderValue::from_str(&self.client_config.user_agent).unwrap(),
        );
        headers.insert("Content-Type", HeaderValue::from_static("application/json"));
        headers.insert("X-Youtube-Client-Name", HeaderValue::from_static("101"));
        headers.insert(
            "X-Youtube-Client-Version",
            HeaderValue::from_str(&self.client_config.client_version).unwrap(),
        );
        headers.insert("Origin", HeaderValue::from_static(base_url));
        headers
    }
    fn client_name(&self) -> &str {
        "VISIONOS"
    }
    fn client_number(&self) -> u32 {
        101
    }
    fn needs_visitor_data(&self) -> bool {
        true
    }
}

pub struct YoutubeClient {
    http: Client,
    strategy: Arc<dyn ClientStrategy>,
}

impl YoutubeClient {
    const API_YOUTUBE_URL: &'static str = "https://www.youtube.com/youtubei/v1/player";
    const YOUTUBE_URL: &'static str = "https://www.youtube.com";
    const VISITOR_URL: &'static str =
        "https://music.youtube.com/youtubei/v1/music/get_search_suggestions";

    fn new(strategy: Arc<dyn ClientStrategy>) -> Self {
        let client = Client::builder()
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .expect("Failed to build HTTP client");
        YoutubeClient {
            http: client,
            strategy: strategy,
        }
    }
    pub fn default_android() -> Self {
        Self::new(Arc::new(AndroidClient::new()))
    }
    pub fn default_visionos() -> Self {
        Self::new(Arc::new(VisionOsClient::new()))
    }
    /// The stream URLs only serve the client that asked for them: download with this.
    pub fn user_agent(&self) -> &str {
        &self.strategy.config().user_agent
    }
    fn set_strategy(&mut self, strategy: Arc<dyn ClientStrategy>) {
        self.strategy = strategy
    }
    pub async fn get_video_info(&self, video_id: &str) -> Result<VideoInfo> {
        let mut headers = self.strategy.build_headers(Self::YOUTUBE_URL);
        let mut payload = self.strategy.build_payload(video_id);
        if self.strategy.needs_visitor_data() {
            let visitor_data = self.fetch_visitor_data().await?;
            payload["context"]["client"]["visitorData"] = json!(visitor_data);
            if let Ok(value) = HeaderValue::from_str(&visitor_data) {
                headers.insert("X-Goog-Visitor-Id", value);
            }
        }

        let response = self
            .http
            .post(Self::API_YOUTUBE_URL)
            .query(&[("prettyPrint", "false")])
            .headers(headers)
            .json(&payload)
            .send()
            .await?;

        response.error_for_status_ref()?;
        let player_response = response.json::<PlayerResponse>().await?;

        self.parse_player_payload(player_response, video_id)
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

    fn parse_player_payload(
        &self,
        player_response: PlayerResponse,
        video_id: &str,
    ) -> Result<VideoInfo> {
        if let Some(status) = player_response.playability_status {
            if status.status != "OK" {
                return Err(YtdlError::PlayabilityError {
                    status: status.status,
                    reason: status.reason.unwrap_or_default(),
                });
            }
        }
        let details = player_response
            .video_details
            .ok_or_else(|| YtdlError::VideoNotFound(video_id.to_string()))?;
        let streaming = player_response
            .streaming_data
            .ok_or(YtdlError::NoSuitableFormat)?;
        let mut formats = Vec::new();
        if let Some(regular) = streaming.formats {
            formats.extend(regular);
        }
        if let Some(adaptive) = streaming.adaptive_formats {
            formats.extend(adaptive);
        }
        Ok(VideoInfo {
            video_id: details.video_id,
            title: details.title,
            author: details.author,
            length_seconds: details.length_seconds.parse::<u32>().unwrap_or(0),
            formats: formats,
        })
    }
    pub fn extract_video_id(url: &str) -> Option<String> {
        let patterns = [
            (r"youtube\.com/watch\?.*v=([a-zA-Z0-9_-]{11})", 1),
            (r"youtu\.be/([a-zA-Z0-9_-]{11})", 1),
            (r"youtube\.com/embed/([a-zA-Z0-9_-]{11})", 1),
            (r"youtube\.com/v/([a-zA-Z0-9_-]{11})", 1),
            (r"youtube\.com/shorts/([a-zA-Z0-9_-]{11})", 1),
        ];

        for (pattern, group) in patterns {
            if let Ok(re) = regex_lite::Regex::new(pattern) {
                if let Some(caps) = re.captures(url) {
                    if let Some(m) = caps.get(group) {
                        return Some(m.as_str().to_string());
                    }
                }
            }
        }
        None
    }
}

#[derive(Deserialize, Debug)]
pub struct VideoInfo {
    pub video_id: String,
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
    video_id: String,
    author: String,
    length_seconds: String,
    title: String,
}

#[derive(Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
struct StreamingData {
    formats: Option<Vec<FormatResponse>>,
    adaptive_formats: Option<Vec<FormatResponse>>,
    expires_in_seconds: String,
}

#[derive(Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct FormatResponse {
    itag: Option<u32>,
    pub url: Option<String>,
    approx_duration_ms: Option<String>,
    audio_channels: Option<u8>,
    audio_quality: Option<String>,
    audio_sample_rate: Option<String>,
    average_bitrate: Option<u32>,
    bitrate: Option<u32>,
    pub mime_type: Option<String>,
    quality: Option<String>,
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

    #[error("Format not available: itag={0}")]
    FormatNotAvailable(u32),

    #[error("No suitable format found")]
    NoSuitableFormat,

    #[error("Playability error: {status} - {reason}")]
    PlayabilityError { status: String, reason: String },

    #[error("Signature decryption required (not implemented)")]
    SignatureRequired,

    #[error("Rate limited by YouTube")]
    RateLimited,

    #[error("Invalid video ID: {0}")]
    InvalidVideoId(String),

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
