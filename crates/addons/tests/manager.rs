mod support;

use mp_addons::manager::ADDONS_FILE;
use mp_addons::*;
use serde_json::json;
use support::{MockServer, Route, fixture};

fn manifest(v: serde_json::Value) -> Manifest {
    serde_json::from_value(v).unwrap()
}

fn base_manifest() -> serde_json::Value {
    serde_json::from_str(&fixture("manifest.json")).unwrap()
}

fn simple(id: &str, version: &str) -> Manifest {
    manifest(
        json!({ "id": id, "version": version, "name": id, "types": ["movie"], "resources": ["stream"] }),
    )
}

#[test]
fn validation_accepts_fixture() {
    validate_manifest(&manifest(base_manifest())).unwrap();
}

#[test]
fn validation_rejects_bad_manifests() {
    let case = |patch: &dyn Fn(&mut serde_json::Value)| {
        let mut v = base_manifest();
        patch(&mut v);
        validate_manifest(&manifest(v)).unwrap_err()
    };
    assert_eq!(
        case(&|v| v["id"] = json!("")),
        ValidationError::MissingField("id")
    );
    assert_eq!(
        case(&|v| v["id"] = json!("has space")),
        ValidationError::BadId("has space".into())
    );
    assert_eq!(
        case(&|v| v["version"] = json!(" ")),
        ValidationError::MissingField("version")
    );
    assert_eq!(
        case(&|v| v["name"] = json!("")),
        ValidationError::MissingField("name")
    );
    assert_eq!(
        case(&|v| v["resources"] = json!([])),
        ValidationError::NoResources
    );
    assert_eq!(
        case(&|v| {
            v["types"] = json!([]);
        }),
        ValidationError::ResourceWithoutTypes("catalog".into())
    );
    assert_eq!(
        case(&|v| v["resources"][1]["types"] = json!(["channel"])),
        ValidationError::UnknownResourceType {
            resource: "meta".into(),
            type_: "channel".into()
        }
    );
    assert_eq!(
        case(&|v| v["resources"][1]["types"] = json!([])),
        ValidationError::ResourceWithoutTypes("meta".into())
    );
    assert_eq!(
        case(&|v| v["resources"][0] = json!("subtitles")),
        ValidationError::CatalogsWithoutResource
    );
    assert_eq!(
        case(&|v| v["catalogs"][0]["id"] = json!("")),
        ValidationError::CatalogIncomplete(0)
    );
    assert_eq!(
        case(&|v| {
            let c = v["catalogs"][0].clone();
            v["catalogs"].as_array_mut().unwrap().push(c);
        }),
        ValidationError::DuplicateCatalog {
            type_: "movie".into(),
            id: "demo-top".into()
        }
    );
    assert_eq!(
        case(&|v| v["catalogs"][0]["extra"][0]["name"] = json!("")),
        ValidationError::CatalogExtraUnnamed {
            type_: "movie".into(),
            id: "demo-top".into()
        }
    );
}

#[test]
fn starts_empty_and_persists_everything() {
    let dir = tempfile::tempdir().unwrap();
    let http = reqwest::Client::new();
    let mut m = AddonManager::open(dir.path(), http.clone()).unwrap();
    assert!(m.addons().is_empty(), "no default add-ons");
    assert!(
        !dir.path().join(ADDONS_FILE).exists(),
        "nothing written until a change"
    );

    for id in ["a", "b", "c"] {
        let out = m.install_manifest(
            &format!("https://{id}.example/manifest.json"),
            simple(id, "1.0.0"),
            OnDuplicate::Update,
        );
        assert_eq!(out.unwrap(), InstallOutcome::Installed);
    }
    m.set_enabled("b", false).unwrap();
    m.reorder(&["c", "a", "b"]).unwrap();

    let m2 = AddonManager::open(dir.path(), http.clone()).unwrap();
    let ids: Vec<_> = m2.addons().iter().map(|a| (a.id(), a.enabled)).collect();
    assert_eq!(ids, [("c", true), ("a", true), ("b", false)]);
    assert_eq!(
        m2.enabled().map(InstalledAddon::id).collect::<Vec<_>>(),
        ["c", "a"]
    );
    assert_eq!(
        m2.get("a").unwrap().transport_url,
        "https://a.example/manifest.json"
    );

    // File format: versioned, ordered, with enabled flags.
    let raw: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.path().join(ADDONS_FILE)).unwrap()).unwrap();
    assert_eq!(raw["version"], 1);
    assert_eq!(raw["addons"][2]["enabled"], false);
    assert_eq!(
        raw["addons"][0]["transportUrl"],
        "https://c.example/manifest.json"
    );
}

#[test]
fn duplicates_update_in_place_or_reject() {
    let dir = tempfile::tempdir().unwrap();
    let mut m = AddonManager::open(dir.path(), reqwest::Client::new()).unwrap();
    m.install_manifest(
        "https://a.example/manifest.json",
        simple("a", "1.0.0"),
        OnDuplicate::Update,
    )
    .unwrap();
    m.install_manifest(
        "https://b.example/manifest.json",
        simple("b", "1.0.0"),
        OnDuplicate::Update,
    )
    .unwrap();
    m.set_enabled("a", false).unwrap();

    let err = m.install_manifest(
        "https://a2.example/manifest.json",
        simple("a", "2.0.0"),
        OnDuplicate::Reject,
    );
    assert!(matches!(err, Err(ManagerError::Duplicate(id)) if id == "a"));
    assert_eq!(m.get("a").unwrap().manifest.version, "1.0.0");

    let out = m
        .install_manifest(
            "https://a2.example/manifest.json",
            simple("a", "2.0.0"),
            OnDuplicate::Update,
        )
        .unwrap();
    assert_eq!(
        out,
        InstallOutcome::Updated {
            previous_version: "1.0.0".into()
        }
    );
    let a = &m.addons()[0];
    assert_eq!(
        (a.id(), a.manifest.version.as_str(), a.enabled),
        ("a", "2.0.0", false),
        "keeps position and flag"
    );
    assert_eq!(a.transport_url, "https://a2.example/manifest.json");
    assert_eq!(m.addons().len(), 2);
}

#[test]
fn uninstall_move_and_errors() {
    let dir = tempfile::tempdir().unwrap();
    let mut m = AddonManager::open(dir.path(), reqwest::Client::new()).unwrap();
    for id in ["a", "b", "c"] {
        m.install_manifest(
            &format!("https://{id}.example/manifest.json"),
            simple(id, "1"),
            OnDuplicate::Update,
        )
        .unwrap();
    }
    m.move_to("c", 0).unwrap();
    m.move_to("a", 99).unwrap();
    assert_eq!(
        m.addons()
            .iter()
            .map(InstalledAddon::id)
            .collect::<Vec<_>>(),
        ["c", "b", "a"]
    );

    assert!(matches!(
        m.reorder(&["a", "b"]),
        Err(ManagerError::BadOrder)
    ));
    assert!(matches!(
        m.reorder(&["a", "a", "b"]),
        Err(ManagerError::BadOrder)
    ));
    assert!(matches!(
        m.reorder(&["a", "b", "x"]),
        Err(ManagerError::BadOrder)
    ));
    assert_eq!(
        m.addons()
            .iter()
            .map(InstalledAddon::id)
            .collect::<Vec<_>>(),
        ["c", "b", "a"],
        "unchanged on error"
    );

    assert_eq!(m.uninstall("b").unwrap().id(), "b");
    assert!(matches!(m.uninstall("b"), Err(ManagerError::NotFound(_))));
    assert!(matches!(
        m.set_enabled("zzz", true),
        Err(ManagerError::NotFound(_))
    ));
    let m2 = AddonManager::open(dir.path(), reqwest::Client::new()).unwrap();
    assert_eq!(
        m2.addons()
            .iter()
            .map(InstalledAddon::id)
            .collect::<Vec<_>>(),
        ["c", "a"]
    );
}

#[test]
fn invalid_manifest_is_not_installed() {
    let dir = tempfile::tempdir().unwrap();
    let mut m = AddonManager::open(dir.path(), reqwest::Client::new()).unwrap();
    let mut bad = simple("a", "1");
    bad.name.clear();
    assert!(matches!(
        m.install_manifest("https://a.example/manifest.json", bad, OnDuplicate::Update),
        Err(ManagerError::Invalid(ValidationError::MissingField("name")))
    ));
    assert!(m.addons().is_empty());
}

#[test]
fn corrupt_file_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(ADDONS_FILE), "{ nope").unwrap();
    assert!(matches!(
        AddonManager::open(dir.path(), reqwest::Client::new()),
        Err(ManagerError::Corrupt { .. })
    ));
}

#[tokio::test]
async fn install_over_http() {
    let server = MockServer::start().await;
    server.route("/demo/manifest.json", Route::json(fixture("manifest.json")));
    server.route(
        "/bad/manifest.json",
        Route::json(r#"{"id":"x","version":"1","name":"x","resources":[]}"#),
    );
    server.route("/notjson/manifest.json", Route::json("<html>"));

    let dir = tempfile::tempdir().unwrap();
    let mut m = AddonManager::open(dir.path(), reqwest::Client::new()).unwrap();
    // Base URL without "manifest.json" is accepted and normalised.
    let out = m
        .install(&server.url("/demo"), OnDuplicate::Update)
        .await
        .unwrap();
    assert_eq!(
        out,
        ("org.example.demo".to_owned(), InstallOutcome::Installed)
    );
    assert_eq!(
        m.addons()[0].transport_url,
        server.url("/demo/manifest.json")
    );
    assert_eq!(m.addons()[0].id(), "org.example.demo");

    assert!(matches!(
        m.install(&server.url("/bad/manifest.json"), OnDuplicate::Update)
            .await,
        Err(ManagerError::Invalid(ValidationError::NoResources))
    ));
    assert!(matches!(
        m.install(&server.url("/notjson/manifest.json"), OnDuplicate::Update)
            .await,
        Err(ManagerError::Addon(_))
    ));
    assert!(matches!(
        m.install(&server.url("/missing/manifest.json"), OnDuplicate::Update)
            .await,
        Err(ManagerError::Addon(_))
    ));
    assert_eq!(m.addons().len(), 1);
}
