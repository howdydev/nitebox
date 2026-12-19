//! Play YouTube trailers in the app's own player without yt-dlp.
//!
//! Asks YouTube's player API (as the clients yt-dlp uses when it has no
//! JavaScript runtime: they need neither a PO token nor the JS player) for
//! the video's streams, and picks one both mpv and ExoPlayer can play:
//! the HLS manifest first, else a muxed file, else a video file plus a
//! separate audio file (mpv only).
//!
//! YouTube changes this API now and then; on failure the app falls back to
//! yt-dlp (if installed) or the browser.

use serde_json::{Value, json};

const PLAYER_URL: &str = "https://www.youtube.com/youtubei/v1/player?prettyPrint=false";

/// A YouTube client identity, as in yt-dlp's `INNERTUBE_CLIENTS`.
struct Client {
    name: &'static str,
    /// `INNERTUBE_CONTEXT_CLIENT_NAME`.
    id: u32,
    version: &'static str,
    user_agent: &'static str,
    extra: fn() -> Value,
}

const CLIENTS: &[Client] = &[
    Client {
        name: "VISIONOS",
        id: 101,
        version: "1.02",
        user_agent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 15_7_3) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15",
        extra: || {
            json!({
                "deviceMake": "Apple",
                "deviceModel": "RealityDevice17,1",
                "osName": "visionOS",
                "osVersion": "26.5.23O471",
            })
        },
    },
    Client {
        name: "ANDROID_VR",
        id: 28,
        version: "1.65.10",
        user_agent: "com.google.android.apps.youtube.vr.oculus/1.65.10 (Linux; U; Android 12L; eureka-user Build/SQ3A.220605.009.A1) gzip",
        extra: || {
            json!({
                "deviceMake": "Oculus",
                "deviceModel": "Quest 3",
                "androidSdkVersion": 32,
                "osName": "Android",
                "osVersion": "12L",
            })
        },
    },
];

/// Streams to play a YouTube video with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct YouTubeStream {
    /// HLS manifest, muxed file or video-only file.
    pub url: String,
    /// Separate audio file when `url` is video only.
    pub audio: Option<String>,
    /// `User-Agent: …` for the player's requests ("Name: value" line).
    pub http_headers: String,
    pub title: Option<String>,
}

/// Find playable streams for YouTube video `id`, up to `max_height`.
/// `audio_split`: whether a separate audio file is acceptable.
pub async fn resolve(
    http: &reqwest::Client,
    id: &str,
    max_height: u64,
    audio_split: bool,
) -> Result<YouTubeStream, String> {
    if id.is_empty()
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err("not a YouTube video id".into());
    }
    // Like yt-dlp: load the watch page first for a visitor id. Without
    // one YouTube often answers "Sign in to confirm you're not a bot".
    let visitor = visitor_data(http, id).await;
    if visitor.is_none() {
        tracing::debug!("youtube {id}: no visitor id from the watch page");
    }
    let mut last = String::from("no YouTube client answered");
    for c in CLIENTS {
        match player(http, c, id, visitor.as_deref()).await {
            Ok(v) => match pick(&v, max_height, audio_split) {
                Some((url, audio)) => {
                    return Ok(YouTubeStream {
                        url,
                        audio,
                        http_headers: format!("User-Agent: {}", c.user_agent),
                        title: v["videoDetails"]["title"].as_str().map(str::to_owned),
                    });
                }
                None => {
                    let status = v["playabilityStatus"]["status"].as_str().unwrap_or("?");
                    let reason = v["playabilityStatus"]["reason"].as_str().unwrap_or("");
                    last = format!("{}: {status} {reason}", c.name);
                }
            },
            Err(e) => last = format!("{}: {e}", c.name),
        }
        tracing::debug!("youtube {id}: {last}");
    }
    Err(last)
}

/// Browser identity for the watch page (yt-dlp's `web` client).
const WEB_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/138.0.0.0 Safari/537.36";

/// `VISITOR_DATA` from the video's watch page. `SOCS=CAI` skips the
/// cookie consent page (EU/UK), as yt-dlp does.
async fn visitor_data(http: &reqwest::Client, id: &str) -> Option<String> {
    let page = http
        .get(format!(
            "https://www.youtube.com/watch?v={id}&bpctr=9999999999&has_verified=1"
        ))
        .header("User-Agent", WEB_UA)
        .header("Accept-Language", "en-US,en;q=0.9")
        .header("Cookie", "SOCS=CAI; PREF=hl=en&tz=UTC")
        .timeout(std::time::Duration::from_secs(15))
        .send()
        .await
        .ok()?
        .text()
        .await
        .ok()?;
    find_visitor(&page)
}

fn find_visitor(page: &str) -> Option<String> {
    for key in ["\"VISITOR_DATA\":\"", "\"visitorData\":\""] {
        if let Some(i) = page.find(key) {
            let rest = &page[i + key.len()..];
            let v: String = rest.chars().take_while(|&c| c != '"').collect();
            if !v.is_empty() && v.len() < 200 {
                // %3D and the like stay encoded, as YouTube sends them.
                return Some(v.replace("\\u003d", "=").replace("\\u0026", "&"));
            }
        }
    }
    None
}

async fn player(
    http: &reqwest::Client,
    c: &Client,
    id: &str,
    visitor: Option<&str>,
) -> Result<Value, String> {
    let mut client = (c.extra)();
    if let Some(v) = visitor {
        client["visitorData"] = v.into();
    }
    client["clientName"] = c.name.into();
    client["clientVersion"] = c.version.into();
    client["userAgent"] = c.user_agent.into();
    client["hl"] = "en".into();
    client["gl"] = "US".into();
    let body = json!({
        "context": { "client": client },
        "videoId": id,
        "playbackContext": { "contentPlaybackContext": { "html5Preference": "HTML5_PREF_WANTS" } },
        "contentCheckOk": true,
        "racyCheckOk": true,
    });
    let mut req = http.post(PLAYER_URL);
    if let Some(v) = visitor {
        req = req.header("X-Goog-Visitor-Id", v);
    }
    let r = req
        .header("User-Agent", c.user_agent)
        .header("Cookie", "SOCS=CAI; PREF=hl=en&tz=UTC")
        .header("X-YouTube-Client-Name", c.id.to_string())
        .header("X-YouTube-Client-Version", c.version)
        .header("Origin", "https://www.youtube.com")
        .json(&body)
        .timeout(std::time::Duration::from_secs(15))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !r.status().is_success() {
        return Err(format!("HTTP {}", r.status()));
    }
    r.json::<Value>().await.map_err(|e| e.to_string())
}

/// The stream to play from a player response.
fn pick(v: &Value, max_height: u64, audio_split: bool) -> Option<(String, Option<String>)> {
    if v["playabilityStatus"]["status"].as_str() != Some("OK") {
        return None;
    }
    let sd = &v["streamingData"];
    let hls = sd["hlsManifestUrl"]
        .as_str()
        .filter(|u| !u.is_empty())
        .map(str::to_owned);
    // mpv plays any HLS variant; for one URL only (ExoPlayer) the HLS
    // master may offer only VP9/AV1 video a TV can't decode (sound, no
    // picture), so an H.264 file comes first there.
    if audio_split && let Some(h) = hls.clone() {
        return Some((h, None));
    }
    let direct = |key: &str| -> Vec<&Value> {
        sd[key]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|f| f["url"].as_str().is_some_and(|u| !u.is_empty()))
            .collect()
    };
    let height = |f: &Value| f["height"].as_u64().unwrap_or(0);
    let mime = |f: &Value| f["mimeType"].as_str().unwrap_or("").to_owned();
    let url = |f: &Value| f["url"].as_str().unwrap_or_default().to_owned();

    let muxed = direct("formats")
        .into_iter()
        .filter(|f| height(f) <= max_height && (audio_split || mime(f).contains("avc1")))
        .max_by_key(|f| height(f));
    let adaptive = direct("adaptiveFormats");
    let video = adaptive
        .iter()
        .filter(|f| {
            let m = mime(f);
            m.starts_with("video/mp4") && m.contains("avc1") && height(f) <= max_height
        })
        .max_by_key(|f| (height(f), f["bitrate"].as_u64().unwrap_or(0)));
    let audio = adaptive
        .iter()
        .filter(|f| mime(f).starts_with("audio/mp4"))
        .max_by_key(|f| f["bitrate"].as_u64().unwrap_or(0));
    match (muxed, video, audio) {
        // Separate files only when they beat the muxed one (often 360p).
        (m, Some(v), Some(a)) if audio_split && m.is_none_or(|m| height(v) > height(m)) => {
            Some((url(v), Some(url(a))))
        }
        (Some(m), _, _) => Some((url(m), None)),
        _ => hls.map(|h| (h, None)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_hls() {
        let v = json!({
            "playabilityStatus": { "status": "OK" },
            "streamingData": {
                "hlsManifestUrl": "https://m/hls.m3u8",
                "formats": [{ "url": "https://m/18", "height": 360, "mimeType": "video/mp4; codecs=\"avc1, mp4a\"" }],
            },
        });
        assert_eq!(
            pick(&v, 1080, true),
            Some(("https://m/hls.m3u8".into(), None))
        );
        // One URL only (ExoPlayer): the H.264 file first.
        assert_eq!(pick(&v, 1080, false), Some(("https://m/18".into(), None)));
    }

    #[test]
    fn split_only_when_allowed_and_better() {
        let v = json!({
            "playabilityStatus": { "status": "OK" },
            "streamingData": {
                "formats": [{ "url": "https://m/18", "height": 360, "mimeType": "video/mp4; codecs=\"avc1.42001E, mp4a.40.2\"" }],
                "adaptiveFormats": [
                    { "url": "https://m/137", "height": 1080, "bitrate": 4, "mimeType": "video/mp4; codecs=\"avc1.640028\"" },
                    { "url": "https://m/2160", "height": 2160, "bitrate": 9, "mimeType": "video/mp4; codecs=\"avc1.640033\"" },
                    { "url": "https://m/140", "bitrate": 1, "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"" },
                ],
            },
        });
        assert_eq!(
            pick(&v, 1080, true),
            Some(("https://m/137".into(), Some("https://m/140".into())))
        );
        assert_eq!(pick(&v, 1080, false), Some(("https://m/18".into(), None)));
    }

    #[test]
    fn visitor_from_page() {
        let page = r#"ytcfg.set({"VISITOR_DATA":"CgtBYmNEZWZHaGlqayi%3D","X":1});"#;
        assert_eq!(
            find_visitor(page).as_deref(),
            Some("CgtBYmNEZWZHaGlqayi%3D")
        );
        assert_eq!(find_visitor("nothing"), None);
    }

    #[test]
    fn unplayable() {
        let v = json!({ "playabilityStatus": { "status": "LOGIN_REQUIRED" } });
        assert_eq!(pick(&v, 1080, true), None);
    }
}
