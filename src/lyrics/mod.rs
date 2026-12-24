pub mod lrclib;
pub mod store;

use std::time::Duration;

#[derive(Debug, Clone, PartialEq)]
pub struct LyricLine {
    pub at: Duration,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Lyrics {
    Synced(Vec<LyricLine>),
    Plain(String),
}

impl Lyrics {
    /// Parses LRC text. Text without any timestamped line is kept as plain lyrics.
    pub fn parse(raw: &str) -> Option<Self> {
        let mut offset_ms: i64 = 0;
        let mut lines = Vec::new();

        for line in raw.lines() {
            let mut rest = line.trim();
            let mut stamps = Vec::new();
            while rest.starts_with('[') {
                let Some(end) = rest.find(']') else { break };
                let tag = &rest[1..end];
                if let Some(t) = parse_timestamp(tag) {
                    stamps.push(t);
                } else if let Some(v) = tag.strip_prefix("offset:") {
                    offset_ms = v.trim().parse().unwrap_or(0);
                }
                rest = &rest[end + 1..];
            }
            for at in stamps {
                lines.push((at, rest.trim().to_string()));
            }
        }

        if lines.is_empty() {
            let plain = raw.trim();
            return (!plain.is_empty()).then(|| Self::Plain(plain.to_string()));
        }

        // A positive offset shows lyrics sooner.
        let mut lines: Vec<LyricLine> = lines
            .into_iter()
            .map(|(at_ms, text)| LyricLine {
                at: Duration::from_millis((at_ms - offset_ms).max(0) as u64),
                text,
            })
            .collect();
        lines.sort_by_key(|l| l.at);
        Some(Self::Synced(lines))
    }
}

/// Index of the line being sung at `pos`, `None` before the first line.
pub fn active_index(lines: &[LyricLine], pos: Duration) -> Option<usize> {
    lines.partition_point(|l| l.at <= pos).checked_sub(1)
}

/// `mm:ss`, `mm:ss.x`, `mm:ss.xx`, `mm:ss.xxx` (or `:` before the fraction), in ms.
fn parse_timestamp(tag: &str) -> Option<i64> {
    let (min, rest) = tag.split_once(':')?;
    let (sec, frac) = match rest.split_once(['.', ':']) {
        Some((s, f)) => (s, f),
        None => (rest, ""),
    };
    let all_digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !all_digits(min) || !all_digits(sec) || !(frac.is_empty() || all_digits(frac)) {
        return None;
    }
    let frac_ms = match frac.len() {
        0 => 0,
        n if n <= 3 => frac.parse::<i64>().ok()? * 10_i64.pow(3 - n as u32),
        _ => frac[..3].parse::<i64>().ok()?,
    };
    Some(min.parse::<i64>().ok()? * 60_000 + sec.parse::<i64>().ok()? * 1000 + frac_ms)
}

const NOISE: &[&str] = &[
    "official",
    "video",
    "audio",
    "lyric",
    "visualizer",
    "visualiser",
    "mv",
    "m/v",
    "hd",
    "hq",
    "4k",
    "remaster",
    "explicit",
    "clean",
    "color coded",
    "eng sub",
    "vietsub",
];

/// Splits a YouTube title (and channel name) into `(artist, track)` for a lyrics search.
pub fn clean_title(title: &str, channel: Option<&str>) -> (Option<String>, String) {
    let mut s = strip_noise_brackets(title);
    // Saved file names have `|` replaced by `_`.
    if let Some(i) = s.find('|').or_else(|| s.find(" _ ")) {
        s.truncate(i);
    }
    let s = strip_track_number(&s);
    let s = cut_featuring(&s);

    let split = [" - ", " – ", " — "]
        .iter()
        .find_map(|sep| s.split_once(sep));
    let (artist, track) = match split {
        Some((a, t)) => (Some(first_artist(a)), t.to_string()),
        None => (
            channel.map(clean_channel).filter(|c| !c.is_empty()),
            s.clone(),
        ),
    };
    let track = track
        .trim()
        .trim_matches(|c| c == '"' || c == '\'')
        .trim()
        .to_string();
    (artist.map(|a| a.trim().to_string()), track)
}

fn strip_noise_brackets(title: &str) -> String {
    let mut out = String::with_capacity(title.len());
    let mut rest = title;
    while let Some(start) = rest.find(['(', '[', '【']) {
        let open = rest[start..].chars().next().unwrap();
        let close = match open {
            '(' => ')',
            '[' => ']',
            _ => '】',
        };
        let Some(len) = rest[start..].find(close) else {
            break;
        };
        let inner = rest[start + open.len_utf8()..start + len].to_lowercase();
        out.push_str(&rest[..start]);
        let is_noise = NOISE.iter().any(|n| inner.contains(n))
            || inner.starts_with("ft")
            || inner.starts_with("feat");
        if !is_noise {
            out.push_str(&rest[start..start + len + close.len_utf8()]);
        }
        rest = &rest[start + len + close.len_utf8()..];
    }
    out.push_str(rest);
    out.split_whitespace()
        .filter(|w| !w.starts_with('#'))
        .collect::<Vec<_>>()
        .join(" ")
}

/// `07. Song` -> `Song`
fn strip_track_number(s: &str) -> String {
    let digits = s.bytes().take_while(u8::is_ascii_digit).count();
    match s[digits..].strip_prefix(". ") {
        Some(rest) if digits > 0 && digits <= 3 => rest.to_string(),
        _ => s.to_string(),
    }
}

fn cut_featuring(s: &str) -> String {
    let lower = s.to_lowercase();
    [" ft. ", " ft ", " feat. ", " feat ", " featuring "]
        .iter()
        .filter_map(|m| lower.find(m))
        .min()
        .map_or_else(|| s.to_string(), |i| s[..i].to_string())
}

/// `A x B`, `A & B`, `A, B` -> `A`
fn first_artist(artists: &str) -> String {
    [" x ", " X ", " & ", ", "]
        .iter()
        .filter_map(|sep| artists.find(sep))
        .min()
        .map_or(artists, |i| &artists[..i])
        .to_string()
}

fn clean_channel(channel: &str) -> String {
    let c = channel.trim();
    let c = c.strip_suffix(" - Topic").unwrap_or(c);
    let c = c.strip_suffix("VEVO").unwrap_or(c);
    let c = c.strip_suffix("Official").unwrap_or(c);
    c.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    #[test]
    fn parses_synced_lines_sorted() {
        let raw = "[ar:Queen]\n[ti:Song]\n[00:12.50]b\n[00:01.33] a \n[01:02]c";
        let Some(Lyrics::Synced(lines)) = Lyrics::parse(raw) else {
            panic!()
        };
        let got: Vec<_> = lines.iter().map(|l| (l.at, l.text.as_str())).collect();
        assert_eq!(got, [(ms(1330), "a"), (ms(12500), "b"), (ms(62000), "c")]);
    }

    #[test]
    fn repeats_line_for_each_timestamp() {
        let Some(Lyrics::Synced(lines)) = Lyrics::parse("[00:10.00][00:30.000]chorus") else {
            panic!()
        };
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[1].at, ms(30000));
    }

    #[test]
    fn fraction_precision() {
        assert_eq!(parse_timestamp("00:01.5"), Some(1500));
        assert_eq!(parse_timestamp("00:01.05"), Some(1050));
        assert_eq!(parse_timestamp("00:01.005"), Some(1005));
        assert_eq!(parse_timestamp("00:01:05"), Some(1050));
        assert_eq!(parse_timestamp("ar:Queen"), None);
    }

    #[test]
    fn applies_offset() {
        let Some(Lyrics::Synced(lines)) = Lyrics::parse("[offset:+500]\n[00:02.00]x\n[00:00.20]y")
        else {
            panic!()
        };
        assert_eq!(lines[0].at, ms(0));
        assert_eq!(lines[1].at, ms(1500));
    }

    #[test]
    fn untimed_text_is_plain() {
        assert_eq!(
            Lyrics::parse("line one\nline two\n"),
            Some(Lyrics::Plain("line one\nline two".into()))
        );
        assert_eq!(Lyrics::parse("  \n"), None);
    }

    #[test]
    fn active_line_lookup() {
        let Some(Lyrics::Synced(lines)) = Lyrics::parse("[00:01.00]a\n[00:05.00]b") else {
            panic!()
        };
        assert_eq!(active_index(&lines, ms(500)), None);
        assert_eq!(active_index(&lines, ms(1000)), Some(0));
        assert_eq!(active_index(&lines, ms(4999)), Some(0));
        assert_eq!(active_index(&lines, ms(99000)), Some(1));
    }

    #[test]
    fn cleans_youtube_titles() {
        assert_eq!(
            clean_title(
                "Queen – Bohemian Rhapsody (Official Video Remastered)",
                None
            ),
            (Some("Queen".into()), "Bohemian Rhapsody".into())
        );
        assert_eq!(
            clean_title("Song Name [4K] | Live at X", Some("Artist - Topic")),
            (Some("Artist".into()), "Song Name".into())
        );
        assert_eq!(
            clean_title("Artist - Track ft. Someone (Lyrics)", None),
            (Some("Artist".into()), "Track".into())
        );
        assert_eq!(
            clean_title("Adele - Hello (Live at the BBC)", None),
            (Some("Adele".into()), "Hello (Live at the BBC)".into())
        );
        assert_eq!(
            clean_title("07. Em - Binz (feat. SOOBIN) _ Gặp Lại Album", None),
            (Some("Em".into()), "Binz".into())
        );
        assert_eq!(
            clean_title("Ice Cube - It Was a Good Day #hiphop #lyrics", None),
            (Some("Ice Cube".into()), "It Was a Good Day".into())
        );
        assert_eq!(
            clean_title("\"Hello\"", Some("AdeleVEVO")),
            (Some("Adele".into()), "Hello".into())
        );
    }
}
