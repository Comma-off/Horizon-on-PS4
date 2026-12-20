/// At the reporter's measured ceiling of about 1.8 KB per frame, 128 MiB
/// covers about 70k plain frames, including Java's deepest reported 59k case.
#[cfg(not(target_vendor = "sony"))]
pub const GUEST_STACK_BYTES: usize = 128 * 1024 * 1024;
/// On the PS4 guests run on an interpreter with a stack of its own, this large, in the heap. The
/// host's threads are sized from this too, and their memory is committed at once there.
#[cfg(target_vendor = "sony")]
pub const GUEST_STACK_BYTES: usize = 8 * 1024 * 1024;
/// Room for Rust host frames below the guest and synchronous host imports above it.
pub const HOST_HEADROOM: usize = 8 * 1024 * 1024;
