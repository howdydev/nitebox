//! Framing, key exchange and the encrypted channel.
//!
//! Every connection starts with a plaintext [`Hello`] and [`Ack`]. Then:
//!
//! - **Pairing**: SPAKE2 on the pairing code gives both sides a shared key
//!   only if they typed the same code. That key is the PSK of a
//!   `Noise_XXpsk3` handshake, which also swaps the devices' long-term
//!   public keys. The prologue binds the hello and the SPAKE2 messages.
//! - **Resync** between paired devices: `Noise_IK`, the initiator already
//!   knowing the responder's key; the responder checks the initiator's key
//!   is one it paired with.
//!
//! After the handshake, messages are JSON, encrypted with
//! ChaCha20-Poly1305 and split into Noise-sized frames.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use spake2::{Ed25519Group, Identity as SpakeId, Password, Spake2};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::Error;
use crate::identity::Identity;

pub const NOISE_XX: &str = "Noise_XXpsk3_25519_ChaChaPoly_BLAKE2s";
pub const NOISE_IK: &str = "Noise_IK_25519_ChaChaPoly_BLAKE2s";
pub const PROTOCOL_VERSION: u32 = 1;
const PROLOGUE: &[u8] = b"mp-pairing/1";
const SPAKE_ID_INITIATOR: &[u8] = b"mp-pairing initiator";
const SPAKE_ID_RESPONDER: &[u8] = b"mp-pairing responder";

/// Largest Noise message.
const MAX_NOISE: usize = 65535;
const TAG: usize = 16;
const MAX_CHUNK: usize = MAX_NOISE - TAG;
/// Largest application message (add-on manifests are the bulk).
pub const MAX_MESSAGE: usize = 32 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Pair,
    Resync,
}

/// First frame, plaintext, from the initiator.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Hello {
    pub proto: u32,
    pub mode: Mode,
}

/// Plaintext reply to [`Hello`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Ack {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Error codes sent in plaintext before or instead of the encrypted channel.
pub mod codes {
    pub const NOT_PAIRING: &str = "not_pairing";
    pub const BUSY: &str = "busy";
    pub const WRONG_CODE: &str = "wrong_code";
    pub const UNKNOWN_DEVICE: &str = "unknown_device";
    pub const VERSION: &str = "version";
}

pub(crate) fn code_to_error(code: &str) -> Error {
    match code {
        codes::NOT_PAIRING => Error::NotPairing,
        codes::BUSY => Error::Busy,
        codes::WRONG_CODE => Error::WrongCode,
        codes::UNKNOWN_DEVICE => Error::UnknownDevice,
        codes::VERSION => Error::Version,
        other => Error::Refused(other.to_owned()),
    }
}

pub async fn write_frame<S: AsyncWrite + Unpin>(s: &mut S, bytes: &[u8]) -> Result<(), Error> {
    let len = u16::try_from(bytes.len()).map_err(|_| Error::Protocol("frame too large".into()))?;
    s.write_all(&len.to_be_bytes()).await?;
    s.write_all(bytes).await?;
    s.flush().await?;
    Ok(())
}

pub async fn read_frame<S: AsyncRead + Unpin>(s: &mut S) -> Result<Vec<u8>, Error> {
    let mut len = [0u8; 2];
    s.read_exact(&mut len).await?;
    let mut buf = vec![0u8; u16::from_be_bytes(len) as usize];
    s.read_exact(&mut buf).await?;
    Ok(buf)
}

pub async fn write_plain<S: AsyncWrite + Unpin, T: Serialize>(
    s: &mut S,
    v: &T,
) -> Result<Vec<u8>, Error> {
    let bytes = serde_json::to_vec(v).map_err(|e| Error::Protocol(e.to_string()))?;
    write_frame(s, &bytes).await?;
    Ok(bytes)
}

pub async fn read_plain<S: AsyncRead + Unpin, T: DeserializeOwned>(
    s: &mut S,
) -> Result<(T, Vec<u8>), Error> {
    let bytes = read_frame(s).await?;
    let v =
        serde_json::from_slice(&bytes).map_err(|e| Error::Protocol(format!("bad message: {e}")))?;
    Ok((v, bytes))
}

/// Send a plaintext error frame (best effort) before closing.
pub async fn send_error<S: AsyncWrite + Unpin>(s: &mut S, code: &str) {
    let _ = write_plain(
        s,
        &Ack {
            error: Some(code.to_owned()),
        },
    )
    .await;
}

fn noise_err(e: snow::Error) -> Error {
    Error::Protocol(format!("handshake: {e}"))
}

/// A frame where an encrypted one was expected: a plaintext error from the
/// peer, or tampering.
fn plaintext_error(frame: &[u8], fallback: Error) -> Error {
    match serde_json::from_slice::<Ack>(frame) {
        Ok(Ack { error: Some(code) }) => code_to_error(&code),
        _ => fallback,
    }
}

/// An established, encrypted connection.
pub struct Channel<S> {
    stream: S,
    noise: snow::TransportState,
    remote_static: Vec<u8>,
    buf: Vec<u8>,
}

impl<S: AsyncRead + AsyncWrite + Unpin> Channel<S> {
    fn new(stream: S, hs: snow::HandshakeState) -> Result<Self, Error> {
        let remote_static = hs
            .get_remote_static()
            .ok_or_else(|| Error::Protocol("no remote key".into()))?
            .to_vec();
        Ok(Self {
            stream,
            noise: hs.into_transport_mode().map_err(noise_err)?,
            remote_static,
            buf: vec![0u8; MAX_NOISE],
        })
    }

    /// The peer's long-term public key, proven by the handshake.
    pub fn remote_static(&self) -> &[u8] {
        &self.remote_static
    }

    async fn send_chunk(&mut self, plain: &[u8]) -> Result<(), Error> {
        let n = self
            .noise
            .write_message(plain, &mut self.buf)
            .map_err(noise_err)?;
        let frame = self.buf[..n].to_vec();
        write_frame(&mut self.stream, &frame).await
    }

    async fn recv_chunk(&mut self) -> Result<Vec<u8>, Error> {
        let frame = read_frame(&mut self.stream).await?;
        match self.noise.read_message(&frame, &mut self.buf) {
            Ok(n) => Ok(self.buf[..n].to_vec()),
            Err(_) => Err(plaintext_error(
                &frame,
                Error::Protocol("decryption failed".into()),
            )),
        }
    }

    pub async fn send_bytes(&mut self, bytes: &[u8]) -> Result<(), Error> {
        if bytes.len() > MAX_MESSAGE {
            return Err(Error::Protocol("message too large".into()));
        }
        self.send_chunk(&(bytes.len() as u64).to_be_bytes()).await?;
        for chunk in bytes.chunks(MAX_CHUNK) {
            self.send_chunk(chunk).await?;
        }
        Ok(())
    }

    pub async fn recv_bytes(&mut self) -> Result<Vec<u8>, Error> {
        let header = self.recv_chunk().await?;
        let len = <[u8; 8]>::try_from(header.as_slice())
            .map(u64::from_be_bytes)
            .map_err(|_| Error::Protocol("bad length header".into()))? as usize;
        if len > MAX_MESSAGE {
            return Err(Error::Protocol("message too large".into()));
        }
        let mut out = Vec::with_capacity(len);
        while out.len() < len {
            let chunk = self.recv_chunk().await?;
            if chunk.is_empty() || out.len() + chunk.len() > len {
                return Err(Error::Protocol("bad chunk".into()));
            }
            out.extend(chunk);
        }
        Ok(out)
    }

    pub async fn send<T: Serialize>(&mut self, v: &T) -> Result<(), Error> {
        let bytes = serde_json::to_vec(v).map_err(|e| Error::Protocol(e.to_string()))?;
        self.send_bytes(&bytes).await
    }

    pub async fn recv<T: DeserializeOwned>(&mut self) -> Result<T, Error> {
        let bytes = self.recv_bytes().await?;
        serde_json::from_slice(&bytes).map_err(|e| Error::Protocol(format!("bad message: {e}")))
    }

    /// Send a plaintext error frame and give the stream back.
    pub async fn fail(mut self, code: &str) {
        send_error(&mut self.stream, code).await;
    }
}

fn prologue(parts: &[&[u8]]) -> Vec<u8> {
    let mut p = PROLOGUE.to_vec();
    for part in parts {
        p.extend((part.len() as u32).to_be_bytes());
        p.extend(*part);
    }
    p
}

/// Run SPAKE2 on `code`; returns the 32-byte key and both messages.
async fn spake<S: AsyncRead + AsyncWrite + Unpin>(
    s: &mut S,
    code: &str,
    initiator: bool,
) -> Result<([u8; 32], Vec<u8>, Vec<u8>), Error> {
    let pw = Password::new(code.as_bytes());
    let (ia, ib) = (
        SpakeId::new(SPAKE_ID_INITIATOR),
        SpakeId::new(SPAKE_ID_RESPONDER),
    );
    let (state, mine) = if initiator {
        Spake2::<Ed25519Group>::start_a(&pw, &ia, &ib)
    } else {
        Spake2::<Ed25519Group>::start_b(&pw, &ia, &ib)
    };
    let theirs = if initiator {
        write_frame(s, &mine).await?;
        read_frame(s).await?
    } else {
        let theirs = read_frame(s).await?;
        write_frame(s, &mine).await?;
        theirs
    };
    let key = state
        .finish(&theirs)
        .map_err(|e| Error::Protocol(format!("pake: {e:?}")))?;
    let key: [u8; 32] = key
        .as_slice()
        .try_into()
        .map_err(|_| Error::Protocol("pake key size".into()))?;
    let (a, b) = if initiator {
        (mine, theirs)
    } else {
        (theirs, mine)
    };
    Ok((key, a, b))
}

/// Initiator side of pairing. `hello` is the bytes of the hello frame sent.
/// `pinned`: the responder's key from a scanned QR code, checked if given.
pub async fn pair_initiator<S: AsyncRead + AsyncWrite + Unpin>(
    mut s: S,
    me: &Identity,
    hello: &[u8],
    code: &str,
    pinned: Option<&[u8]>,
) -> Result<Channel<S>, Error> {
    let (psk, a, b) = spake(&mut s, code, true).await?;
    let prologue = prologue(&[hello, &a, &b]);
    let mut hs = snow::Builder::new(NOISE_XX.parse().expect("params"))
        .local_private_key(me.private_key())
        .and_then(|b| b.psk(3, &psk))
        .and_then(|b| b.prologue(&prologue))
        .and_then(|b| b.build_initiator())
        .map_err(noise_err)?;
    let mut buf = vec![0u8; MAX_NOISE];
    let n = hs.write_message(&[], &mut buf).map_err(noise_err)?;
    write_frame(&mut s, &buf[..n]).await?;
    let frame = read_frame(&mut s).await?;
    if hs.read_message(&frame, &mut buf).is_err() {
        return Err(plaintext_error(&frame, Error::WrongCode));
    }
    if let Some(pin) = pinned
        && hs.get_remote_static() != Some(pin)
    {
        return Err(Error::KeyMismatch);
    }
    let n = hs.write_message(&[], &mut buf).map_err(noise_err)?;
    write_frame(&mut s, &buf[..n]).await?;
    Channel::new(s, hs)
}

/// Responder side of pairing. Fails with [`Error::WrongCode`] when the
/// initiator used another code (after telling it so).
pub async fn pair_responder<S: AsyncRead + AsyncWrite + Unpin>(
    mut s: S,
    me: &Identity,
    hello: &[u8],
    code: &str,
) -> Result<Channel<S>, Error> {
    let (psk, a, b) = spake(&mut s, code, false).await?;
    let prologue = prologue(&[hello, &a, &b]);
    let mut hs = snow::Builder::new(NOISE_XX.parse().expect("params"))
        .local_private_key(me.private_key())
        .and_then(|b| b.psk(3, &psk))
        .and_then(|b| b.prologue(&prologue))
        .and_then(|b| b.build_responder())
        .map_err(noise_err)?;
    let mut buf = vec![0u8; MAX_NOISE];
    let frame = read_frame(&mut s).await?;
    hs.read_message(&frame, &mut buf).map_err(noise_err)?;
    let n = hs.write_message(&[], &mut buf).map_err(noise_err)?;
    write_frame(&mut s, &buf[..n]).await?;
    let frame = read_frame(&mut s).await?;
    if hs.read_message(&frame, &mut buf).is_err() {
        send_error(&mut s, codes::WRONG_CODE).await;
        return Err(Error::WrongCode);
    }
    Channel::new(s, hs)
}

/// Initiator side of a resync with a paired device whose key is `remote`.
pub async fn resync_initiator<S: AsyncRead + AsyncWrite + Unpin>(
    mut s: S,
    me: &Identity,
    hello: &[u8],
    remote: &[u8],
) -> Result<Channel<S>, Error> {
    let prologue = prologue(&[hello]);
    let mut hs = snow::Builder::new(NOISE_IK.parse().expect("params"))
        .local_private_key(me.private_key())
        .and_then(|b| b.remote_public_key(remote))
        .and_then(|b| b.prologue(&prologue))
        .and_then(|b| b.build_initiator())
        .map_err(noise_err)?;
    let mut buf = vec![0u8; MAX_NOISE];
    let n = hs.write_message(&[], &mut buf).map_err(noise_err)?;
    write_frame(&mut s, &buf[..n]).await?;
    let frame = read_frame(&mut s).await?;
    if hs.read_message(&frame, &mut buf).is_err() {
        return Err(plaintext_error(&frame, Error::KeyMismatch));
    }
    Channel::new(s, hs)
}

/// Responder side of a resync. `is_trusted` gets the initiator's key.
pub async fn resync_responder<S: AsyncRead + AsyncWrite + Unpin>(
    mut s: S,
    me: &Identity,
    hello: &[u8],
    is_trusted: impl Fn(&[u8]) -> bool,
) -> Result<Channel<S>, Error> {
    let prologue = prologue(&[hello]);
    let mut hs = snow::Builder::new(NOISE_IK.parse().expect("params"))
        .local_private_key(me.private_key())
        .and_then(|b| b.prologue(&prologue))
        .and_then(|b| b.build_responder())
        .map_err(noise_err)?;
    let mut buf = vec![0u8; MAX_NOISE];
    let frame = read_frame(&mut s).await?;
    hs.read_message(&frame, &mut buf).map_err(noise_err)?;
    let trusted = hs.get_remote_static().is_some_and(&is_trusted);
    if !trusted {
        send_error(&mut s, codes::UNKNOWN_DEVICE).await;
        return Err(Error::UnknownDevice);
    }
    let n = hs.write_message(&[], &mut buf).map_err(noise_err)?;
    write_frame(&mut s, &buf[..n]).await?;
    Channel::new(s, hs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::duplex;

    async fn pair(
        code_a: &str,
        code_b: &str,
        pin: Option<Vec<u8>>,
    ) -> (Result<(), Error>, Result<(), Error>) {
        let (a, b) = duplex(1 << 20);
        let ia = Identity::generate("A");
        let ib = Identity::generate("B");
        let pin = pin.unwrap_or_else(|| ib.public_key().to_vec());
        let ib2 = ib.clone();
        let ia_pub = ia.public_key().to_vec();
        let (ca, cb) = (code_a.to_owned(), code_b.to_owned());
        let ta = tokio::spawn(async move {
            // As in the real protocol, the responder speaks first.
            let mut ch = pair_initiator(a, &ia, b"hello", &ca, Some(&pin)).await?;
            let got: String = ch.recv().await?;
            assert_eq!(got.len(), 160_000);
            ch.send(&"pong").await?;
            Ok::<_, Error>(())
        });
        let tb = tokio::spawn(async move {
            let mut ch = pair_responder(b, &ib2, b"hello", &cb).await?;
            assert_eq!(ch.remote_static(), ia_pub.as_slice());
            ch.send(&"ping".repeat(40_000)).await?; // > one Noise frame
            let back: String = ch.recv().await?;
            assert_eq!(back, "pong");
            Ok::<_, Error>(())
        });
        (ta.await.unwrap(), tb.await.unwrap())
    }

    #[tokio::test]
    async fn pairing_with_same_code_works() {
        let (a, b) = pair("ABCD2345", "ABCD2345", None).await;
        a.unwrap();
        b.unwrap();
    }

    #[tokio::test]
    async fn pairing_with_wrong_code_fails_on_both_sides() {
        let (a, b) = pair("ABCD2345", "ABCD2346", None).await;
        assert!(matches!(a, Err(Error::WrongCode)), "{a:?}");
        assert!(matches!(b, Err(Error::WrongCode)), "{b:?}");
    }

    #[tokio::test]
    async fn pinned_key_mismatch_is_caught() {
        let (a, _b) = pair("ABCD2345", "ABCD2345", Some(vec![9; 32])).await;
        assert!(matches!(a, Err(Error::KeyMismatch)), "{a:?}");
    }

    #[tokio::test]
    async fn resync_checks_trust() {
        for trusted in [true, false] {
            let (a, b) = duplex(1 << 16);
            let ia = Identity::generate("A");
            let ib = Identity::generate("B");
            let ib_pub = ib.public_key().to_vec();
            let ia_pub = ia.public_key().to_vec();
            let ta = tokio::spawn(async move {
                let mut ch = resync_initiator(a, &ia, b"h", &ib_pub).await?;
                ch.send(&1u32).await?;
                Ok::<_, Error>(())
            });
            let tb = tokio::spawn(async move {
                let mut ch =
                    resync_responder(b, &ib, b"h", |k| trusted && k == ia_pub.as_slice()).await?;
                let v: u32 = ch.recv().await?;
                Ok::<_, Error>(v)
            });
            let (ra, rb) = (ta.await.unwrap(), tb.await.unwrap());
            if trusted {
                ra.unwrap();
                assert_eq!(rb.unwrap(), 1);
            } else {
                assert!(matches!(ra, Err(Error::UnknownDevice)), "{ra:?}");
                assert!(matches!(rb, Err(Error::UnknownDevice)));
            }
        }
    }
}
