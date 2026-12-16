//! The librqbit-backed engine.

use std::collections::{HashMap, HashSet};
use std::io;
use std::sync::{Arc, Mutex};

use librqbit::api::TorrentIdOrHash;
use librqbit::dht::PersistentDhtConfig;
use librqbit::{
    AddTorrent, AddTorrentOptions, AddTorrentResponse, ManagedTorrent, Session, SessionOptions,
};
use mp_debrid::{CandidateFile, pick_file};

use crate::server::{ReadSeek, StreamServer, StreamSource};
use crate::{EngineConfig, StreamInfo, StreamStats, TorrentError, TorrentRef, cache};

fn engine_err(e: impl std::fmt::Display) -> TorrentError {
    TorrentError::Engine(format!("{e:#}"))
}

pub(crate) struct Live {
    session: Arc<Session>,
    server: StreamServer,
    streams: Mutex<HashMap<String, Active>>,
}

struct Active {
    info: StreamInfo,
    handle: Arc<ManagedTorrent>,
}

/// One file of a torrent, readable while it downloads.
struct TorrentFile {
    handle: Arc<ManagedTorrent>,
    file_id: usize,
    len: u64,
    name: String,
}

impl StreamSource for TorrentFile {
    fn len(&self) -> u64 {
        self.len
    }

    fn filename(&self) -> &str {
        &self.name
    }

    fn open(&self) -> io::Result<Box<dyn ReadSeek>> {
        // librqbit moves piece priority to wherever this stream reads from.
        let s = self
            .handle
            .clone()
            .stream(self.file_id)
            .map_err(io::Error::other)?;
        Ok(Box::new(s))
    }
}

/// Files of a torrent as candidates for the shared picker. Padding files
/// keep their index but are never chosen.
fn candidates(
    info: &librqbit::TorrentMetaV1Info<librqbit::ByteBufOwned>,
) -> Result<Vec<CandidateFile>, TorrentError> {
    let mut out = Vec::new();
    for (i, d) in info.iter_file_details().map_err(engine_err)?.enumerate() {
        if d.attrs().padding {
            continue;
        }
        let path = d.filename.to_vec().map_err(engine_err)?.join("/");
        out.push(CandidateFile {
            torrent_index: Some(i as u32),
            path,
            size: d.len,
        });
    }
    Ok(out)
}

impl Live {
    pub async fn start(config: &EngineConfig) -> Result<Self, TorrentError> {
        tokio::fs::create_dir_all(&config.cache_dir).await?;
        if let Some(dir) = &config.state_dir {
            tokio::fs::create_dir_all(dir).await?;
        }
        let opts = SessionOptions {
            disable_dht_persistence: config.state_dir.is_none(),
            dht_config: config.state_dir.as_ref().map(|d| PersistentDhtConfig {
                config_filename: Some(d.join("dht.json")),
                ..Default::default()
            }),
            listen_port_range: config.listen_port_range.clone(),
            enable_upnp_port_forwarding: config.enable_upnp,
            ..Default::default()
        };
        let session = Session::new_with_opts(config.cache_dir.clone(), opts)
            .await
            .map_err(engine_err)?;
        let server = StreamServer::start(config.http_bind).await?;
        Ok(Self {
            session,
            server,
            streams: Mutex::default(),
        })
    }

    pub async fn stream(
        &self,
        config: &EngineConfig,
        torrent: &TorrentRef,
    ) -> Result<StreamInfo, TorrentError> {
        let hash = torrent.info_hash.to_string();

        // Fetch the metadata (or reuse it) and choose the file.
        let listed = tokio::time::timeout(
            config.metadata_timeout,
            self.session.add_torrent(
                AddTorrent::from_url(torrent.magnet_uri()),
                Some(AddTorrentOptions {
                    list_only: true,
                    trackers: (!torrent.trackers.is_empty()).then(|| torrent.trackers.clone()),
                    ..Default::default()
                }),
            ),
        )
        .await
        .map_err(|_| TorrentError::MetadataTimeout)?
        .map_err(engine_err)?;

        let (handle, file_idx, files) = match listed {
            AddTorrentResponse::ListOnly(list) => {
                let files = candidates(&list.info)?;
                let pos = pick_file(&files, torrent)?;
                let file_idx = files[pos].torrent_index.unwrap_or_default() as usize;
                if let Some(found) = self.find_active(&hash, file_idx) {
                    return Ok(found);
                }
                let added = self
                    .session
                    .add_torrent(
                        AddTorrent::TorrentFileBytes(list.torrent_bytes),
                        Some(AddTorrentOptions {
                            only_files: Some(vec![file_idx]),
                            sub_folder: Some(hash.clone()),
                            overwrite: true,
                            initial_peers: Some(list.seen_peers),
                            trackers: (!torrent.trackers.is_empty())
                                .then(|| torrent.trackers.clone()),
                            ..Default::default()
                        }),
                    )
                    .await
                    .map_err(engine_err)?;
                let handle = added
                    .into_handle()
                    .ok_or_else(|| engine_err("torrent was not added"))?;
                (handle, file_idx, files)
            }
            AddTorrentResponse::AlreadyManaged(_, handle)
            | AddTorrentResponse::Added(_, handle) => {
                let files = handle
                    .with_metadata(|m| candidates(&m.info))
                    .map_err(engine_err)??;
                let pos = pick_file(&files, torrent)?;
                let file_idx = files[pos].torrent_index.unwrap_or_default() as usize;
                if let Some(found) = self.find_active(&hash, file_idx) {
                    return Ok(found);
                }
                // Add our file to what the torrent already downloads.
                let mut only: HashSet<usize> = handle
                    .only_files()
                    .unwrap_or_default()
                    .into_iter()
                    .collect();
                only.insert(file_idx);
                self.session
                    .update_only_files(&handle, &only)
                    .await
                    .map_err(engine_err)?;
                if handle.is_paused() {
                    self.session.unpause(&handle).await.map_err(engine_err)?;
                }
                (handle, file_idx, files)
            }
        };

        handle.wait_until_initialized().await.map_err(engine_err)?;

        let file = files
            .iter()
            .find(|f| f.torrent_index == Some(file_idx as u32))
            .ok_or(TorrentError::NoPlayableFile)?;
        let name = file
            .path
            .rsplit('/')
            .next()
            .unwrap_or(&file.path)
            .to_owned();
        let source = Arc::new(TorrentFile {
            handle: handle.clone(),
            file_id: file_idx,
            len: file.size,
            name: name.clone(),
        });
        let token = self.server.register(source);
        let url = self.server.url(&token).expect("just registered");
        let info = StreamInfo {
            token: token.clone(),
            url,
            info_hash: torrent.info_hash.clone(),
            file_idx: file_idx as u32,
            filename: name,
            size: file.size,
        };
        self.streams.lock().unwrap().insert(
            token,
            Active {
                info: info.clone(),
                handle,
            },
        );

        // Mark as recently used and keep the cache in bounds, off the
        // async threads.
        let (dir, max, keep) = (
            config.cache_dir.clone(),
            config.max_cache_bytes,
            self.active_hashes(),
        );
        tokio::task::spawn_blocking(move || {
            let _ = cache::touch(&dir, &hash);
            if let Err(e) = cache::enforce_limit(&dir, max, &keep) {
                tracing::warn!(%e, "cache cleanup failed");
            }
        });
        tracing::info!(file = %info.filename, size = info.size, "torrent stream ready");
        Ok(info)
    }

    fn find_active(&self, hash: &str, file_idx: usize) -> Option<StreamInfo> {
        self.streams
            .lock()
            .unwrap()
            .values()
            .find(|a| a.info.info_hash.as_str() == hash && a.info.file_idx as usize == file_idx)
            .map(|a| a.info.clone())
    }

    pub fn active_hashes(&self) -> HashSet<String> {
        self.streams
            .lock()
            .unwrap()
            .values()
            .map(|a| a.info.info_hash.to_string())
            .collect()
    }

    pub fn stats(&self, token: &str) -> Result<StreamStats, TorrentError> {
        let streams = self.streams.lock().unwrap();
        let a = streams.get(token).ok_or(TorrentError::UnknownStream)?;
        let s = a.handle.stats();
        let live = s.live.as_ref();
        Ok(StreamStats {
            file_downloaded: s
                .file_progress
                .get(a.info.file_idx as usize)
                .copied()
                .unwrap_or(0),
            file_size: a.info.size,
            download_mbps: live.map(|l| l.download_speed.mbps).unwrap_or(0.0),
            upload_mbps: live.map(|l| l.upload_speed.mbps).unwrap_or(0.0),
            peers: live.map(|l| l.snapshot.peer_stats.live).unwrap_or(0),
        })
    }

    pub async fn stop(&self, config: &EngineConfig, token: &str) -> Result<(), TorrentError> {
        let removed = self
            .streams
            .lock()
            .unwrap()
            .remove(token)
            .ok_or(TorrentError::UnknownStream)?;
        self.server.unregister(token);
        let hash = removed.info.info_hash.to_string();
        if !self.active_hashes().contains(&hash) {
            // Leave the session but keep the files for next time.
            let id: TorrentIdOrHash = removed.handle.id().into();
            drop(removed);
            self.session.delete(id, false).await.map_err(engine_err)?;
        }
        let (dir, max, keep) = (
            config.cache_dir.clone(),
            config.max_cache_bytes,
            self.active_hashes(),
        );
        tokio::task::spawn_blocking(move || cache::enforce_limit(&dir, max, &keep))
            .await
            .map_err(engine_err)??;
        Ok(())
    }

    pub async fn shutdown(self) {
        self.server.shutdown();
        self.session.stop().await;
    }
}
