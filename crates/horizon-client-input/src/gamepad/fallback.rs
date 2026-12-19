//! The engine's extension point for a fallback pad backend (docs/layers.md).
//
//! A platform crate implements [`FallbackBackend`] and [`register`]s it before the game
//! runs; the engine's pad code reads it through [`backend`]. With none registered,
//! the engine has no fallback and reads only gilrs' pads.

use horizon_hooks::input::Slot;

use super::PadState;

/// A pad backend the engine can fall back to when gilrs lists a pad but never feeds it
/// events. The platform implements it; the engine reads it.
pub trait FallbackBackend: Sync {
    /// The first available pad's state and name, or `None` if none reports one.
    fn poll(&self) -> Option<(PadState, Option<String>)>;
    /// The one log line when the fallback takes over, naming the controller it reads.
    fn log_adopted(&self, name: Option<&str>);
    /// Drives the pad's motors, `0.0..=1.0` each, for `millis` (the backend stops them on a
    /// later [`Self::poll`]); `(0.0, 0.0)` stops them now. A backend without motors keeps the
    /// default, which does nothing.
    fn rumble(&self, strong: f32, weak: f32, millis: u32) {
        let _ = (strong, weak, millis);
    }
}

static BACKEND: Slot<dyn FallbackBackend> = Slot::new();

/// Registers the fallback backend, before the game runs (as `horizon_hooks::register`).
/// The first one registered is used.
pub fn register(backend: &'static dyn FallbackBackend) -> Result<(), horizon_hooks::TooLate> {
    BACKEND.register(backend)
}

/// The registered fallback backend, `None` with none.
pub fn backend() -> Option<&'static dyn FallbackBackend> {
    BACKEND.get()
}
