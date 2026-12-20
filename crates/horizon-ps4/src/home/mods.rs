//! The installed mods and their switches, in the list the game itself keeps.

use horizon_mod_package::manifest::{self, Manifest, Package};
use horizon_mod_package::mod_list::{DIR, FILE, ModList};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

/// The manifests of the mods built into the program.
static BUILT_IN: Mutex<Vec<&str>> = Mutex::new(Vec::new());

/// Lists a mod built into the program among the installed ones.
pub fn add_built_in(manifest: &'static str) {
    BUILT_IN.lock().unwrap_or_else(PoisonError::into_inner).push(manifest);
}

/// The data packs the game copies into each new world, and where the ones switched off wait.
pub const PACKS: &str = "new-world-datapacks";
const PACKS_OFF: &str = "new-world-datapacks-off";

/// A `.hmod` file or folder in the game's mods folder, or a data pack for new worlds.
#[derive(Clone, Debug, PartialEq)]
pub struct Mod {
    /// What [`switch`] takes: a mod's ID, or a pack's file. None for a file that can't be read.
    pub id: Option<String>,
    pub name: String,
    pub detail: String,
    pub on: bool,
}

pub fn installed(dir: &Path) -> Vec<Mod> {
    installed_with(dir, &BUILT_IN.lock().unwrap_or_else(PoisonError::into_inner))
}

pub(super) fn installed_with(dir: &Path, built_in: &[&str]) -> Vec<Mod> {
    let list = ModList::load(dir);
    let read = |path: PathBuf| match Package::read(&path) {
        Ok(package) if package.is_native() => Mod {
            id: None,
            name: package.manifest.name,
            detail: "Has to be built into the game, so it can't run on a PS4".into(),
            on: false,
        },
        Ok(package) => Mod {
            on: list.enabled.contains(&package.manifest.id),
            id: Some(package.manifest.id),
            name: package.manifest.name,
            detail: package.manifest.version,
        },
        Err(e) => Mod {
            id: None,
            name: path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            detail: format!("Can't be read: {e}"),
            on: false,
        },
    };
    let mut mods: Vec<Mod> = manifest::find(&dir.join(DIR)).into_iter().map(read).collect();
    let built_in = built_in.iter().filter_map(|text| {
        Manifest::parse(text).inspect_err(|e| eprintln!("A built-in mod isn't listed: {e}")).ok()
    });
    for m in built_in {
        // One in the mods folder takes the place of the one built in.
        if !mods.iter().any(|other| other.id.as_ref() == Some(&m.id)) {
            mods.push(Mod {
                on: list.enabled.contains(&m.id),
                id: Some(m.id),
                name: m.name,
                detail: format!("Comes with the game. {}", m.description),
            });
        }
    }
    for (folder, on) in [(PACKS, true), (PACKS_OFF, false)] {
        let files = fs::read_dir(dir.join(folder)).into_iter().flatten().flatten();
        let names = files.filter_map(|file| file.file_name().into_string().ok());
        mods.extend(names.filter_map(|file| {
            Some(Mod {
                name: file.strip_suffix(".zip")?.into(),
                id: Some(format!("{PACKS}/{file}")),
                detail: "Goes into worlds you create while it's on, and stays in them".into(),
                on,
            })
        }));
    }
    mods.sort_by_key(|m| m.name.to_lowercase());
    mods
}

/// Where the pack `id` ([`PACKS`]`/<file>`) is now, on or off.
pub fn pack_file(dir: &Path, id: &str) -> Option<PathBuf> {
    let file = id.strip_prefix(PACKS)?.strip_prefix('/').filter(|f| !f.contains(['/', '\\']))?;
    [PACKS, PACKS_OFF].map(|folder| dir.join(folder).join(file)).into_iter().find(|p| p.is_file())
}

pub fn switch(dir: &Path, id: &str, on: bool) -> Result<(), String> {
    if let Some(from) = pack_file(dir, id) {
        let folder = dir.join(if on { PACKS } else { PACKS_OFF });
        let to = folder.join(from.file_name().unwrap_or_default());
        return fs::create_dir_all(&folder)
            .and_then(|()| fs::rename(&from, &to))
            .map_err(|e| format!("{}: {e}", to.display()));
    }
    let mut list = ModList::load(dir);
    if on {
        list.enabled.insert(id.to_owned());
        list.disabled.remove(id);
    } else {
        list.enabled.remove(id);
    }
    fs::write(dir.join(FILE), list.serialize()).map_err(|e| format!("{FILE}: {e}"))
}
