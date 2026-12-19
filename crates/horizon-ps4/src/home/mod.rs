//! The launcher's home screen, shown before the game opens its window: Play, Mods and Account,
//! worked with the pad. Settings are the game's own menus' job.

pub mod canvas;
pub mod mods;

use crate::setup::first_start::Key;
use canvas::{Canvas, Colour, Face, HEIGHT, WIDTH};
use mods::Mod;
use std::path::{Path, PathBuf};

const DEEP: Colour = 0x07302f;
const TILE: Colour = 0x0b5c5a;
const LINE: Colour = 0xff6b4a;
const PAPER: Colour = 0xf3fff6;
const SOFT: Colour = 0xa9d6c8;
/// Behind the selected row.
const PLATE: Colour = 0x0f6f6a;

const LEFT: f32 = 128.0;
/// The horizon line's top on the home page.
const HORIZON: f32 = 800.0;
/// Rows that fit on a page under its title.
const ROWS: usize = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Home,
    Mods,
    Account,
}

/// What a button press asks of the caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Stay,
    Play,
    SignIn,
    SignOut,
    Quit,
}

pub struct Home {
    dir: PathBuf,
    pub page: Page,
    row: usize,
    mods: Vec<Mod>,
    account: Option<String>,
    /// Whether this build has an app ID to sign in with.
    can_sign_in: bool,
    /// What went wrong with the last change.
    problem: Option<String>,
}

const MENU: [&str; 4] = ["Play", "Mods", "Account", "Close"];

impl Home {
    pub fn new(dir: &Path, account: Option<String>, can_sign_in: bool) -> Self {
        Self {
            dir: dir.into(),
            page: Page::Home,
            row: 0,
            mods: mods::installed(dir),
            account,
            can_sign_in,
            problem: None,
        }
    }

    pub fn set_account(&mut self, account: Option<String>) {
        self.account = account;
    }

    fn rows(&self) -> usize {
        match self.page {
            Page::Home => MENU.len(),
            Page::Mods => self.mods.len(),
            Page::Account => usize::from(self.account.is_some() || self.can_sign_in),
        }
    }

    pub fn press(&mut self, key: Key) -> Event {
        self.problem = None;
        match key {
            Key::Up => self.row = self.row.saturating_sub(1),
            Key::Down => self.row = (self.row + 1).min(self.rows().saturating_sub(1)),
            Key::Back if self.page != Page::Home => {
                self.row = if self.page == Page::Mods { 1 } else { 2 };
                self.page = Page::Home;
            }
            Key::Back => {}
            Key::Confirm => return self.confirm(),
        }
        Event::Stay
    }

    fn confirm(&mut self) -> Event {
        match (self.page, self.row) {
            (Page::Home, 0) => return Event::Play,
            (Page::Home, 3) => return Event::Quit,
            (Page::Home, row) => {
                self.page = [Page::Mods, Page::Account][row - 1];
                self.row = 0;
            }
            (Page::Mods, row) => {
                if let Some(Mod { id: Some(id), on, .. }) = self.mods.get_mut(row) {
                    match mods::switch(&self.dir, id, !*on) {
                        Ok(()) => *on = !*on,
                        Err(e) => self.problem = Some(e),
                    }
                }
            }
            (Page::Account, _) if self.account.is_some() => return Event::SignOut,
            (Page::Account, _) if self.can_sign_in => return Event::SignIn,
            (Page::Account, _) => {}
        }
        Event::Stay
    }

    pub fn draw(&self, c: &mut Canvas) {
        c.gradient(TILE, DEEP);
        match self.page {
            Page::Home => self.draw_home(c),
            Page::Mods => self.draw_mods(c),
            Page::Account => self.draw_account(c),
        }
        if let Some(problem) = &self.problem {
            c.text_within(Face::Regular, 30.0, LEFT, 940.0, 1660.0, 0xffb3a1, problem);
        }
    }

    fn draw_home(&self, c: &mut Canvas) {
        signature(c);
        c.text(Face::SemiBold, 104.0, LEFT, 196.0, PAPER, "Horizon on PS4");
        let on = self.mods.iter().filter(|m| m.on).count();
        let details = [
            self.account.as_ref().map_or("Offline".into(), |name| format!("as {name}")),
            match (on, self.mods.len()) {
                (_, 0) => "None installed".into(),
                (on, all) => format!("{on} of {all} on"),
            },
            self.account.clone().unwrap_or("Not signed in".into()),
            String::new(),
        ];
        for (i, (name, detail)) in MENU.iter().zip(details).enumerate() {
            let y = 268.0 + i as f32 * 96.0;
            row(c, y, 880.0, i == self.row, name, &detail);
        }
        let x = hint(c, LEFT, 1000.0, true, "Select");
        let notice = "Not an official Minecraft product. Not approved by or associated with Mojang or Microsoft.";
        let width = c.text_width(Face::Regular, 24.0, notice);
        debug_assert!(x < WIDTH as f32 - LEFT - width);
        c.text(Face::Regular, 24.0, WIDTH as f32 - LEFT - width, 1000.0, SOFT, notice);
    }

    fn draw_mods(&self, c: &mut Canvas) {
        title(c, "Mods");
        if self.mods.is_empty() {
            paragraph(
                c,
                290.0,
                "No mods are installed. Put Horizon mods (.hmod files) in /data/horizon/horizon-mods, \
                 then open Horizon again.",
            );
        }
        // The selected row stays in view.
        let first = self.row.saturating_sub(ROWS - 1);
        for (i, m) in self.mods.iter().enumerate().skip(first).take(ROWS) {
            let y = 230.0 + (i - first) as f32 * 112.0;
            let state = match (&m.id, m.on) {
                (None, _) => "",
                (_, true) => "On",
                (_, false) => "Off",
            };
            row(c, y, 1664.0, i == self.row, &m.name, state);
            c.text_within(Face::Regular, 28.0, LEFT + 32.0, y + 90.0, 1500.0, SOFT, &m.detail);
        }
        let x = match self.mods.get(self.row) {
            Some(Mod { id: Some(_), on, .. }) => {
                hint(c, LEFT, 1000.0, true, if *on { "Turn off" } else { "Turn on" }) + 56.0
            }
            _ => LEFT,
        };
        hint(c, x, 1000.0, false, "Back");
    }

    fn draw_account(&self, c: &mut Canvas) {
        title(c, "Account");
        let (text, action) = match (&self.account, self.can_sign_in) {
            (Some(name), _) => (
                format!("Signed in as {name}. Your sign-in is kept on this console."),
                Some("Sign out"),
            ),
            (None, true) => (
                "Sign in with the Microsoft account that owns Minecraft: Java Edition to play on \
                 online servers with your own name and skin."
                    .into(),
                Some("Sign in with Microsoft"),
            ),
            (None, false) => (
                "Signing in isn't part of this version yet. You can play your own worlds offline."
                    .into(),
                None,
            ),
        };
        let y = paragraph(c, 290.0, &text);
        let mut x = LEFT;
        if let Some(action) = action {
            row(c, y + 24.0, 880.0, true, action, "");
            x = hint(c, x, 1000.0, true, "Select") + 56.0;
        }
        hint(c, x, 1000.0, false, "Back");
    }
}

/// The logo's pillars on a horizon across the whole screen, with their reflection.
fn signature(c: &mut Canvas) {
    for x in [1330.0, 1600.0] {
        c.rect([x, HORIZON - 300.0, 130.0, 300.0], 0.0, PAPER);
        // The ripples: below the line, height, sideways, colour.
        for (below, height, aside, colour) in [
            (54.0, 34.0, 0.0, 0x9fe8cf),
            (100.0, 24.0, 18.0, 0x62c7ac),
            (136.0, 14.0, -14.0, 0x3a9d88),
        ] {
            c.rect([x + aside, HORIZON + below, 130.0, height], 0.0, colour);
        }
    }
    c.rect([0.0, HORIZON, WIDTH as f32, 40.0], 0.0, LINE);
}

fn title(c: &mut Canvas, text: &str) {
    c.text(Face::SemiBold, 88.0, LEFT, 172.0, PAPER, text);
}

/// Wrapped text from `y`, and where the next thing goes.
fn paragraph(c: &mut Canvas, y: f32, text: &str) -> f32 {
    let lines = c.wrapped(Face::Regular, 36.0, 1240.0, text);
    lines.iter().fold(y, |y, line| {
        c.text(Face::Regular, 36.0, LEFT, y, SOFT, line);
        y + 54.0
    })
}

/// A row of a list: what it is, and its value at the right.
fn row(c: &mut Canvas, y: f32, width: f32, selected: bool, name: &str, value: &str) {
    if selected {
        c.rect([LEFT, y, width, 84.0], 12.0, PLATE);
    }
    let baseline = y + if width > 1600.0 { 50.0 } else { 58.0 };
    let (face, colour) = if selected { (Face::SemiBold, PAPER) } else { (Face::Medium, SOFT) };
    let taken = c.text_width(Face::Regular, 34.0, value);
    let colour_of_value = if selected { PAPER } else { SOFT };
    c.text(Face::Regular, 34.0, LEFT + width - 32.0 - taken, baseline, colour_of_value, value);
    c.text_within(face, 48.0, LEFT + 32.0, baseline, width - taken - 110.0, colour, name);
}

/// A button and what it does, and where that ends.
fn hint(c: &mut Canvas, x: f32, baseline: f32, cross: bool, text: &str) -> f32 {
    if cross {
        c.cross_button(x, baseline - 25.0, 26.0, PAPER);
    } else {
        c.circle_button(x, baseline - 26.0, 28.0, PAPER);
    }
    c.text(Face::Regular, 32.0, x + 42.0, baseline, SOFT, text)
}

fn capital(text: &str) -> String {
    let mut letters = text.chars();
    letters.next().map_or(String::new(), |c| c.to_uppercase().chain(letters).collect())
}

/// A page of the setup: `Cross: ` and `Circle: ` lines get their button, and lines set in with
/// spaces (the code and its address) are large.
pub fn draw_page(c: &mut Canvas, heading: &str, lines: &[&str]) {
    c.gradient(TILE, DEEP);
    title(c, heading);
    let mut y = 290.0;
    for line in lines {
        if let Some(text) = line.strip_prefix("Cross: ") {
            hint(c, LEFT, y, true, &capital(text));
            y += 60.0;
        } else if let Some(text) = line.strip_prefix("Circle: ") {
            hint(c, LEFT, y, false, &capital(text));
            y += 60.0;
        } else if line.starts_with("   ") {
            c.text(Face::Mono, 60.0, LEFT + 42.0, y + 20.0, PAPER, line.trim());
            y += 84.0;
        } else if line.is_empty() {
            y += 24.0;
        } else {
            y = paragraph(c, y, line);
        }
    }
    c.rect([0.0, HEIGHT as f32 - 20.0, WIDTH as f32, 20.0], 0.0, LINE);
}

#[cfg(test)]
mod tests;
