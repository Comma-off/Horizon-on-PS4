//! First start on a console, which has no launcher: Microsoft sign-in ([`msa`]), then the
//! player's own copy of the game from Mojang's servers ([`fetch`]), assembled without Java by
//! `horizon_prepare::facts::assemble`. The package holds none of Mojang's files.

pub mod fetch;
pub mod first_start;
pub mod msa;

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

/// The computed tables (docs/prepare-without-java.md), in the package's `assets` or on a USB drive.
pub const FACTS: &str = "horizon-facts-26.3.zip";

/// Where the setup is, for a screen to show.
#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    /// Files an earlier try left.
    Checking { done: u64, total: u64 },
    Downloading { done: u64, total: u64 },
    /// `0.0..=1.0`.
    Assembling(f32),
    /// `0.0..=1.0`.
    Sounds(f32),
    /// The file the game loads quickly from.
    Packing,
}

/// Downloads the game into `base` and assembles it at `resources`. A stopped download goes on
/// where it was the next time. `resources` is only replaced by a complete assembly.
pub fn install(
    source: &fetch::Source,
    facts: &Path,
    base: &Path,
    resources: &Path,
    cancel: &AtomicBool,
    step: &(dyn Fn(Step) + Sync),
    note: &(dyn Fn(&str) + Sync),
) -> Result<(), String> {
    let store = base.join("download");
    let files = fetch::download(
        source,
        &store,
        cancel,
        &|done, total| step(Step::Checking { done, total }),
        &|done, total| step(Step::Downloading { done, total }),
    )?;
    let mut staging = resources.as_os_str().to_owned();
    staging.push(".new");
    let staging = PathBuf::from(staging);
    remove_dir(&staging)?;
    horizon_prepare::facts::assemble(
        &horizon_prepare::facts::Sources {
            facts,
            client_jar: &files.client_jar,
            asset_index: &files.asset_index,
            assets_dir: None,
        },
        &staging,
        note,
        &|done| step(Step::Assembling(done)),
    )?;
    add_sounds(&files.asset_index, &store, &staging, &|done| step(Step::Sounds(done)))?;
    remove_dir(resources)?;
    std::fs::rename(&staging, resources).map_err(|e| format!("{}: {e}", resources.display()))?;
    // The resources now hold all of it.
    if let Err(e) = remove_dir(&store) {
        note(&format!("the finished download stays: {e}"));
    }
    step(Step::Packing);
    pack(resources, note);
    Ok(())
}

/// Writes `horizon-data.bin`, without which a start reads 28,000 files one by one (100 s on a
/// PS4 rather than 9). It holds the folder's path, so it comes last. The game writes it after a
/// start that finds none, so a failure only costs time.
fn pack(resources: &Path, note: &(dyn Fn(&str) + Sync)) {
    for _ in 0..2 {
        match horizon_core::prepared_files::write(resources) {
            Ok(()) => return,
            Err(e) => note(&format!("no quick-loading file: {e}")),
        }
    }
}

/// Moves the sounds over, which assembly leaves to a step that needs a PC's launcher folders.
/// Copying them took a console minutes. The download has checked every object.
fn add_sounds(
    index: &Path,
    store: &Path,
    resources: &Path,
    progress: &dyn Fn(f32),
) -> Result<(), String> {
    let index = fetch::read_json(index)?;
    let listed = index["objects"].as_object().ok_or("The asset index has no objects")?;
    let assets = resources.join("assets");
    let sounds: Vec<_> = listed
        .iter()
        .filter(|(n, _)| *n == "minecraft/sounds.json" || n.starts_with("minecraft/sounds/"))
        .collect();
    // Several names can share an object: only the last one may take it away.
    let mut uses = std::collections::HashMap::new();
    for (_, object) in &sounds {
        *uses.entry(object["hash"].as_str().unwrap_or_default()).or_insert(0) += 1;
    }
    for (at, (name, object)) in sounds.iter().enumerate() {
        progress(at as f32 / sounds.len() as f32);
        let plain = |c| matches!(c, std::path::Component::Normal(_));
        if !Path::new(name).components().all(plain) {
            return Err("The asset index has an unsafe name".into());
        }
        let hash = object["hash"].as_str().unwrap_or_default();
        let to = assets.join(name);
        let failed = |e: std::io::Error| format!("{}: {e}", to.display());
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).map_err(failed)?;
        }
        let from = fetch::object_path(store, hash)?;
        let left = uses.entry(hash).or_insert(1);
        *left -= 1;
        if *left == 0 {
            std::fs::rename(from, &to).map_err(failed)?;
        } else {
            std::fs::copy(from, &to).map_err(failed)?;
        }
    }
    Ok(())
}

fn remove_dir(dir: &Path) -> Result<(), String> {
    match std::fs::remove_dir_all(dir) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(format!("{}: {e}", dir.display()))
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sounds_get_their_names_and_stay_in_the_assets() {
        let dir = mock::folder("sounds");
        let hash = "ab".repeat(20);
        let object = fetch::object_path(&dir, &hash).unwrap();
        std::fs::create_dir_all(object.parent().unwrap()).unwrap();
        std::fs::write(object, b"ogg").unwrap();
        let index = dir.join("index.json");
        let list = |name: &str| {
            let objects = serde_json::json!({"objects": {
                name: {"hash": hash, "size": 3}, "minecraft/sounds/twin.ogg": {"hash": hash},
                "minecraft/lang/x.json": {"hash": "none"},
            }});
            std::fs::write(&index, objects.to_string()).unwrap();
        };
        let out = dir.join("out");
        list("minecraft/sounds/mob/cow.ogg");
        add_sounds(&index, &dir, &out, &|_| {}).unwrap();
        for name in ["mob/cow.ogg", "twin.ogg"] {
            let sound = out.join("assets/minecraft/sounds").join(name);
            assert_eq!(std::fs::read(sound).unwrap(), b"ogg");
        }
        assert!(!out.join("assets/minecraft/lang").exists());
        list("minecraft/sounds/../../../../escaped");
        assert!(add_sounds(&index, &dir, &out, &|_| {}).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[cfg(test)]
pub(crate) mod mock {
    use std::collections::HashMap;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};

    type Answers = HashMap<String, Vec<(u16, Vec<u8>)>>;

    /// An HTTP server on this computer. Each path gives its answers in turn, the last one again
    /// and again; an unknown path is a 404.
    pub struct Server {
        pub url: String,
        answers: Arc<Mutex<Answers>>,
        /// Each request's path and body.
        pub seen: Arc<Mutex<Vec<(String, String)>>>,
    }

    impl Server {
        pub fn new() -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let answers = Arc::new(Mutex::new(Answers::new()));
            let seen = Arc::new(Mutex::new(Vec::new()));
            let (a, s) = (answers.clone(), seen.clone());
            std::thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    let (a, s) = (a.clone(), s.clone());
                    std::thread::spawn(move || {
                        let mut stream = stream;
                        let mut reader = BufReader::new(stream.try_clone().unwrap());
                        let mut first = String::new();
                        reader.read_line(&mut first).unwrap();
                        let path = first.split(' ').nth(1).unwrap_or("").to_owned();
                        let mut length = 0;
                        loop {
                            let mut line = String::new();
                            reader.read_line(&mut line).unwrap();
                            if line.trim().is_empty() {
                                break;
                            }
                            let line = line.to_lowercase();
                            if let Some(n) = line.strip_prefix("content-length:") {
                                length = n.trim().parse().unwrap();
                            }
                        }
                        let mut body = vec![0; length];
                        reader.read_exact(&mut body).unwrap();
                        let body = String::from_utf8(body).unwrap();
                        s.lock().unwrap().push((path.clone(), body));
                        let (status, body) = match a.lock().unwrap().get_mut(&path) {
                            Some(list) if list.len() > 1 => list.remove(0),
                            Some(list) => list[0].clone(),
                            None => (404, Vec::new()),
                        };
                        let head = format!(
                            "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = stream.write_all(head.as_bytes());
                        let _ = stream.write_all(&body);
                    });
                }
            });
            Self { url, answers, seen }
        }

        pub fn answer(&self, path: &str, status: u16, body: impl AsRef<[u8]>) {
            let answer = (status, body.as_ref().to_vec());
            self.answers.lock().unwrap().entry(path.to_owned()).or_default().push(answer);
        }

        pub fn requests(&self, path: &str) -> Vec<String> {
            let seen = self.seen.lock().unwrap();
            seen.iter().filter(|(p, _)| p == path).map(|(_, b)| b.clone()).collect()
        }
    }

    pub fn folder(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("horizon-ps4-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
}
