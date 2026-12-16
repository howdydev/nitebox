//! Subtitle tracks from every source, and how to order them.

use serde::{Deserialize, Serialize};

use crate::Language;

/// Where a track comes from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SubtitleSource {
    /// Inside the video file; `track_id` is mpv's `sid`.
    Embedded { track_id: i64 },
    /// From an add-on's subtitles resource or a stream's `subtitles` list.
    Addon { addon: String },
    /// From OpenSubtitles; the URL comes from a download call.
    OpenSubtitles {
        file_id: u64,
        hash_match: bool,
        downloads: u64,
    },
}

/// One subtitle the user can pick.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubtitleTrack {
    /// Unique within one list.
    pub id: String,
    pub language: Language,
    /// Release or file name, when known, to show next to the language.
    pub label: Option<String>,
    /// Direct URL mpv can load. `None` for OpenSubtitles until downloaded,
    /// and for embedded tracks.
    pub url: Option<String>,
    pub source: SubtitleSource,
    pub hearing_impaired: bool,
    /// Machine- or AI-translated.
    pub machine_translated: bool,
}

impl SubtitleTrack {
    /// From an add-on subtitle entry.
    pub fn from_addon(addon_name: &str, sub: &mp_addons::Subtitle) -> Self {
        let id = sub.id.clone().unwrap_or_else(|| sub.url.clone());
        Self {
            id: format!("addon:{addon_name}:{id}"),
            language: Language::parse(&sub.lang),
            label: None,
            url: Some(sub.url.clone()),
            source: SubtitleSource::Addon {
                addon: addon_name.to_owned(),
            },
            hearing_impaired: false,
            machine_translated: false,
        }
    }

    fn quality(&self) -> (u8, u64) {
        match &self.source {
            SubtitleSource::OpenSubtitles {
                hash_match: true,
                downloads,
                ..
            } => (4, *downloads),
            SubtitleSource::Embedded { .. } => (3, 0),
            SubtitleSource::OpenSubtitles { downloads, .. } => (1, *downloads),
            SubtitleSource::Addon { .. } => (2, 0),
        }
    }
}

/// Order tracks for display and auto-selection, best first:
/// 1. the user's languages, in their order (region-exact before same
///    language in another region), other languages last;
/// 2. human translations before machine ones, and regular before
///    hearing-impaired unless `prefer_hearing_impaired`;
/// 3. tracks made for this exact file (hash match), then embedded, then
///    add-on, then other OpenSubtitles results by downloads.
///
/// Duplicate URLs are dropped. The sort is stable.
pub fn rank_tracks(
    mut tracks: Vec<SubtitleTrack>,
    preferred: &[Language],
    prefer_hearing_impaired: bool,
) -> Vec<SubtitleTrack> {
    let mut seen = std::collections::HashSet::new();
    tracks.retain(|t| t.url.as_ref().is_none_or(|u| seen.insert(u.clone())));

    let lang_rank = |l: &Language| -> usize {
        if let Some(i) = preferred.iter().position(|p| p == l) {
            return i * 2;
        }
        if let Some(i) = preferred.iter().position(|p| p.same_base(l)) {
            return i * 2 + 1;
        }
        usize::MAX
    };
    tracks.sort_by_key(|t| {
        let (q, downloads) = t.quality();
        (
            lang_rank(&t.language),
            t.machine_translated,
            t.hearing_impaired != prefer_hearing_impaired,
            std::cmp::Reverse(q),
            std::cmp::Reverse(downloads),
        )
    });
    tracks
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(id: &str, lang: &str, source: SubtitleSource) -> SubtitleTrack {
        SubtitleTrack {
            id: id.into(),
            language: Language::parse(lang),
            label: None,
            url: Some(format!("https://x/{id}.srt")),
            source,
            hearing_impaired: false,
            machine_translated: false,
        }
    }

    fn os(downloads: u64, hash_match: bool) -> SubtitleSource {
        SubtitleSource::OpenSubtitles {
            file_id: 1,
            hash_match,
            downloads,
        }
    }

    fn addon() -> SubtitleSource {
        SubtitleSource::Addon { addon: "a".into() }
    }

    #[test]
    fn ranks_by_language_then_quality() {
        let mut hi = track("en-hi", "en", os(9_999, false));
        hi.hearing_impaired = true;
        let mut mt = track("en-mt", "en", os(9_999, false));
        mt.machine_translated = true;
        let tracks = vec![
            track("de", "ger", addon()),
            track("en-os", "eng", os(10, false)),
            track("en-popular", "en", os(500, false)),
            track("en-hash", "en", os(1, true)),
            track("en-addon", "English", addon()),
            hi,
            mt,
            track("ptbr", "pob", addon()),
            track("pt", "por", addon()),
        ];
        let pref = [Language::parse("en"), Language::parse("pt-BR")];
        let ids: Vec<String> = rank_tracks(tracks, &pref, false)
            .into_iter()
            .map(|t| t.id)
            .collect();
        assert_eq!(
            ids,
            [
                "en-hash",
                "en-addon",
                "en-popular",
                "en-os",
                "en-hi",
                "en-mt",
                "ptbr",
                "pt",
                "de"
            ]
        );
    }

    #[test]
    fn dedupes_urls_and_from_addon() {
        let sub: mp_addons::Subtitle = serde_json::from_value(
            serde_json::json!({"id": "1", "url": "https://s/1.srt", "lang": "spa"}),
        )
        .unwrap();
        let a = SubtitleTrack::from_addon("Subs", &sub);
        assert_eq!(a.language.to_string(), "es");
        assert_eq!(a.id, "addon:Subs:1");
        let b = SubtitleTrack::from_addon("Other", &sub);
        assert_eq!(rank_tracks(vec![a, b], &[], false).len(), 1);
    }
}
