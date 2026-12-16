use mp_addons::{MetaItem, Video};

/// The episode after `(season, episode)` in a series' video list, skipping
/// specials (season 0). Episodes are ordered by season then episode,
/// whatever order the add-on listed them in.
pub fn next_episode(meta: &MetaItem, season: u32, episode: u32) -> Option<&Video> {
    meta.videos
        .iter()
        .filter_map(|v| Some((v.season?, v.episode?, v)))
        .filter(|&(s, e, _)| s > 0 && (s, e) > (season, episode))
        .min_by_key(|&(s, e, _)| (s, e))
        .map(|(_, _, v)| v)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn video(s: u32, e: u32) -> Video {
        serde_json::from_value(serde_json::json!({
            "id": format!("tt1:{s}:{e}"), "season": s, "episode": e
        }))
        .unwrap()
    }

    fn meta(videos: Vec<Video>) -> MetaItem {
        let mut m: MetaItem = serde_json::from_value(
            serde_json::json!({"id": "tt1", "type": "series", "name": "Show"}),
        )
        .unwrap();
        m.videos = videos;
        m
    }

    #[test]
    fn next_in_season_then_next_season() {
        let m = meta(vec![video(2, 1), video(1, 2), video(0, 1), video(1, 1)]);
        assert_eq!(next_episode(&m, 1, 1).unwrap().id, "tt1:1:2");
        assert_eq!(next_episode(&m, 1, 2).unwrap().id, "tt1:2:1");
        assert!(next_episode(&m, 2, 1).is_none());
    }
}
