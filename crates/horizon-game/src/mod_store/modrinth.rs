//! Fabric mods from Modrinth, as far as they are data. The console downloads the author's own file
//! and converts it here (`horizon_port_pack::check`): blocks, items, recipes and world generation
//! come along, Java code never runs. A mod that reshapes vanilla's own dimensions, which a converted
//! mod may not, is a data pack already: its file goes as it is into each world created from then on.
//!
//! Modrinth has some 12,000 Fabric mods for this version, and most are code. The converter can't
//! tell a mod that is whole without its code from one that is useless without it, and some
//! converted mods stop the game from starting. So `modrinth.json` lists the exact versions that
//! were converted and then tried in a world on a PC (tools/modrinth_mods.py): a newer one waits
//! for the next release of the port.

use super::{CANCELLED, agent, fetch, no_answer};
use horizon_client::mod_registry::{self, GAME};
use horizon_mod_package::Package;
use horizon_port_pack::check::{self, Verdict};
use horizon_ps4::home::mods;
use horizon_ps4::home::store::{Offer, Store, size};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha512};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

pub(super) const SOURCE: &str = "modrinth";
const API: &str = "https://api.modrinth.com/v2";
/// Where Modrinth keeps every file it lists.
const FILES: &str = "https://cdn.modrinth.com/";
const WORK: &str = "mod-browser/converting";
/// More than any listed mod's jar.
const MAX_JAR: u64 = 128 << 20;
const MAX_ANSWER: u64 = 16 << 20;
const UNREADABLE: &str = "Modrinth's answer can't be read.";

/// A mod of `modrinth.json`.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Tried {
    /// Modrinth's ID of the project.
    project: String,
    /// Its name in addresses.
    slug: String,
    /// Modrinth's ID of the version that was tried.
    version: String,
    /// Its file is used as a data pack for new worlds.
    #[serde(default)]
    pack: bool,
    /// What is missing here, for the player.
    #[serde(default)]
    without: String,
    /// The projects of the list it is no good without.
    #[serde(default)]
    needs: Vec<String>,
}

fn tried() -> Vec<Tried> {
    serde_json::from_str(include_str!("modrinth.json")).expect("modrinth.json (a test reads it)")
}

/// A file to download, as Modrinth lists it.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Jar {
    pub version: String,
    pub number: String,
    url: String,
    pub size: u64,
    pub sha512: String,
    pub title: String,
}

pub struct Modrinth {
    home: PathBuf,
    agent: ureq::Agent,
    jars: Mutex<HashMap<String, Jar>>,
}

impl Modrinth {
    pub fn new(home: &Path) -> Self {
        Self { home: home.into(), agent: agent(), jars: Mutex::default() }
    }

    fn install_one(
        &self,
        tried: &Tried,
        jar: &Jar,
        cancel: &AtomicBool,
        progress: &(dyn Fn(String) + Sync),
    ) -> Result<(), String> {
        let work = self.home.join(WORK);
        let _ = fs::remove_dir_all(&work);
        let disk = |e: std::io::Error| format!("{}: {e}", work.display());
        fs::create_dir_all(&work).map_err(disk)?;
        let done = self.install_in(&work, tried, jar, cancel, progress);
        let _ = fs::remove_dir_all(&work);
        done
    }

    fn install_in(
        &self,
        work: &Path,
        tried: &Tried,
        jar: &Jar,
        cancel: &AtomicBool,
        progress: &(dyn Fn(String) + Sync),
    ) -> Result<(), String> {
        let bytes = get(&self.agent, jar, cancel, progress)?;
        let disk = |e: std::io::Error| format!("{}: {e}", work.display());
        let file = work.join("mod.jar");
        fs::write(&file, bytes).map_err(disk)?;
        let mut entry = json!({
            "source": SOURCE,
            "project": tried.project,
            "slug": tried.slug,
            "title": jar.title,
            "kind": "mod",
            "version": jar.version,
            "number": jar.number,
            "checksum": format!("SHA-512:{}", jar.sha512),
            "page": format!("https://modrinth.com/mod/{}", tried.project),
            "dependency": false,
        });
        if tried.pack {
            let old = mod_registry::installed_from(&self.home, SOURCE)?.remove(&tried.project);
            if let Some((_, old)) = old {
                self.remove_pack(&old)?;
            }
            let id = free_pack(&self.home, &jar.title, &tried.slug)?;
            let to = self.home.join(&id);
            let there = |e: std::io::Error| format!("{}: {e}", to.display());
            fs::create_dir_all(self.home.join(mods::PACKS)).map_err(there)?;
            fs::rename(&file, &to).map_err(there)?;
            entry["file"] = id.into();
            return mod_registry::record(&self.home, entry);
        }
        progress(format!("Converting {}. This can take a few minutes.", jar.title));
        let found = check::check(&file, work)?;
        if found.verdict == Verdict::No {
            return Err(format!("{} can't be converted any more: {}", jar.title, found.summary));
        }
        if cancel.load(Relaxed) {
            return Err(CANCELLED.into());
        }
        // One file: a console's hard disk takes seconds over thousands of small ones at each start.
        let package = work.join(format!("{}.hmod", found.mod_id));
        pack(&work.join("carry"), &package)?;
        entry["verdict"] = found.verdict.label().into();
        entry["skipped"] = json!(found.skipped);
        entry["namespaces"] = json!(found.namespaces);
        mod_registry::install_package(&self.home, &package, entry)?;
        mods::switch(&self.home, &found.mod_id, true)
    }

    fn remove_pack(&self, id: &str) -> Result<(), String> {
        match mods::pack_file(&self.home, id) {
            Some(file) => fs::remove_file(&file).map_err(|e| format!("{}: {e}", file.display())),
            None => Ok(()),
        }
    }

    /// The versions of the installed mods whose files are still there, by project.
    fn installed(&self) -> Result<HashMap<String, String>, String> {
        let all = mod_registry::installed_from(&self.home, SOURCE)?.into_iter();
        Ok(all
            .filter(|(_, (_, file))| {
                self.home.join(file).exists() || mods::pack_file(&self.home, file).is_some()
            })
            .map(|(project, (number, _))| (project, number))
            .collect())
    }
}

impl Store for Modrinth {
    fn list(
        &self,
        _cancel: &AtomicBool,
        progress: &(dyn Fn(String) + Sync),
    ) -> Result<Vec<Offer>, String> {
        progress("Asking Modrinth".into());
        let tried = tried();
        let projects: Vec<&str> = tried.iter().map(|t| t.project.as_str()).collect();
        let ids: Vec<&str> = tried.iter().map(|t| t.version.as_str()).collect();
        let (hits, versions) = look_up(&self.agent, &projects, &ids)?;
        let jars = jars(&tried, &hits, &versions);
        let installed = self.installed()?;
        let offers = offers(&tried, &hits, &jars, &installed);
        *self.jars.lock().unwrap_or_else(|e| e.into_inner()) = jars;
        Ok(offers)
    }

    fn install(
        &self,
        id: &str,
        cancel: &AtomicBool,
        progress: &(dyn Fn(String) + Sync),
    ) -> Result<Vec<String>, String> {
        let tried = tried();
        let installed = self.installed()?;
        let mut ids = Vec::new();
        for t in with_needs(&tried, id) {
            let jar = self.jars.lock().unwrap_or_else(|e| e.into_inner()).get(&t.project).cloned();
            let jar = jar.ok_or("A mod this one needs isn't on Modrinth any more.")?;
            if installed.get(&t.project) != Some(&jar.number) {
                self.install_one(t, &jar, cancel, progress)?;
            }
            ids.push(t.project.clone());
        }
        match ids.is_empty() {
            true => Err("This mod isn't in the list any more.".into()),
            false => Ok(ids),
        }
    }

    fn remove(&self, id: &str) -> Result<(), String> {
        let installed = mod_registry::installed_from(&self.home, SOURCE)?;
        if let Some((_, file)) = installed.get(id).filter(|(_, file)| file.starts_with(mods::PACKS)) {
            self.remove_pack(file)?;
            return mod_registry::forget(&self.home, SOURCE, id);
        }
        let mod_id = mod_registry::remove(&self.home, SOURCE, id)?;
        mods::switch(&self.home, &mod_id, false)
    }
}

/// Modrinth's answer to a question.
pub(super) fn ask(agent: &ureq::Agent, path: &str, query: &[(&str, &str)]) -> Result<Value, String> {
    let request = query
        .iter()
        .fold(agent.get(&format!("{API}{path}")), |r, (name, value)| r.query(name, value));
    let response = request.call().map_err(|e| no_answer(&e))?;
    let body = std::io::Read::take(response.into_reader(), MAX_ANSWER);
    serde_json::from_reader(body).map_err(|_| UNREADABLE.into())
}

/// The pages of `projects`, and the `versions` by their IDs.
pub(super) fn look_up(
    agent: &ureq::Agent,
    projects: &[&str],
    versions: &[&str],
) -> Result<(Vec<Value>, Vec<Value>), String> {
    let any: Vec<String> = projects.iter().map(|p| format!("project_id:{p}")).collect();
    let facets = json!([any]).to_string();
    let mut found = ask(agent, "/search", &[("facets", &facets), ("limit", "100")])?;
    let versions = ask(agent, "/versions", &[("ids", &json!(versions).to_string())])?;
    match (found["hits"].take(), versions) {
        (Value::Array(hits), Value::Array(versions)) => Ok((hits, versions)),
        _ => Err(UNREADABLE.into()),
    }
}

/// Downloads `jar`, whole and undamaged.
pub(super) fn get(
    agent: &ureq::Agent,
    jar: &Jar,
    cancel: &AtomicBool,
    progress: &(dyn Fn(String) + Sync),
) -> Result<Vec<u8>, String> {
    let bytes = fetch(agent, &jar.url, jar.size, cancel, &|have| {
        progress(format!("Downloading {}: {} of {}", jar.title, size(have), size(jar.size)));
    })?;
    match bytes.len() as u64 == jar.size && hex(&Sha512::digest(&bytes)) == jar.sha512 {
        true => Ok(bytes),
        false => Err(format!("{} arrived damaged.", jar.title)),
    }
}

/// The files of the tried versions Modrinth still has, by project.
fn jars(tried: &[Tried], hits: &[Value], versions: &[Value]) -> HashMap<String, Jar> {
    tried
        .iter()
        .filter_map(|t| {
            let hit = hits.iter().find(|h| h["project_id"] == t.project.as_str())?;
            let version = versions
                .iter()
                .find(|v| v["id"] == t.version.as_str() && v["project_id"] == t.project.as_str())?;
            Some((t.project.clone(), jar_of(version, hit["title"].as_str()?, &["fabric"])?))
        })
        .collect()
}

/// The file of `version`, when it is for this Minecraft and one of `loaders`.
pub(super) fn jar_of(version: &Value, title: &str, loaders: &[&str]) -> Option<Jar> {
    let has = |list: &str, what: &str| version[list].as_array().is_some_and(|l| l.iter().any(|v| v == what));
    if !loaders.iter().any(|loader| has("loaders", loader)) || !has("game_versions", GAME) {
        return None;
    }
    let files = version["files"].as_array()?;
    let file = files.iter().find(|f| f["primary"] == true).or(files.first())?;
    let url = file["url"].as_str().filter(|url| url.starts_with(FILES))?;
    Some(Jar {
        version: version["id"].as_str()?.into(),
        number: version["version_number"].as_str()?.into(),
        url: url.into(),
        size: file["size"].as_u64().filter(|size| *size <= MAX_JAR)?,
        sha512: file["hashes"]["sha512"].as_str()?.to_ascii_lowercase(),
        title: title.into(),
    })
}

/// The tried mods Modrinth still has for this Minecraft, most downloaded first.
fn offers(
    tried: &[Tried],
    hits: &[Value],
    jars: &HashMap<String, Jar>,
    installed: &HashMap<String, String>,
) -> Vec<Offer> {
    let mut found: Vec<(u64, Offer)> = tried
        .iter()
        .filter_map(|t| {
            let hit = hits.iter().find(|h| h["project_id"] == t.project.as_str())?;
            let all = with_needs(tried, &t.project);
            // Not without what it needs.
            let needed: Option<Vec<&Jar>> = all.iter().map(|n| jars.get(&n.project)).collect();
            let needed = needed?;
            let jar = &jars[&t.project];
            let text = |key: &str| hit[key].as_str().unwrap_or_default().to_owned();
            let mut description = text("description");
            if !t.without.is_empty() {
                description = format!("{description}\n\nMissing here: {}", t.without);
            }
            description.push_str(match t.pack {
                true => "\n\nOnly worlds you create after installing it have it, and they keep it: \
                    removing it here doesn't change them.",
                false => "\n\nThis is a Fabric mod from Modrinth. Your console downloads it and \
                    converts it for Horizon.",
            });
            let offer = Offer {
                id: t.project.clone(),
                name: text("title"),
                summary: text("description"),
                description,
                authors: text("author"),
                version: jar.number.clone(),
                size: jar.size,
                installed: installed.get(&t.project).cloned(),
                needs: needed[..needed.len() - 1].iter().map(|n| n.title.clone()).collect(),
            };
            Some((hit["downloads"].as_u64().unwrap_or(0), offer))
        })
        .collect();
    found.sort_by(|a, b| b.0.cmp(&a.0));
    found.into_iter().map(|(_, offer)| offer).collect()
}

/// `id`'s mod after everything it needs; empty when the list hasn't got it all.
fn with_needs<'a>(tried: &'a [Tried], id: &str) -> Vec<&'a Tried> {
    fn add<'a>(tried: &'a [Tried], id: &str, out: &mut Vec<&'a Tried>, depth: usize) -> Option<()> {
        if out.iter().any(|t| t.project == id) {
            return Some(());
        }
        let own = tried.iter().find(|t| t.project == id).filter(|_| depth < 8)?;
        for need in &own.needs {
            add(tried, need, out, depth + 1)?;
        }
        out.push(own);
        Some(())
    }
    let mut out = Vec::new();
    match add(tried, id, &mut out, 0) {
        Some(()) => out,
        None => Vec::new(),
    }
}

/// Packs the converted mod's folder as a `.hmod` file, checked as the game checks one.
fn pack(folder: &Path, to: &Path) -> Result<(), String> {
    fn walk(dir: &Path, name: &str, out: &mut Vec<(String, Vec<u8>)>) -> std::io::Result<()> {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let file = entry.file_name();
            let file = file.to_str().ok_or(std::io::ErrorKind::InvalidData)?;
            let name = if name.is_empty() { file.to_owned() } else { format!("{name}/{file}") };
            match entry.file_type()?.is_dir() {
                true => walk(&entry.path(), &name, out)?,
                false => out.push((name, fs::read(entry.path())?)),
            }
        }
        Ok(())
    }
    let mut files = Vec::new();
    walk(folder, "", &mut files).map_err(|e| format!("{}: {e}", folder.display()))?;
    files.sort();
    let at = files
        .iter()
        .position(|(name, _)| name == horizon_mod_package::manifest::MANIFEST)
        .ok_or("The converted mod has no manifest.")?;
    let manifest = String::from_utf8(files.remove(at).1).map_err(|e| e.to_string())?;
    let files: Vec<(&str, &[u8])> = files.iter().map(|(n, b)| (n.as_str(), b.as_slice())).collect();
    let bytes = Package::write_files(&manifest, &files)?;
    fs::write(to, bytes).map_err(|e| format!("{}: {e}", to.display()))
}

/// A data pack file no other pack has: two mods may share a title.
fn free_pack(home: &Path, title: &str, slug: &str) -> Result<String, String> {
    let title = file_name(title);
    let ids = [title.clone(), format!("{title} - {slug}")].map(|name| format!("{}/{name}.zip", mods::PACKS));
    let free = ids.iter().find(|id| mods::pack_file(home, id).is_none());
    free.cloned().ok_or_else(|| format!("{} is already there: move it away first.", ids[1]))
}

/// `title` as a file's name, which the world's list of data packs shows.
pub(super) fn file_name(title: &str) -> String {
    title.chars().filter(|c| c.is_ascii_alphanumeric() || " -_'".contains(*c)).collect()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_is_whole() {
        let tried = tried();
        for t in &tried {
            assert!(!with_needs(&tried, &t.project).is_empty(), "{} needs a mod not listed", t.slug);
            assert_eq!(tried.iter().filter(|o| o.project == t.project).count(), 1, "{}", t.slug);
        }
        // The folder the game reads.
        assert_eq!(mods::PACKS, horizon_client::datapack::NEW_WORLD_PACKS);
        // Modrinth answers at most this many.
        assert!(tried.len() <= 100);
    }

    #[test]
    fn two_packs_of_one_title_get_files_of_their_own() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        let first = free_pack(home, "Structures", "one").unwrap();
        assert_eq!(first, "new-world-datapacks/Structures.zip");
        // Switched off, it still has its name.
        fs::create_dir_all(home.join("new-world-datapacks-off")).unwrap();
        fs::write(home.join("new-world-datapacks-off/Structures.zip"), "").unwrap();
        let second = free_pack(home, "Structures", "two").unwrap();
        assert_eq!(second, "new-world-datapacks/Structures - two.zip");
    }

    #[test]
    fn a_mod_is_offered_with_a_file_for_this_game() {
        let version = |loader: &str, game: &str, url: &str| {
            json!({ "id": "v", "version_number": "2.0", "loaders": [loader], "game_versions": [game],
                "files": [{ "primary": true, "size": 5, "url": url, "hashes": { "sha512": "AB" } }] })
        };
        let there = "https://cdn.modrinth.com/data/a/b.jar";
        let jar = jar_of(&version("fabric", GAME, there), "Towns", &["fabric"]).unwrap();
        assert_eq!((jar.number.as_str(), jar.sha512.as_str()), ("2.0", "ab"));
        assert_eq!(jar_of(&version("forge", GAME, there), "", &["fabric"]), None);
        assert_eq!(jar_of(&version("fabric", "1.21", there), "", &["fabric"]), None);
        assert_eq!(jar_of(&version("fabric", GAME, "https://elsewhere.com/b.jar"), "", &["fabric"]), None);

        let tried: Vec<Tried> = serde_json::from_value(json!([
            { "project": "towns", "slug": "towns", "version": "v-towns" },
            { "project": "more", "slug": "more", "version": "v-more", "needs": ["towns"], "without": "The bell." },
            { "project": "lone", "slug": "lone", "version": "v-lone", "needs": ["gone"] },
            { "project": "gone", "slug": "gone", "version": "v-gone" },
        ]))
        .unwrap();
        let hit = |id: &str, downloads: u64| json!({ "project_id": id, "title": id, "downloads": downloads });
        let hits = [hit("towns", 5), hit("more", 9), hit("lone", 1)];
        let of = |id: &str, project: &str| {
            let mut v = version("fabric", GAME, there);
            (v["id"], v["project_id"]) = (json!(id), json!(project));
            v
        };
        let versions = [of("v-more", "more"), of("v-towns", "towns"), of("newer", "towns"), of("v-lone", "lone")];
        let jars = jars(&tried, &hits, &versions);
        assert_eq!(jars["towns"].version, "v-towns", "the tried version, not a newer one");
        let installed = HashMap::from([("towns".to_owned(), "1.0".to_owned())]);
        let offers = offers(&tried, &hits, &jars, &installed);
        let ids: Vec<&str> = offers.iter().map(|o| o.id.as_str()).collect();
        assert_eq!(ids, ["more", "towns"], "by downloads, and not without what is needed");
        assert_eq!(offers[0].needs, ["towns"]);
        assert!(offers[0].description.contains("Missing here: The bell."));
        assert!(offers[1].has_update());
    }
}
