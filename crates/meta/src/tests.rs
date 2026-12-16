use serde_json::json;
use wiremock::matchers::{header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::*;

fn endpoints(server: &MockServer) -> Endpoints {
    Endpoints {
        tmdb: format!("{}/tmdb", server.uri()),
        tmdb_images: "https://img.test/t/p".into(),
        omdb: format!("{}/omdb", server.uri()),
        mdblist: format!("{}/mdb", server.uri()),
        fanart: format!("{}/fanart", server.uri()),
    }
}

fn movie_req() -> Request {
    Request::from_stremio("movie", "tt1375666").unwrap()
}

fn tmdb_movie() -> serde_json::Value {
    json!({
        "id": 27205,
        "imdb_id": "tt1375666",
        "title": "Inception",
        "tagline": "Your mind is the scene of the crime.",
        "overview": "Cobb, a skilled thief...",
        "genres": [{"id": 28, "name": "Action"}, {"id": 878, "name": "Science Fiction"}],
        "runtime": 148,
        "release_date": "2010-07-15",
        "status": "Released",
        "vote_average": 8.369,
        "vote_count": 36000,
        "production_companies": [{"name": "Legendary Pictures"}, {"name": "Syncopy"}],
        "credits": {
            "cast": [
                {"id": 6193, "name": "Leonardo DiCaprio", "character": "Cobb", "profile_path": "/leo.jpg"},
                {"id": 24045, "name": "Joseph Gordon-Levitt", "character": "Arthur", "profile_path": null}
            ],
            "crew": [
                {"id": 525, "name": "Christopher Nolan", "job": "Director", "profile_path": "/nolan.jpg"},
                {"id": 525, "name": "Christopher Nolan", "job": "Screenplay", "profile_path": "/nolan.jpg"},
                {"id": 1, "name": "Someone", "job": "Gaffer"}
            ]
        },
        "videos": {"results": [
            {"site": "YouTube", "key": "teaser1", "type": "Teaser", "official": true, "iso_639_1": "en", "name": "Teaser", "published_at": "2009-12-01"},
            {"site": "YouTube", "key": "clip1", "type": "Clip", "official": true, "iso_639_1": "en", "name": "Clip"},
            {"site": "YouTube", "key": "old", "type": "Trailer", "official": true, "iso_639_1": "en", "name": "Trailer 1", "published_at": "2010-01-01"},
            {"site": "YouTube", "key": "final", "type": "Trailer", "official": true, "iso_639_1": "en", "name": "Final Trailer", "published_at": "2010-05-01"}
        ]},
        "images": {
            "logos": [
                {"file_path": "/logo-de.png", "iso_639_1": "de", "vote_average": 9.0},
                {"file_path": "/logo-en.png", "iso_639_1": "en", "vote_average": 5.0}
            ],
            "backdrops": [
                {"file_path": "/text.jpg", "iso_639_1": "en"},
                {"file_path": "/clean.jpg", "iso_639_1": null}
            ]
        },
        "recommendations": {"results": [
            {"id": 157336, "title": "Interstellar", "release_date": "2014-11-05", "poster_path": "/inter.jpg"},
            {"id": 1, "title": "No poster"}
        ]},
        "similar": {"results": [
            {"id": 157336, "title": "Interstellar", "release_date": "2014-11-05", "poster_path": "/inter.jpg"},
            {"id": 603, "title": "The Matrix", "release_date": "1999-03-30", "poster_path": "/matrix.jpg"}
        ]},
        "external_ids": {"imdb_id": "tt1375666"},
        "release_dates": {"results": [
            {"iso_3166_1": "GB", "release_dates": [{"certification": "12A", "type": 3}]},
            {"iso_3166_1": "US", "release_dates": [{"certification": "", "type": 1}, {"certification": "PG-13", "type": 3}]}
        ]}
    })
}

async fn mount_tmdb(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/tmdb/find/tt1375666"))
        .and(query_param("api_key", "tmdbkey"))
        .and(query_param("external_source", "imdb_id"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"movie_results": [{"id": 27205}], "tv_results": []})),
        )
        .expect(1)
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/tmdb/movie/27205"))
        .and(query_param("api_key", "tmdbkey"))
        .and(query_param("language", "en-US"))
        .respond_with(ResponseTemplate::new(200).set_body_json(tmdb_movie()))
        .expect(1)
        .mount(server)
        .await;
}

#[test]
fn request_from_stremio_ids() {
    let r = Request::from_stremio("series", "tt0903747:1:2").unwrap();
    assert_eq!(r.kind, MediaKind::Series);
    assert_eq!(r.imdb_id.as_deref(), Some("tt0903747"));
    let r = Request::from_stremio("movie", "tmdb:603").unwrap();
    assert_eq!(r.tmdb_id, Some(603));
    assert!(Request::from_stremio("movie", "kitsu:1").is_none());
    assert!(Request::from_stremio("channel", "tt1").is_none());
}

#[test]
fn keys_ignore_blank() {
    let mut k = Keys::default();
    k.set(Provider::Omdb, Some("   ".into()));
    assert!(!k.any());
    k.set(Provider::Omdb, Some(" abc ".into()));
    assert_eq!(k.get(Provider::Omdb), Some("abc"));
}

#[tokio::test]
async fn no_keys_no_requests() {
    let server = MockServer::start().await;
    let e = Enricher::with_endpoints(Keys::default(), None, endpoints(&server));
    let out = e.enrich(&movie_req()).await;
    assert!(out.is_empty());
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn tmdb_movie_details() {
    let server = MockServer::start().await;
    mount_tmdb(&server).await;
    let keys = Keys {
        tmdb: Some("tmdbkey".into()),
        ..Keys::default()
    };
    let e = Enricher::with_endpoints(keys, None, endpoints(&server));
    let out = e.enrich(&movie_req()).await;
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    assert_eq!(out.tmdb_id, Some(27205));
    assert_eq!(out.title.as_deref(), Some("Inception"));
    assert_eq!(
        out.tagline.as_deref(),
        Some("Your mind is the scene of the crime.")
    );
    assert_eq!(out.runtime_minutes, Some(148));
    assert_eq!(out.certification.as_deref(), Some("PG-13"));
    assert_eq!(out.genres, ["Action", "Science Fiction"]);
    assert_eq!(out.studios, ["Legendary Pictures", "Syncopy"]);
    assert_eq!(out.cast.len(), 2);
    assert_eq!(out.cast[0].character.as_deref(), Some("Cobb"));
    assert_eq!(
        out.cast[0].photo.as_deref(),
        Some("https://img.test/t/p/w185/leo.jpg")
    );
    assert_eq!(out.cast[1].photo, None);
    let crew: Vec<_> = out
        .crew
        .iter()
        .map(|c| (c.name.as_str(), c.job.as_str()))
        .collect();
    assert_eq!(
        crew,
        [
            ("Christopher Nolan", "Director"),
            ("Christopher Nolan", "Screenplay")
        ]
    );
    assert_eq!(out.directors().count(), 1);
    // Newest official trailer first, teasers after, clips dropped.
    let keys: Vec<_> = out.trailers.iter().map(|t| t.key.as_str()).collect();
    assert_eq!(keys, ["final", "old", "teaser1"]);
    assert_eq!(
        out.logo.as_deref(),
        Some("https://img.test/t/p/w500/logo-en.png")
    );
    assert_eq!(out.backdrops[0], "https://img.test/t/p/w1280/clean.jpg");
    let similar: Vec<_> = out.similar.iter().map(|s| s.tmdb_id).collect();
    assert_eq!(similar, [157336, 603]);
    assert_eq!(out.similar[0].year.as_deref(), Some("2014"));
    let tmdb = out.rating(RatingSource::Tmdb).unwrap();
    assert_eq!(tmdb.display, "8.4");
    assert_eq!(tmdb.score, Some(84));
}

#[tokio::test]
async fn bearer_token_for_v4_keys() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/tmdb/configuration"))
        .and(header("authorization", "Bearer eyJtoken"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .expect(1)
        .mount(&server)
        .await;
    let e = Enricher::with_endpoints(Keys::default(), None, endpoints(&server));
    e.check_key(Provider::Tmdb, "eyJtoken").await.unwrap();
}

#[tokio::test]
async fn ratings_merge_mdblist_then_omdb() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/mdb/imdb/movie/tt1375666"))
        .and(query_param("apikey", "mdbkey"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "title": "Inception",
            "ratings": [
                {"source": "imdb", "value": 8.8, "score": 88, "votes": 2600000},
                {"source": "tomatoes", "value": 87, "score": 87},
                {"source": "popcorn", "value": 91, "score": 91},
                {"source": "letterboxd", "value": 4.2, "score": 84},
                {"source": "metacritic", "value": null, "score": null},
                {"source": "trakt", "value": 86, "score": 86},
                {"source": "rogerebert", "value": 3.0, "score": 75}
            ]
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/omdb/"))
        .and(query_param("i", "tt1375666"))
        .and(query_param("apikey", "omdbkey"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "Response": "True",
            "imdbID": "tt1375666",
            "imdbRating": "8.7",
            "imdbVotes": "2,500,000",
            "Rated": "PG-13",
            "Awards": "Won 4 Oscars. 159 wins & 220 nominations total",
            "Ratings": [
                {"Source": "Internet Movie Database", "Value": "8.7/10"},
                {"Source": "Rotten Tomatoes", "Value": "50%"},
                {"Source": "Metacritic", "Value": "74/100"}
            ]
        })))
        .mount(&server)
        .await;
    let keys = Keys {
        omdb: Some("omdbkey".into()),
        mdblist: Some("mdbkey".into()),
        ..Keys::default()
    };
    let e = Enricher::with_endpoints(keys, None, endpoints(&server));
    let out = e.enrich(&movie_req()).await;
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    let got: Vec<_> = out
        .ratings
        .iter()
        .map(|r| (r.source, r.display.as_str()))
        .collect();
    assert_eq!(
        got,
        [
            (RatingSource::Imdb, "8.8"),
            (RatingSource::RottenTomatoes, "87%"),
            (RatingSource::RottenTomatoesAudience, "91%"),
            // MDBList had none; OMDb fills it.
            (RatingSource::Metacritic, "74"),
            (RatingSource::Letterboxd, "4.2"),
            (RatingSource::Trakt, "86%"),
        ]
    );
    assert_eq!(
        out.rating(RatingSource::Imdb).unwrap().votes,
        Some(2_600_000)
    );
    assert_eq!(
        out.rating(RatingSource::RottenTomatoes).unwrap().is_fresh(),
        Some(true)
    );
    assert_eq!(
        out.awards.as_deref(),
        Some("Won 4 Oscars. 159 wins & 220 nominations total")
    );
    assert_eq!(out.certification.as_deref(), Some("PG-13"));
}

#[tokio::test]
async fn omdb_bad_key_is_reported() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/omdb/"))
        .respond_with(
            ResponseTemplate::new(401)
                .set_body_json(json!({"Response": "False", "Error": "Invalid API key!"})),
        )
        .mount(&server)
        .await;
    let e = Enricher::with_endpoints(Keys::default(), None, endpoints(&server));
    let err = e.check_key(Provider::Omdb, "nope").await.unwrap_err();
    assert!(matches!(err, MetaError::InvalidKey("OMDb")));

    let keys = Keys {
        omdb: Some("nope".into()),
        ..Keys::default()
    };
    e.set_keys(keys);
    let out = e.enrich(&movie_req()).await;
    assert!(out.ratings.is_empty());
    assert_eq!(out.errors.len(), 1);
    assert_eq!(out.errors[0].0, Provider::Omdb);
}

#[tokio::test]
async fn series_logo_from_fanart_via_tvdb() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/tmdb/find/tt0903747"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"movie_results": [], "tv_results": [{"id": 1396}]})),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/tmdb/tv/1396"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": 1396,
            "name": "Breaking Bad",
            "first_air_date": "2008-01-20",
            "episode_run_time": [47],
            "networks": [{"name": "AMC"}],
            "created_by": [{"id": 66633, "name": "Vince Gilligan", "profile_path": "/vg.jpg"}],
            "aggregate_credits": {
                "cast": [{"id": 17419, "name": "Bryan Cranston", "roles": [{"character": "Walter White"}], "profile_path": "/bc.jpg"}],
                "crew": [{"id": 9, "name": "Episode Director", "jobs": [{"job": "Director"}]}]
            },
            "content_ratings": {"results": [{"iso_3166_1": "US", "rating": "TV-MA"}]},
            "images": {"logos": [{"file_path": "/tmdb-logo.png", "iso_639_1": "en"}]},
            "external_ids": {"imdb_id": "tt0903747", "tvdb_id": 81189}
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/fanart/tv/81189"))
        .and(query_param("api_key", "fankey"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "hdtvlogo": [
                {"url": "https://assets.fanart.tv/fr.png", "lang": "fr", "likes": "9"},
                {"url": "https://assets.fanart.tv/en-low.png", "lang": "en", "likes": "1"},
                {"url": "https://assets.fanart.tv/en-top.png", "lang": "en", "likes": "5"}
            ],
            "clearlogo": [{"url": "https://assets.fanart.tv/sd.png", "lang": "en", "likes": "50"}]
        })))
        .mount(&server)
        .await;
    let keys = Keys {
        tmdb: Some("k".into()),
        fanart: Some("fankey".into()),
        ..Keys::default()
    };
    let e = Enricher::with_endpoints(keys, None, endpoints(&server));
    let out = e
        .enrich(&Request::from_stremio("series", "tt0903747").unwrap())
        .await;
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    assert_eq!(
        out.logo.as_deref(),
        Some("https://assets.fanart.tv/en-top.png")
    );
    assert_eq!(out.certification.as_deref(), Some("TV-MA"));
    assert_eq!(out.runtime_minutes, Some(47));
    assert_eq!(out.studios, ["AMC"]);
    assert_eq!(out.cast[0].character.as_deref(), Some("Walter White"));
    let crew: Vec<_> = out
        .crew
        .iter()
        .map(|c| (c.name.as_str(), c.job.as_str()))
        .collect();
    assert_eq!(crew, [("Vince Gilligan", "Creator")]);
}

#[tokio::test]
async fn cache_serves_repeat_and_stale_on_error() {
    let server = MockServer::start().await;
    mount_tmdb(&server).await; // each mock expects exactly one call
    let dir = tempfile::tempdir().unwrap();
    let keys = Keys {
        tmdb: Some("tmdbkey".into()),
        ..Keys::default()
    };
    let e = Enricher::with_endpoints(keys.clone(), Some(dir.path().into()), endpoints(&server));
    let first = e.enrich(&movie_req()).await;
    let second = e.enrich(&movie_req()).await;
    assert_eq!(first, second);
    assert_eq!(second.title.as_deref(), Some("Inception"));

    // No API key text in the cache.
    for f in std::fs::read_dir(dir.path()).unwrap() {
        let text = std::fs::read_to_string(f.unwrap().path()).unwrap();
        assert!(!text.contains("tmdbkey"));
    }

    // Age the entry past its TTL and take the server away: stale data wins
    // over an error.
    let cache = e.cache().unwrap();
    let key = "tmdb:movie:tt1375666:en-US";
    let mut entry = cache.load(key).unwrap();
    entry.fetched_at = 0;
    cache.put(&entry);
    drop(server);
    let e2 = Enricher::with_endpoints(
        keys,
        Some(dir.path().into()),
        Endpoints {
            tmdb: "http://127.0.0.1:9/tmdb".into(),
            ..Endpoints::default()
        },
    );
    let third = e2.enrich(&movie_req()).await;
    assert_eq!(third.title.as_deref(), Some("Inception"));
    assert!(third.errors.is_empty());
}

#[tokio::test]
async fn not_found_is_cached_and_quiet() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/tmdb/find/tt1375666"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"movie_results": [], "tv_results": []})),
        )
        .expect(1)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let keys = Keys {
        tmdb: Some("k".into()),
        ..Keys::default()
    };
    let e = Enricher::with_endpoints(keys, Some(dir.path().into()), endpoints(&server));
    assert!(e.enrich(&movie_req()).await.errors.is_empty());
    assert!(e.enrich(&movie_req()).await.errors.is_empty());
}

#[tokio::test]
async fn imdb_id_for_similar_title() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/tmdb/movie/157336/external_ids"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"imdb_id": "tt0816692"})))
        .mount(&server)
        .await;
    let keys = Keys {
        tmdb: Some("k".into()),
        ..Keys::default()
    };
    let e = Enricher::with_endpoints(keys, None, endpoints(&server));
    assert_eq!(
        e.imdb_id(MediaKind::Movie, 157336)
            .await
            .unwrap()
            .as_deref(),
        Some("tt0816692")
    );
}
