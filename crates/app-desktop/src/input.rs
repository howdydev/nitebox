//! Input sources mapped onto one set of logical commands.
//!
//! The keyboard is mapped in `ui/app.slint` (key -> `NavKey`) and arrives
//! here through [`Command::from`]. A gamepad or TV remote is polled by
//! `gamepad.rs`, which translates its buttons with [`gamepad_command`].
//! Everything downstream (focus, menus, player shortcuts) is shared.

use crate::NavKey;

/// A logical input command, independent of the device that produced it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Up,
    Down,
    Left,
    Right,
    Next,
    Prev,
    Activate,
    Back,
    PlayPause,
    Fullscreen,
    Mute,
    Subtitles,
    Audio,
    NextEpisode,
    Stats,
    /// Picture & subtitle adjustments panel (V).
    Adjust,
    /// Picture-in-picture (P).
    Pip,
    /// Subtitles 0.1 s earlier / later (G / H).
    SubEarlier,
    SubLater,
    /// Dialogue boost on / off (D).
    DialogueBoost,
    /// Options for the focused item (context menu). Play / pause in the player.
    Menu,
}

impl From<NavKey> for Command {
    fn from(k: NavKey) -> Self {
        match k {
            NavKey::Up => Self::Up,
            NavKey::Down => Self::Down,
            NavKey::Left => Self::Left,
            NavKey::Right => Self::Right,
            NavKey::Next => Self::Next,
            NavKey::Prev => Self::Prev,
            NavKey::Activate => Self::Activate,
            NavKey::Back => Self::Back,
            NavKey::PlayPause => Self::PlayPause,
            NavKey::Fullscreen => Self::Fullscreen,
            NavKey::Mute => Self::Mute,
            NavKey::Subtitles => Self::Subtitles,
            NavKey::Audio => Self::Audio,
            NavKey::NextEpisode => Self::NextEpisode,
            NavKey::Stats => Self::Stats,
            NavKey::Adjust => Self::Adjust,
            NavKey::Pip => Self::Pip,
            NavKey::SubEarlier => Self::SubEarlier,
            NavKey::SubLater => Self::SubLater,
            NavKey::Dialogue => Self::DialogueBoost,
            NavKey::Menu => Self::Menu,
        }
    }
}

/// Buttons of a standard (Xbox-layout) gamepad or a TV remote's D-pad.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GamepadButton {
    DPadUp,
    DPadDown,
    DPadLeft,
    DPadRight,
    /// A / Cross / remote OK.
    South,
    /// B / Circle / remote Back.
    East,
    /// X / Square.
    West,
    /// Y / Triangle.
    North,
    LeftShoulder,
    RightShoulder,
    /// Start / Menu.
    Start,
    /// Back / View / Select.
    Select,
}

/// Map a gamepad button to a command. D-pad = arrows, South = Enter,
/// East = Escape, shoulders = Shift+Tab / Tab, Start (Menu) = options menu
/// (play/pause in the player),
/// West = subtitles, North = audio, Select = stats.
pub fn gamepad_command(b: GamepadButton) -> Option<Command> {
    Some(match b {
        GamepadButton::DPadUp => Command::Up,
        GamepadButton::DPadDown => Command::Down,
        GamepadButton::DPadLeft => Command::Left,
        GamepadButton::DPadRight => Command::Right,
        GamepadButton::South => Command::Activate,
        GamepadButton::East => Command::Back,
        GamepadButton::LeftShoulder => Command::Prev,
        GamepadButton::RightShoulder => Command::Next,
        GamepadButton::Start => Command::Menu,
        GamepadButton::West => Command::Subtitles,
        GamepadButton::North => Command::Audio,
        GamepadButton::Select => Command::Stats,
    })
}

/// Analog stick to D-pad direction, with a dead zone. `x`/`y` are in -1..=1,
/// y pointing down. Returns the dominant axis only.
pub fn stick_direction(x: f32, y: f32, dead_zone: f32) -> Option<Command> {
    if x.abs().max(y.abs()) < dead_zone {
        return None;
    }
    Some(if x.abs() > y.abs() {
        if x > 0.0 {
            Command::Right
        } else {
            Command::Left
        }
    } else if y > 0.0 {
        Command::Down
    } else {
        Command::Up
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gamepad_maps_to_the_same_commands_as_the_keyboard() {
        assert_eq!(
            gamepad_command(GamepadButton::DPadUp),
            Some(Command::from(NavKey::Up))
        );
        assert_eq!(
            gamepad_command(GamepadButton::DPadLeft),
            Some(Command::from(NavKey::Left))
        );
        assert_eq!(
            gamepad_command(GamepadButton::South),
            Some(Command::from(NavKey::Activate))
        );
        assert_eq!(
            gamepad_command(GamepadButton::East),
            Some(Command::from(NavKey::Back))
        );
        assert_eq!(
            gamepad_command(GamepadButton::RightShoulder),
            Some(Command::from(NavKey::Next))
        );
    }

    #[test]
    fn stick_uses_dead_zone_and_dominant_axis() {
        assert_eq!(stick_direction(0.1, -0.1, 0.5), None);
        assert_eq!(stick_direction(0.9, 0.3, 0.5), Some(Command::Right));
        assert_eq!(stick_direction(-0.2, -0.8, 0.5), Some(Command::Up));
        assert_eq!(stick_direction(0.0, 0.7, 0.5), Some(Command::Down));
    }
}
