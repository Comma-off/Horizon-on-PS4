//! The PS4's own on-screen keyboard (`libSceImeDialog`), which the system draws over the game.

use horizon_client_input::gamepad::system_keyboard::{Answer, Request, SystemKeyboard};
use std::sync::atomic::{AtomicU8, Ordering::Relaxed};

/// The most UTF-16 units the system takes.
const MAX: usize = 2048;

const SHUT: u8 = 0;
const OPEN: u8 = 1;
/// Told to go away, and not gone yet.
const CLOSING: u8 = 2;
/// Gone, with the button that closed it perhaps still held: it isn't for the game.
const RELEASING: u8 = 3;
static STATE: AtomicU8 = AtomicU8::new(SHUT);

#[cfg(target_vendor = "sony")]
unsafe extern "C" {
    fn horizon_ps4_ime_open(user: u32, text: *const u16, max_length: u32, lines: i32) -> i32;
    fn horizon_ps4_ime_poll(text: *mut *const u16) -> i32;
    fn horizon_ps4_ime_close();
}

pub struct OrbisKeyboard;
pub static ORBIS: OrbisKeyboard = OrbisKeyboard;

/// `text` for the system, ending in 0; None when it is longer than the keyboard takes, which would
/// cut it.
fn to_system(text: &str) -> Option<Vec<u16>> {
    let units: Vec<u16> = text.encode_utf16().take_while(|unit| *unit != 0).chain([0]).collect();
    (units.len() <= MAX + 1).then_some(units)
}

fn from_system(units: &[u16]) -> String {
    let text = units.split(|unit| *unit == 0).next().unwrap_or_default();
    String::from_utf16_lossy(text).replace("\r\n", "\n").replace('\r', "\n")
}

/// Whether the pad is the keyboard's, with `held` telling whether a button is down.
pub fn takes_pad(held: bool) -> bool {
    match STATE.load(Relaxed) {
        SHUT => false,
        RELEASING if !held => {
            STATE.store(SHUT, Relaxed);
            true
        }
        CLOSING => {
            ask();
            true
        }
        _ => true,
    }
}

/// What the system says of the open keyboard.
fn ask() -> Answer {
    #[cfg(target_vendor = "sony")]
    {
        let mut text = std::ptr::null();
        let answer = match unsafe { horizon_ps4_ime_poll(&mut text) } {
            0 => return Answer::Typing,
            1 if !text.is_null() => {
                // The shim's buffer, always ending in 0.
                let units = unsafe { std::slice::from_raw_parts(text, MAX + 1) };
                Answer::Done(from_system(units))
            }
            _ => Answer::Closed,
        };
        STATE.store(RELEASING, Relaxed);
        answer
    }
    #[cfg(not(target_vendor = "sony"))]
    {
        let _ = from_system;
        STATE.store(SHUT, Relaxed);
        Answer::Closed
    }
}

impl SystemKeyboard for OrbisKeyboard {
    fn open(&self, request: &Request<'_>) -> bool {
        let Some(text) = to_system(request.text) else {
            return false;
        };
        if STATE.load(Relaxed) == OPEN || STATE.load(Relaxed) == CLOSING {
            return false;
        }
        let max = request.max_length.max(text.len() - 1).clamp(1, MAX) as u32;
        #[cfg(target_vendor = "sony")]
        let opened = {
            let user = crate::USER_ID.load(Relaxed) as u32;
            unsafe { horizon_ps4_ime_open(user, text.as_ptr(), max, request.lines.into()) == 0 }
        };
        #[cfg(not(target_vendor = "sony"))]
        let opened = {
            let _ = max;
            false
        };
        if opened {
            STATE.store(OPEN, Relaxed);
        }
        opened
    }

    fn poll(&self) -> Answer {
        match STATE.load(Relaxed) {
            OPEN => ask(),
            _ => Answer::Closed,
        }
    }

    fn close(&self) {
        if STATE.load(Relaxed) == OPEN {
            #[cfg(target_vendor = "sony")]
            unsafe {
                horizon_ps4_ime_close();
            }
            STATE.store(CLOSING, Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_goes_to_the_system_and_back() {
        let units = to_system("a\u{1f600}é").unwrap();
        assert_eq!(units, [0x61, 0xd83d, 0xde00, 0xe9, 0]);
        let mut buffer = units.clone();
        buffer.extend([0x62, 0x63]);
        assert_eq!(from_system(&buffer), "a\u{1f600}é", "nothing after its end");
        assert_eq!(from_system(&[0x61, 0x0d, 0x0a, 0x62, 0x0d, 0x63]), "a\nb\nc");
        assert!(to_system(&"a".repeat(MAX)).is_some());
        assert!(to_system(&"a".repeat(MAX + 1)).is_none());
    }

    #[test]
    fn the_button_that_closed_it_is_not_the_games() {
        STATE.store(RELEASING, Relaxed);
        assert!(takes_pad(true));
        assert!(takes_pad(false), "the frame of the release");
        assert!(!takes_pad(true), "the next press");
    }
}
