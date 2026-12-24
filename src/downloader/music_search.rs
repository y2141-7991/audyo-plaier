//! Song search through YouTube Music's internal API. Only songs, no videos.

use std::time::Duration;

use reqwest::{
    Client,
    header::{ORIGIN, USER_AGENT},
};
use serde_json::{Value, json};

use crate::downloader::client::Result;

const SEARCH_URL: &str = "https://music.youtube.com/youtubei/v1/search";
/// The "Songs" filter chip of the YouTube Music search page.
const SONGS_FILTER: &str = "EgWKAQIIAWoKEAkQBRAKEAMQBA%3D%3D";
pub const CLIENT_VERSION: &str = "1.20241211.01.00";
pub const BROWSER_UA: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36";

#[derive(Debug, Clone, PartialEq)]
pub struct Song {
    pub video_id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    /// As shown by YouTube Music, e.g. `5:55`; empty if missing.
    pub duration: String,
}

pub async fn search_songs(query: &str) -> Result<Vec<Song>> {
    let body = json!({
        "context": {
            "client": {
                "clientName": "WEB_REMIX",
                "clientVersion": CLIENT_VERSION,
                "hl": "en",
                "gl": "US",
            }
        },
        "query": query,
        "params": SONGS_FILTER,
    });
    let response = Client::builder()
        .timeout(Duration::from_secs(15))
        .build()?
        .post(SEARCH_URL)
        .query(&[("prettyPrint", "false")])
        .header(ORIGIN, "https://music.youtube.com")
        .header(USER_AGENT, BROWSER_UA)
        .json(&body)
        .send()
        .await?;
    response.error_for_status_ref()?;
    Ok(parse_songs(&response.json::<Value>().await?))
}

/// Results that miss a field we need are skipped rather than failing the search.
fn parse_songs(response: &Value) -> Vec<Song> {
    response
        .pointer("/contents/tabbedSearchResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|section| section.pointer("/musicShelfRenderer/contents")?.as_array())
        .flatten()
        .filter_map(|item| parse_item(item.get("musicResponsiveListItemRenderer")?))
        .collect()
}

fn parse_item(item: &Value) -> Option<Song> {
    let video_id = item
        .pointer("/playlistItemData/videoId")?
        .as_str()?
        .to_string();
    let title = column_text(item, 0)?;
    // "Artist • Album • 5:55"
    let meta = column_text(item, 1).unwrap_or_default();
    let mut parts: Vec<&str> = meta.split(" • ").collect();
    let duration = match parts.last() {
        Some(last) if is_duration(last) => parts.pop().unwrap_or_default().to_string(),
        _ => String::new(),
    };
    Some(Song {
        video_id,
        title,
        artist: parts.first().unwrap_or(&"").to_string(),
        album: parts.get(1).unwrap_or(&"").to_string(),
        duration,
    })
}

fn column_text(item: &Value, column: usize) -> Option<String> {
    let runs = item
        .pointer(&format!(
            "/flexColumns/{column}/musicResponsiveListItemFlexColumnRenderer/text/runs"
        ))?
        .as_array()?;
    let text: String = runs
        .iter()
        .filter_map(|r| r.get("text")?.as_str())
        .collect();
    (!text.is_empty()).then_some(text)
}

fn is_duration(s: &str) -> bool {
    !s.is_empty()
        && s.split(':')
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_saved_response() {
        let raw = include_str!("../../tests/fixtures/ytmusic_search.json");
        let songs = parse_songs(&serde_json::from_str(raw).unwrap());
        assert_eq!(songs.len(), 3);
        assert_eq!(
            songs[0],
            Song {
                video_id: "BSTsnWoslP4".into(),
                title: "Bohemian Rhapsody".into(),
                artist: "Queen".into(),
                album: "A Night At The Opera".into(),
                duration: "5:55".into(),
            }
        );
    }

    #[test]
    fn skips_items_without_video_id() {
        let response = json!({"contents": {"tabbedSearchResultsRenderer": {"tabs": [{"tabRenderer":
        {"content": {"sectionListRenderer": {"contents": [{"musicShelfRenderer": {"contents": [
            {"musicResponsiveListItemRenderer": {"flexColumns": []}}
        ]}}]}}}}]}}});
        assert!(parse_songs(&response).is_empty());
        assert!(parse_songs(&json!({})).is_empty());
    }

    #[test]
    fn duration_detection() {
        assert!(is_duration("5:55"));
        assert!(is_duration("1:02:03"));
        assert!(!is_duration("A Night At The Opera"));
        assert!(!is_duration(""));
    }
}
