//! "Who's watching?": the full-screen profile picker, and the editor for
//! one profile (name, picture, colour, kids). Drawn by
//! `ui/screens/profiles.slint`; one focus scope (profiles).
//!
//! Picking: lane 0 the profile tiles, then Add; lane 1 Manage / Done.
//! Editing: lane 0 the name, lanes 1-2 the pictures (ten a row, the first
//! is the initial), lane 3 the colours, lane 4 the kids switch, lane 5 the
//! buttons. Up and Down keep the column across the picture and colour rows.

use crate::focus::{FocusModel, Move};
use crate::input::Command;
use mp_core::settings::settings::{MAIN_PROFILE, MAX_PROFILES, Profile, Profiles};

/// Pictures in `Avatars` (components/avatar.slint).
pub const ICONS: usize = 19;
/// Colours in `Avatars`.
pub const COLORS: usize = 10;
/// Cells in a picture or colour row.
const ROW: usize = 10;
/// The close button (mouse only).
pub const CLOSE_LANE: usize = 9;

const NAME: usize = 0;
const PICS: usize = 1;
const COLOURS: usize = 3;
const KIDS: usize = 4;
const BUTTONS: usize = 5;

/// A profile's colour: its own, else teal for kids, else one by its place.
pub fn color_of(p: &Profile, index: usize) -> u8 {
    if let Some(c) = p.color.filter(|&c| (c as usize) < COLORS) {
        return c;
    }
    if p.kids {
        return 6;
    }
    const ORDER: [u8; COLORS] = [0, 5, 3, 1, 6, 7, 2, 4, 8, 9];
    ORDER[index % COLORS]
}

/// A profile's picture for the UI (-1: the initial).
pub fn icon_of(p: &Profile) -> i32 {
    p.icon
        .filter(|&i| (i as usize) < ICONS)
        .map_or(-1, i32::from)
}

/// The first letter of a name, upper case ("?" for none).
pub fn initial(name: &str) -> String {
    name.trim()
        .chars()
        .next()
        .map(|c| c.to_uppercase().collect())
        .unwrap_or_else(|| "?".into())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProfilesAction {
    None,
    /// Leave the page (keeping the profile in use).
    Close,
    /// Use this profile.
    Switch(String),
    /// The editor opened: put this in the name field.
    EditName(String),
    /// Save the editor (the name is in the field).
    Save(Edit),
    /// Delete this profile.
    Delete(String),
}

/// What the editor holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edit {
    /// `None` for a new profile.
    pub id: Option<String>,
    pub icon: Option<u8>,
    pub color: u8,
    pub kids: bool,
}

#[derive(Debug, Clone)]
pub struct Editor {
    pub edit: Edit,
    pub main: bool,
    pub name_editing: bool,
    pub confirm_delete: bool,
    focus: FocusModel,
}

impl Editor {
    fn new(edit: Edit, main: bool) -> Self {
        let mut e = Self {
            edit,
            main,
            name_editing: false,
            confirm_delete: false,
            focus: FocusModel::new(vec![1, ROW, ROW, COLORS, 0, 0]),
        };
        e.fit();
        e
    }

    fn deletable(&self) -> bool {
        self.edit.id.is_some() && !self.main
    }

    fn fit(&mut self) {
        self.focus.set_len(KIDS, usize::from(!self.main));
        let buttons = if self.confirm_delete {
            2
        } else {
            2 + usize::from(self.deletable())
        };
        self.focus.set_len(BUTTONS, buttons);
    }

    /// The picture cell (lane, col) of the chosen picture.
    fn pic_cell(&self) -> (usize, usize) {
        let k = self.edit.icon.map_or(0, |i| i as usize + 1);
        (PICS + k / ROW, k % ROW)
    }

    pub fn focus(&self) -> (usize, usize) {
        self.focus
            .focus()
            .map(|f| (f.lane, f.col))
            .unwrap_or((NAME, 0))
    }

    fn go(&mut self, m: Move) {
        let (lane, col) = self.focus();
        let grid = PICS..=COLOURS;
        let target = match m {
            Move::Up if lane > PICS && grid.contains(&lane) => Some(lane - 1),
            Move::Down if lane < COLOURS && grid.contains(&lane) => Some(lane + 1),
            _ => None,
        };
        match target {
            Some(t) => _ = self.focus.focus_at(t, col),
            None => _ = self.focus.go(m),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ProfilePage {
    /// Pencils on the tiles: picking one edits it.
    pub manage: bool,
    pub editor: Option<Editor>,
    focus: FocusModel,
}

impl ProfilePage {
    /// The page, focused on the profile in use.
    pub fn new(ps: &Profiles) -> Self {
        let mut p = Self {
            manage: false,
            editor: None,
            focus: FocusModel::new(vec![0, 1]),
        };
        p.fit(ps);
        let active = ps.list.iter().position(|q| q.id == ps.active).unwrap_or(0);
        p.focus.focus_at(0, active);
        p
    }

    pub fn can_add(&self, ps: &Profiles) -> bool {
        !self.manage && ps.list.len() < MAX_PROFILES
    }

    /// The profile list changed (or Manage turned on or off).
    pub fn fit(&mut self, ps: &Profiles) {
        let n = ps.list.len() + usize::from(self.can_add(ps));
        self.focus.set_len(0, n);
    }

    /// The focused item on the page.
    pub fn focus(&self) -> (usize, usize) {
        if let Some(e) = &self.editor {
            return e.focus();
        }
        self.focus
            .focus()
            .map(|f| (f.lane, f.col))
            .unwrap_or((0, 0))
    }

    pub fn command(&mut self, cmd: Command, ps: &Profiles) -> (bool, ProfilesAction) {
        let m = match cmd {
            Command::Up => Move::Up,
            Command::Down => Move::Down,
            Command::Left => Move::Left,
            Command::Right => Move::Right,
            Command::Next => Move::Next,
            Command::Prev => Move::Prev,
            Command::Activate => return (true, self.activate(ps)),
            Command::Back => return (true, self.back(ps)),
            // Keys never fall through to the page underneath.
            _ => return (true, ProfilesAction::None),
        };
        match self.editor.as_mut() {
            Some(e) => e.go(m),
            None => _ = self.focus.go(m),
        }
        (true, ProfilesAction::None)
    }

    pub fn hover(&mut self, lane: usize, col: usize) -> bool {
        match self.editor.as_mut() {
            Some(e) if !e.name_editing => e.focus.focus_at(lane, col),
            Some(_) => false,
            None => self.focus.focus_at(lane, col),
        }
    }

    pub fn click(&mut self, lane: usize, col: usize, ps: &Profiles) -> ProfilesAction {
        if lane == CLOSE_LANE {
            if self.editor.is_none() {
                return ProfilesAction::Close;
            }
            self.close_editor(ps);
            return ProfilesAction::None;
        }
        let moved = match self.editor.as_mut() {
            Some(e) => {
                e.name_editing = false;
                e.focus.focus_at(lane, col)
            }
            None => self.focus.focus_at(lane, col),
        };
        if !moved && self.focus() != (lane, col) {
            return ProfilesAction::None;
        }
        self.activate(ps)
    }

    /// The name field gave the keyboard back.
    pub fn name_done(&mut self) {
        if let Some(e) = self.editor.as_mut() {
            e.name_editing = false;
        }
    }

    /// The editor's changes were saved (or the profile deleted): back to
    /// the tiles, on `focus_id` if given.
    pub fn saved(&mut self, ps: &Profiles, focus_id: Option<&str>) {
        self.editor = None;
        self.fit(ps);
        if let Some(i) = focus_id.and_then(|id| ps.list.iter().position(|p| p.id == id)) {
            self.focus.focus_at(0, i);
        }
    }

    fn close_editor(&mut self, ps: &Profiles) {
        let id = self.editor.take().and_then(|e| e.edit.id);
        self.saved(ps, id.as_deref());
    }

    fn back(&mut self, ps: &Profiles) -> ProfilesAction {
        if let Some(e) = self.editor.as_mut() {
            if e.confirm_delete {
                e.confirm_delete = false;
                e.fit();
                e.focus.focus_at(BUTTONS, 2);
            } else {
                self.close_editor(ps);
            }
            return ProfilesAction::None;
        }
        if self.manage {
            self.set_manage(false, ps);
            return ProfilesAction::None;
        }
        ProfilesAction::Close
    }

    fn set_manage(&mut self, on: bool, ps: &Profiles) {
        self.manage = on;
        self.fit(ps);
    }

    fn open_editor(&mut self, ps: &Profiles, index: Option<usize>) -> ProfilesAction {
        let (edit, main, name) = match index.and_then(|i| ps.list.get(i).map(|p| (i, p))) {
            Some((i, p)) => (
                Edit {
                    id: Some(p.id.clone()),
                    icon: p.icon.filter(|&k| (k as usize) < ICONS),
                    color: color_of(p, i),
                    kids: p.kids,
                },
                p.id == MAIN_PROFILE,
                p.name.clone(),
            ),
            None => {
                // A colour no one has yet.
                let used: Vec<u8> = ps
                    .list
                    .iter()
                    .enumerate()
                    .map(|(i, p)| color_of(p, i))
                    .collect();
                let color = (0..COLORS as u8)
                    .find(|c| !used.contains(c))
                    .unwrap_or(0);
                (
                    Edit {
                        id: None,
                        icon: None,
                        color,
                        kids: false,
                    },
                    false,
                    String::new(),
                )
            }
        };
        let mut e = Editor::new(edit, main);
        if e.edit.id.is_none() {
            // A new profile starts with its name.
            e.focus.focus_at(NAME, 0);
            e.name_editing = true;
        } else {
            let (lane, col) = e.pic_cell();
            e.focus.focus_at(lane, col);
        }
        self.editor = Some(e);
        ProfilesAction::EditName(name)
    }

    fn activate(&mut self, ps: &Profiles) -> ProfilesAction {
        let (lane, col) = self.focus();
        if let Some(e) = self.editor.as_mut() {
            let mut close = false;
            match lane {
                NAME => e.name_editing = true,
                PICS | 2 => {
                    let k = (lane - PICS) * ROW + col;
                    if k <= ICONS {
                        e.edit.icon = k.checked_sub(1).map(|i| i as u8);
                    }
                }
                COLOURS => e.edit.color = col.min(COLORS - 1) as u8,
                KIDS => e.edit.kids = !e.edit.kids,
                BUTTONS if e.confirm_delete => {
                    if col == 0 {
                        if let Some(id) = e.edit.id.clone() {
                            return ProfilesAction::Delete(id);
                        }
                    }
                    e.confirm_delete = false;
                    e.fit();
                    e.focus.focus_at(BUTTONS, 2);
                }
                BUTTONS => match col {
                    0 => return ProfilesAction::Save(e.edit.clone()),
                    1 => close = true,
                    _ => {
                        e.confirm_delete = true;
                        e.fit();
                        // Land on "Keep it", so a double press keeps it.
                        e.focus.focus_at(BUTTONS, 1);
                    }
                },
                _ => {}
            }
            if close {
                self.close_editor(ps);
            }
            return ProfilesAction::None;
        }
        match lane {
            0 if col < ps.list.len() => {
                if self.manage {
                    self.open_editor(ps, Some(col))
                } else {
                    ProfilesAction::Switch(ps.list[col].id.clone())
                }
            }
            0 if self.can_add(ps) => self.open_editor(ps, None),
            1 => {
                self.set_manage(!self.manage, ps);
                ProfilesAction::None
            }
            _ => ProfilesAction::None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn two() -> Profiles {
        let mut ps = Profiles::default();
        ps.add("Sam", true);
        ps
    }

    #[test]
    fn pick_switches_and_add_opens_editor() {
        let ps = two();
        let mut p = ProfilePage::new(&ps);
        assert_eq!(p.focus(), (0, 0));
        p.command(Command::Right, &ps);
        let (_, a) = p.command(Command::Activate, &ps);
        assert_eq!(a, ProfilesAction::Switch(ps.list[1].id.clone()));
        p.command(Command::Right, &ps);
        let (_, a) = p.command(Command::Activate, &ps);
        assert_eq!(a, ProfilesAction::EditName(String::new()));
        assert!(p.editor.as_ref().unwrap().name_editing);
    }

    #[test]
    fn editor_grid_keeps_column_and_saves() {
        let ps = two();
        let mut p = ProfilePage::new(&ps);
        p.command(Command::Down, &ps);
        p.command(Command::Activate, &ps); // Manage on
        p.command(Command::Up, &ps);
        p.command(Command::Activate, &ps); // edit "Me"
        assert_eq!(p.focus(), (PICS, 0));
        p.command(Command::Right, &ps);
        p.command(Command::Right, &ps);
        p.command(Command::Activate, &ps);
        p.command(Command::Down, &ps);
        p.command(Command::Down, &ps);
        assert_eq!(p.focus(), (COLOURS, 2));
        p.command(Command::Activate, &ps);
        p.command(Command::Down, &ps); // no kids lane for main: buttons
        assert_eq!(p.focus().0, BUTTONS);
        let a = p.click(BUTTONS, 0, &ps);
        assert_eq!(
            a,
            ProfilesAction::Save(Edit {
                id: Some(MAIN_PROFILE.into()),
                icon: Some(1),
                color: 2,
                kids: false,
            })
        );
    }
}
