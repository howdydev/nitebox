//! Season detection on synthetic episodes: a shared "theme" placed at a
//! different offset in each episode, surrounded by different music.

use mp_skip::audio::Pcm;
use mp_skip::fingerprint::SAMPLE_RATE;
use mp_skip::season::{EpisodeAudio, SeasonOptions, SkipCache, analyze_season};
use mp_skip::{SegmentKind, SkipSource};

/// Small deterministic PRNG (xorshift).
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }
}

/// Random notes with harmonics: `secs` long, different for every seed.
fn music(seed: u64, secs: f64) -> Vec<f32> {
    let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let n = (secs * SAMPLE_RATE as f64) as usize;
    let mut out = Vec::with_capacity(n);
    while out.len() < n {
        let freq = 220.0 * 2f32.powf((rng.next() % 30) as f32 / 12.0);
        let len = (0.15 + 0.35 * rng.unit()) * SAMPLE_RATE as f32;
        for k in 0..len as usize {
            let t = k as f32 / SAMPLE_RATE as f32;
            let env = (1.0 - k as f32 / len).max(0.0);
            let s = (1..=4)
                .map(|h| (std::f32::consts::TAU * freq * h as f32 * t).sin() / h as f32)
                .sum::<f32>();
            out.push(0.3 * env * s);
        }
    }
    out.truncate(n);
    out
}

struct Layout {
    intro_at: f64,
    credits_at: f64,
}

const INTRO_LEN: f64 = 20.0;
const CREDITS_LEN: f64 = 16.0;
const EPISODE: f64 = 75.0;

fn episode(n: u64, layout: &Layout, intro: &[f32], credits: &[f32], noise: f32) -> Pcm {
    let mut samples = music(1000 + n, EPISODE);
    let at = |t: f64| (t * SAMPLE_RATE as f64) as usize;
    samples[at(layout.intro_at)..at(layout.intro_at) + intro.len()].copy_from_slice(intro);
    samples[at(layout.credits_at)..at(layout.credits_at) + credits.len()].copy_from_slice(credits);
    // Different noise and volume per episode, so matches are never exact.
    let mut rng = Rng(n + 7);
    for s in &mut samples {
        *s = *s * (1.0 - n as f32 * 0.1) + noise * (rng.unit() - 0.5);
    }
    Pcm {
        sample_rate: SAMPLE_RATE,
        samples,
    }
}

/// Fingerprints as the app would take them: the start and the end windows.
fn analyse(key: &str, pcm: &Pcm, intro_window: f64, credits_window: f64) -> EpisodeAudio {
    let rate = pcm.sample_rate as f64;
    let head = Pcm {
        sample_rate: pcm.sample_rate,
        samples: pcm.samples[..(intro_window * rate) as usize].to_vec(),
    };
    let tail_start = pcm.duration() - credits_window;
    let tail = Pcm {
        sample_rate: pcm.sample_rate,
        samples: pcm.samples[(tail_start * rate) as usize..].to_vec(),
    };
    EpisodeAudio::from_pcm(key, pcm.duration(), Some(&head), Some((&tail, tail_start)))
}

fn layouts() -> Vec<Layout> {
    // Offsets deliberately not on the fingerprint hop grid.
    vec![
        Layout {
            intro_at: 3.17,
            credits_at: EPISODE - CREDITS_LEN - 2.0,
        },
        Layout {
            intro_at: 11.42,
            credits_at: EPISODE - CREDITS_LEN - 4.33,
        },
        Layout {
            intro_at: 0.0,
            credits_at: EPISODE - CREDITS_LEN,
        },
        Layout {
            intro_at: 7.91,
            credits_at: EPISODE - CREDITS_LEN - 1.27,
        },
    ]
}

fn season_with(noise: f32) -> Vec<EpisodeAudio> {
    let intro = music(1, INTRO_LEN);
    let credits = music(2, CREDITS_LEN);
    layouts()
        .iter()
        .enumerate()
        .map(|(i, l)| {
            analyse(
                &format!("tt0000001:1:{}", i + 1),
                &episode(i as u64, l, &intro, &credits, noise),
                40.0,
                30.0,
            )
        })
        .collect()
}

#[test]
fn finds_shared_intro_and_credits() {
    check(&season_with(0.01));
}

#[test]
fn survives_noise_and_volume_changes() {
    check(&season_with(0.1));
}

fn season() -> Vec<EpisodeAudio> {
    season_with(0.01)
}

fn check(eps: &[EpisodeAudio]) {
    let opts = SeasonOptions {
        credits_min: 10.0,
        ..Default::default()
    };
    let found = analyze_season(eps, &opts);
    for (i, l) in layouts().iter().enumerate() {
        let segs = &found[&format!("tt0000001:1:{}", i + 1)];
        let intro = segs
            .iter()
            .find(|s| s.kind == SegmentKind::Intro)
            .expect("intro found");
        let credits = segs
            .iter()
            .find(|s| s.kind == SegmentKind::Credits)
            .expect("credits found");
        assert_eq!(intro.source, SkipSource::Fingerprint);
        let close = |got: f64, want: f64, what: &str| {
            assert!(
                (got - want).abs() < 1.0,
                "episode {}: {what} {got:.2}, expected {want:.2}",
                i + 1
            )
        };
        close(intro.start, l.intro_at, "intro start");
        close(intro.end, l.intro_at + INTRO_LEN, "intro end");
        close(credits.start, l.credits_at, "credits start");
        let credits_end = l.credits_at + CREDITS_LEN;
        // Credits within 5 s of the end are extended to the end.
        let want_end = if EPISODE - credits_end < 5.0 {
            EPISODE
        } else {
            credits_end
        };
        close(credits.end, want_end, "credits end");
    }
}

#[test]
fn unrelated_episodes_have_nothing() {
    let eps: Vec<_> = (0..3)
        .map(|i| {
            let pcm = Pcm {
                sample_rate: SAMPLE_RATE,
                samples: music(500 + i, 45.0),
            };
            analyse(&format!("x:1:{i}"), &pcm, 40.0, 30.0)
        })
        .collect();
    let found = analyze_season(&eps, &SeasonOptions::default());
    assert!(found.values().all(|s| s.is_empty()), "{found:?}");
}

#[test]
fn cache_adds_episodes_and_persists() {
    let dir = tempfile::tempdir().unwrap();
    let cache = SkipCache::new(dir.path());
    let opts = SeasonOptions {
        credits_min: 10.0,
        ..Default::default()
    };
    let show = "tt0000001/odd name";

    let mut eps = season().into_iter();
    let mut c = cache.load(show, 1).unwrap();
    assert!(c.segments.is_empty());
    c.add_episode(eps.next().unwrap(), &opts);
    assert!(
        c.segments["tt0000001:1:1"].intro().is_none(),
        "one episode alone has nothing to compare with"
    );
    cache.save(show, 1, &c).unwrap();

    // A later session adds the next episode; both get results.
    let mut c = cache.load(show, 1).unwrap();
    c.add_episode(eps.next().unwrap(), &opts);
    cache.save(show, 1, &c).unwrap();
    let first = cache.segments(show, 1, "tt0000001:1:1").unwrap().unwrap();
    assert!(first.intro().is_some() && first.credits().is_some());
    assert!(
        cache
            .segments(show, 1, "tt0000001:1:2")
            .unwrap()
            .unwrap()
            .intro()
            .is_some()
    );
    assert!(cache.segments(show, 2, "tt0000001:2:1").unwrap().is_none());
}
