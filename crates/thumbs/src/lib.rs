//! Seek bar preview thumbnails.
//!
//! A [`Thumbnailer`] owns one background thread with its own headless
//! libmpv (see [`grab`]). The app tells it which stream is playing
//! ([`Thumbnailer::open`]) and where the pointer is on the seek bar
//! ([`Thumbnailer::want`]); it answers with [`ThumbEvent`]s.
//!
//! Work is lazy and bounded: only the slot under the pointer and a few
//! neighbours are generated, the newest pointer position always wins,
//! and generation pauses while the main player is buffering
//! ([`Thumbnailer::set_paused`]) so previews never starve playback. Frames
//! are cached in memory by the app and on disk here (small JPEGs per
//! title), so a title previews instantly the second time.
//!
//! Works for anything libmpv can seek in: local files, direct and debrid
//! HTTP(S) links (range requests) and the torrent engine's local HTTP
//! stream.

pub mod cache;
pub mod grab;
pub mod grid;

// Linked for its build script only (libmpv search path on Windows).
use mp_player as _;

use cache::DiskCache;
use grab::{GrabError, Grabber};
pub use grid::Grid;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::Duration;

/// Width of generated thumbnails, in pixels. The tooltip is 256 logical
/// px wide, so this stays sharp up to 1.5x scale.
pub const THUMB_WIDTH: u32 = 384;
/// Neighbouring slots generated on each side once the hovered one is done.
pub const PREFETCH_RADIUS: u32 = 3;

/// One preview frame.
#[derive(Clone)]
pub struct Thumb {
    /// The `key` given to [`Thumbnailer::open`].
    pub key: Arc<str>,
    pub grid: Grid,
    pub slot: u32,
    pub width: u32,
    pub height: u32,
    /// RGBA, `width * height * 4` bytes.
    pub rgba: Arc<Vec<u8>>,
}

impl std::fmt::Debug for Thumb {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Thumb")
            .field("key", &self.key)
            .field("slot", &self.slot)
            .field("size", &(self.width, self.height))
            .finish()
    }
}

#[derive(Debug, Clone)]
pub enum ThumbEvent {
    /// The stream opened: this is its grid.
    Ready {
        key: Arc<str>,
        grid: Grid,
    },
    Frame(Thumb),
    /// No previews for this stream (no video, can't open or seek it).
    Unavailable {
        key: Arc<str>,
    },
}

enum Cmd {
    Open {
        key: Arc<str>,
        url: String,
        headers: Vec<String>,
    },
    Want(f64),
    Pause(bool),
    Close,
    Quit,
}

/// Handle to the thumbnail thread. Dropping it stops the thread.
pub struct Thumbnailer {
    tx: Sender<Cmd>,
    /// Bumped by every command that makes in-flight work stale.
    generation: Arc<AtomicU64>,
    thread: Option<JoinHandle<()>>,
}

impl Thumbnailer {
    /// Start the thread. Frames are cached under `cache_dir`; `on_event`
    /// is called on the thumbnail thread.
    pub fn spawn(cache_dir: PathBuf, on_event: impl Fn(ThumbEvent) + Send + 'static) -> Self {
        let (tx, rx) = mpsc::channel();
        let generation = Arc::new(AtomicU64::new(0));
        let gen2 = generation.clone();
        let thread = std::thread::Builder::new()
            .name("thumbs".into())
            .spawn(move || Worker::new(cache_dir, rx, gen2, Box::new(on_event)).run())
            .ok();
        Self {
            tx,
            generation,
            thread,
        }
    }

    /// Preview `url` from now on. `key` names the title and source for the
    /// cache (stable across sessions, unlike expiring debrid links).
    pub fn open(&self, key: &str, url: &str, headers: Vec<String>) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        let _ = self.tx.send(Cmd::Open {
            key: key.into(),
            url: url.into(),
            headers,
        });
    }

    /// The pointer is over `t` seconds on the seek bar.
    pub fn want(&self, t: f64) {
        let _ = self.tx.send(Cmd::Want(t));
    }

    /// Hold off while the main player is buffering.
    pub fn set_paused(&self, paused: bool) {
        let _ = self.tx.send(Cmd::Pause(paused));
    }

    /// Playback ended: drop the stream.
    pub fn close(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        let _ = self.tx.send(Cmd::Close);
    }
}

impl Drop for Thumbnailer {
    fn drop(&mut self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        let _ = self.tx.send(Cmd::Quit);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

struct Job {
    key: Arc<str>,
    url: String,
    headers: Vec<String>,
    disk: Option<DiskCache>,
    /// Set once the grabber opened the stream.
    grid: Option<Grid>,
    done: HashSet<u32>,
    failed: bool,
}

struct Worker {
    cache_dir: PathBuf,
    rx: Receiver<Cmd>,
    generation: Arc<AtomicU64>,
    emit: Box<dyn Fn(ThumbEvent) + Send>,
    grabber: Option<Grabber>,
    grabber_failed: bool,
    job: Option<Job>,
    want: Option<f64>,
    paused: bool,
}

impl Worker {
    fn new(
        cache_dir: PathBuf,
        rx: Receiver<Cmd>,
        generation: Arc<AtomicU64>,
        emit: Box<dyn Fn(ThumbEvent) + Send>,
    ) -> Self {
        Self {
            cache_dir,
            rx,
            generation,
            emit,
            grabber: None,
            grabber_failed: false,
            job: None,
            want: None,
            paused: false,
        }
    }

    fn run(mut self) {
        loop {
            // Block only when there is nothing to do.
            let cmd = if self.next_slot().is_some() && !self.paused {
                match self.rx.try_recv() {
                    Ok(c) => Some(c),
                    Err(mpsc::TryRecvError::Empty) => None,
                    Err(mpsc::TryRecvError::Disconnected) => return,
                }
            } else {
                match self.rx.recv_timeout(Duration::from_secs(60)) {
                    Ok(c) => Some(c),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            };
            if let Some(cmd) = cmd {
                if !self.handle(cmd) {
                    return;
                }
                continue; // drain the queue before working
            }
            if !self.paused {
                self.step();
            }
        }
    }

    /// Apply a command; `false` to quit.
    fn handle(&mut self, cmd: Cmd) -> bool {
        match cmd {
            Cmd::Open { key, url, headers } => {
                let disk = DiskCache::open(&self.cache_dir.clone(), &key)
                    .inspect_err(|e| tracing::warn!("thumbs: cache: {e}"))
                    .ok();
                self.job = Some(Job {
                    key,
                    url,
                    headers,
                    disk,
                    grid: None,
                    done: HashSet::new(),
                    failed: false,
                });
                self.want = None;
            }
            Cmd::Want(t) => self.want = Some(t),
            Cmd::Pause(p) => self.paused = p,
            Cmd::Close => {
                self.job = None;
                self.want = None;
                if let Some(g) = self.grabber.as_mut() {
                    g.close();
                }
            }
            Cmd::Quit => return false,
        }
        true
    }

    /// The next slot to make: the wanted one, then its neighbours.
    fn next_slot(&self) -> Option<u32> {
        let job = self.job.as_ref().filter(|j| !j.failed)?;
        let want = self.want?;
        let Some(grid) = job.grid else {
            // Not opened yet: opening is the next piece of work.
            return Some(0);
        };
        let centre = grid.slot(want);
        std::iter::once(centre)
            .chain(grid.around(centre, PREFETCH_RADIUS))
            .find(|s| !job.done.contains(s))
    }

    fn step(&mut self) {
        let started = self.generation.load(Ordering::SeqCst);
        let generation = self.generation.clone();
        let abort = move || generation.load(Ordering::SeqCst) != started;
        let Some(slot) = self.next_slot() else { return };

        if self.grabber.is_none() && !self.grabber_failed {
            match Grabber::new() {
                Ok(g) => self.grabber = Some(g),
                Err(e) => {
                    tracing::warn!("thumbs: no headless libmpv: {e:?}");
                    self.grabber_failed = true;
                }
            }
        }
        let Some(job) = self.job.as_mut() else { return };
        let Some(grabber) = self.grabber.as_mut() else {
            job.failed = true;
            (self.emit)(ThumbEvent::Unavailable {
                key: job.key.clone(),
            });
            return;
        };

        let grid = match job.grid {
            Some(g) => g,
            None => match grabber.open(&job.url, &job.headers, &abort) {
                Ok(info) => match Grid::new(info.duration) {
                    Some(g) => {
                        job.grid = Some(g);
                        (self.emit)(ThumbEvent::Ready {
                            key: job.key.clone(),
                            grid: g,
                        });
                        return; // pick the slot again with the grid
                    }
                    None => {
                        Self::give_up(job, &self.emit, "unknown or short duration");
                        return;
                    }
                },
                Err(GrabError::Aborted) => return,
                Err(e) => {
                    Self::give_up(job, &self.emit, &format!("{e:?}"));
                    grabber.close();
                    return;
                }
            },
        };

        job.done.insert(slot);
        if let Some((w, h, rgba)) = job.disk.as_ref().and_then(|d| d.load(grid.interval, slot)) {
            (self.emit)(ThumbEvent::Frame(Thumb {
                key: job.key.clone(),
                grid,
                slot,
                width: w,
                height: h,
                rgba: Arc::new(rgba),
            }));
            return;
        }
        match grabber.grab(grid.time(slot), THUMB_WIDTH, &abort) {
            Ok(f) => {
                if let Some(d) = &job.disk
                    && let Err(e) = d.store(grid.interval, slot, f.width, f.height, &f.rgba)
                {
                    tracing::debug!("thumbs: store: {e}");
                }
                (self.emit)(ThumbEvent::Frame(Thumb {
                    key: job.key.clone(),
                    grid,
                    slot,
                    width: f.width,
                    height: f.height,
                    rgba: Arc::new(f.rgba),
                }));
            }
            Err(GrabError::Aborted) => {
                job.done.remove(&slot);
            }
            Err(e) => {
                // One bad seek (e.g. past a truncated end) is not fatal.
                tracing::debug!(slot, "thumbs: grab failed: {e:?}");
            }
        }
    }

    fn give_up(job: &mut Job, emit: &dyn Fn(ThumbEvent), why: &str) {
        tracing::info!(key = %job.key, "thumbs: no previews: {why}");
        job.failed = true;
        emit(ThumbEvent::Unavailable {
            key: job.key.clone(),
        });
    }
}
