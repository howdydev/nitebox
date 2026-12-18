//! Context menu for a title: right-click on a card, the keyboard Menu key
//! (or Shift+F10) or the gamepad's Menu button.
//!
//! Each entry is its own focus lane, so Up / Down move and Enter picks.
//! Back or Menu closes it.

use crate::focus::{FocusModel, Move};
use crate::input::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuAction {
    Play,
    Details,
    ToggleList,
    ToggleWatched,
    /// Drop the title from Continue watching (progress kept).
    RemoveFromContinue,
    /// Forget the watch progress (also drops it from Continue watching).
    ResetProgress,
    /// The profile menu: switch to profile `n`.
    Profile(usize),
    /// The profile menu: open Settings > Profiles.
    ManageProfiles,
    /// Episode menu (title page): play it, the last-used source when it
    /// matches.
    EpisodePlay,
    /// Episode menu: open the source picker for it.
    EpisodeChooseSource,
    /// Episode menu: mark it watched or unwatched.
    EpisodeToggleWatched,
    /// Episode menu: forget its resume point.
    EpisodeRemoveProgress,
    /// Episode menu: mark it and every episode before it watched.
    EpisodeWatchedUpTo,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuEntry {
    pub action: MenuAction,
    pub label: String,
    pub icon: &'static str,
}

#[derive(Debug, Clone)]
pub struct Menu {
    pub item: u32,
    pub episode: Option<(u32, u32)>,
    pub title: String,
    pub subtitle: String,
    pub entries: Vec<MenuEntry>,
    pub focus: FocusModel,
    /// Opened by the mouse: drawn at the pointer, not centred.
    pub at_pointer: bool,
}

/// What a menu command asks the app to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuOutcome {
    /// Still open.
    Stay,
    Close,
    Pick(MenuAction),
}

pub struct MenuState {
    pub resume: bool,
    /// On the Continue watching row (with or without a resume point).
    pub in_continue: bool,
    pub in_list: bool,
    pub watched: bool,
}

impl Menu {
    pub fn new(
        item: u32,
        episode: Option<(u32, u32)>,
        title: String,
        subtitle: String,
        s: MenuState,
        at_pointer: bool,
    ) -> Self {
        let play = match (episode, s.resume) {
            (Some((se, n)), true) => format!("Resume S{se} E{n}"),
            (None, true) => "Resume".to_owned(),
            _ => "Play".to_owned(),
        };
        let entries = vec![
            MenuEntry {
                action: MenuAction::Play,
                label: play,
                icon: "play",
            },
            MenuEntry {
                action: MenuAction::Details,
                label: "Details".into(),
                icon: "info",
            },
            MenuEntry {
                action: MenuAction::ToggleList,
                label: if s.in_list {
                    "Remove from Watchlist"
                } else {
                    "Add to Watchlist"
                }
                .into(),
                icon: if s.in_list { "check" } else { "plus" },
            },
            MenuEntry {
                action: MenuAction::ToggleWatched,
                label: if s.watched {
                    "Mark as unwatched"
                } else {
                    "Mark as watched"
                }
                .into(),
                icon: "eye",
            },
        ];
        let mut entries = entries;
        if s.in_continue || s.resume {
            entries.push(MenuEntry {
                action: MenuAction::RemoveFromContinue,
                label: "Remove from Continue watching".into(),
                icon: "close",
            });
        }
        if s.resume {
            entries.push(MenuEntry {
                action: MenuAction::ResetProgress,
                label: "Reset progress".into(),
                icon: "replay",
            });
        }
        let focus = FocusModel::new(vec![1; entries.len()]);
        Self {
            item,
            episode,
            title,
            subtitle,
            entries,
            focus,
            at_pointer,
        }
    }

    /// The ⋯ menu of an episode card on a series page.
    pub fn episode(
        item: u32,
        episode: (u32, u32),
        title: String,
        subtitle: String,
        watched: bool,
        has_progress: bool,
        at_pointer: bool,
    ) -> Self {
        let (season, number) = episode;
        let mut entries = vec![
            MenuEntry {
                action: MenuAction::EpisodePlay,
                label: if has_progress {
                    format!("Resume S{season} E{number}")
                } else {
                    format!("Play S{season} E{number}")
                },
                icon: "play",
            },
            MenuEntry {
                action: MenuAction::EpisodeChooseSource,
                label: "Choose source".into(),
                icon: "sources",
            },
            MenuEntry {
                action: MenuAction::EpisodeToggleWatched,
                label: if watched {
                    "Mark as unwatched"
                } else {
                    "Mark as watched"
                }
                .into(),
                icon: "eye",
            },
        ];
        if has_progress {
            entries.push(MenuEntry {
                action: MenuAction::EpisodeRemoveProgress,
                label: "Remove progress".into(),
                icon: "replay",
            });
        }
        entries.push(MenuEntry {
            action: MenuAction::EpisodeWatchedUpTo,
            label: "Mark all up to here as watched".into(),
            icon: "check",
        });
        let focus = FocusModel::new(vec![1; entries.len()]);
        Self {
            item,
            episode: Some(episode),
            title,
            subtitle,
            entries,
            focus,
            at_pointer,
        }
    }

    /// "Who's watching?": one entry per profile (name, kids, in use), then
    /// Manage profiles. Focus starts on the profile in use.
    pub fn profiles(list: &[(String, bool, bool)], at_pointer: bool) -> Self {
        let mut entries: Vec<MenuEntry> = list
            .iter()
            .enumerate()
            .map(|(i, (name, kids, active))| MenuEntry {
                action: MenuAction::Profile(i),
                label: if *kids {
                    format!("{name} (kids)")
                } else {
                    name.clone()
                },
                icon: if *active { "check" } else { "user" },
            })
            .collect();
        entries.push(MenuEntry {
            action: MenuAction::ManageProfiles,
            label: "Manage profiles".into(),
            icon: "settings",
        });
        let mut focus = FocusModel::new(vec![1; entries.len()]);
        let active = list.iter().position(|p| p.2).unwrap_or(0);
        focus.focus_at(active, 0);
        Self {
            item: u32::MAX,
            episode: None,
            title: "Who's watching?".into(),
            subtitle: String::new(),
            entries,
            focus,
            at_pointer,
        }
    }

    pub fn command(&mut self, cmd: Command) -> MenuOutcome {
        match cmd {
            Command::Up | Command::Prev => _ = self.focus.go(Move::Up),
            Command::Down | Command::Next => _ = self.focus.go(Move::Down),
            Command::Activate => return self.pick(),
            Command::Back | Command::Menu => return MenuOutcome::Close,
            _ => {}
        }
        // Keys never fall through to the page under the menu.
        MenuOutcome::Stay
    }

    pub fn hover(&mut self, index: usize) {
        self.focus.focus_at(index, 0);
    }

    pub fn click(&mut self, index: usize) -> MenuOutcome {
        self.hover(index);
        self.pick()
    }

    fn pick(&self) -> MenuOutcome {
        self.focus
            .focus()
            .and_then(|f| self.entries.get(f.lane))
            .map_or(MenuOutcome::Close, |e| MenuOutcome::Pick(e.action))
    }

    pub fn focused(&self) -> usize {
        self.focus.focus().map_or(0, |f| f.lane)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn menu() -> Menu {
        Menu::new(
            1,
            Some((1, 3)),
            "T".into(),
            String::new(),
            MenuState {
                resume: true,
                in_continue: true,
                in_list: false,
                watched: false,
            },
            false,
        )
    }

    #[test]
    fn entries_reflect_state() {
        let m = menu();
        assert_eq!(m.entries[0].label, "Resume S1 E3");
        assert_eq!(m.entries[2].label, "Add to Watchlist");
        let m = Menu::new(
            1,
            None,
            "T".into(),
            String::new(),
            MenuState {
                resume: false,
                in_continue: false,
                in_list: true,
                watched: true,
            },
            true,
        );
        assert_eq!(m.entries[0].label, "Play");
        assert_eq!(m.entries[2].label, "Remove from Watchlist");
        assert_eq!(m.entries[3].label, "Mark as unwatched");
        assert_eq!(
            m.entries.len(),
            4,
            "no continue-watching entries without progress"
        );
        assert_eq!(menu().entries[4].action, MenuAction::RemoveFromContinue);
        // "Next episode" cards have no resume point but can be removed.
        let m = Menu::new(
            1,
            Some((1, 4)),
            "T".into(),
            String::new(),
            MenuState {
                resume: false,
                in_continue: true,
                in_list: false,
                watched: false,
            },
            false,
        );
        let actions: Vec<_> = m.entries.iter().map(|e| e.action).collect();
        assert!(actions.contains(&MenuAction::RemoveFromContinue));
        assert!(!actions.contains(&MenuAction::ResetProgress));
    }

    #[test]
    fn keys_move_pick_and_close() {
        let mut m = menu();
        assert_eq!(m.command(Command::Down), MenuOutcome::Stay);
        assert_eq!(
            m.command(Command::Activate),
            MenuOutcome::Pick(MenuAction::Details)
        );
        assert_eq!(m.command(Command::Left), MenuOutcome::Stay, "swallowed");
        assert_eq!(m.command(Command::Menu), MenuOutcome::Close);
        assert_eq!(m.click(2), MenuOutcome::Pick(MenuAction::ToggleList));
    }
}
