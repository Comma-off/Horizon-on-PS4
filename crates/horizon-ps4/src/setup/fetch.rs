//! The player's own download of the pinned version from Mojang's servers, as other launchers get
//! it: the version JSON, the client jar, the asset index and its objects. Each file is checked
//! against its pinned or listed SHA-1 and size, and gets its name only once whole.

use serde_json::Value;
use sha1::{Digest, Sha1};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::time::Duration;

pub const CANCELLED: &str = "The download was stopped.";
/// Files at a time: most are small sounds, so one at a time would mostly wait.
const JOBS: usize = 8;
const ATTEMPTS: usize = 3;

/// Where the files come from and what they must be.
pub struct Source {
    /// The version JSON's address; its SHA-1 pins everything it names.
    pub manifest_url: String,
    pub manifest_sha1: String,
    pub client_sha1: String,
    /// The asset objects' address, without the trailing slash.
    pub objects: String,
}

impl Source {
    /// Mojang's servers and the version this build is made for (`research-lock.json`).
    pub fn mojang() -> Result<Self, String> {
        let lock: Value = serde_json::from_str(include_str!("../../../../research-lock.json"))
            .map_err(|e| format!("research-lock.json: {e}"))?;
        let pins = &lock["minecraft"];
        let (version, manifest_sha1) = (text(pins, "version")?, text(pins, "manifest_sha1")?);
        Ok(Self {
            manifest_url: format!(
                "https://piston-meta.mojang.com/v1/packages/{manifest_sha1}/{version}.json"
            ),
            manifest_sha1,
            client_sha1: text(pins, "client_sha1")?,
            objects: "https://resources.download.minecraft.net".into(),
        })
    }
}

/// The downloaded files `assemble` reads; the objects are beside the index.
#[derive(Debug)]
pub struct Files {
    pub client_jar: PathBuf,
    pub asset_index: PathBuf,
}

#[derive(Clone)]
struct Wanted {
    url: String,
    sha1: String,
    size: Option<u64>,
    path: PathBuf,
}

/// Downloads into `store`, keeping whole files already there. `checking` gets the bytes of those
/// looked at so far, then `progress` the bytes there; both get the bytes in all.
pub fn download(
    source: &Source,
    store: &Path,
    cancel: &AtomicBool,
    checking: &(dyn Fn(u64, u64) + Sync),
    progress: &(dyn Fn(u64, u64) + Sync),
) -> Result<Files, String> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(30))
        .max_idle_connections_per_host(JOBS)
        .https_only(!cfg!(test))
        .user_agent(concat!("horizon-on-ps4/", env!("CARGO_PKG_VERSION")))
        .build();
    let quiet = AtomicU64::new(0);
    let manifest = Wanted {
        url: source.manifest_url.clone(),
        sha1: source.manifest_sha1.clone(),
        size: None,
        path: store.join("version.json"),
    };
    fetch(&agent, &manifest, cancel, &quiet, &|_| {})?;
    let manifest = read_json(&manifest.path)?;

    let client = &manifest["downloads"]["client"];
    if text(client, "sha1")? != source.client_sha1 {
        return Err("Mojang's version file names another game jar.".into());
    }
    let jar = Wanted {
        url: text(client, "url")?,
        sha1: source.client_sha1.clone(),
        size: client["size"].as_u64(),
        path: store.join("client.jar"),
    };
    let listed = &manifest["assetIndex"];
    let index = Wanted {
        url: text(listed, "url")?,
        sha1: text(listed, "sha1")?,
        size: listed["size"].as_u64(),
        path: store.join("assets/indexes/index.json"),
    };
    fetch(&agent, &index, cancel, &quiet, &|_| {})?;

    let files = Files { client_jar: jar.path.clone(), asset_index: index.path.clone() };
    let mut wanted = vec![jar];
    wanted.extend(objects(&read_json(&index.path)?, &source.objects, store)?);
    let total = wanted.iter().filter_map(|w| w.size).sum();
    let wanted = missing(wanted, total, cancel, checking)?;
    fetch_all(&agent, &wanted, total, cancel, progress)?;
    Ok(files)
}

/// Where the store keeps an object. The hash becomes a path, so it must be one.
pub(super) fn object_path(store: &Path, sha1: &str) -> Result<PathBuf, String> {
    if sha1.len() != 40 || !sha1.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return Err("The asset index has a malformed hash".into());
    }
    Ok(store.join("assets/objects").join(&sha1[..2]).join(sha1))
}

/// The index's objects, each once: several names can share one.
fn objects(index: &Value, base: &str, store: &Path) -> Result<Vec<Wanted>, String> {
    let listed = index["objects"].as_object().ok_or("The asset index has no objects")?;
    let mut unique = BTreeMap::new();
    for object in listed.values() {
        let sha1 = text(object, "hash")?;
        object_path(store, &sha1)?;
        unique.insert(sha1, object["size"].as_u64());
    }
    Ok(unique
        .into_iter()
        .map(|(sha1, size)| {
            let place = format!("{}/{sha1}", &sha1[..2]);
            Wanted {
                url: format!("{base}/{place}"),
                path: store.join("assets/objects").join(place),
                sha1,
                size,
            }
        })
        .collect())
}

/// The files not there yet: an earlier try may have left most of them.
fn missing(
    wanted: Vec<Wanted>,
    total: u64,
    cancel: &AtomicBool,
    checking: &(dyn Fn(u64, u64) + Sync),
) -> Result<Vec<Wanted>, String> {
    let (next, looked) = (AtomicUsize::new(0), AtomicU64::new(0));
    let lacking = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..JOBS.min(wanted.len()) {
            scope.spawn(|| {
                while !cancel.load(Relaxed) {
                    let at = next.fetch_add(1, Relaxed);
                    let Some(file) = wanted.get(at) else { return };
                    if whole(file) {
                        let size = file.size.unwrap_or(0);
                        checking(looked.fetch_add(size, Relaxed) + size, total);
                    } else {
                        lacking.lock().unwrap_or_else(|e| e.into_inner()).push(at);
                    }
                }
            });
        }
    });
    if cancel.load(Relaxed) {
        return Err(CANCELLED.into());
    }
    let mut lacking = lacking.into_inner().unwrap_or_else(|e| e.into_inner());
    lacking.sort_unstable();
    Ok(lacking.into_iter().map(|at| wanted[at].clone()).collect())
}

/// Gets `wanted`, what is missing of `total` bytes.
fn fetch_all(
    agent: &ureq::Agent,
    wanted: &[Wanted],
    total: u64,
    cancel: &AtomicBool,
    progress: &(dyn Fn(u64, u64) + Sync),
) -> Result<(), String> {
    let there = total - wanted.iter().filter_map(|w| w.size).sum::<u64>();
    let (next, done) = (AtomicUsize::new(0), AtomicU64::new(there));
    let failed = Mutex::new(None);
    let stop = AtomicBool::new(false);
    progress(there, total);
    std::thread::scope(|scope| {
        for _ in 0..JOBS.min(wanted.len()) {
            scope.spawn(|| {
                while !stop.load(Relaxed) {
                    let Some(file) = wanted.get(next.fetch_add(1, Relaxed)) else { return };
                    if let Err(e) = fetch(agent, file, cancel, &done, &|done| progress(done, total))
                    {
                        stop.store(true, Relaxed);
                        failed.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert(e);
                    }
                }
            });
        }
    });
    failed.into_inner().unwrap_or_else(|e| e.into_inner()).map_or(Ok(()), Err)
}

/// One file, tried [`ATTEMPTS`] times. `done` counts the bytes of every file so far.
fn fetch(
    agent: &ureq::Agent,
    file: &Wanted,
    cancel: &AtomicBool,
    done: &AtomicU64,
    progress: &dyn Fn(u64),
) -> Result<(), String> {
    if whole(file) {
        let size = file.size.unwrap_or(0);
        progress(done.fetch_add(size, Relaxed) + size);
        return Ok(());
    }
    let mut last = String::new();
    for attempt in 0..ATTEMPTS {
        if cancel.load(Relaxed) {
            return Err(CANCELLED.into());
        }
        if attempt > 0 {
            std::thread::sleep(Duration::from_millis(500 << attempt));
        }
        let mut counted = 0;
        let result = try_fetch(agent, file, cancel, &mut |n| {
            counted += n;
            progress(done.fetch_add(n, Relaxed) + n);
        });
        match result {
            Ok(()) => return Ok(()),
            Err(e) if e == CANCELLED => return Err(e),
            Err(e) => last = e,
        }
        done.fetch_sub(counted, Relaxed);
    }
    Err(last)
}

fn try_fetch(
    agent: &ureq::Agent,
    file: &Wanted,
    cancel: &AtomicBool,
    read: &mut dyn FnMut(u64),
) -> Result<(), String> {
    let host = file.url.split('/').nth(2).unwrap_or("the server");
    let response = agent.get(&file.url).call().map_err(|e| match e {
        ureq::Error::Status(code, _) => format!("{host} answered {code}."),
        ureq::Error::Transport(e) => format!("Could not reach {host} ({:?}).", e.kind()),
    })?;
    let disk = |e: std::io::Error| format!("Could not save {}: {e}", file.path.display());
    if let Some(parent) = file.path.parent() {
        fs::create_dir_all(parent).map_err(disk)?;
    }
    let part = file.path.with_extension("part");
    let mut out = File::create(&part).map_err(disk)?;
    let mut body = response.into_reader().take(file.size.unwrap_or(16 << 20) + 1);
    let (mut hash, mut length) = (Sha1::new(), 0);
    let mut buffer = vec![0; 64 << 10];
    loop {
        if cancel.load(Relaxed) {
            return Err(CANCELLED.into());
        }
        let n = match body.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(format!("The connection to {host} was lost.")),
        };
        hash.update(&buffer[..n]);
        out.write_all(&buffer[..n]).map_err(disk)?;
        length += n as u64;
        read(n as u64);
    }
    drop(out);
    if file.size.is_some_and(|size| size != length) || hex(&hash.finalize()) != file.sha1 {
        return Err(format!("A file from {host} arrived damaged."));
    }
    fs::rename(&part, &file.path).map_err(disk)
}

/// Whether the file is there and is the one wanted.
fn whole(file: &Wanted) -> bool {
    let Ok(mut have) = File::open(&file.path) else { return false };
    if file.size.is_some_and(|size| have.metadata().map_or(true, |m| m.len() != size)) {
        return false;
    }
    let mut hash = Sha1::new();
    let mut buffer = vec![0; 64 << 10];
    loop {
        match have.read(&mut buffer) {
            Ok(0) => return hex(&hash.finalize()) == file.sha1,
            Ok(n) => hash.update(&buffer[..n]),
            Err(_) => return false,
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn text(v: &Value, key: &str) -> Result<String, String> {
    v[key].as_str().map(str::to_owned).ok_or_else(|| format!("Mojang's list has no {key}"))
}

pub(super) fn read_json(path: &Path) -> Result<Value, String> {
    let bytes = fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::super::mock::{Server, folder};
    use super::*;

    fn sha1(data: &[u8]) -> String {
        hex(&Sha1::digest(data))
    }

    /// A version with a jar and two sounds, one of them under two names.
    fn version(server: &Server, jar_answer: &[u8]) -> Source {
        let (jar, one, two) = (b"the jar".as_slice(), b"one".as_slice(), b"two!".as_slice());
        let index = format!(
            r#"{{"objects":{{"a":{{"hash":"{0}","size":3}},"b":{{"hash":"{1}","size":4}},"c":{{"hash":"{0}","size":3}}}}}}"#,
            sha1(one),
            sha1(two)
        );
        let manifest = format!(
            r#"{{"downloads":{{"client":{{"url":"{0}/jar","sha1":"{1}","size":7}}}},"assetIndex":{{"url":"{0}/index","sha1":"{2}","size":{3}}}}}"#,
            server.url,
            sha1(jar),
            sha1(index.as_bytes()),
            index.len()
        );
        server.answer("/manifest", 200, &manifest);
        server.answer("/index", 200, &index);
        server.answer("/jar", 200, jar_answer);
        for object in [one, two] {
            let hash = sha1(object);
            server.answer(&format!("/objects/{}/{hash}", &hash[..2]), 200, object);
        }
        Source {
            manifest_url: format!("{}/manifest", server.url),
            manifest_sha1: sha1(manifest.as_bytes()),
            client_sha1: sha1(jar),
            objects: format!("{}/objects", server.url),
        }
    }

    #[test]
    fn a_version_downloads_once_and_counts_every_byte() {
        let (server, dir) = (Server::new(), folder("fetch"));
        let source = version(&server, b"the jar");
        let most = AtomicU64::new(0);
        let count = |done, total| {
            assert_eq!(total, 14);
            most.fetch_max(done, Relaxed);
        };
        let files = download(&source, &dir, &AtomicBool::new(false), &|_, _| {}, &count).unwrap();
        assert_eq!(fs::read(files.client_jar).unwrap(), b"the jar");
        let one = sha1(b"one");
        assert_eq!(fs::read(dir.join("assets/objects").join(&one[..2]).join(&one)).unwrap(), b"one");
        assert_eq!(most.load(Relaxed), 14);
        let requests = server.seen.lock().unwrap().len();
        assert_eq!(requests, 5);
        download(&source, &dir, &AtomicBool::new(false), &|_, _| {}, &count).unwrap();
        assert_eq!(server.seen.lock().unwrap().len(), requests, "whole files are kept");

        // One file short, only that one is fetched, and the count starts at what is there.
        fs::remove_file(dir.join("client.jar")).unwrap();
        let (looked, first) = (AtomicU64::new(0), Mutex::new(None));
        let sizes = Mutex::new((0, 0));
        download(
            &source,
            &dir,
            &AtomicBool::new(false),
            &|seen, _| {
                looked.fetch_max(seen, Relaxed);
            },
            &|done, total| {
                first.lock().unwrap().get_or_insert(done);
                *sizes.lock().unwrap() = (done, total);
            },
        )
        .unwrap();
        assert_eq!(server.seen.lock().unwrap().len(), requests + 1);
        let (done, total) = *sizes.lock().unwrap();
        let jar = "the jar".len() as u64;
        assert_eq!((done, *first.lock().unwrap()), (total, Some(total - jar)));
        assert_eq!(looked.load(Relaxed), total - jar);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_damaged_file_is_refused_and_not_kept() {
        let (server, dir) = (Server::new(), folder("damaged"));
        let source = version(&server, b"THE JAR");
        let error = download(&source, &dir, &AtomicBool::new(false), &|_, _| {}, &|_, _| {}).unwrap_err();
        assert!(error.contains("damaged"), "{error}");
        assert!(!dir.join("client.jar").exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_dropped_answer_is_tried_again() {
        let (server, dir) = (Server::new(), folder("again"));
        server.answer("/jar", 503, "");
        let source = version(&server, b"the jar");
        download(&source, &dir, &AtomicBool::new(false), &|_, _| {}, &|_, _| {}).unwrap();
        assert_eq!(server.requests("/jar").len(), 2);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn hashes_that_are_not_hashes_never_become_paths() {
        let index = serde_json::json!({"objects": {"a": {"hash": "../../../../etc/passwd", "size": 1}}});
        assert!(objects(&index, "", Path::new("/x")).is_err());
    }

    /// The real servers, without an account: `-- --ignored` by hand.
    #[test]
    #[ignore = "downloads the game from Mojang (HORIZON_PS4_FETCH_DIR)"]
    fn mojang_serves_the_pinned_version() {
        let dir = PathBuf::from(std::env::var_os("HORIZON_PS4_FETCH_DIR").unwrap());
        let source = Source::mojang().unwrap();
        let last = AtomicU64::new(0);
        let files = download(&source, &dir.join("download"), &AtomicBool::new(false), &|_, _| {}, &|d, t| {
            if d * 10 / t.max(1) > last.fetch_max(d * 10 / t.max(1), Relaxed) {
                println!("{} of {} MB", d >> 20, t >> 20);
            }
        })
        .unwrap();
        println!("{files:?}");
        if let Some(facts) = std::env::var_os("HORIZON_PS4_FACTS") {
            let out = dir.join("resources/26.3");
            super::super::install(
                &source, Path::new(&facts), &dir, &out, &AtomicBool::new(false), &|_| {},
                &|line| println!("{line}"),
            )
            .unwrap();
            assert!(out.join("horizon-resources.json").is_file());
            assert!(!dir.join("download").exists());
            assert!(horizon_core::prepared_files::open(&out).is_some());
        }
    }
}
