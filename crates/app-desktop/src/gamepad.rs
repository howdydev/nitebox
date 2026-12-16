//! Gamepad and TV-remote input through `gilrs`.
//!
//! [`Gamepads::poll`] runs on the UI thread from a `slint::Timer` (every
//! frame or so). It drains gilrs events, translates buttons with
//! [`crate::input::gamepad_command`] and the left stick with
//! [`crate::input::stick_direction`], and returns the resulting commands.
//! Holding a direction (D-pad or stick) repeats it like a keyboard key:
//! first after [`REPEAT_DELAY`], then every [`REPEAT_EVERY`], speeding up to
//! [`REPEAT_FAST`] after [`ACCELERATE_AFTER`].

use crate::input::{Command, GamepadButton, gamepad_command, stick_direction};
use std::time::{Duration, Instant};

pub const REPEAT_DELAY: Duration = Duration::from_millis(380);
pub const REPEAT_EVERY: Duration = Duration::from_millis(110);
pub const REPEAT_FAST: Duration = Duration::from_millis(60);
pub const ACCELERATE_AFTER: Duration = Duration::from_millis(1600);
/// The stick engages past this deflection and releases below [`STICK_RELEASE`].
pub const STICK_PRESS: f32 = 0.55;
pub const STICK_RELEASE: f32 = 0.35;

fn is_direction(c: Command) -> bool {
    matches!(
        c,
        Command::Up | Command::Down | Command::Left | Command::Right
    )
}

/// Auto-repeat for one held direction. Pure timing logic, unit-tested.
#[derive(Debug, Default)]
pub struct Repeat {
    held: Option<Held>,
}

#[derive(Debug, Clone, Copy)]
struct Held {
    cmd: Command,
    since: Instant,
    next: Instant,
}

impl Repeat {
    /// A direction went down: it fires now, and repeats while held.
    pub fn press(&mut self, cmd: Command, now: Instant) {
        self.held = Some(Held {
            cmd,
            since: now,
            next: now + REPEAT_DELAY,
        });
    }

    /// A direction was released (only clears it if it is the one held).
    pub fn release(&mut self, cmd: Command) {
        if self.held.is_some_and(|h| h.cmd == cmd) {
            self.held = None;
        }
    }

    pub fn clear(&mut self) {
        self.held = None;
    }

    #[cfg(test)]
    pub fn held(&self) -> Option<Command> {
        self.held.map(|h| h.cmd)
    }

    /// Repeats due by `now` (at most one per call, so a stalled frame never
    /// fires a burst that overshoots).
    pub fn due(&mut self, now: Instant) -> Option<Command> {
        let h = self.held.as_mut()?;
        if now < h.next {
            return None;
        }
        let every = if now.duration_since(h.since) >= ACCELERATE_AFTER {
            REPEAT_FAST
        } else {
            REPEAT_EVERY
        };
        h.next = now + every;
        Some(h.cmd)
    }
}

/// Left-stick state with hysteresis, so a stick resting near the threshold
/// doesn't chatter.
#[derive(Debug, Default)]
pub struct Stick {
    x: f32,
    y: f32,
    dir: Option<Command>,
}

impl Stick {
    /// Update an axis (`y` points down). Returns `(released, pressed)`
    /// direction changes.
    pub fn set(&mut self, x: Option<f32>, y: Option<f32>) -> (Option<Command>, Option<Command>) {
        if let Some(x) = x {
            self.x = x;
        }
        if let Some(y) = y {
            self.y = y;
        }
        let threshold = if self.dir.is_some() {
            STICK_RELEASE
        } else {
            STICK_PRESS
        };
        let now = stick_direction(self.x, self.y, threshold);
        if now == self.dir {
            return (None, None);
        }
        let old = std::mem::replace(&mut self.dir, now);
        (old, now)
    }
}

/// Polls every connected pad.
pub struct Gamepads {
    gilrs: Option<gilrs::Gilrs>,
    repeat: Repeat,
    stick: Stick,
}

impl Gamepads {
    pub fn new() -> Self {
        let gilrs = match gilrs::Gilrs::new() {
            Ok(g) => {
                for (_, pad) in g.gamepads() {
                    tracing::info!(name = pad.name(), "gamepad connected");
                }
                Some(g)
            }
            Err(e) => {
                tracing::warn!("gamepad support unavailable: {e}");
                None
            }
        };
        Self {
            gilrs,
            repeat: Repeat::default(),
            stick: Stick::default(),
        }
    }

    /// Whether repeats may still be pending (keep the poll timer fast).
    pub fn active(&self) -> bool {
        self.gilrs.is_some()
    }

    /// Drain pad events and return the commands they produce, in order.
    pub fn poll(&mut self, now: Instant) -> Vec<Command> {
        let mut out = Vec::new();
        let Some(g) = self.gilrs.as_mut() else {
            return out;
        };
        while let Some(gilrs::Event { event, .. }) = g.next_event() {
            use gilrs::EventType as E;
            match event {
                E::ButtonPressed(b, _) => {
                    if let Some(cmd) = map_button(b).and_then(gamepad_command) {
                        if is_direction(cmd) {
                            self.repeat.press(cmd, now);
                        }
                        out.push(cmd);
                    }
                }
                E::ButtonReleased(b, _) => {
                    if let Some(cmd) = map_button(b).and_then(gamepad_command) {
                        self.repeat.release(cmd);
                    }
                }
                E::AxisChanged(axis, v, _) => {
                    // gilrs reports y up-positive; ours points down.
                    let (released, pressed) = match axis {
                        gilrs::Axis::LeftStickX => self.stick.set(Some(v), None),
                        gilrs::Axis::LeftStickY => self.stick.set(None, Some(-v)),
                        _ => (None, None),
                    };
                    if let Some(r) = released {
                        self.repeat.release(r);
                    }
                    if let Some(p) = pressed {
                        self.repeat.press(p, now);
                        out.push(p);
                    }
                }
                E::Connected => tracing::info!("gamepad connected"),
                E::Disconnected => {
                    tracing::info!("gamepad disconnected");
                    self.repeat.clear();
                }
                _ => {}
            }
        }
        if out.is_empty()
            && let Some(cmd) = self.repeat.due(now)
        {
            out.push(cmd);
        }
        out
    }
}

fn map_button(b: gilrs::Button) -> Option<GamepadButton> {
    use gilrs::Button as B;
    Some(match b {
        B::DPadUp => GamepadButton::DPadUp,
        B::DPadDown => GamepadButton::DPadDown,
        B::DPadLeft => GamepadButton::DPadLeft,
        B::DPadRight => GamepadButton::DPadRight,
        B::South => GamepadButton::South,
        B::East => GamepadButton::East,
        B::West => GamepadButton::West,
        B::North => GamepadButton::North,
        B::LeftTrigger => GamepadButton::LeftShoulder,
        B::RightTrigger => GamepadButton::RightShoulder,
        B::Start => GamepadButton::Start,
        B::Select => GamepadButton::Select,
        B::Mode => GamepadButton::Start,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn held_direction_repeats_after_delay_then_accelerates() {
        let t = Instant::now();
        let mut r = Repeat::default();
        r.press(Command::Down, t);
        assert_eq!(
            r.due(t + Duration::from_millis(100)),
            None,
            "no repeat before the delay"
        );
        assert_eq!(r.due(t + REPEAT_DELAY), Some(Command::Down));
        assert_eq!(r.due(t + REPEAT_DELAY + Duration::from_millis(50)), None);
        assert_eq!(r.due(t + REPEAT_DELAY + REPEAT_EVERY), Some(Command::Down));
        // After the acceleration point repeats come faster.
        let late = t + ACCELERATE_AFTER + Duration::from_millis(1);
        assert_eq!(r.due(late), Some(Command::Down));
        assert_eq!(r.due(late + REPEAT_FAST), Some(Command::Down));
    }

    #[test]
    fn a_stalled_frame_fires_one_repeat_not_a_burst() {
        let t = Instant::now();
        let mut r = Repeat::default();
        r.press(Command::Right, t);
        let stalled = t + Duration::from_secs(1);
        assert_eq!(r.due(stalled), Some(Command::Right));
        assert_eq!(r.due(stalled), None);
    }

    #[test]
    fn releasing_another_direction_keeps_the_held_one() {
        let t = Instant::now();
        let mut r = Repeat::default();
        r.press(Command::Left, t);
        r.press(Command::Up, t);
        r.release(Command::Left);
        assert_eq!(r.held(), Some(Command::Up));
        r.release(Command::Up);
        assert_eq!(r.held(), None);
    }

    #[test]
    fn stick_has_hysteresis() {
        let mut s = Stick::default();
        assert_eq!(
            s.set(Some(0.4), None),
            (None, None),
            "below the press threshold"
        );
        assert_eq!(s.set(Some(0.7), None), (None, Some(Command::Right)));
        assert_eq!(
            s.set(Some(0.4), None),
            (None, None),
            "still held above the release threshold"
        );
        assert_eq!(s.set(Some(0.2), None), (Some(Command::Right), None));
        assert_eq!(s.set(None, Some(0.9)), (None, Some(Command::Down)));
    }
}
