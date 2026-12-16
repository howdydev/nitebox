//! [`SyncService`]: the API the UI uses.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use tokio::net::{TcpListener, TcpStream};
use tokio::sync::broadcast;

use crate::data::{Section, SyncSource};
use crate::discovery::{DiscoveredDevice, Discovery, local_addrs};
use crate::identity::Identity;
use crate::invite::{INVITE_TTL, Invite, InviteLink, MAX_ATTEMPTS, new_code, normalize_code};
use crate::merge::Side;
use crate::peers::{PeerInfo, PeerStore};
use crate::session::{DeviceHello, Msg, ResponderPolicy, SyncReport, run_initiator, run_responder};
use crate::wire::{self, Ack, Hello, Mode, PROTOCOL_VERSION, codes};
use crate::{Error, SyncEvent};

/// Port tried first, so a paired device can still be reached at its last
/// address when mDNS is blocked. Any free port is used if it's taken.
pub const DEFAULT_PORT: u16 = 47821;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(4);
const SESSION_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone)]
pub struct SyncConfig {
    /// Where `paired-devices.json` lives.
    pub data_dir: PathBuf,
    /// 0 means [`DEFAULT_PORT`], falling back to any free port.
    pub port: u16,
    /// Address to listen on; `0.0.0.0` normally, loopback in tests.
    pub bind_ip: std::net::IpAddr,
    /// Advertise and browse with mDNS.
    pub discovery: bool,
    /// Accept and send debrid/OpenSubtitles sign-ins when the other device
    /// asks to include them. Off unless the user turned it on.
    pub allow_credentials: bool,
}

impl SyncConfig {
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.into(),
            port: 0,
            bind_ip: std::net::Ipv4Addr::UNSPECIFIED.into(),
            discovery: true,
            allow_credentials: false,
        }
    }
}

/// What one sync started here covers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncOptions {
    pub sections: Vec<Section>,
    /// Who wins when both devices changed the same thing.
    pub winner: Side,
}

impl Default for SyncOptions {
    /// Settings, add-ons and the library (My List and watch progress),
    /// this device winning conflicts. Sign-ins are only sent when asked
    /// for with [`SyncOptions::with_credentials`].
    fn default() -> Self {
        Self {
            sections: vec![Section::Settings, Section::Addons, Section::Library],
            winner: Side::Initiator,
        }
    }
}

impl SyncOptions {
    pub fn with_credentials(mut self, yes: bool) -> Self {
        self.sections.retain(|s| *s != Section::Credentials);
        if yes {
            self.sections.push(Section::Credentials);
        }
        self
    }

    /// Prefer the other device's values on conflicts ("copy from TV").
    pub fn prefer_other(mut self) -> Self {
        self.winner = Side::Responder;
        self
    }
}

struct OpenInvite {
    invite: Invite,
    failures: u32,
}

pub(crate) struct Inner {
    identity: Identity,
    source: Arc<dyn SyncSource>,
    peers: Mutex<PeerStore>,
    invite: Mutex<Option<OpenInvite>>,
    allow_credentials: Mutex<bool>,
    port: u16,
    pub(crate) events: broadcast::Sender<SyncEvent>,
    discovery: Option<Discovery>,
    /// One pairing handshake at a time.
    pairing: tokio::sync::Mutex<()>,
    /// One sync at a time on this device, in either role.
    syncing: tokio::sync::Mutex<()>,
    /// Background sync (see [`SyncService::start_auto_sync`]).
    pub(crate) auto: crate::autosync::AutoState,
}

/// Pairing and sync between this device and others on the network.
///
/// Start it once when the app starts (it listens for paired devices'
/// syncs) and keep it. Cloning is cheap.
#[derive(Clone)]
pub struct SyncService {
    pub(crate) inner: Arc<Inner>,
    accept: Arc<tokio::task::AbortHandle>,
}

impl SyncService {
    /// Listen, and start mDNS if enabled. Must be called inside a Tokio
    /// runtime.
    pub async fn start(
        identity: Identity,
        source: Arc<dyn SyncSource>,
        config: SyncConfig,
    ) -> Result<Self, Error> {
        let listener = if config.port == 0 {
            match TcpListener::bind((config.bind_ip, DEFAULT_PORT)).await {
                Ok(l) => l,
                Err(_) => TcpListener::bind((config.bind_ip, 0)).await?,
            }
        } else {
            TcpListener::bind((config.bind_ip, config.port)).await?
        };
        let port = listener.local_addr()?.port();
        let (events, _) = broadcast::channel(64);
        let discovery = if config.discovery {
            match Discovery::start(&identity, port, events.clone()) {
                Ok(d) => Some(d),
                Err(e) => {
                    tracing::warn!(error = %e, "mDNS unavailable; devices must be paired by QR code or address");
                    None
                }
            }
        } else {
            None
        };
        let inner = Arc::new(Inner {
            peers: Mutex::new(PeerStore::open(&config.data_dir)),
            identity,
            source,
            invite: Mutex::new(None),
            allow_credentials: Mutex::new(config.allow_credentials),
            port,
            events,
            discovery,
            pairing: tokio::sync::Mutex::new(()),
            syncing: tokio::sync::Mutex::new(()),
            auto: Default::default(),
        });
        let weak = Arc::downgrade(&inner);
        let task = tokio::spawn(async move {
            loop {
                let Ok((stream, addr)) = listener.accept().await else {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    continue;
                };
                let Some(inner) = weak.upgrade() else { break };
                tokio::spawn(async move {
                    match tokio::time::timeout(SESSION_TIMEOUT, inner.serve(stream, addr)).await {
                        Ok(Ok(())) => {}
                        Ok(Err(e)) => tracing::info!(%addr, error = %e, "incoming sync failed"),
                        Err(_) => tracing::info!(%addr, "incoming sync timed out"),
                    }
                });
            }
        });
        Ok(Self {
            inner,
            accept: Arc::new(task.abort_handle()),
        })
    }

    pub fn identity(&self) -> &Identity {
        &self.inner.identity
    }

    pub fn port(&self) -> u16 {
        self.inner.port
    }

    pub fn subscribe(&self) -> broadcast::Receiver<SyncEvent> {
        self.inner.events.subscribe()
    }

    pub fn set_allow_credentials(&self, yes: bool) {
        *self
            .inner
            .allow_credentials
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = yes;
    }

    pub fn allow_credentials(&self) -> bool {
        *self
            .inner
            .allow_credentials
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    // ---- Waiting to be paired (usually the TV) ----

    /// Open a pairing invite: show its code and QR code. Replaces any open
    /// one. It closes after [`INVITE_TTL`], [`MAX_ATTEMPTS`] wrong codes, or
    /// one successful pairing.
    pub fn open_invite(&self) -> Invite {
        self.open_invite_with_addrs(local_addrs(self.inner.port))
    }

    /// [`Self::open_invite`] with explicit addresses for the QR code.
    pub fn open_invite_with_addrs(&self, mut addrs: Vec<SocketAddr>) -> Invite {
        if addrs.is_empty() {
            addrs.push(SocketAddr::from(([127, 0, 0, 1], self.inner.port)));
        }
        let code = new_code();
        let invite = Invite {
            link: InviteLink {
                code: code.clone(),
                public_key: self.inner.identity.public_key().to_vec(),
                addrs,
                name: self.inner.identity.name.clone(),
            },
            code,
            expires_at: SystemTime::now() + INVITE_TTL,
        };
        *self.inner.invite.lock().unwrap_or_else(|e| e.into_inner()) = Some(OpenInvite {
            invite: invite.clone(),
            failures: 0,
        });
        self.inner.advertise(true);
        invite
    }

    pub fn current_invite(&self) -> Option<Invite> {
        self.inner
            .invite
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .filter(|o| !o.invite.is_expired())
            .map(|o| o.invite.clone())
    }

    pub fn close_invite(&self) {
        self.inner.close_invite(None);
    }

    // ---- Pairing from this device (usually the PC) ----

    /// Devices seen on the network (not this one).
    pub fn discovered(&self) -> Vec<DiscoveredDevice> {
        self.inner
            .discovery
            .as_ref()
            .map(Discovery::devices)
            .unwrap_or_default()
    }

    /// Pair using a scanned QR code (or pasted link), then sync.
    pub async fn pair_with_link(
        &self,
        link: &InviteLink,
        opts: SyncOptions,
    ) -> Result<(PeerInfo, SyncReport), Error> {
        self.inner
            .pair(&link.addrs, &link.code, Some(&link.public_key), opts)
            .await
    }

    /// Pair with a device found on the network, using the code it shows.
    pub async fn pair_with_code(
        &self,
        device: &DiscoveredDevice,
        typed_code: &str,
        opts: SyncOptions,
    ) -> Result<(PeerInfo, SyncReport), Error> {
        self.pair_with_code_at(&device.addrs, typed_code, opts)
            .await
    }

    /// Pair with a device at an address typed by hand.
    pub async fn pair_with_code_at(
        &self,
        addrs: &[SocketAddr],
        typed_code: &str,
        opts: SyncOptions,
    ) -> Result<(PeerInfo, SyncReport), Error> {
        let code = normalize_code(typed_code).ok_or(Error::WrongCode)?;
        self.inner.pair(addrs, &code, None, opts).await
    }

    // ---- Paired devices ----

    pub fn paired_devices(&self) -> Vec<PeerInfo> {
        self.inner
            .peers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .list()
    }

    /// Forget a device. It can no longer sync with this one until paired
    /// again.
    pub fn forget(&self, id: &str) -> Result<bool, Error> {
        self.inner
            .peers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(id)
    }

    /// Sync with a paired device now.
    pub async fn sync_with(&self, peer_id: &str, opts: SyncOptions) -> Result<SyncReport, Error> {
        self.inner.resync(peer_id, opts).await
    }

    /// Sync with every paired device that can be reached. Results by id.
    pub async fn sync_all(&self, opts: SyncOptions) -> Vec<(String, Result<SyncReport, Error>)> {
        let mut out = Vec::new();
        for p in self.paired_devices() {
            let r = self.sync_with(&p.id, opts.clone()).await;
            out.push((p.id, r));
        }
        out
    }

    /// Stop listening and advertising.
    pub fn shutdown(&self) {
        self.accept.abort();
        self.stop_auto_sync();
        if let Some(d) = &self.inner.discovery {
            d.stop();
        }
    }
}

impl Inner {
    pub(crate) fn paired_list(&self) -> Vec<PeerInfo> {
        self.peers.lock().unwrap_or_else(|e| e.into_inner()).list()
    }

    pub(crate) fn discovered_list(&self) -> Vec<DiscoveredDevice> {
        self.discovery
            .as_ref()
            .map(Discovery::devices)
            .unwrap_or_default()
    }

    pub(crate) fn credentials_allowed(&self) -> bool {
        self.allowed_sections().contains(&Section::Credentials)
    }

    fn me(&self) -> DeviceHello {
        DeviceHello {
            name: self.identity.name.clone(),
            platform: self.identity.platform,
            port: self.port,
        }
    }

    fn advertise(&self, pairing: bool) {
        if let Some(d) = &self.discovery
            && let Err(e) = d.advertise(pairing)
        {
            tracing::warn!(error = %e, "mDNS advertise failed");
        }
    }

    fn close_invite(&self, reason: Option<&str>) {
        let was_open = self
            .invite
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
            .is_some();
        if was_open {
            self.advertise(false);
            if let Some(r) = reason {
                let _ = self.events.send(SyncEvent::InviteClosed {
                    reason: r.to_owned(),
                });
            }
        }
    }

    fn allowed_sections(&self) -> Vec<Section> {
        let mut v = vec![Section::Settings, Section::Addons, Section::Library];
        if *self
            .allow_credentials
            .lock()
            .unwrap_or_else(|e| e.into_inner())
        {
            v.push(Section::Credentials);
        }
        v
    }

    fn check_wanted(&self, opts: &SyncOptions) -> Result<(), Error> {
        if opts.sections.contains(&Section::Credentials)
            && !self.allowed_sections().contains(&Section::Credentials)
        {
            return Err(Error::CredentialsNotAllowed);
        }
        Ok(())
    }

    async fn connect(addrs: &[SocketAddr]) -> Result<(TcpStream, SocketAddr), Error> {
        let mut last = Error::Unreachable;
        for a in addrs {
            match tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(a)).await {
                Ok(Ok(s)) => {
                    let _ = s.set_nodelay(true);
                    return Ok((s, *a));
                }
                Ok(Err(e)) => last = Error::Io(e),
                Err(_) => last = Error::Unreachable,
            }
        }
        Err(last)
    }

    /// Connect and say hello, retrying a few times while the other device
    /// is busy finishing another sync.
    async fn open(
        addrs: &[SocketAddr],
        mode: Mode,
    ) -> Result<(TcpStream, SocketAddr, Vec<u8>), Error> {
        let mut tries = 0;
        loop {
            let (mut stream, addr) = Self::connect(addrs).await?;
            match Self::hello(&mut stream, mode).await {
                Ok(h) => return Ok((stream, addr, h)),
                Err(Error::Busy) if tries < 4 => {
                    tries += 1;
                    tokio::time::sleep(Duration::from_millis(250 * tries)).await;
                }
                Err(e) => return Err(e),
            }
        }
    }

    async fn hello(stream: &mut TcpStream, mode: Mode) -> Result<Vec<u8>, Error> {
        let hello = wire::write_plain(
            stream,
            &Hello {
                proto: PROTOCOL_VERSION,
                mode,
            },
        )
        .await?;
        let (ack, _) = wire::read_plain::<_, Ack>(stream).await?;
        match ack.error {
            Some(code) => Err(wire::code_to_error(&code)),
            None => Ok(hello),
        }
    }

    async fn pair(
        self: &Arc<Self>,
        addrs: &[SocketAddr],
        code: &str,
        pinned: Option<&[u8]>,
        opts: SyncOptions,
    ) -> Result<(PeerInfo, SyncReport), Error> {
        self.check_wanted(&opts)?;
        let _sync = self.syncing.lock().await;
        let fut = async {
            let (stream, addr, hello) = Self::open(addrs, Mode::Pair).await?;
            let mut ch = wire::pair_initiator(stream, &self.identity, &hello, code, pinned).await?;
            let remote = ch.remote_static().to_vec();
            let (peer, mut report, bases) = run_initiator(
                &mut ch,
                self.source.as_ref(),
                &self.identity.id(),
                self.me(),
                &opts.sections,
                opts.winner,
                |_| None,
            )
            .await?;
            let peer_addr = SocketAddr::new(addr.ip(), peer.port);
            let info = {
                let mut peers = self.peers.lock().unwrap_or_else(|e| e.into_inner());
                let info = peers.add(&remote, &peer.name, peer.platform, vec![peer_addr])?;
                peers.synced(&info.id, bases, None, None)?;
                peers.get(&info.id).unwrap_or(info)
            };
            report.peer_id = info.id.clone();
            Ok::<_, Error>((info, report))
        };
        let (info, report) = tokio::time::timeout(SESSION_TIMEOUT, fut)
            .await
            .map_err(|_| Error::Timeout)??;
        let _ = self.events.send(SyncEvent::Paired(info.clone()));
        Ok((info, report))
    }

    pub(crate) async fn resync(
        self: &Arc<Self>,
        peer_id: &str,
        opts: SyncOptions,
    ) -> Result<SyncReport, Error> {
        self.check_wanted(&opts)?;
        let peer = self
            .peers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(peer_id)
            .ok_or_else(|| Error::NotPaired(peer_id.to_owned()))?;
        let key = peer
            .public_key_bytes()
            .ok_or_else(|| Error::Store("bad stored key".into()))?;
        let mut addrs: Vec<SocketAddr> = self
            .discovery
            .as_ref()
            .and_then(|d| d.get(peer_id))
            .filter(|d| d.public_key == key)
            .map(|d| d.addrs)
            .unwrap_or_default();
        for a in &peer.last_addrs {
            if !addrs.contains(a) {
                addrs.push(*a);
            }
        }
        let _sync = self.syncing.lock().await;
        let fut = async {
            let (stream, addr, hello) = Self::open(&addrs, Mode::Resync).await?;
            let mut ch = wire::resync_initiator(stream, &self.identity, &hello, &key).await?;
            let bases = |s| {
                self.peers
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .base(peer_id, s)
            };
            let (hello_back, mut report, new_bases) = run_initiator(
                &mut ch,
                self.source.as_ref(),
                &self.identity.id(),
                self.me(),
                &opts.sections,
                opts.winner,
                bases,
            )
            .await?;
            self.peers
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .synced(
                    peer_id,
                    new_bases,
                    Some(&hello_back.name),
                    Some(SocketAddr::new(addr.ip(), hello_back.port)),
                )?;
            report.peer_id = peer_id.to_owned();
            Ok::<_, Error>(report)
        };
        tokio::time::timeout(SESSION_TIMEOUT, fut)
            .await
            .map_err(|_| Error::Timeout)?
    }

    /// Handle one incoming connection.
    async fn serve(self: Arc<Self>, mut stream: TcpStream, addr: SocketAddr) -> Result<(), Error> {
        let _ = stream.set_nodelay(true);
        let (hello, hello_bytes) = wire::read_plain::<_, Hello>(&mut stream).await?;
        if hello.proto != PROTOCOL_VERSION {
            wire::send_error(&mut stream, codes::VERSION).await;
            return Err(Error::Version);
        }
        let policy = ResponderPolicy {
            allowed: self.allowed_sections(),
        };
        match hello.mode {
            Mode::Pair => {
                let code = {
                    let mut guard = self.invite.lock().unwrap_or_else(|e| e.into_inner());
                    if guard.as_ref().is_some_and(|o| o.invite.is_expired()) {
                        *guard = None;
                    }
                    guard.as_ref().map(|o| o.invite.code.clone())
                };
                let Some(code) = code else {
                    wire::send_error(&mut stream, codes::NOT_PAIRING).await;
                    return Err(Error::NotPairing);
                };
                let Ok(_pairing) = self.pairing.try_lock() else {
                    wire::send_error(&mut stream, codes::BUSY).await;
                    return Err(Error::Busy);
                };
                let Ok(_sync) = self.syncing.try_lock() else {
                    wire::send_error(&mut stream, codes::BUSY).await;
                    return Err(Error::Busy);
                };
                wire::write_plain(&mut stream, &Ack { error: None }).await?;
                let mut ch =
                    match wire::pair_responder(stream, &self.identity, &hello_bytes, &code).await {
                        Ok(ch) => ch,
                        Err(e) => {
                            let mut close = false;
                            if let Some(o) = self
                                .invite
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .as_mut()
                            {
                                o.failures += 1;
                                close = o.failures >= MAX_ATTEMPTS;
                            }
                            if close {
                                self.close_invite(Some("too many wrong codes"));
                            }
                            let _ = self.events.send(SyncEvent::PairingFailed {
                                reason: e.to_string(),
                            });
                            return Err(e);
                        }
                    };
                // The code is used up once the handshake succeeds.
                self.close_invite(None);
                let remote = ch.remote_static().to_vec();
                let paired = Mutex::new(None::<PeerInfo>);
                let result = run_responder(
                    &mut ch,
                    self.source.as_ref(),
                    &self.identity.id(),
                    self.me(),
                    &policy,
                    |_| None,
                    |peer| {
                        let info = self.peers.lock().unwrap_or_else(|e| e.into_inner()).add(
                            &remote,
                            &peer.name,
                            peer.platform,
                            vec![SocketAddr::new(addr.ip(), peer.port)],
                        )?;
                        *paired.lock().unwrap_or_else(|e| e.into_inner()) = Some(info);
                        Ok(())
                    },
                )
                .await;
                let info = paired.into_inner().unwrap_or_else(|e| e.into_inner());
                if let Some(info) = &info {
                    let _ = self.events.send(SyncEvent::Paired(info.clone()));
                }
                let (_, mut report, bases) = result?;
                let info =
                    info.ok_or_else(|| Error::Protocol("peer never introduced itself".into()))?;
                self.peers
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .synced(&info.id, bases, None, None)?;
                ch.send(&Msg::Done).await?;
                report.peer_id = info.id;
                let _ = self.events.send(SyncEvent::Synced(report));
                Ok(())
            }
            Mode::Resync => {
                let Ok(_sync) = self.syncing.try_lock() else {
                    wire::send_error(&mut stream, codes::BUSY).await;
                    return Err(Error::Busy);
                };
                wire::write_plain(&mut stream, &Ack { error: None }).await?;
                let mut ch = wire::resync_responder(stream, &self.identity, &hello_bytes, |k| {
                    self.peers
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .is_trusted(k)
                })
                .await?;
                let peer = self
                    .peers
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .by_key(ch.remote_static())
                    .ok_or(Error::UnknownDevice)?;
                let bases = |s| {
                    self.peers
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .base(&peer.id, s)
                };
                let (hello_back, mut report, new_bases) = run_responder(
                    &mut ch,
                    self.source.as_ref(),
                    &self.identity.id(),
                    self.me(),
                    &policy,
                    bases,
                    |_| Ok(()),
                )
                .await?;
                self.peers
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .synced(
                        &peer.id,
                        new_bases,
                        Some(&hello_back.name),
                        Some(SocketAddr::new(addr.ip(), hello_back.port)),
                    )?;
                ch.send(&Msg::Done).await?;
                report.peer_id = peer.id;
                let _ = self.events.send(SyncEvent::Synced(report));
                Ok(())
            }
        }
    }
}
