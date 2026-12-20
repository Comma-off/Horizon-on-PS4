//! Shader packs from Modrinth, in the `shaders/` format the game reads (`horizon-shaders`). The
//! console downloads the author's own file into `shaderpacks/`; the game's Shader Packs page picks
//! one. `shaders.json` lists the exact versions that were tried in a world on a PC
//! (tools/modrinth_shaders.py): not every pack works in Horizon.

use super::agent;
use super::modrinth::{Jar, SOURCE, file_name, get, jar_of, look_up};
use horizon_client::mod_registry;
use horizon_client::shader_pack_list::DIR;
use horizon_ps4::home::store::{Offer, Store};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;

/// A pack of `shaders.json`.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Tried {
    /// Modrinth's ID of the project.
    project: String,
    /// Its name in addresses.
    slug: String,
    /// Modrinth's ID of the version that was tried.
    version: String,
    /// What is different here, for the player.
    #[serde(default)]
    note: String,
}

fn tried() -> Vec<Tried> {
    serde_json::from_str(include_str!("shaders.json")).expect("shaders.json (a test reads it)")
}

pub struct Shaders {
    home: PathBuf,
    agent: ureq::Agent,
    packs: Mutex<HashMap<String, Jar>>,
}

impl Shaders {
    pub fn new(home: &Path) -> Self {
        Self { home: home.into(), agent: agent(), packs: Mutex::default() }
    }

    /// Puts a downloaded pack in its place, instead of its earlier version.
    fn place(&self, tried: &Tried, pack: &Jar, bytes: &[u8]) -> Result<(), String> {
        let id = format!("{DIR}/{}.zip", file_name(&pack.title));
        let old = mod_registry::installed_from(&self.home, SOURCE)?.remove(&tried.project);
        let old = old.map(|(_, file)| file).filter(|file| is_pack_file(file));
        let to = self.home.join(&id);
        if to.exists() && old.as_ref() != Some(&id) {
            return Err(format!("{id} is already there: move it away first."));
        }
        let there = |e: std::io::Error| format!("{}: {e}", to.display());
        fs::create_dir_all(self.home.join(DIR)).map_err(there)?;
        // The game never sees half a file.
        let part = self.home.join(DIR).join(".download");
        fs::write(&part, bytes).and_then(|()| fs::rename(&part, &to)).map_err(there)?;
        if let Some(old) = old.filter(|old| *old != id) {
            let _ = fs::remove_file(self.home.join(old));
        }
        mod_registry::record(
            &self.home,
            json!({
                "source": SOURCE,
                "project": tried.project,
                "slug": tried.slug,
                "title": pack.title,
                "kind": "shaderpack",
                "version": pack.version,
                "number": pack.number,
                "file": id,
                "checksum": format!("SHA-512:{}", pack.sha512),
                "page": format!("https://modrinth.com/shader/{}", tried.project),
                "dependency": false,
            }),
        )
    }
}

/// Whether a record's file is one directly in the packs' folder: anyone can edit the records.
fn is_pack_file(file: &str) -> bool {
    file.strip_prefix(DIR)
        .and_then(|f| f.strip_prefix('/'))
        .is_some_and(|f| !f.contains(['/', '\\']) && f.ends_with(".zip"))
}

impl Store for Shaders {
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
        let mut installed = mod_registry::installed_from(&self.home, SOURCE)?;
        installed.retain(|_, (_, file)| self.home.join(file).is_file());
        let found = offers(&tried, &hits, &versions, &installed);
        let (offers, packs) = found.into_iter().map(|(o, pack)| (o.clone(), (o.id, pack))).unzip();
        *self.packs.lock().unwrap_or_else(|e| e.into_inner()) = packs;
        Ok(offers)
    }

    fn install(
        &self,
        id: &str,
        cancel: &AtomicBool,
        progress: &(dyn Fn(String) + Sync),
    ) -> Result<Vec<String>, String> {
        let tried = tried().into_iter().find(|t| t.project == id);
        let pack = self.packs.lock().unwrap_or_else(|e| e.into_inner()).get(id).cloned();
        let (Some(tried), Some(pack)) = (tried, pack) else {
            return Err("This shader pack isn't in the list any more.".into());
        };
        let bytes = get(&self.agent, &pack, cancel, progress)?;
        self.place(&tried, &pack, &bytes)?;
        Ok(vec![tried.project])
    }

    fn remove(&self, id: &str) -> Result<(), String> {
        let installed = mod_registry::installed_from(&self.home, SOURCE)?;
        if let Some((_, file)) = installed.get(id).filter(|(_, file)| is_pack_file(file)) {
            let file = self.home.join(file);
            match fs::remove_file(&file) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    return Err(format!("{}: {e}", file.display()));
                }
                _ => {}
            }
        }
        mod_registry::forget(&self.home, SOURCE, id)
    }
}

/// The tried packs Modrinth still has for this Minecraft, most downloaded first.
fn offers(
    tried: &[Tried],
    hits: &[Value],
    versions: &[Value],
    installed: &HashMap<String, (String, String)>,
) -> Vec<(Offer, Jar)> {
    let mut found: Vec<(u64, Offer, Jar)> = tried
        .iter()
        .filter_map(|t| {
            let hit = hits.iter().find(|h| h["project_id"] == t.project.as_str())?;
            let version = versions
                .iter()
                .find(|v| v["id"] == t.version.as_str() && v["project_id"] == t.project.as_str())?;
            let text = |key: &str| hit[key].as_str().unwrap_or_default().to_owned();
            let pack = jar_of(version, &text("title"), &["iris", "optifine"])?;
            let note = if t.note.is_empty() { String::new() } else { format!("\n\n{}", t.note) };
            let offer = Offer {
                id: t.project.clone(),
                name: text("title"),
                summary: text("description"),
                description: format!(
                    "{}{note}\n\nTo use it, pick it in the game: Options, Video Settings, Shaders, \
                     Shader Packs. The first time takes a while, and shader packs make the game slower.",
                    text("description")
                ),
                authors: text("author"),
                version: pack.number.clone(),
                size: pack.size,
                installed: installed.get(&t.project).map(|(number, _)| number.clone()),
                needs: Vec::new(),
            };
            Some((hit["downloads"].as_u64().unwrap_or(0), offer, pack))
        })
        .collect();
    found.sort_by(|a, b| b.0.cmp(&a.0));
    found.into_iter().map(|(_, offer, pack)| (offer, pack)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use horizon_client::mod_registry::GAME;

    #[test]
    fn a_pack_is_placed_updated_and_removed() {
        let home = tempfile::tempdir().unwrap();
        let tried = tried().remove(0);
        let id = tried.project.as_str();
        let of = |number: &str, title: &str| {
            let hits = [json!({ "project_id": id, "title": title, "downloads": 1 })];
            let versions = [json!({ "id": tried.version, "project_id": id, "version_number": number,
                "loaders": ["iris"], "game_versions": [GAME], "files": [{ "primary": true, "size": 3,
                "url": "https://cdn.modrinth.com/data/a/b.zip", "hashes": { "sha512": "AB" } }] })];
            let installed = mod_registry::installed_from(home.path(), SOURCE).unwrap();
            offers(std::slice::from_ref(&tried), &hits, &versions, &installed).remove(0)
        };
        let shaders = Shaders::new(home.path());
        let files = || {
            let dir = fs::read_dir(home.path().join("shaderpacks")).unwrap();
            dir.map(|f| f.unwrap().file_name().into_string().unwrap()).collect::<Vec<_>>()
        };
        shaders.place(&tried, &of("1", "Glow: One").1, b"one").unwrap();
        assert_eq!(files(), ["Glow One.zip"]);
        let (offer, newer) = of("2", "Glow Two");
        assert!(offer.has_update());
        shaders.place(&tried, &newer, b"two").unwrap();
        assert_eq!(files(), ["Glow Two.zip"], "the earlier file is gone");
        shaders.remove(id).unwrap();
        assert_eq!((files().len(), of("2", "Glow Two").0.installed), (0, None));

        // Someone's own file stays.
        fs::write(home.path().join("shaderpacks/Glow Two.zip"), "mine").unwrap();
        assert!(shaders.place(&tried, &newer, b"two").is_err());
        assert_eq!(fs::read(home.path().join("shaderpacks/Glow Two.zip")).unwrap(), b"mine");
    }

    #[test]
    #[ignore = "downloads every listed pack from Modrinth"]
    fn every_listed_pack_installs() {
        let home = tempfile::tempdir().unwrap();
        let shaders = Shaders::new(home.path());
        let cancel = AtomicBool::new(false);
        let offers = shaders.list(&cancel, &|_| ()).unwrap();
        assert_eq!(offers.len(), tried().len());
        for offer in &offers {
            shaders.install(&offer.id, &cancel, &|_| ()).unwrap();
        }
        assert!(shaders.list(&cancel, &|_| ()).unwrap().iter().all(|o| o.installed.is_some()));
        let found = horizon_client::shader_pack_list::scan(&home.path().join(DIR));
        assert_eq!(found.len(), offers.len(), "the game lists them all");
    }
}
