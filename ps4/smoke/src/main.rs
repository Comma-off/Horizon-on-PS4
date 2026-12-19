//! The first thing to run on a console: checks, one at a time, what the game needs from Rust's
//! `std`, orbis-compat, the shim and Mesa RADV. Each step is written to
//! `/data/horizon/logs/smoke.txt` before it runs, and a crash or a hang is shown on the screen with
//! its step and address (`ps4/shim/horizon_diag.c`).

use core::ffi::{CStr, c_char, c_void};
use std::ffi::CString;
use std::fmt::Debug;
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream, ToSocketAddrs};
use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

unsafe extern "C" {
    fn vkGetInstanceProcAddr(instance: *mut c_void, name: *const c_char) -> *const c_void;
    fn horizon_ps4_early_init(out_user_id: *mut i32) -> i32;
    fn horizon_ps4_diag_start(title: *const c_char, log: *const c_char);
    fn horizon_ps4_stage(name: *const c_char);
    fn horizon_ps4_stage_result(text: *const c_char, ok: i32);
    fn horizon_ps4_dns_error() -> i32;
    fn horizon_ps4_socket_probe(port: i32, out: *mut c_char, size: usize);
    fn sysconf(name: i32) -> i64;
    fn kqueue() -> i32;
    fn kevent(queue: i32, changes: *const Event, change_count: i32, events: *mut Event,
        event_count: i32, timeout: *const [i64; 2]) -> i32;
    fn horizon_ps4_finish(text: *const c_char, ok: i32) -> !;
}

static QUEUE: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(-1);

/// FreeBSD 12's `kevent`, which Rust's network crates use.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Event {
    ident: usize,
    filter: i16,
    flags: u16,
    fflags: u32,
    data: i64,
    udata: usize,
    ext: [u64; 4],
}

type Check = fn() -> Result<String, String>;

#[repr(C)]
struct ApplicationInfo {
    s_type: i32,
    next: *const c_void,
    name: *const c_char,
    version: u32,
    engine: *const c_char,
    engine_version: u32,
    api_version: u32,
}

#[repr(C)]
struct InstanceCreateInfo {
    s_type: i32,
    next: *const c_void,
    flags: u32,
    application: *const ApplicationInfo,
    layer_count: u32,
    layers: *const *const c_char,
    extension_count: u32,
    extensions: *const *const c_char,
}

fn at<E: std::fmt::Display>(step: &'static str) -> impl Fn(E) -> String {
    move |error| format!("{step}: {error}")
}

fn same<T: PartialEq + Debug>(what: &str, got: T, expected: T) -> Result<(), String> {
    if got == expected { Ok(()) } else { Err(format!("{what}: {got:?}, not {expected:?}")) }
}

fn files() -> Result<String, String> {
    let dir = Path::new("/data/horizon/smoke-test");
    let _ = fs::remove_dir_all(dir);
    fs::create_dir_all(dir.join("a/b")).map_err(at("create folders"))?;
    let file = dir.join("hello.txt");
    fs::write(&file, b"horizon").map_err(at("write"))?;
    let read = fs::read(&file).map_err(at("read"))?;
    same("contents", &read[..], &b"horizon"[..])?;
    let info = fs::metadata(&file).map_err(at("information"))?;
    same("size", info.len(), 7)?;
    same("is a file", info.is_file(), true)?;
    let age = info.modified().map_err(at("date"))?.elapsed().unwrap_or_default();
    same("written just now", age < Duration::from_secs(60), true)?;

    let mut append = fs::OpenOptions::new().append(true).open(&file).map_err(at("append"))?;
    append.write_all(b"!").map_err(at("append"))?;
    append.sync_all().map_err(at("sync"))?;
    same("size when open", append.metadata().map_err(at("information"))?.len(), 8)?;
    drop(append);
    fs::rename(&file, dir.join("a/b/moved.txt")).map_err(at("rename"))?;

    let mut listed = Vec::new();
    for entry in fs::read_dir(dir.join("a/b")).map_err(at("list"))? {
        let entry = entry.map_err(at("list"))?;
        listed.push((entry.file_name(), entry.metadata().map_err(at("listed file"))?.len()));
    }
    same("list", listed, vec![("moved.txt".into(), 8)])?;
    let real = fs::canonicalize(dir.join("a/../a/./b")).map_err(at("full path"))?;
    same("full path", real, dir.join("a/b"))?;
    let relative = fs::metadata("smoke-test/a/b/moved.txt").map_err(at("relative path"))?;
    same("relative path", relative.len(), 8)?;
    fs::remove_dir_all(dir).map_err(at("delete folders"))?;
    same("deleted", dir.exists(), false)?;
    Ok("write, read, size, date, append, rename, list, delete".into())
}

fn second_handle() -> Result<String, String> {
    let path = "/data/horizon/smoke-handle.txt";
    let mut file = fs::File::create(path).map_err(at("create"))?;
    let mut copy = file.try_clone().map_err(at("copy"))?;
    file.write_all(b"one ").map_err(at("write"))?;
    copy.write_all(b"two").map_err(at("write through the copy"))?;
    drop((file, copy));
    let read = fs::read(path).map_err(at("read"))?;
    fs::remove_file(path).map_err(at("delete"))?;
    same("contents", &read[..], &b"one two"[..])?;
    Ok("shares its place in the file".into())
}

/// The game's main stack, and as many of its worker threads at once.
fn stacks() -> Result<String, String> {
    #[inline(never)]
    fn deep(left: usize) -> usize {
        let room = std::hint::black_box([left as u8; 4096]);
        if left == 0 { 0 } else { deep(left - 1) + usize::from(room[left % 4096] == left as u8) }
    }
    // 12 MiB of the main stack's 16, then 6 of each thread's 8.
    same("main", horizon_guest_stack::run_main(|| deep(3000)), 3000)?;
    let threads: Vec<_> = (0..16)
        .map(|i| {
            horizon_guest_stack::spawn(format!("stack {i}"), || deep(1500))
                .map_err(|error| format!("thread {i}: {error}"))
        })
        .collect::<Result<_, _>>()?;
    for thread in threads {
        same("thread", thread.join().map_err(|_| "a thread panicked")?, 1500)?;
    }
    Ok("16 MiB, and 16 threads of 8 MiB".into())
}

/// Worlds and logs are locked while they are open.
fn lock() -> Result<String, String> {
    let path = "/data/horizon/smoke-lock.txt";
    let file = fs::File::create(path).map_err(at("create"))?;
    file.try_lock().map_err(|error| format!("lock: {error}"))?;
    let other = fs::File::open(path).map_err(at("open"))?;
    let refused = other.try_lock().is_err();
    file.unlock().map_err(at("unlock"))?;
    fs::remove_file(path).map_err(at("delete"))?;
    same("a second lock refused", refused, true)?;
    Ok("held and released".into())
}

/// Not a failure when missing: says whether the game would find its files.
fn game_files() -> Result<String, String> {
    let mut text = String::new();
    for root in ["/data/horizon", "/mnt/usb0/horizon", "/mnt/usb1/horizon"] {
        let folder = format!("{root}/resources/26.3");
        match fs::read(format!("{folder}/horizon-resources.json")) {
            Ok(_) => {
                let count = fs::read_dir(&folder).map_err(at("list"))?.count();
                return Ok(format!("{count} entries in {folder}"));
            }
            Err(error) => text += &format!("{root}: {}; ", error.raw_os_error().unwrap_or(0)),
        }
    }
    Ok(format!("not found: {}", text.trim_end_matches("; ")))
}

/// What the game's network threads sleep on and wake each other with.
fn events() -> Result<String, String> {
    const EVFILT_USER: i16 = -11;
    const EV_ADD_CLEAR: u16 = 0x21;
    const NOTE_TRIGGER: u32 = 0x0100_0000;
    let event = |flags, fflags| Event { ident: 7, filter: EVFILT_USER, flags, fflags, ..Event::default() };
    let call = |change: &[Event], out: &mut [Event]| {
        let wait = [5i64, 0];
        let got = unsafe {
            kevent(QUEUE.load(Relaxed), change.as_ptr(), change.len() as i32, out.as_mut_ptr(),
                out.len() as i32, &wait)
        };
        if got < 0 { Err(std::io::Error::last_os_error()) } else { Ok(got) }
    };
    QUEUE.store(unsafe { kqueue() }, Relaxed);
    call(&[event(EV_ADD_CLEAR, 0)], &mut []).map_err(at("add"))?;
    call(&[event(0, NOTE_TRIGGER)], &mut []).map_err(at("trigger"))?;
    let mut out = [Event::default(); 2];
    same("events", call(&[], &mut out).map_err(at("wait"))?, 1)?;
    same("event", (out[0].ident, out[0].filter), (7, EVFILT_USER))?;
    Ok("sent and received".into())
}

fn package() -> Result<String, String> {
    let size = fs::metadata("/app0/eboot.bin").map_err(at("eboot.bin"))?.len();
    let page = unsafe { sysconf(47) };
    same("memory page", page, 0x4000)?;
    if !(1 << 20..1 << 30).contains(&size) {
        return Err(format!("eboot.bin can't be {size} bytes"));
    }
    Ok(format!("eboot.bin is {} MB", size >> 20))
}

/// A message through the console's own network, with nothing leaving it.
fn sockets() -> Result<String, String> {
    let probe = {
        let listener = TcpListener::bind("127.0.0.1:0").map_err(at("listen"))?;
        let port = listener.local_addr().map_err(at("address"))?.port();
        let mut text = [0u8; 128];
        unsafe { horizon_ps4_socket_probe(port.into(), text.as_mut_ptr().cast(), text.len()) };
        CStr::from_bytes_until_nul(&text).unwrap_or_default().to_string_lossy().into_owned()
    };
    exchange().map(|()| probe.clone()).map_err(|error| format!("{error}; {probe}"))
}

fn exchange() -> Result<(), String> {
    let listener = TcpListener::bind("127.0.0.1:0").map_err(at("listen"))?;
    let address = listener.local_addr().map_err(at("address"))?;
    let server = std::thread::spawn(move || -> std::io::Result<()> {
        let (mut stream, _) = listener.accept()?;
        let mut message = [0; 4];
        stream.read_exact(&mut message)?;
        stream.write_all(&message)
    });
    let mut stream =
        TcpStream::connect_timeout(&address, Duration::from_secs(5)).map_err(at("connect"))?;
    stream.set_read_timeout(Some(Duration::from_secs(5))).map_err(at("timeout"))?;
    // The game reads and writes a connection through two handles.
    let mut writer = stream.try_clone().map_err(at("copy"))?;
    writer.write_all(b"ping").map_err(at("send"))?;
    drop(writer);
    let mut answer = [0; 4];
    stream.read_exact(&mut answer).map_err(at("receive"))?;
    server.join().map_err(|_| "a thread panicked")?.map_err(at("accept"))?;
    same("answer", &answer, b"ping")
}

/// Whether the server the game's files come from can be reached. Sends it nothing.
fn internet() -> Result<String, String> {
    let host = "piston-meta.mojang.com";
    let address = (host, 443)
        .to_socket_addrs()
        .map_err(|error| format!("{host}: {error}, {:x}", unsafe { horizon_ps4_dns_error() }))?
        .next()
        .ok_or("no address")?;
    TcpStream::connect_timeout(&address, Duration::from_secs(10))
        .map_err(|error| format!("{host} at {address}: {error}"))?;
    Ok(format!("reached {host}"))
}

/// Four threads that allocate, fill, check and free at once: the heap breaks here if its locks are off.
fn threads() -> Result<String, String> {
    let workers: Vec<_> = (1..=4u8)
        .map(|id| {
            std::thread::spawn(move || {
                let mut blocks: [Vec<u8>; 64] = std::array::from_fn(|_| Vec::new());
                let mut random = u32::from(id);
                for _ in 0..100_000 {
                    random = random.wrapping_mul(1_103_515_245).wrapping_add(12345);
                    let block = &mut blocks[(random >> 16) as usize % 64];
                    if block.iter().step_by(31).any(|&byte| byte != id) {
                        return false;
                    }
                    *block = vec![id; 1 + (random >> 8) as usize % 3000];
                }
                true
            })
        })
        .collect();
    for worker in workers {
        if !worker.join().map_err(|_| "a thread panicked")? {
            return Err("two threads were given the same memory".to_owned());
        }
    }
    Ok(format!("{:?} cores", std::thread::available_parallelism()))
}

fn clock() -> Result<String, String> {
    let start = Instant::now();
    std::thread::sleep(Duration::from_millis(50));
    let slept = start.elapsed();
    if !(Duration::from_millis(45)..Duration::from_secs(1)).contains(&slept) {
        return Err(format!("a 50 ms sleep took {slept:?}"));
    }
    Ok(format!("a 50 ms sleep took {slept:?}"))
}

fn memory() -> Result<String, String> {
    let mut block = vec![0u8; 256 << 20];
    for page in block.chunks_mut(4096) {
        page[0] = 1;
    }
    let touched: usize = block.iter().step_by(4096).map(|&b| usize::from(b)).sum();
    if touched != block.len() / 4096 {
        return Err(format!("only {touched} pages kept their value"));
    }
    Ok("256 MiB allocated and written".into())
}

/// As wgpu starts: an instance with the surface extensions, then the first GPU's name.
fn vulkan() -> Result<String, String> {
    type Create =
        unsafe extern "C" fn(*const InstanceCreateInfo, *const c_void, *mut *mut c_void) -> i32;
    type Enumerate = unsafe extern "C" fn(*mut c_void, *mut u32, *mut *mut c_void) -> i32;
    type Properties = unsafe extern "C" fn(*mut c_void, *mut c_void);
    let application = ApplicationInfo {
        s_type: 0,
        next: null(),
        name: c"Horizon smoke test".as_ptr(),
        version: 1,
        engine: null(),
        engine_version: 0,
        api_version: 1 << 22 | 1 << 12, // Vulkan 1.1
    };
    let extensions = [c"VK_KHR_surface".as_ptr(), c"VK_EXT_headless_surface".as_ptr()];
    let info = InstanceCreateInfo {
        s_type: 1,
        next: null(),
        flags: 0,
        application: &application,
        layer_count: 0,
        layers: null(),
        extension_count: extensions.len() as u32,
        extensions: extensions.as_ptr(),
    };
    let load = |instance, name: &CStr| {
        let function = unsafe { vkGetInstanceProcAddr(instance, name.as_ptr()) };
        if function.is_null() {
            return Err(format!("no {name:?}"));
        }
        Ok(function)
    };
    unsafe {
        let create: Create = core::mem::transmute(load(null_mut(), c"vkCreateInstance")?);
        let mut instance = null_mut();
        let result = create(&info, null(), &mut instance);
        if result != 0 {
            return Err(format!("vkCreateInstance returned {result}"));
        }
        let enumerate: Enumerate =
            core::mem::transmute(load(instance, c"vkEnumeratePhysicalDevices")?);
        let (mut count, mut gpu) = (1u32, null_mut());
        let result = enumerate(instance, &mut count, &mut gpu);
        if result < 0 || count == 0 {
            return Err(format!("{count} GPUs, result {result}"));
        }
        let properties: Properties =
            core::mem::transmute(load(instance, c"vkGetPhysicalDeviceProperties")?);
        // VkPhysicalDeviceProperties is 824 bytes; deviceName starts at byte 20.
        let mut raw = [0u64; 128];
        properties(gpu, raw.as_mut_ptr().cast());
        let name = CStr::from_ptr(raw.as_ptr().cast::<c_char>().add(20));
        Ok(name.to_string_lossy().into_owned())
    }
}

/// Runs before `main` and Rust's own startup, so a hang there is reported too.
extern "C" fn before_main() {
    unsafe {
        horizon_ps4_diag_start(
            c"Horizon-on-PS4 smoke test".as_ptr(),
            c"/data/horizon/logs/smoke.txt".as_ptr(),
        )
    }
}

#[used]
#[unsafe(link_section = ".init_array")]
static BEFORE_MAIN: extern "C" fn() = before_main;

fn c_text(text: &str) -> CString {
    CString::new(text.replace('\0', " ")).unwrap_or_default()
}

fn stage(name: &str) {
    unsafe { horizon_ps4_stage(c_text(name).as_ptr()) }
}

fn result(text: &str, ok: bool) {
    unsafe { horizon_ps4_stage_result(c_text(text).as_ptr(), ok.into()) }
}

fn main() {
    result("Rust startup: ok", true);
    stage("user service");
    let mut user_id = 0i32;
    unsafe { horizon_ps4_early_init(&mut user_id) };
    result(&format!("user service: ok (user {user_id})"), true);
    let checks: [(&str, Check); 13] = [
        ("files", files),
        ("second handle", second_handle),
        ("package", package),
        ("threads", threads),
        ("clock", clock),
        ("memory", memory),
        ("vulkan", vulkan),
        ("lock", lock),
        ("game files", game_files),
        ("events", events),
        ("sockets", sockets),
        ("internet", internet),
        // Last: without its stack the game, and so this, ends the program.
        ("stacks", stacks),
    ];
    let mut failed = Vec::new();
    for (name, check) in checks {
        stage(name);
        match check() {
            Ok(detail) => result(&format!("{name}: ok ({detail})"), true),
            Err(error) => {
                result(&format!("{name}: FAILED ({error})"), false);
                failed.push(name);
            }
        }
    }
    let summary = if failed.is_empty() {
        "All checks passed".to_owned()
    } else {
        format!("FAILED: {}", failed.join(", "))
    };
    unsafe { horizon_ps4_finish(c_text(&summary).as_ptr(), failed.is_empty().into()) }
}
