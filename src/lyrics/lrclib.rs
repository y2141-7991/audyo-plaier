use std::time::Duration;

use reqwest::Client;
use serde::Deserialize;

use super::clean_title;

const SEARCH_URL: &str = "https://lrclib.net/api/search";
/// Accepted difference between the track and an LRCLIB entry's duration.
const DURATION_TOLERANCE_SECS: f64 = 3.0;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    duration: Option<f64>,
    #[serde(default)]
    instrumental: bool,
    plain_lyrics: Option<String>,
    synced_lyrics: Option<String>,
}

/// Searches LRCLIB for a YouTube title and returns the raw LRC (or plain) lyrics text.
/// `duration_secs` of 0 means unknown and skips the duration match.
pub async fn fetch(title: &str, channel: Option<&str>, duration_secs: u64) -> Option<String> {
    let client = Client::builder()
        .user_agent(concat!(
            "audyo-plaier/",
            env!("CARGO_PKG_VERSION"),
            " (https://github.com/y2141-7991/audyo-plaier)"
        ))
        .timeout(Duration::from_secs(10))
        .build()
        .ok()?;

    let (artist, track) = clean_title(title, channel);
    if track.is_empty() {
        return None;
    }

    let mut queries: Vec<Vec<(&str, String)>> = Vec::new();
    if let Some(artist) = &artist {
        queries.push(vec![
            ("track_name", track.clone()),
            ("artist_name", artist.clone()),
        ]);
        queries.push(vec![("q", format!("{artist} {track}"))]);
    }
    queries.push(vec![("q", track.clone())]);

    for query in queries {
        let Ok(resp) = client.get(SEARCH_URL).query(&query).send().await else {
            return None; // network down: don't try the other queries
        };
        let Ok(records) = resp.json::<Vec<Record>>().await else {
            continue;
        };
        if let Some(lyrics) = best_match(records, duration_secs) {
            return Some(lyrics);
        }
    }
    None
}

fn best_match(records: Vec<Record>, duration_secs: u64) -> Option<String> {
    let wanted = duration_secs as f64;
    records
        .into_iter()
        .filter(|r| !r.instrumental)
        .filter_map(|r| {
            let diff = match (duration_secs, r.duration) {
                (0, _) | (_, None) => 0.0,
                (_, Some(d)) => (d - wanted).abs(),
            };
            if diff > DURATION_TOLERANCE_SECS {
                return None;
            }
            let non_empty = |s: Option<String>| s.filter(|s| !s.trim().is_empty());
            match non_empty(r.synced_lyrics) {
                Some(s) => Some((0, diff, s)),
                None => non_empty(r.plain_lyrics).map(|p| (1, diff, p)),
            }
        })
        .min_by(|a, b| (a.0, a.1).partial_cmp(&(b.0, b.1)).unwrap())
        .map(|(_, _, lyrics)| lyrics)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(duration: f64, synced: Option<&str>, plain: Option<&str>) -> Record {
        Record {
            duration: Some(duration),
            instrumental: false,
            plain_lyrics: plain.map(Into::into),
            synced_lyrics: synced.map(Into::into),
        }
    }

    #[test]
    fn prefers_synced_then_closest_duration() {
        let records = vec![
            rec(200.0, None, Some("plain exact")),
            rec(202.0, Some("[00:01.00]far"), None),
            rec(199.0, Some("[00:01.00]near"), None),
            rec(260.0, Some("[00:01.00]wrong song"), None),
        ];
        assert_eq!(best_match(records, 200).as_deref(), Some("[00:01.00]near"));
    }

    #[test]
    fn rejects_out_of_tolerance() {
        assert_eq!(best_match(vec![rec(260.0, Some("x"), None)], 200), None);
        assert_eq!(
            best_match(vec![rec(260.0, Some("x"), None)], 0).as_deref(),
            Some("x")
        );
    }
}
