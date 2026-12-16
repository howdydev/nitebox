//! Installed add-on list: validation, persistence, ordering.
//!
//! The manager ships with an empty list. Users install add-ons themselves by
//! manifest URL; nothing is bundled or installed by default.

use crate::client::{AddonClient, AddonError};
use crate::models::Manifest;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// File name of the persisted add-on list inside the data directory.
pub const ADDONS_FILE: &str = "addons.json";
const FORMAT_VERSION: u32 = 1;

#[derive(Debug, thiserror::Error)]
pub enum ManagerError {
    #[error(transparent)]
    Addon(#[from] AddonError),
    #[error("invalid manifest: {0}")]
    Invalid(#[from] ValidationError),
    #[error("add-on {0} is already installed")]
    Duplicate(String),
    #[error("add-on {0} is not installed")]
    NotFound(String),
    #[error("reorder must list every installed add-on exactly once")]
    BadOrder,
    #[error("i/o error on {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("corrupt add-on list {path}: {source}")]
    Corrupt {
        path: PathBuf,
        source: serde_json::Error,
    },
}

/// A problem found in a manifest.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ValidationError {
    #[error("missing or empty field `{0}`")]
    MissingField(&'static str),
    #[error("id `{0}` must not contain whitespace")]
    BadId(String),
    #[error("manifest declares no resources")]
    NoResources,
    #[error("resource `{0}` has an empty name")]
    EmptyResourceName(usize),
    #[error("resource `{0}` applies to no type (no own types and manifest `types` is empty)")]
    ResourceWithoutTypes(String),
    #[error("resource `{resource}` lists type `{type_}` that is not in manifest `types`")]
    UnknownResourceType { resource: String, type_: String },
    #[error("manifest declares catalogs but no `catalog` resource")]
    CatalogsWithoutResource,
    #[error("catalog #{0} has an empty id or type")]
    CatalogIncomplete(usize),
    #[error("catalog `{type_}/{id}` is declared twice")]
    DuplicateCatalog { type_: String, id: String },
    #[error("catalog `{type_}/{id}` has an extra with an empty name")]
    CatalogExtraUnnamed { type_: String, id: String },
}

/// Check a manifest for the fields and invariants the rest of the app relies on.
///
/// Deliberately tolerant of things that real add-ons commonly get slightly
/// wrong (e.g. catalog types not listed in `types`), strict on things that
/// would make requests ambiguous or impossible.
pub fn validate_manifest(m: &Manifest) -> Result<(), ValidationError> {
    if m.id.trim().is_empty() {
        return Err(ValidationError::MissingField("id"));
    }
    if m.id.chars().any(char::is_whitespace) {
        return Err(ValidationError::BadId(m.id.clone()));
    }
    if m.version.trim().is_empty() {
        return Err(ValidationError::MissingField("version"));
    }
    if m.name.trim().is_empty() {
        return Err(ValidationError::MissingField("name"));
    }
    if m.resources.is_empty() {
        return Err(ValidationError::NoResources);
    }
    for (i, r) in m.resources.iter().enumerate() {
        if r.name().trim().is_empty() {
            return Err(ValidationError::EmptyResourceName(i));
        }
        match r.types() {
            None if m.types.is_empty() => {
                return Err(ValidationError::ResourceWithoutTypes(r.name().to_owned()));
            }
            Some(t) if t.is_empty() => {
                return Err(ValidationError::ResourceWithoutTypes(r.name().to_owned()));
            }
            Some(t) if !m.types.is_empty() => {
                if let Some(bad) = t.iter().find(|t| !m.types.contains(t)) {
                    return Err(ValidationError::UnknownResourceType {
                        resource: r.name().to_owned(),
                        type_: bad.clone(),
                    });
                }
            }
            _ => {}
        }
    }
    if !m.catalogs.is_empty() && !m.resources.iter().any(|r| r.name() == "catalog") {
        return Err(ValidationError::CatalogsWithoutResource);
    }
    let mut seen = HashSet::new();
    for (i, c) in m.catalogs.iter().enumerate() {
        if c.id.trim().is_empty() || c.type_.trim().is_empty() {
            return Err(ValidationError::CatalogIncomplete(i));
        }
        if !seen.insert((c.type_.as_str(), c.id.as_str())) {
            return Err(ValidationError::DuplicateCatalog {
                type_: c.type_.clone(),
                id: c.id.clone(),
            });
        }
        if c.extra.iter().any(|e| e.name.trim().is_empty()) {
            return Err(ValidationError::CatalogExtraUnnamed {
                type_: c.type_.clone(),
                id: c.id.clone(),
            });
        }
    }
    Ok(())
}

/// One installed add-on as persisted on disk.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledAddon {
    /// The manifest URL the user installed from.
    pub transport_url: String,
    pub manifest: Manifest,
    pub enabled: bool,
}

impl InstalledAddon {
    pub fn id(&self) -> &str {
        &self.manifest.id
    }

    pub fn client(&self, http: reqwest::Client) -> Result<AddonClient, AddonError> {
        AddonClient::with_http(http, &self.transport_url)
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct AddonsFile {
    version: u32,
    addons: Vec<InstalledAddon>,
}

/// What to do when installing an add-on whose id is already installed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OnDuplicate {
    /// Replace the manifest and URL, keeping position and enabled flag.
    #[default]
    Update,
    /// Fail with [`ManagerError::Duplicate`].
    Reject,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallOutcome {
    Installed,
    Updated { previous_version: String },
}

/// Owns the ordered list of installed add-ons and its JSON file.
#[derive(Debug)]
pub struct AddonManager {
    data_dir: PathBuf,
    http: reqwest::Client,
    addons: Vec<InstalledAddon>,
}

impl AddonManager {
    /// Load the list from `data_dir/addons.json`; a missing file means an
    /// empty list (no add-ons are installed by default).
    pub fn open(data_dir: impl Into<PathBuf>, http: reqwest::Client) -> Result<Self, ManagerError> {
        let data_dir = data_dir.into();
        let path = data_dir.join(ADDONS_FILE);
        let addons = match std::fs::read(&path) {
            Ok(bytes) => {
                let file: AddonsFile =
                    serde_json::from_slice(&bytes).map_err(|source| ManagerError::Corrupt {
                        path: path.clone(),
                        source,
                    })?;
                file.addons
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(source) => return Err(ManagerError::Io { path, source }),
        };
        Ok(Self {
            data_dir,
            http,
            addons,
        })
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn http(&self) -> &reqwest::Client {
        &self.http
    }

    /// All installed add-ons in user order.
    pub fn addons(&self) -> &[InstalledAddon] {
        &self.addons
    }

    /// Enabled add-ons in user order.
    pub fn enabled(&self) -> impl Iterator<Item = &InstalledAddon> {
        self.addons.iter().filter(|a| a.enabled)
    }

    pub fn get(&self, id: &str) -> Option<&InstalledAddon> {
        self.addons.iter().find(|a| a.id() == id)
    }

    /// Fetch the manifest at `manifest_url`, validate it and install it.
    /// Returns the installed add-on's id with the outcome.
    pub async fn install(
        &mut self,
        manifest_url: &str,
        on_dup: OnDuplicate,
    ) -> Result<(String, InstallOutcome), ManagerError> {
        let client = AddonClient::with_http(self.http.clone(), manifest_url)?;
        let manifest = client.manifest().await?;
        let id = manifest.id.clone();
        let url = client.url_for("manifest.json")?.to_string();
        Ok((id, self.install_manifest(&url, manifest, on_dup)?))
    }

    /// Install an already-fetched manifest (also used by tests).
    pub fn install_manifest(
        &mut self,
        transport_url: &str,
        manifest: Manifest,
        on_dup: OnDuplicate,
    ) -> Result<InstallOutcome, ManagerError> {
        validate_manifest(&manifest)?;
        let outcome = match self
            .addons
            .iter_mut()
            .find(|a| a.manifest.id == manifest.id)
        {
            Some(_) if on_dup == OnDuplicate::Reject => {
                return Err(ManagerError::Duplicate(manifest.id));
            }
            Some(existing) => {
                let previous_version = std::mem::replace(&mut existing.manifest, manifest).version;
                existing.transport_url = transport_url.to_owned();
                InstallOutcome::Updated { previous_version }
            }
            None => {
                self.addons.push(InstalledAddon {
                    transport_url: transport_url.to_owned(),
                    manifest,
                    enabled: true,
                });
                InstallOutcome::Installed
            }
        };
        self.save()?;
        Ok(outcome)
    }

    pub fn uninstall(&mut self, id: &str) -> Result<InstalledAddon, ManagerError> {
        let idx = self.index_of(id)?;
        let removed = self.addons.remove(idx);
        self.save()?;
        Ok(removed)
    }

    pub fn set_enabled(&mut self, id: &str, enabled: bool) -> Result<(), ManagerError> {
        let idx = self.index_of(id)?;
        self.addons[idx].enabled = enabled;
        self.save()
    }

    /// Move one add-on to `new_index` (clamped to the end of the list).
    pub fn move_to(&mut self, id: &str, new_index: usize) -> Result<(), ManagerError> {
        let idx = self.index_of(id)?;
        let item = self.addons.remove(idx);
        let new_index = new_index.min(self.addons.len());
        self.addons.insert(new_index, item);
        self.save()
    }

    /// Replace the whole order. `ids` must be a permutation of the installed ids.
    pub fn reorder<S: AsRef<str>>(&mut self, ids: &[S]) -> Result<(), ManagerError> {
        let unique: HashSet<&str> = ids.iter().map(AsRef::as_ref).collect();
        if ids.len() != self.addons.len()
            || unique.len() != ids.len()
            || !self.addons.iter().all(|a| unique.contains(a.id()))
        {
            return Err(ManagerError::BadOrder);
        }
        let rank = |a: &InstalledAddon| ids.iter().position(|id| id.as_ref() == a.id());
        self.addons.sort_by_key(rank);
        self.save()
    }

    fn index_of(&self, id: &str) -> Result<usize, ManagerError> {
        self.addons
            .iter()
            .position(|a| a.id() == id)
            .ok_or_else(|| ManagerError::NotFound(id.to_owned()))
    }

    /// Write the list atomically (temp file + rename).
    fn save(&self) -> Result<(), ManagerError> {
        let io = |path: &Path| {
            let path = path.to_owned();
            move |source| ManagerError::Io { path, source }
        };
        std::fs::create_dir_all(&self.data_dir).map_err(io(&self.data_dir))?;
        let path = self.data_dir.join(ADDONS_FILE);
        let tmp = self.data_dir.join(format!("{ADDONS_FILE}.tmp"));
        let file = AddonsFile {
            version: FORMAT_VERSION,
            addons: self.addons.clone(),
        };
        let json = serde_json::to_vec_pretty(&file).expect("add-on list serializes");
        std::fs::write(&tmp, json).map_err(io(&tmp))?;
        std::fs::rename(&tmp, &path).map_err(io(&path))?;
        Ok(())
    }
}
