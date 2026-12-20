//! PlayStation 4 (Orbis OS) hardware integration layer for Horizon-on-PS4:
//! - Storage layout (`/data/horizon`, `/mnt/usb0/horizon`, `/mnt/usb1/horizon`, `/app0`)
//! - DualShock 4 (`libScePad`) controller backend (`FallbackBackend`), rumble, and RGB lightbar
//! - System On-Screen Keyboard (`libSceImeDialog`) trigger & polling
//! - Audio output (`libSceAudioOut`) 48,000 Hz 16-bit stereo PCM helper
//! - System notifications (`sceKernelSendNotificationRequest`) and clean exit
//!   (`sceSystemServiceLoadExec`)
//! - First start: Microsoft sign-in and the player's own game files from Mojang ([`setup`])

pub mod home;
pub mod setup;

use horizon_client_input::gamepad::{self, Button, PadState};
#[cfg(target_vendor = "sony")]
use horizon_client_render::audio::pcm_sink::{self, PcmPort, PcmSink};
#[cfg(target_vendor = "sony")]
use std::ffi::CString;
use std::path::{Path, PathBuf};
#[cfg(target_vendor = "sony")]
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::Once;

/// Persistent read/write game directory on jailbroken PS4 internal HDD.
pub const PS4_DATA_ROOT: &str = "/data/horizon";
/// Read-only mounted package root.
pub const PS4_APP0_ROOT: &str = "/app0";
/// Removable USB drives checked for imported facts archives, mods, or worlds.
pub const PS4_USB_ROOTS: [&str; 2] = ["/mnt/usb0/horizon", "/mnt/usb1/horizon"];

// Exact OpenOrbis `OrbisPadButtonDataOffset` bitmasks (`orbis/_types/pad.h`)
pub const ORBIS_PAD_BUTTON_L3: u32 = 0x0002;
pub const ORBIS_PAD_BUTTON_R3: u32 = 0x0004;
pub const ORBIS_PAD_BUTTON_OPTIONS: u32 = 0x0008;
pub const ORBIS_PAD_BUTTON_UP: u32 = 0x0010;
pub const ORBIS_PAD_BUTTON_RIGHT: u32 = 0x0020;
pub const ORBIS_PAD_BUTTON_DOWN: u32 = 0x0040;
pub const ORBIS_PAD_BUTTON_LEFT: u32 = 0x0080;
pub const ORBIS_PAD_BUTTON_L2: u32 = 0x0100;
pub const ORBIS_PAD_BUTTON_R2: u32 = 0x0200;
pub const ORBIS_PAD_BUTTON_L1: u32 = 0x0400;
pub const ORBIS_PAD_BUTTON_R1: u32 = 0x0800;
pub const ORBIS_PAD_BUTTON_TRIANGLE: u32 = 0x1000;
pub const ORBIS_PAD_BUTTON_CIRCLE: u32 = 0x2000;
pub const ORBIS_PAD_BUTTON_CROSS: u32 = 0x4000;
pub const ORBIS_PAD_BUTTON_SQUARE: u32 = 0x8000;
pub const ORBIS_PAD_BUTTON_TOUCH_PAD: u32 = 0x0010_0000;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RawPs4PadState {
    pub buttons: u32,
    pub lx: u8,
    pub ly: u8,
    pub rx: u8,
    pub ry: u8,
    pub l2: u8,
    pub r2: u8,
    pub touch_points: u8,
    pub touch_x: u16,
    pub touch_y: u16,
    pub connected: u8,
}

#[cfg(target_vendor = "sony")]
unsafe extern "C" {
    fn horizon_ps4_game_start();
    fn horizon_ps4_early_init(out_user_id: *mut i32) -> i32;
    fn horizon_ps4_notify(msg: *const core::ffi::c_char);
    fn horizon_ps4_exit(code: i32) -> !;
    fn horizon_ps4_pad_open(user_id: i32) -> i32;
    fn horizon_ps4_pad_read(handle: i32, out: *mut RawPs4PadState) -> i32;
    fn horizon_ps4_pad_set_lightbar(handle: i32, r: u8, g: u8, b: u8) -> i32;
    fn horizon_ps4_pad_set_vibration(handle: i32, large_motor: u8, small_motor: u8) -> i32;
    fn horizon_ps4_log(line: *const core::ffi::c_char);
    fn horizon_ps4_picture(pixels: *const u32);
    fn horizon_ps4_audio_open(samples_per_grain: i32) -> i32;
    fn horizon_ps4_audio_output(handle: i32, pcm_stereo: *const i16) -> i32;
    fn horizon_ps4_audio_close(handle: i32);
    fn horizon_ps4_ime_open(
        user_id: u32,
        title: *const core::ffi::c_char,
        initial_text: *const core::ffi::c_char,
        max_len: u32,
    ) -> i32;
}

#[cfg(target_vendor = "sony")]
static USER_ID: AtomicI32 = AtomicI32::new(1);
#[cfg(target_vendor = "sony")]
static PAD_HANDLE: AtomicI32 = AtomicI32::new(-1);
static INIT_ONCE: Once = Once::new();

/// Convert an 8-bit unsigned DualShock 4 stick axis (`0..=255`, center `128`) into `-1.0..=1.0`.
/// When `invert` is true (vertical Y axes on DS4, where `0` is up and `255` is down), up becomes
/// `+1.0`.
#[inline]
pub fn normalize_stick_axis(raw: u8, invert: bool) -> f32 {
    let centered = (f32::from(raw) - 127.5) / 127.5;
    let val = if invert { -centered } else { centered };
    val.clamp(-1.0, 1.0)
}

/// Convert an 8-bit unsigned DualShock 4 trigger (`0..=255`) into `0.0..=1.0`.
#[inline]
pub fn normalize_trigger(raw: u8, digital_fallback: bool) -> f32 {
    let analog = (f32::from(raw) / 255.0).clamp(0.0, 1.0);
    if analog > 0.02 {
        analog
    } else if digital_fallback {
        1.0
    } else {
        0.0
    }
}

/// Map a raw `OrbisPadData` snapshot into Horizon's engine `PadState`.
pub fn map_raw_pad_state(raw: &RawPs4PadState) -> PadState {
    let mut state = PadState::default();
    let b = raw.buttons;
    for (button, mask) in [
        (Button::South, ORBIS_PAD_BUTTON_CROSS),
        (Button::East, ORBIS_PAD_BUTTON_CIRCLE),
        (Button::West, ORBIS_PAD_BUTTON_SQUARE),
        (Button::North, ORBIS_PAD_BUTTON_TRIANGLE),
        (Button::LeftBumper, ORBIS_PAD_BUTTON_L1),
        (Button::RightBumper, ORBIS_PAD_BUTTON_R1),
        (Button::LeftStick, ORBIS_PAD_BUTTON_L3),
        (Button::RightStick, ORBIS_PAD_BUTTON_R3),
        (Button::Start, ORBIS_PAD_BUTTON_OPTIONS),
        (Button::Select, ORBIS_PAD_BUTTON_TOUCH_PAD),
        (Button::DPadUp, ORBIS_PAD_BUTTON_UP),
        (Button::DPadDown, ORBIS_PAD_BUTTON_DOWN),
        (Button::DPadLeft, ORBIS_PAD_BUTTON_LEFT),
        (Button::DPadRight, ORBIS_PAD_BUTTON_RIGHT),
    ] {
        state.set(button, (b & mask) != 0);
    }
    state.left = [
        normalize_stick_axis(raw.lx, false),
        normalize_stick_axis(raw.ly, true),
    ];
    state.right = [
        normalize_stick_axis(raw.rx, false),
        normalize_stick_axis(raw.ry, true),
    ];
    state.triggers = [
        normalize_trigger(raw.l2, (b & ORBIS_PAD_BUTTON_L2) != 0),
        normalize_trigger(raw.r2, (b & ORBIS_PAD_BUTTON_R2) != 0),
    ];
    state
}

/// DualShock 4 backend registered into `horizon_client_input::gamepad::fallback`.
pub struct DualShock4Backend;

pub static DUALSHOCK4_BACKEND: DualShock4Backend = DualShock4Backend;

/// When the motors started by [`DualShock4Backend::rumble`] stop, as `Instant` millis since
/// [`init`]; `0` while they are still.
static RUMBLE_UNTIL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static EPOCH: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

fn now_millis() -> u64 {
    EPOCH.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64
}

/// A `0.0..=1.0` motor strength as the DualShock 4's `0..=255`.
pub fn motor_level(strength: f32) -> u8 {
    (strength.clamp(0.0, 1.0) * 255.0).round() as u8
}

impl gamepad::fallback::FallbackBackend for DualShock4Backend {
    fn rumble(&self, strong: f32, weak: f32, millis: u32) {
        let (large, small) = (motor_level(strong), motor_level(weak));
        let until = if (large, small) == (0, 0) {
            0
        } else {
            now_millis() + u64::from(millis.max(1))
        };
        RUMBLE_UNTIL.store(until, std::sync::atomic::Ordering::Relaxed);
        set_vibration(large, small);
    }

    fn poll(&self) -> Option<(PadState, Option<String>)> {
        let until = RUMBLE_UNTIL.load(std::sync::atomic::Ordering::Relaxed);
        if until != 0 && now_millis() >= until {
            RUMBLE_UNTIL.store(0, std::sync::atomic::Ordering::Relaxed);
            set_vibration(0, 0);
        }
        #[cfg(target_vendor = "sony")]
        {
            let handle = ensure_pad_open();
            if handle < 0 {
                return None;
            }
            let mut raw = RawPs4PadState {
                lx: 128,
                ly: 128,
                rx: 128,
                ry: 128,
                ..Default::default()
            };
            let rc = unsafe { horizon_ps4_pad_read(handle, &mut raw) };
            if rc == 0 && raw.connected != 0 {
                return Some((
                    map_raw_pad_state(&raw),
                    Some("Sony DualShock 4 (ScePad)".to_owned()),
                ));
            }
            None
        }
        #[cfg(not(target_vendor = "sony"))]
        {
            None
        }
    }

    fn log_adopted(&self, name: Option<&str>) {
        log::info!(
            "Horizon-PS4: adopted native DualShock 4 controller ({})",
            name.unwrap_or("ScePad")
        );
    }
}

#[cfg(target_vendor = "sony")]
fn ensure_pad_open() -> i32 {
    let current = PAD_HANDLE.load(Ordering::Relaxed);
    if current >= 0 {
        return current;
    }
    let uid = USER_ID.load(Ordering::Relaxed);
    let opened = unsafe { horizon_ps4_pad_open(uid) };
    if opened >= 0 {
        PAD_HANDLE.store(opened, Ordering::Relaxed);
        // Horizon cobalt-indigo sunrise lightbar accent
        let _ = unsafe { horizon_ps4_pad_set_lightbar(opened, 45, 110, 245) };
    }
    opened
}

/// Before `main`: what the game prints goes to `/data/horizon/logs/game.txt` and onto the screen,
/// until it opens the display and again when it crashes or ends with an error.
#[cfg(target_vendor = "sony")]
extern "C" fn before_main() {
    unsafe { horizon_ps4_game_start() }
}

#[cfg(target_vendor = "sony")]
#[used]
#[unsafe(link_section = ".init_array")]
static BEFORE_MAIN: extern "C" fn() = before_main;

/// Initialize the PS4 runtime: the `/data/horizon` folders, the sound output and the DualShock 4
/// backend.
pub fn init() {
    INIT_ONCE.call_once(|| {
        #[cfg(target_vendor = "sony")]
        {
            let mut uid = 1i32;
            unsafe {
                horizon_ps4_early_init(&mut uid);
            }
            USER_ID.store(uid, Ordering::Relaxed);
            let _ = ensure_pad_open();
            let _ = pcm_sink::register(&SCE_AUDIO_OUT);
        }
        let _ = now_millis();
        let _ = gamepad::fallback::register(&DUALSHOCK4_BACKEND);
    });
}

/// Set DualShock 4 vibration motor intensities (`0..=255`).
pub fn set_vibration(large_motor: u8, small_motor: u8) {
    #[cfg(target_vendor = "sony")]
    {
        let handle = ensure_pad_open();
        if handle >= 0 {
            let _ = unsafe { horizon_ps4_pad_set_vibration(handle, large_motor, small_motor) };
        }
    }
    #[cfg(not(target_vendor = "sony"))]
    {
        let _ = (large_motor, small_motor);
    }
}

/// Set DualShock 4 RGB lightbar color (`0..=255`).
pub fn set_lightbar(r: u8, g: u8, b: u8) {
    #[cfg(target_vendor = "sony")]
    {
        let handle = ensure_pad_open();
        if handle >= 0 {
            let _ = unsafe { horizon_ps4_pad_set_lightbar(handle, r, g, b) };
        }
    }
    #[cfg(not(target_vendor = "sony"))]
    {
        let _ = (r, g, b);
    }
}

/// Display a native PS4 top-left corner system toast notification.
pub fn notify(message: &str) {
    #[cfg(target_vendor = "sony")]
    if let Ok(cstr) = CString::new(message) {
        unsafe {
            horizon_ps4_notify(cstr.as_ptr());
        }
    }
    #[cfg(not(target_vendor = "sony"))]
    log::info!("[PS4 Toast] {message}");
}

/// Open the PS4 system On-Screen Keyboard (`SceImeDialog`).
pub fn open_ime(title: &str, initial_text: &str, max_len: u32) -> bool {
    #[cfg(target_vendor = "sony")]
    {
        let uid = USER_ID.load(Ordering::Relaxed).max(1) as u32;
        let Ok(c_title) = CString::new(title) else {
            return false;
        };
        let Ok(c_init) = CString::new(initial_text) else {
            return false;
        };
        unsafe { horizon_ps4_ime_open(uid, c_title.as_ptr(), c_init.as_ptr(), max_len) == 0 }
    }
    #[cfg(not(target_vendor = "sony"))]
    {
        let _ = (title, initial_text, max_len);
        false
    }
}

/// Terminate the PS4 process cleanly via `sceSystemServiceLoadExec("exit", NULL)`.
pub fn exit_cleanly(code: i32) -> ! {
    #[cfg(target_vendor = "sony")]
    unsafe {
        horizon_ps4_exit(code)
    }
    #[cfg(not(target_vendor = "sony"))]
    std::process::exit(code)
}

/// Resolve the active Horizon game data directory (`/data/horizon` on PS4, or the `HORIZON_HOME`
/// override).
pub fn data_dir() -> PathBuf {
    if let Some(home) = std::env::var_os("HORIZON_HOME") {
        return PathBuf::from(home);
    }
    #[cfg(target_vendor = "sony")]
    {
        PathBuf::from(PS4_DATA_ROOT)
    }
    #[cfg(not(target_vendor = "sony"))]
    {
        std::env::temp_dir().join("horizon-ps4-dev")
    }
}

/// Turns the pad's state into key presses: one when a button goes down, and more while a
/// direction is held.
#[derive(Default)]
pub struct PadKeys {
    /// What is down, and when it counts again.
    held: Option<(setup::first_start::Key, u64)>,
    started: bool,
}

impl PadKeys {
    const FIRST_REPEAT: u64 = 400;
    const REPEAT: u64 = 130;

    pub fn read(&mut self, state: &PadState, now: u64) -> Option<setup::first_start::Key> {
        use setup::first_start::Key;
        let y = state.left[1];
        let down = [
            (Key::Back, state.held(Button::East)),
            (Key::Confirm, state.held(Button::South)),
            (Key::Up, state.held(Button::DPadUp) || y > 0.6),
            (Key::Down, state.held(Button::DPadDown) || y < -0.6),
        ];
        let key = down.into_iter().find_map(|(key, down)| down.then_some(key));
        // A button held since before the launcher opened was meant for something else.
        let first = !std::mem::replace(&mut self.started, true);
        match (key, self.held) {
            (None, _) => {
                self.held = None;
                None
            }
            (Some(key), Some((held, again))) if key == held => {
                let repeats = !matches!(key, Key::Confirm | Key::Back);
                (repeats && now >= again).then(|| {
                    self.held = Some((key, now + Self::REPEAT));
                    key
                })
            }
            (Some(key), _) => {
                self.held = Some((key, now + Self::FIRST_REPEAT));
                (!first).then_some(key)
            }
        }
    }
}

/// The launcher's screen and the pad, until the game opens its window.
#[cfg(target_vendor = "sony")]
struct StartScreen {
    canvas: std::cell::RefCell<home::canvas::Canvas>,
    keys: std::cell::RefCell<PadKeys>,
}

#[cfg(target_vendor = "sony")]
impl StartScreen {
    fn show(&self, draw: impl FnOnce(&mut home::canvas::Canvas)) {
        let mut canvas = self.canvas.borrow_mut();
        draw(&mut canvas);
        unsafe { horizon_ps4_picture(canvas.pixels.as_ptr()) }
    }
}

#[cfg(target_vendor = "sony")]
impl setup::first_start::Ui for StartScreen {
    fn page(&self, title: &str, lines: &[&str]) {
        self.show(|canvas| home::draw_page(canvas, title, lines));
    }

    fn key(&self) -> Option<setup::first_start::Key> {
        use gamepad::fallback::FallbackBackend;
        let (state, _) = DUALSHOCK4_BACKEND.poll()?;
        self.keys.borrow_mut().read(&state, now_millis())
    }

    fn note(&self, line: &str) {
        note(line);
    }
}

/// A line for the console's log, also before the game's own log is open.
#[cfg(target_vendor = "sony")]
fn note(line: &str) {
    if let Ok(line) = CString::new(line) {
        unsafe { horizon_ps4_log(line.as_ptr()) }
    }
}

/// Runs `work` while a page titled `title` shows what it is doing. Circle stops it.
#[cfg(target_vendor = "sony")]
fn with_progress<T: Send>(
    screen: &StartScreen,
    title: &str,
    work: &(
         dyn Fn(&std::sync::atomic::AtomicBool, &(dyn Fn(String) + Sync)) -> Result<T, String> + Sync
     ),
) -> Result<T, String> {
    use setup::first_start::{Ui, in_background};
    let now = std::sync::Mutex::new(String::from("Connecting"));
    let shown = std::cell::RefCell::new(String::new());
    let (result, cancelled) = in_background(
        screen,
        &|cancel| work(cancel, &|step| *now.lock().unwrap_or_else(|e| e.into_inner()) = step),
        &|| {
            let now = now.lock().unwrap_or_else(|e| e.into_inner()).clone();
            if *shown.borrow() != now {
                screen.page(title, &[&now, "", "Circle: stop"]);
                *shown.borrow_mut() = now;
            }
        },
    );
    result.map_err(|e| if cancelled { "Stopped.".into() } else { e })
}

/// Gets the game files if they are missing, shows the home screen, and gives the arguments the
/// game starts with on Play. `None`: the player closed it.
#[cfg(target_vendor = "sony")]
pub fn first_start(
    stores: [&(dyn home::store::Store + Sync); home::store::SOURCES.len()],
) -> Option<Vec<std::ffi::OsString>> {
    use setup::first_start::{Outcome, Setup, Ui};
    let base = data_dir();
    let marked = |dir: &Path| dir.join("horizon-resources.json").is_file();
    let target = prepared_resources_dir(&base);
    let resources = || default_resources_dir(&base, marked);
    let install = |cancel: &std::sync::atomic::AtomicBool,
                   step: &(dyn Fn(setup::Step) + Sync)| {
        let facts = find_external_file(setup::FACTS)
            .ok_or_else(|| format!("This package is missing {}.", setup::FACTS))?;
        let source = setup::fetch::Source::mojang()?;
        let tell = |line: &str| note(&format!("Setup: {line}"));
        setup::install(&source, &facts, &base, &target, cancel, step, &tell)
    };
    let setup = Setup {
        endpoints: setup::msa::Endpoints::live(),
        client_id: setup::msa::client_id(),
        base: &base,
        prepared: &|| marked(&resources()),
        install: &install,
    };
    let screen = StartScreen { canvas: Default::default(), keys: Default::default() };
    if !(setup.prepared)() && setup.run(&screen) == Outcome::Quit {
        return None;
    }
    let mut home = home::Home::new(&base, setup.signed_in_as(), setup.client_id.is_some());
    note("Home screen");
    loop {
        screen.show(|canvas| home.draw(canvas));
        let key = loop {
            if let Some(key) = screen.key() {
                break key;
            }
            std::thread::sleep(std::time::Duration::from_millis(16));
        };
        match home.press(key) {
            home::Event::Stay => {}
            home::Event::Play => {
                if let Outcome::Play { session } = setup.play(&screen) {
                    return Some(launch_args(base.clone(), resources(), session));
                }
            }
            home::Event::Browse => home.offered(with_progress(
                &screen,
                home::store::SOURCES[home.source].0,
                &|cancel, progress| stores[home.source].list(cancel, progress),
            )),
            home::Event::Install => {
                let Some((id, name)) = home.chosen().map(|o| (o.id.clone(), o.name.clone())) else {
                    continue;
                };
                note(&format!("Mods: installing {id}"));
                let store = stores[home.source];
                let done = with_progress(&screen, &name, &|cancel, progress| {
                    store.install(&id, cancel, progress)
                });
                if let Err(e) = &done {
                    note(&format!("Mods: {id} not installed: {e}"));
                }
                home.was_installed(done);
            }
            home::Event::Remove => {
                if let Some(id) = home.chosen().map(|o| o.id.clone()) {
                    note(&format!("Mods: removing {id}"));
                    home.was_removed(stores[home.source].remove(&id));
                }
            }
            home::Event::SignIn => setup.sign_in_now(&screen),
            home::Event::SignOut => setup.sign_out(&screen),
            home::Event::Quit => return None,
        }
        home.set_account(setup.signed_in_as());
    }
}

/// Prepared 26.3 resources directory (`/data/horizon/resources/26.3` on PS4).
pub fn prepared_resources_dir(base: &Path) -> PathBuf {
    base.join("resources").join("26.3")
}

/// Locate an optional file (such as `horizon-facts-26.3.zip` or `msa_client_id.txt`) across
/// `/data/horizon`, `/mnt/usb0/horizon`, `/mnt/usb1/horizon`, and `/app0`.
pub fn find_external_file(filename: &str) -> Option<PathBuf> {
    let mut candidates = vec![data_dir().join(filename)];
    for usb in PS4_USB_ROOTS {
        candidates.push(Path::new(usb).join(filename));
    }
    candidates.push(Path::new(PS4_APP0_ROOT).join("assets").join(filename));
    candidates.into_iter().find(|p| p.is_file())
}

/// The resources folder a console starts with: the first prepared one of the internal drive's,
/// a USB drive's and the package's own, else the internal drive's (where the asset fetcher
/// writes).
pub fn default_resources_dir(base: &Path, is_prepared: impl Fn(&Path) -> bool) -> PathBuf {
    let hdd = prepared_resources_dir(base);
    let mut candidates = vec![hdd.clone()];
    candidates.extend(PS4_USB_ROOTS.iter().map(|usb| prepared_resources_dir(Path::new(usb))));
    candidates.push(Path::new(PS4_APP0_ROOT).join("resources"));
    candidates
        .into_iter()
        .find(|dir| is_prepared(dir))
        .unwrap_or(hdd)
}

/// The arguments the game starts with on a console, which has no command line: its folders,
/// fullscreen at 1080p and, until the player has settings, a render distance the PS4's Jaguar
/// cores keep up with.
pub fn launch_args(
    base: PathBuf,
    resources: PathBuf,
    session: Option<PathBuf>,
) -> Vec<std::ffi::OsString> {
    let mut args: Vec<std::ffi::OsString> = Vec::new();
    if !base.join("options.txt").is_file() {
        args.push("--render-distance".into());
        args.push("6".into());
    }
    for (flag, value) in [
        ("--resources", resources.into_os_string()),
        ("--game-dir", base.clone().into_os_string()),
        ("--home", base.into_os_string()),
        ("--width", "1920".into()),
        ("--height", "1080".into()),
    ] {
        args.push(flag.into());
        args.push(value);
    }
    if let Some(session) = session {
        args.push("--session-file".into());
        args.push(session.into_os_string());
    }
    args.push("--fullscreen".into());
    args
}

/// `libSceAudioOut`'s main port: 48 kHz, 16-bit stereo, fed by the engine's mixer thread.
#[cfg(target_vendor = "sony")]
struct SceAudioOut;
#[cfg(target_vendor = "sony")]
static SCE_AUDIO_OUT: SceAudioOut = SceAudioOut;

#[cfg(target_vendor = "sony")]
impl PcmSink for SceAudioOut {
    fn open(&self, frames: usize) -> Result<Box<dyn PcmPort>, String> {
        let grain = i32::try_from(frames).map_err(|_| format!("{frames} frames is too many"))?;
        let handle = unsafe { horizon_ps4_audio_open(grain) };
        if handle < 0 {
            return Err(format!("sceAudioOutOpen failed ({handle:#x})"));
        }
        Ok(Box::new(SceAudioPort {
            handle,
            pcm: vec![0; frames * 2],
            last: None,
            late: 0,
            worst: std::time::Duration::ZERO,
            grains: 0,
        }))
    }
}

#[cfg(target_vendor = "sony")]
struct SceAudioPort {
    handle: i32,
    pcm: Vec<i16>,
    /// When the last grain was taken, and the grains since the last report that came so long
    /// after the one before that the port ran dry.
    last: Option<std::time::Instant>,
    late: u32,
    worst: std::time::Duration,
    grains: u32,
}

#[cfg(target_vendor = "sony")]
impl SceAudioPort {
    /// Logs, about every 20 seconds, how often the port ran dry: that is heard as a crackle.
    fn note_lateness(&mut self) {
        let now = std::time::Instant::now();
        let grain = std::time::Duration::from_micros(self.pcm.len() as u64 / 2 * 1_000_000 / 48_000);
        if let Some(gap) = self.last.replace(now).map(|last| now - last) {
            self.late += u32::from(gap > grain * 2);
            self.worst = self.worst.max(gap);
        }
        self.grains += 1;
        if grain * self.grains >= std::time::Duration::from_secs(20) {
            if self.late > 0 {
                log::info!(
                    "Sound output: {} of {} grains late, the longest gap {} ms",
                    self.late,
                    self.grains,
                    self.worst.as_millis()
                );
            }
            (self.late, self.grains, self.worst) = (0, 0, std::time::Duration::ZERO);
        }
    }
}

#[cfg(target_vendor = "sony")]
impl PcmPort for SceAudioPort {
    fn name(&self) -> String {
        "PS4 SceAudioOut".to_owned()
    }
    fn rate(&self) -> u32 {
        48_000
    }
    fn channels(&self) -> u16 {
        2
    }
    fn write(&mut self, samples: &[f32]) -> Result<(), String> {
        pcm_from_f32(samples, &mut self.pcm);
        // Blocks until the hardware has taken the previous grain.
        let rc = unsafe { horizon_ps4_audio_output(self.handle, self.pcm.as_ptr()) };
        if rc < 0 {
            return Err(format!("sceAudioOutOutput failed ({rc:#x})"));
        }
        self.note_lateness();
        Ok(())
    }
}

#[cfg(target_vendor = "sony")]
impl Drop for SceAudioPort {
    fn drop(&mut self) {
        unsafe { horizon_ps4_audio_close(self.handle) }
    }
}

/// Mixer samples (`-1.0..=1.0`, clipped) as signed 16-bit PCM.
pub fn pcm_from_f32(samples: &[f32], out: &mut [i16]) {
    for (dst, &sample) in out.iter_mut().zip(samples) {
        *dst = (sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dualshock4_axes_and_buttons_map_accurately() {
        let raw = RawPs4PadState {
            buttons: ORBIS_PAD_BUTTON_CROSS
                | ORBIS_PAD_BUTTON_TRIANGLE
                | ORBIS_PAD_BUTTON_L1
                | ORBIS_PAD_BUTTON_OPTIONS
                | ORBIS_PAD_BUTTON_DPAD_LEFT_ALIAS,
            lx: 255,
            ly: 0, // full up on DS4 -> +1.0 in PadState
            rx: 0,
            ry: 255, // full down on DS4 -> -1.0 in PadState
            l2: 0,
            r2: 255,
            touch_points: 0,
            touch_x: 0,
            touch_y: 0,
            connected: 1,
        };
        let mapped = map_raw_pad_state(&raw);
        assert!(mapped.held(Button::South));
        assert!(mapped.held(Button::North));
        assert!(mapped.held(Button::LeftBumper));
        assert!(mapped.held(Button::Start));
        assert!(mapped.held(Button::DPadLeft));
        assert!(!mapped.held(Button::East));
        assert!((mapped.left[0] - 1.0).abs() < 0.02);
        assert!((mapped.left[1] - 1.0).abs() < 0.02);
        assert!((mapped.right[0] + 1.0).abs() < 0.02);
        assert!((mapped.right[1] + 1.0).abs() < 0.02);
        assert_eq!(mapped.triggers[0], 0.0);
        assert!((mapped.triggers[1] - 1.0).abs() < 0.01);
    }

    const ORBIS_PAD_BUTTON_DPAD_LEFT_ALIAS: u32 = ORBIS_PAD_BUTTON_LEFT;

    #[test]
    fn digital_trigger_fallback_engages_when_analog_is_zero() {
        let raw = RawPs4PadState {
            buttons: ORBIS_PAD_BUTTON_L2,
            lx: 128,
            ly: 128,
            rx: 128,
            ry: 128,
            l2: 0,
            r2: 0,
            ..Default::default()
        };
        let mapped = map_raw_pad_state(&raw);
        assert_eq!(mapped.triggers[0], 1.0);
        assert_eq!(mapped.triggers[1], 0.0);
    }

    #[test]
    fn the_players_render_distance_is_left_alone() {
        let dir = std::env::temp_dir().join(format!("horizon-ps4-args-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let sets_it = || {
            let args = launch_args(dir.clone(), dir.clone(), None);
            args.windows(2).any(|a| a[0] == "--render-distance" && a[1] == "6")
        };
        assert!(sets_it(), "a first start");
        std::fs::write(dir.join("options.txt"), "renderDistance:9\n").unwrap();
        assert!(!sets_it());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_held_direction_repeats_and_a_held_cross_does_not() {
        use setup::first_start::Key;
        let pad = |button: Option<Button>| {
            let mut state = PadState::default();
            if let Some(button) = button {
                state.set(button, true);
            }
            state
        };
        let (cross, down, none) = (pad(Some(Button::South)), pad(Some(Button::DPadDown)), pad(None));
        let mut keys = PadKeys::default();
        // Cross still down from starting the app.
        assert_eq!(keys.read(&cross, 0), None);
        assert_eq!(keys.read(&none, 10), None);
        assert_eq!(keys.read(&cross, 20), Some(Key::Confirm));
        assert_eq!(keys.read(&cross, 5000), None);
        assert_eq!(keys.read(&down, 5010), Some(Key::Down));
        assert_eq!(keys.read(&down, 5300), None);
        assert_eq!(keys.read(&down, 5420), Some(Key::Down));
        assert_eq!(keys.read(&down, 5430), None);
        let mut stick = pad(None);
        stick.left = [0.0, 1.0];
        assert_eq!(keys.read(&stick, 5440), Some(Key::Up));
    }

    #[test]
    fn resources_prefer_the_first_prepared_drive() {
        let base = Path::new("/data/horizon");
        let usb = Path::new("/mnt/usb1/horizon/resources/26.3");
        assert_eq!(default_resources_dir(base, |d| d == usb), usb);
        assert_eq!(
            default_resources_dir(base, |_| false),
            Path::new("/data/horizon/resources/26.3")
        );
    }

    #[test]
    fn pcm_conversion_clips_and_scales() {
        let mut out = [0i16; 4];
        pcm_from_f32(&[1.0, -1.0, 2.0, 0.5], &mut out);
        assert_eq!(out, [32767, -32767, 32767, 16383]);
    }
}
