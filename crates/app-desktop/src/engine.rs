//! The playback engine behind the player screen: libmpv everywhere, or on
//! Android, by default, Media3 ExoPlayer (`android::exo`), which sends the
//! TV's hardware decoder output straight to the screen.
//!
//! Same calls as `mp_player::Player`, so the app drives either one. mpv
//! property names are mapped for ExoPlayer where it has an equivalent;
//! the rest (picture adjustments) only apply to mpv. ExoPlayer's
//! subtitles are drawn by the app (subcues.rs) with the same sub-* look,
//! delay and night mode (a compressor on its audio session).

#[cfg(target_os = "android")]
use std::cell::Cell;

use mp_core::player::{LoadOptions, Player, Result, TrackInfo};

use crate::subcues::Look;
#[cfg(target_os = "android")]
use crate::subcues::Timeline;
#[cfg(target_os = "android")]
use std::sync::{Arc, Mutex};

/// App-drawn subtitle state (ExoPlayer).
#[cfg(target_os = "android")]
#[derive(Default)]
struct Subs {
    /// mpv sub-* values set by the app: the look.
    props: std::collections::HashMap<String, String>,
    /// Seconds, positive = later.
    delay: f64,
    /// Cue changes ExoPlayer has shown so far (embedded subtitles).
    live: Timeline,
    /// External subtitle files in the order added, once downloaded.
    external: Arc<Mutex<Vec<Option<Timeline>>>>,
}

pub struct Engine {
    pub mpv: Player,
    /// ExoPlayer plays the current video.
    #[cfg(target_os = "android")]
    exo: Cell<bool>,
    #[cfg(target_os = "android")]
    volume: Cell<f64>,
    #[cfg(target_os = "android")]
    muted: Cell<bool>,
    /// mpv `sid=auto` (subtitles on by default) or `no`.
    #[cfg(target_os = "android")]
    subs_auto: Cell<bool>,
    #[cfg(target_os = "android")]
    subs: std::cell::RefCell<Subs>,
}

impl Engine {
    pub fn new(mpv: Player) -> Self {
        Self {
            mpv,
            #[cfg(target_os = "android")]
            exo: Cell::new(false),
            #[cfg(target_os = "android")]
            volume: Cell::new(100.0),
            #[cfg(target_os = "android")]
            muted: Cell::new(false),
            #[cfg(target_os = "android")]
            subs_auto: Cell::new(true),
            #[cfg(target_os = "android")]
            subs: Default::default(),
        }
    }

    /// Android: pick the engine for the next video (settings).
    #[cfg(target_os = "android")]
    pub fn choose(&self, exo: bool) {
        if exo == self.exo.get() && (exo || crate::android::video_layer_active()) {
            return;
        }
        if exo {
            let _ = self.mpv.stop();
            crate::android::video_layer_use_mpv(false);
        } else {
            crate::android::exo::release();
            crate::android::video_layer_use_mpv(true);
        }
        self.exo.set(exo);
    }

    pub fn is_exo(&self) -> bool {
        #[cfg(target_os = "android")]
        return self.exo.get();
        #[cfg(not(target_os = "android"))]
        false
    }

    /// The engine's own error for a stream that didn't start (ExoPlayer).
    pub fn exo_error(&self) -> Option<String> {
        #[cfg(target_os = "android")]
        if self.exo.get() {
            let e = crate::android::exo::error();
            return Some(e).filter(|e| !e.is_empty());
        }
        None
    }

    /// ExoPlayer's subtitle text on screen now (mpv draws its own).
    pub fn subtitle_text(&self) -> String {
        #[cfg(target_os = "android")]
        if self.exo.get() {
            return self.exo_subtitle_text();
        }
        String::new()
    }

    #[cfg(target_os = "android")]
    fn exo_subtitle_text(&self) -> String {
        use crate::android::exo;
        let mut s = self.subs.borrow_mut();
        for line in exo::cue_log().lines() {
            if let Some((t, text)) = line.split_once('\t')
                && let Ok(us) = t.parse::<f64>()
            {
                s.live.push(us / 1e6, text.replace('\u{1}', "\n"));
            }
        }
        let Some(pos) = self.property_f64("time-pos") else {
            return String::new();
        };
        let at = pos - s.delay;
        // The selected subtitle track, if it is one of our files.
        let tracks = exo::tracks();
        let selected = tracks.lines().find_map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            (f.len() >= 10 && f[0] == "sub" && f[6] == "1")
                .then(|| f[7].parse::<usize>().unwrap_or(0))
        });
        match selected {
            // Subtitles off.
            None => String::new(),
            // Our file, parsed: timed here, so both delay directions work.
            Some(n) if n > 0 => {
                let ext = s.external.lock().unwrap();
                match ext.get(n - 1) {
                    Some(Some(tl)) => tl.at(at).to_owned(),
                    _ => exo::cues(),
                }
            }
            // Embedded: a later delay replays what ExoPlayer showed; it
            // can't show cues before their time.
            _ if s.delay > 0.0 && !s.live.is_empty() => s.live.at(at).to_owned(),
            _ => exo::cues(),
        }
    }

    /// How app-drawn subtitles look (Settings > Subtitles, Adjust panel).
    pub fn subtitle_look(&self) -> Look {
        #[cfg(target_os = "android")]
        {
            let s = self.subs.borrow();
            return Look::from_props(|k| s.props.get(k).cloned());
        }
        #[cfg(not(target_os = "android"))]
        Look::from_props(|_| None)
    }

    pub fn load_with(&self, url: &str, opts: &LoadOptions) -> Result<()> {
        #[cfg(target_os = "android")]
        if self.exo.get() {
            // mpv's start: seconds, or a percentage (unknown length here).
            let start = opts
                .start
                .as_deref()
                .filter(|s| !s.ends_with('%'))
                .and_then(|s| s.parse::<f64>().ok())
                .unwrap_or(0.0);
            {
                let mut s = self.subs.borrow_mut();
                s.live.clear();
                s.external.lock().unwrap().clear();
            }
            crate::android::exo::load(url, &opts.http_headers, start, self.subs_auto.get());
            return Ok(());
        }
        self.mpv.load_with(url, opts)
    }

    /// External audio for the next file (mpv only; ExoPlayer gets one URL).
    pub fn set_audio_file(&self, url: Option<&str>) -> Result<()> {
        self.mpv.set_audio_file(url)
    }

    pub fn set_string(&self, name: &str, value: &str) -> Result<()> {
        #[cfg(target_os = "android")]
        {
            // Languages and default subtitles apply to both engines.
            match name {
                "sid" => self.subs_auto.set(value != "no"),
                "af" => crate::android::exo::set_audio_fx(
                    value.contains(crate::session::NIGHT_FILTER),
                    value.contains(crate::session::DIALOGUE_FILTER),
                ),
                "video-aspect-override" | "panscan" | "keepaspect" | "video-zoom" => {
                    let p = PICTURE.with(|p| {
                        let mut p = p.borrow_mut();
                        match name {
                            "video-aspect-override" => p.0 = parse_aspect(value),
                            "panscan" => p.1 = value.parse::<f32>().unwrap_or(0.0) > 0.5,
                            "keepaspect" => p.2 = value == "no",
                            _ => p.3 = 2f32.powf(value.parse().unwrap_or(0.0)),
                        }
                        *p
                    });
                    crate::android::exo::set_picture(p.0, p.1, p.2, p.3);
                }
                "sub-delay" => self.subs.borrow_mut().delay = value.parse().unwrap_or(0.0),
                n if n.starts_with("sub-") => {
                    self.subs
                        .borrow_mut()
                        .props
                        .insert(n.to_owned(), value.to_owned());
                }
                "alang" | "slang" => {
                    let (a, s) = LANGS.with(|l| {
                        let mut l = l.borrow_mut();
                        if name == "alang" {
                            l.0 = value.to_owned();
                        } else {
                            l.1 = value.to_owned();
                        }
                        l.clone()
                    });
                    crate::android::exo::set_languages(&a, &s);
                }
                _ => {}
            }
        }
        // Also while ExoPlayer plays: idle mpv keeps the subtitle style and
        // languages for when the user switches back.
        self.mpv.set_string(name, value)
    }

    pub fn stop(&self) -> Result<()> {
        #[cfg(target_os = "android")]
        if self.exo.get() {
            crate::android::exo::stop();
            return Ok(());
        }
        self.mpv.stop()
    }

    pub fn set_paused(&self, paused: bool) -> Result<()> {
        #[cfg(target_os = "android")]
        if self.exo.get() {
            crate::android::exo::set_paused(paused);
            return Ok(());
        }
        self.mpv.set_paused(paused)
    }

    pub fn is_paused(&self) -> bool {
        #[cfg(target_os = "android")]
        if self.exo.get() {
            return field(&crate::android::exo::state(), 3).is_some_and(|v| v == "1");
        }
        self.mpv.is_paused()
    }

    pub fn seek_absolute(&self, seconds: f64) -> Result<()> {
        #[cfg(target_os = "android")]
        if self.exo.get() {
            crate::android::exo::seek_to(seconds);
            return Ok(());
        }
        self.mpv.seek_absolute(seconds)
    }

    pub fn set_volume(&self, volume: f64) -> Result<()> {
        #[cfg(target_os = "android")]
        if self.exo.get() {
            self.volume.set(volume);
            if !self.muted.get() {
                crate::android::exo::set_volume((volume / 100.0).clamp(0.0, 1.0) as f32);
            }
            return Ok(());
        }
        self.mpv.set_volume(volume)
    }

    pub fn set_mute(&self, mute: bool) -> Result<()> {
        #[cfg(target_os = "android")]
        if self.exo.get() {
            self.muted.set(mute);
            let v = if mute { 0.0 } else { self.volume.get() / 100.0 };
            crate::android::exo::set_volume(v.clamp(0.0, 1.0) as f32);
            return Ok(());
        }
        self.mpv.set_mute(mute)
    }

    pub fn set_speed(&self, speed: f64) -> Result<()> {
        #[cfg(target_os = "android")]
        if self.exo.get() {
            crate::android::exo::set_speed(speed as f32);
            return Ok(());
        }
        self.mpv.set_speed(speed)
    }

    pub fn add_subtitle(&self, url: &str, title: &str, lang: &str) -> Result<()> {
        #[cfg(target_os = "android")]
        if self.exo.get() {
            crate::android::exo::add_subtitle(url, title, lang);
            // Also fetch and parse it here, to time it with the delay.
            let external = self.subs.borrow().external.clone();
            let index = {
                let mut ext = external.lock().unwrap();
                ext.push(None);
                ext.len() - 1
            };
            let url = url.to_owned();
            std::thread::spawn(move || {
                if let Some(text) = fetch_text(&url) {
                    let tl = Timeline::from_file(&text);
                    if !tl.is_empty()
                        && let Some(slot) = external.lock().unwrap().get_mut(index)
                    {
                        *slot = Some(tl);
                    }
                }
            });
            return Ok(());
        }
        self.mpv.add_subtitle(url, title, lang)
    }

    pub fn set_audio_track(&self, id: Option<i64>) -> Result<()> {
        #[cfg(target_os = "android")]
        if self.exo.get() {
            if let Some(id) = id {
                crate::android::exo::select_track(true, id as i32);
            }
            return Ok(());
        }
        self.mpv.set_audio_track(id)
    }

    pub fn set_subtitle_track(&self, id: Option<i64>) -> Result<()> {
        #[cfg(target_os = "android")]
        if self.exo.get() {
            crate::android::exo::select_track(false, id.unwrap_or(0) as i32);
            return Ok(());
        }
        self.mpv.set_subtitle_track(id)
    }

    pub fn tracks(&self) -> Vec<TrackInfo> {
        #[cfg(target_os = "android")]
        if self.exo.get() {
            return parse_tracks(&crate::android::exo::tracks());
        }
        self.mpv.tracks()
    }

    pub fn chapters(&self) -> Vec<(f64, Option<String>)> {
        #[cfg(target_os = "android")]
        if self.exo.get() {
            return Vec::new();
        }
        self.mpv.chapters()
    }

    /// mpv names: duration, time-pos, demuxer-cache-time.
    pub fn property_f64(&self, name: &str) -> Option<f64> {
        #[cfg(target_os = "android")]
        if self.exo.get() {
            let st = crate::android::exo::state();
            let ms = |i| field(&st, i)?.parse::<f64>().ok();
            let idle = field(&st, 6).is_none_or(|v| v == "1");
            return match name {
                "duration" if !idle => ms(1).filter(|d| *d > 0.0).map(|d| d / 1000.0),
                "time-pos" if !idle => ms(0).map(|d| d / 1000.0),
                "demuxer-cache-time" if !idle => ms(2).map(|d| d / 1000.0),
                "estimated-vf-fps" | "container-fps" => ms(9).filter(|f| *f > 0.0),
                "frame-drop-count" | "decoder-frame-drop-count" => ms(10),
                _ => None,
            };
        }
        self.mpv.property_f64(name)
    }

    /// mpv names: eof-reached, paused-for-cache, width, height,
    /// hwdec-current, video-codec, estimated-vf-fps.
    pub fn property_string(&self, name: &str) -> Option<String> {
        #[cfg(target_os = "android")]
        if self.exo.get() {
            let st = crate::android::exo::state();
            let flag = |i| field(&st, i).map(|v| if v == "1" { "yes" } else { "no" }.to_owned());
            return match name {
                "eof-reached" => flag(4),
                "paused-for-cache" => flag(5),
                "width" => field(&st, 7).filter(|v| *v != "0").map(str::to_owned),
                "height" => field(&st, 8).filter(|v| *v != "0").map(str::to_owned),
                "estimated-vf-fps" => field(&st, 9).filter(|v| *v != "0.0").map(str::to_owned),
                "video-codec" | "video-format" => field(&st, 11).map(str::to_owned),
                "hwdec-current" => Some(format!("ExoPlayer ({})", crate::android::exo::decoder())),
                "frame-drop-count" | "decoder-frame-drop-count" => {
                    field(&st, 10).map(str::to_owned)
                }
                _ => None,
            };
        }
        self.mpv.property_string(name)
    }
}

#[cfg(target_os = "android")]
thread_local! {
    /// Last alang / slang, sent to ExoPlayer together.
    static LANGS: std::cell::RefCell<(String, String)> = Default::default();
    /// Picture for ExoPlayer's video layer: aspect override (0 = the
    /// video's own), fill (crop), stretch, zoom factor.
    #[cfg(target_os = "android")]
    static PICTURE: std::cell::RefCell<(f32, bool, bool, f32)> =
        const { std::cell::RefCell::new((0.0, false, false, 1.0)) };
}

/// mpv `video-aspect-override` value ("no", "16:9", "2.39") as a ratio;
/// 0 means use the video's own aspect.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn parse_aspect(v: &str) -> f32 {
    let r = match v.split_once(':') {
        Some((w, h)) => match (w.trim().parse::<f32>(), h.trim().parse::<f32>()) {
            (Ok(w), Ok(h)) if h > 0.0 => w / h,
            _ => 0.0,
        },
        None => v.trim().parse().unwrap_or(0.0),
    };
    if r.is_finite() && r > 0.0 { r } else { 0.0 }
}

/// A subtitle file's text: a URL or a local path.
#[cfg(target_os = "android")]
fn fetch_text(url: &str) -> Option<String> {
    if !url.starts_with("http://") && !url.starts_with("https://") {
        let path = url.strip_prefix("file://").unwrap_or(url);
        return std::fs::read(path)
            .ok()
            .map(|b| String::from_utf8_lossy(&b).into_owned());
    }
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()?;
    rt.block_on(async {
        let http = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(20))
            .build()
            .ok()?;
        let resp = http.get(url).send().await.ok()?.error_for_status().ok()?;
        let bytes = resp.bytes().await.ok()?;
        Some(String::from_utf8_lossy(&bytes).into_owned())
    })
}

#[cfg(target_os = "android")]
fn field(state: &str, i: usize) -> Option<&str> {
    state.split('\t').nth(i).filter(|_| !state.is_empty())
}

#[cfg(any(target_os = "android", test))]
fn parse_tracks(text: &str) -> Vec<TrackInfo> {
    use mp_core::player::TrackKind;
    text.lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.split('\t').collect();
            if f.len() < 10 {
                return None;
            }
            let kind = match f[0] {
                "audio" => TrackKind::Audio,
                "sub" => TrackKind::Subtitle,
                "video" => TrackKind::Video,
                _ => return None,
            };
            let opt = |s: &str| Some(s.to_owned()).filter(|s| !s.is_empty());
            Some(TrackInfo {
                id: f[1].parse().ok()?,
                kind,
                title: opt(f[2]),
                lang: opt(f[3]).filter(|l| l != "und"),
                codec: opt(f[4]),
                channels: f[5].parse().ok().filter(|c| *c > 0),
                selected: f[6] == "1",
                external: f[7] != "0",
                default: f[8] == "1",
                forced: f[9] == "1",
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use mp_core::player::TrackKind;

    #[test]
    fn parses_exo_tracks() {
        let t = parse_tracks(
            "video\t1\t\t\tavc1\t0\t1\t0\t0\t0\naudio\t1\tSurround\ten\tmp4a\t6\t1\t0\t1\t0\nsub\t1\t\tund\t\t0\t0\t1\t0\t0\n",
        );
        assert_eq!(t.len(), 3);
        assert_eq!(t[1].kind, TrackKind::Audio);
        assert_eq!(t[1].channels, Some(6));
        assert!(t[1].selected && t[1].default);
        assert_eq!(t[2].lang, None);
        assert!(t[2].external);
    }
}
