//! The engine's extension point for the system's own on-screen keyboard (docs/layers.md): a
//! console's, which edits a whole text over the game and hands it back.
//!
//! A platform crate implements [`SystemKeyboard`] and [`register`]s it before the game runs.

use horizon_hooks::input::Slot;

use super::TextKeyboard;

/// What the keyboard edits.
#[derive(Clone, Debug, PartialEq)]
pub struct Request<'a> {
    /// The text to start from.
    pub text: &'a str,
    /// The most UTF-16 units the field takes.
    pub max_length: usize,
    /// Enter makes a new line.
    pub lines: bool,
}

/// What became of the keyboard since it opened.
#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    Typing,
    Done(String),
    /// Closed without a text.
    Closed,
}

pub trait SystemKeyboard: Sync {
    /// Opens the keyboard. False when it can't: the game's own opens instead.
    fn open(&self, request: &Request<'_>) -> bool;
    /// Asked each frame while it is open.
    fn poll(&self) -> Answer;
    /// Takes it away: the field is gone.
    fn close(&self);
}

static KEYBOARD: Slot<dyn SystemKeyboard> = Slot::new();

/// Registers the system's keyboard, before the game runs (as `horizon_hooks::register`).
/// The first one registered is used.
pub fn register(keyboard: &'static dyn SystemKeyboard) -> Result<(), horizon_hooks::TooLate> {
    KEYBOARD.register(keyboard)
}

/// The system's keyboard, unless there is none or the player chose another.
pub fn keyboard(choice: TextKeyboard) -> Option<&'static dyn SystemKeyboard> {
    KEYBOARD.get().filter(|_| choice == TextKeyboard::Auto)
}
