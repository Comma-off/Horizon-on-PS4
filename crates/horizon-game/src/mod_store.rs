//! The mods a console's launcher offers (`horizon_ps4::home::store`), over the engine's registry
//! code: the content mods that work without a computer to build the code on.
//!
//! The index doesn't say which of its content mods carry code or need a mod that does. Each file
//! says so itself: its list of names and its manifest, read from the server in a few small pieces
//! ([`Remote`]) and kept by the file's SHA-256. Nothing is trusted for it: an install checks the
//! whole file against the verified index.

pub mod modrinth;
pub mod shaders;

use horizon_client::mod_registry;
use horizon_mod_package::index::{Index, Version};
use horizon_ps4::home::mods;
use horizon_ps4::home::store::{Offer, Store, size};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::time::Duration;

/// Brings the verified index in a game folder up to date (`index::record::store`).
pub type Refresh = fn(&Path) -> Result<(), String>;

const JOBS: usize = 6;
const CANCELLED: &str = "Stopped.";
/// What is known of the files looked into so far.
const FACTS: &str = "mod-browser/contents.json";

/// What a mod's file says of itself.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Facts {
    code: bool,
    /// The mods it can't do without.
    needs: Vec<String>,
}

pub struct ModStore {
    home: PathBuf,
    refresh: Refresh,
    agent: ureq::Agent,
    /// The offers, as listed last.
    offers: Mutex<HashMap<String, Vec<String>>>,
}

impl ModStore {
    pub fn new(home: &Path, refresh: Refresh) -> Self {
        Self {
            home: home.into(),
            refresh,
            agent: agent(),
            offers: Mutex::default(),
        }
    }

    fn index(&self) -> Result<Index, String> {
        mod_registry::load_index(&self.home, mod_registry::location().as_deref())
    }

    /// The facts of every content mod in `index`, asking the server for those not known yet.
    fn facts(
        &self,
        index: &Index,
        cancel: &AtomicBool,
        progress: &(dyn Fn(String) + Sync),
    ) -> Result<HashMap<String, Facts>, String> {
        let path = self.home.join(FACTS);
        let mut known: BTreeMap<String, Facts> = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let versions: Vec<(&str, &Version)> = index
            .projects
            .iter()
            .filter_map(|p| Some((p.id.as_str(), mod_registry::installable(index, p)?)))
            .collect();
        known.retain(|sha256, _| versions.iter().any(|(_, v)| v.file.sha256 == *sha256));
        let wanted: Vec<&Version> = versions
            .iter()
            .filter(|(_, v)| !known.contains_key(&v.file.sha256))
            .map(|(_, v)| *v)
            .collect();
        let (next, done) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let found = Mutex::new(Vec::new());
        std::thread::scope(|scope| {
            for _ in 0..JOBS.min(wanted.len()) {
                scope.spawn(|| {
                    while let Some(v) = wanted.get(next.fetch_add(1, Relaxed)) {
                        if cancel.load(Relaxed) {
                            return;
                        }
                        let facts = look_into(&self.agent, &v.file.url, v.file.size);
                        found.lock().unwrap_or_else(|e| e.into_inner()).push((&v.file.sha256, facts));
                        let done = done.fetch_add(1, Relaxed) + 1;
                        progress(format!("Checking which mods run here: {done} of {}", wanted.len()));
                    }
                });
            }
        });
        if cancel.load(Relaxed) {
            return Err(CANCELLED.into());
        }
        let mut problem = None;
        for (sha256, facts) in found.into_inner().unwrap_or_else(|e| e.into_inner()) {
            match facts {
                Ok(facts) => drop(known.insert(sha256.clone(), facts)),
                Err(e) => problem = Some(e),
            }
        }
        // Only what saves time the next start.
        if !wanted.is_empty()
            && let Ok(text) = serde_json::to_vec(&known)
            && path.parent().is_some_and(|dir| std::fs::create_dir_all(dir).is_ok())
        {
            let _ = std::fs::write(&path, text);
        }
        match problem {
            // One file that can't be reached is only missing from the list.
            Some(e) if known.is_empty() => Err(e),
            _ => Ok(versions
                .iter()
                .filter_map(|(id, v)| Some(((*id).into(), known.get(&v.file.sha256)?.clone())))
                .collect()),
        }
    }
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(30))
        .max_idle_connections_per_host(JOBS)
        .https_only(true)
        .user_agent(concat!("horizon-on-ps4/", env!("CARGO_PKG_VERSION")))
        .build()
}

/// At most `max` bytes and one more of `url`, so its reader can tell one too long.
fn fetch(
    agent: &ureq::Agent,
    url: &str,
    max: u64,
    cancel: &AtomicBool,
    progress: &dyn Fn(u64),
) -> Result<Vec<u8>, String> {
    let response = agent.get(url).call().map_err(|e| no_answer(&e))?;
    let mut body = response.into_reader().take(max + 1);
    let (mut bytes, mut buffer) = (Vec::new(), vec![0; 64 << 10]);
    loop {
        if cancel.load(Relaxed) {
            return Err(CANCELLED.into());
        }
        match body.read(&mut buffer) {
            Ok(0) => return Ok(bytes),
            Ok(n) => bytes.extend_from_slice(&buffer[..n]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => return Err("The connection was lost.".into()),
        }
        progress(bytes.len() as u64);
    }
}

impl Store for ModStore {
    fn list(
        &self,
        cancel: &AtomicBool,
        progress: &(dyn Fn(String) + Sync),
    ) -> Result<Vec<Offer>, String> {
        progress("Getting the list of mods".into());
        // Offline, the list verified last still shows what is installed.
        let refreshed = match mod_registry::location() {
            Some(_) => Ok(()),
            None => (self.refresh)(&self.home),
        };
        let index = match self.index() {
            Ok(index) => index,
            Err(e) => return Err(refreshed.err().unwrap_or(e)),
        };
        let mut facts = self.facts(&index, cancel, progress)?;
        let listings = mod_registry::listings(&index, &self.home);
        for l in &listings {
            let names = index.projects.iter().map(|p| (p.id.as_str(), p.name.as_str()));
            if let Some(facts) = facts.get_mut(&l.id) {
                facts.needs.extend(told_needs(&l.id, &l.summary, names));
            }
        }
        let halves: HashSet<&str> = listings
            .iter()
            .filter(|l| is_half(&l.summary, &l.description))
            .map(|l| l.id.as_str())
            .collect();
        let needs = runnable(&facts, &halves);
        let name = |id: &String| index.project(id).map_or(id.clone(), |p| p.name.clone());
        let offers = listings
            .iter()
            .filter_map(|l| {
                Some(Offer {
                    id: l.id.clone(),
                    name: l.name.clone(),
                    summary: l.summary.clone(),
                    description: l.description.clone(),
                    authors: l.authors.join(", "),
                    version: l.version.clone(),
                    size: mod_registry::installable(&index, index.project(&l.id)?)?.file.size,
                    installed: l.installed.clone(),
                    needs: needs.get(&l.id)?.iter().map(name).collect(),
                })
            })
            .collect();
        *self.offers.lock().unwrap_or_else(|e| e.into_inner()) = needs;
        Ok(offers)
    }

    fn install(
        &self,
        id: &str,
        cancel: &AtomicBool,
        progress: &(dyn Fn(String) + Sync),
    ) -> Result<Vec<String>, String> {
        let offers = self.offers.lock().unwrap_or_else(|e| e.into_inner());
        let mut ids = offers.get(id).ok_or("This mod isn't in the list any more.")?.clone();
        drop(offers);
        ids.push(id.to_owned());
        let index = self.index()?;
        for id in &ids {
            let name = index.project(id).map_or(id.as_str(), |p| p.name.as_str());
            let get = |url: &str, max: u64| {
                if url.starts_with("file://") {
                    return mod_registry::download(url, max);
                }
                fetch(&self.agent, url, max, cancel, &|have| {
                    progress(format!("Downloading {name}: {} of {}", size(have), size(max)));
                })
            };
            mod_registry::install(&index, &self.home, id, &get)?;
            mods::switch(&self.home, id, true)?;
        }
        Ok(ids)
    }

    fn remove(&self, id: &str) -> Result<(), String> {
        let mod_id = mod_registry::remove(&self.home, "horizon", id)?;
        mods::switch(&self.home, &mod_id, false)
    }
}

fn no_answer(e: &ureq::Error) -> String {
    match e {
        ureq::Error::Status(code, _) => format!("The server answered {code}."),
        ureq::Error::Transport(e) => format!("The server can't be reached ({:?}).", e.kind()),
    }
}

/// Whether a page says the mod is the half without code of a mod in two parts. Their manifests
/// don't tell, so this goes by how their authors put it.
fn is_half(summary: &str, description: &str) -> bool {
    let start: String = description.chars().take(600).collect();
    let text = format!("{summary}\n{start}").to_lowercase();
    ["native mod", "native part", "mod nativo", "one of the two parts", "content half", "asset/content pack only"]
        .iter()
        .any(|sign| text.contains(sign))
}

/// The other mods a summary says this one needs ("Needs Vast Ores."): not every manifest lists them.
fn told_needs<'a>(
    own: &str,
    summary: &str,
    names: impl Iterator<Item = (&'a str, &'a str)>,
) -> Vec<String> {
    let text = summary.to_lowercase();
    let Some(told) = text.find("needs ").or_else(|| text.find("requires ")) else {
        return Vec::new();
    };
    let sentence = text[told..].split(". ").next().unwrap_or_default();
    names
        .filter(|(id, name)| *id != own && name.len() > 3 && sentence.contains(&name.to_lowercase()))
        .map(|(id, _)| id.to_owned())
        .collect()
}

/// The mods that run here, each with all the others it needs, those first.
fn runnable(facts: &HashMap<String, Facts>, halves: &HashSet<&str>) -> HashMap<String, Vec<String>> {
    fn gather(
        id: &str,
        facts: &HashMap<String, Facts>,
        halves: &HashSet<&str>,
        path: &mut Vec<String>,
        out: &mut Vec<String>,
    ) -> Option<()> {
        if out.iter().chain(path.iter()).any(|i| i == id) {
            return Some(());
        }
        let own = facts.get(id).filter(|f| !f.code && !halves.contains(id))?;
        path.push(id.to_owned());
        for need in &own.needs {
            gather(need, facts, halves, path, out)?;
        }
        path.pop();
        out.push(id.to_owned());
        Some(())
    }
    facts
        .keys()
        .filter_map(|id| {
            let mut all = Vec::new();
            gather(id, facts, halves, &mut Vec::new(), &mut all)?;
            all.pop();
            Some((id.clone(), all))
        })
        .collect()
}

fn look_into(agent: &ureq::Agent, url: &str, size: u64) -> Result<Facts, String> {
    match url.strip_prefix("file://") {
        Some(path) => facts_of(std::fs::File::open(path).map_err(|e| format!("{path}: {e}"))?),
        None => facts_of(Remote { agent, url, size, at: 0, pieces: HashMap::new() }),
    }
}

fn facts_of(file: impl Read + Seek) -> Result<Facts, String> {
    let mut zip = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
    let code = zip.index_for_name(horizon_mod_package::manifest::WASM).is_some();
    let mut text = String::new();
    zip.by_name(horizon_mod_package::manifest::MANIFEST)
        .map_err(|e| e.to_string())?
        .take(1 << 20)
        .read_to_string(&mut text)
        .map_err(|e| e.to_string())?;
    let manifest: toml::Table = text.parse().map_err(|e: toml::de::Error| e.to_string())?;
    let needs = manifest.get("dependencies").and_then(|d| d.as_table());
    Ok(Facts {
        code: code || manifest.contains_key("wasm") || manifest.contains_key("native"),
        needs: needs
            .into_iter()
            .flatten()
            .filter(|(_, d)| d.get("optional").and_then(|o| o.as_bool()) != Some(true))
            .map(|(id, _)| id.clone())
            .collect(),
    })
}

/// A file on a server, of which only the pieces read are fetched.
struct Remote<'a> {
    agent: &'a ureq::Agent,
    url: &'a str,
    size: u64,
    at: u64,
    pieces: HashMap<u64, Vec<u8>>,
}

const PIECE: u64 = 64 << 10;

impl Remote<'_> {
    fn fetch(&self, piece: u64) -> io::Result<Vec<u8>> {
        let start = piece * PIECE;
        let length = PIECE.min(self.size - start);
        let response = self
            .agent
            .get(self.url)
            .set("Range", &format!("bytes={start}-{}", start + length - 1))
            .call()
            .map_err(|e| io::Error::other(no_answer(&e)))?;
        // A server without ranges sends the whole file.
        let before = if response.status() == 206 { 0 } else { start };
        let mut reader = response.into_reader();
        io::copy(&mut reader.by_ref().take(before), &mut io::sink())?;
        let mut bytes = Vec::new();
        reader.take(length).read_to_end(&mut bytes)?;
        if bytes.len() as u64 != length {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        Ok(bytes)
    }
}

impl Read for Remote<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.at >= self.size || out.is_empty() {
            return Ok(0);
        }
        let piece = self.at / PIECE;
        if !self.pieces.contains_key(&piece) {
            let bytes = self.fetch(piece)?;
            self.pieces.insert(piece, bytes);
        }
        let from = &self.pieces[&piece][(self.at % PIECE) as usize..];
        let n = from.len().min(out.len());
        out[..n].copy_from_slice(&from[..n]);
        self.at += n as u64;
        Ok(n)
    }
}

impl Seek for Remote<'_> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let at = match to {
            SeekFrom::Start(at) => Some(at),
            SeekFrom::End(by) => self.size.checked_add_signed(by),
            SeekFrom::Current(by) => self.at.checked_add_signed(by),
        };
        self.at = at.ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(code: bool, needs: &[&str]) -> Facts {
        Facts { code, needs: needs.iter().map(|n| (*n).to_owned()).collect() }
    }

    #[test]
    fn a_mod_is_offered_only_with_everything_it_needs() {
        let all = HashMap::from([
            ("ores".to_owned(), facts(false, &[])),
            ("depths".to_owned(), facts(false, &["ores"])),
            ("star".to_owned(), facts(false, &["depths", "ores"])),
            ("zoom".to_owned(), facts(true, &[])),
            ("addon".to_owned(), facts(false, &["zoom"])),
            ("orphan".to_owned(), facts(false, &["not_listed"])),
            ("half".to_owned(), facts(false, &[])),
            ("loop_a".to_owned(), facts(false, &["loop_b"])),
            ("loop_b".to_owned(), facts(false, &["loop_a"])),
        ]);
        let runs = runnable(&all, &HashSet::from(["half"]));
        let mut ids: Vec<&str> = runs.keys().map(String::as_str).collect();
        ids.sort_unstable();
        assert_eq!(ids, ["depths", "loop_a", "loop_b", "ores", "star"]);
        assert_eq!(runs["star"], ["ores", "depths"], "what is needed comes first");
        assert_eq!(runs["loop_a"], ["loop_b"]);
    }

    #[test]
    fn a_summary_tells_what_its_manifest_does_not() {
        let names = [("ores", "Vast Ores"), ("depths", "Vast Depths"), ("doors", "Doors")];
        let told = |text: &str| told_needs("depths", text, names.into_iter());
        assert_eq!(told("Metals of Vast Depths. Needs Vast Ores. With Doors."), ["ores"]);
        assert_eq!(told("Goes well with Vast Ores"), [""; 0]);
    }

    #[test]
    fn a_file_tells_its_code_and_needs() {
        let file = |manifest: &str, extra: &str| {
            let mut zip = zip::ZipWriter::new(io::Cursor::new(Vec::new()));
            for (name, text) in [("horizon-mod.toml", manifest), (extra, "")] {
                zip.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
                io::Write::write_all(&mut zip, text.as_bytes()).unwrap();
            }
            zip.finish().unwrap()
        };
        let content = "id = \"a\"\n[dependencies]\nores = \"^1\"\nextra = { version = \"^1\", optional = true }\n";
        let found = facts_of(file(content, "assets/a.json")).unwrap();
        assert_eq!((found.code, found.needs), (false, vec!["ores".to_owned()]));
        assert!(facts_of(file("id = \"b\"", "mod.wasm")).unwrap().code);
    }
}
