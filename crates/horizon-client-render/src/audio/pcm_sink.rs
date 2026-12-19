//! The engine's extension point for a platform PCM output (docs/layers.md).
//!
//! A build without the `audio` feature has no cpal. A platform crate whose OS has its own
//! blocking audio port (the PS4's `SceAudioOut`) implements [`PcmSink`] and [`register`]s it
//! before the game runs; the mixer then feeds it from a thread of its own. With none
//! registered, such a build stays silent, as before.

use horizon_hooks::input::Slot;

/// Opens the platform's output port.
pub trait PcmSink: Sync {
    /// Opens a port that takes `frames` interleaved frames per [`PcmPort::write`].
    fn open(&self, frames: usize) -> Result<Box<dyn PcmPort>, String>;
}

/// An open output port. Dropping it closes the port.
pub trait PcmPort: Send {
    /// The device name settings and captures show.
    fn name(&self) -> String;
    /// Frames per second.
    fn rate(&self) -> u32;
    /// Interleaved channels per frame.
    fn channels(&self) -> u16;
    /// Plays one grain of `frames * channels` interleaved samples in `-1.0..=1.0`, blocking
    /// until the port has room for it.
    fn write(&mut self, samples: &[f32]) -> Result<(), String>;
}

static SINK: Slot<dyn PcmSink> = Slot::new();

/// Registers the platform's output, before the game runs. The first one registered is used.
pub fn register(sink: &'static dyn PcmSink) -> Result<(), horizon_hooks::TooLate> {
    SINK.register(sink)
}

/// The registered output, `None` with none.
pub fn sink() -> Option<&'static dyn PcmSink> {
    SINK.get()
}
