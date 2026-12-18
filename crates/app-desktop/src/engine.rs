//! The playback engine behind the player screen: libmpv everywhere, or on
//! Android, by default, Media3 ExoPlayer (`android::exo`), which sends the
//! TV's hardware decoder output straight to the screen.
//!
//! Same calls as `mp_player::Player`, so the app drives either one. mpv
//! property names are mapped for ExoPlayer where it has an equivalent;
//! the rest (subtitle styling, picture adjustments) only apply to mpv.

#[cfg(target_os = "android")]
use std::cell::Cell;

use mp_core::player::{LoadOptions, Player, Result, TrackInfo};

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
            return crate::android::exo::cues();
        }
        String::new()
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
            crate::android::exo::load(url, &opts.http_headers, start, self.subs_auto.get());
            return Ok(());
        }
        self.mpv.load_with(url, opts)
    }

    pub fn set_string(&self, name: &str, value: &str) -> Result<()> {
        #[cfg(target_os = "android")]
        {
            // Languages and default subtitles apply to both engines.
            match name {
                "sid" => self.subs_auto.set(value != "no"),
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
                external: f[7] == "1",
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
