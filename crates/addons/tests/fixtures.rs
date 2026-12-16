use mp_addons::*;

fn load<T: serde::de::DeserializeOwned>(name: &str) -> T {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

#[test]
fn manifest() {
    let m: Manifest = load("manifest.json");
    assert_eq!(m.id, "org.example.demo");
    assert_eq!(m.resources.len(), 3);
    assert_eq!(m.catalogs[0].extra.len(), 3);
    assert!(m.behavior_hints.configurable);
    assert!(m.supports("catalog", "series", None));
    assert!(m.supports("meta", "movie", Some("demo:1")));
    assert!(!m.supports("meta", "movie", Some("tt123")));
    assert!(!m.supports("meta", "series", Some("demo:1")));
    assert!(m.supports("stream", "series", Some("tt123:1:1")));
    assert!(!m.supports("subtitles", "movie", None));
}

#[test]
fn catalog() {
    let c: CatalogResponse = load("catalog.json");
    let names: Vec<_> = c.metas.iter().map(|m| m.name.as_str()).collect();
    assert_eq!(names, ["Example One", "Example Two"]);
    assert_eq!(c.metas[1].release_info.as_deref(), Some("2008"));
}

#[test]
fn meta() {
    let m: MetaResponse = load("meta.json");
    assert_eq!(m.meta.videos.len(), 2);
    assert_eq!(m.meta.videos[1].title.as_deref(), Some("Second"));
    assert_eq!(m.meta.videos[1].episode, Some(2));
}

#[test]
fn streams() {
    let s: StreamResponse = load("streams.json");
    assert!(matches!(&s.streams[0].source, StreamSource::Url { url } if url.ends_with(".mp4")));
    assert!(s.streams[0].behavior_hints.not_web_ready);
    assert_eq!(s.streams[0].behavior_hints.proxy_headers.as_ref().unwrap().request["User-Agent"], "x");
    assert!(matches!(&s.streams[1].source, StreamSource::Torrent { file_idx: Some(1), sources, .. } if sources.len() == 1));
    assert!(matches!(&s.streams[2].source, StreamSource::YouTube { .. }));
    assert!(matches!(&s.streams[3].source, StreamSource::External { .. }));
}

#[test]
fn subtitles() {
    let s: SubtitlesResponse = load("subtitles.json");
    assert_eq!(s.subtitles.len(), 2);
    assert_eq!(s.subtitles[1].id, None);
}
