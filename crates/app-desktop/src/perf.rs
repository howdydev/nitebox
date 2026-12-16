//! Opt-in frame and event-loop statistics (`MP_FRAME_STATS=1`), logged once
//! a second. Used to diagnose stutter, e.g. while the window is dragged.

use std::cell::RefCell;
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct FrameStats {
    window_start: Option<Instant>,
    frame_start: Option<Instant>,
    frames: u32,
    render_total: Duration,
    render_max: Duration,
    /// Largest gap between two event-loop ticks of the probe timer.
    loop_gap_max: Duration,
    last_probe: Option<Instant>,
}

thread_local! {
    static STATS: RefCell<Option<FrameStats>> = const { RefCell::new(None) };
}

/// Turn statistics on if `MP_FRAME_STATS=1`. Returns the probe timer, which
/// must be kept alive.
pub fn init() -> Option<slint::Timer> {
    if std::env::var("MP_FRAME_STATS").ok().as_deref() != Some("1") {
        return None;
    }
    STATS.with(|s| *s.borrow_mut() = Some(FrameStats::default()));
    let t = slint::Timer::default();
    t.start(slint::TimerMode::Repeated, Duration::from_millis(16), probe);
    Some(t)
}

fn with(f: impl FnOnce(&mut FrameStats)) {
    STATS.with(|s| {
        if let Some(st) = s.borrow_mut().as_mut() {
            f(st)
        }
    });
}

pub fn frame_begin() {
    with(|s| s.frame_start = Some(Instant::now()));
}

pub fn frame_end() {
    with(|s| {
        if let Some(t) = s.frame_start.take() {
            let d = t.elapsed();
            s.frames += 1;
            s.render_total += d;
            s.render_max = s.render_max.max(d);
        }
    });
}

fn probe() {
    with(|s| {
        let now = Instant::now();
        if let Some(last) = s.last_probe {
            s.loop_gap_max = s.loop_gap_max.max(now.duration_since(last));
        }
        s.last_probe = Some(now);
        let start = *s.window_start.get_or_insert(now);
        if now.duration_since(start) >= Duration::from_secs(1) {
            let avg = if s.frames > 0 {
                s.render_total / s.frames
            } else {
                Duration::ZERO
            };
            tracing::info!(
                target: "frame_stats",
                "frames/s={} render avg={:.1}ms max={:.1}ms loop-gap max={:.1}ms",
                s.frames,
                avg.as_secs_f64() * 1e3,
                s.render_max.as_secs_f64() * 1e3,
                s.loop_gap_max.as_secs_f64() * 1e3,
            );
            *s = FrameStats {
                window_start: Some(now),
                last_probe: Some(now),
                ..Default::default()
            };
        }
    });
}
