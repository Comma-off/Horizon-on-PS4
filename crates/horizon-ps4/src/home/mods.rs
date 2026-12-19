//! The installed mods and their switches, in the list the game itself keeps.

use horizon_mod_package::manifest::{self, Package};
use horizon_mod_package::mod_list::{DIR, FILE, ModList};
use std::fs;
use std::path::{Path, PathBuf};

/// A `.hmod` file or folder in the game's mods folder.
#[derive(Clone, Debug, PartialEq)]
pub struct Mod {
    /// None for a file that can't be read.
    pub id: Option<String>,
    pub name: String,
    pub detail: String,
    pub on: bool,
}

pub fn installed(dir: &Path) -> Vec<Mod> {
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
    manifest::find(&dir.join(DIR)).into_iter().map(read).collect()
}

pub fn switch(dir: &Path, id: &str, on: bool) -> Result<(), String> {
    let mut list = ModList::load(dir);
    if on {
        list.enabled.insert(id.to_owned());
        list.disabled.remove(id);
    } else {
        list.enabled.remove(id);
    }
    fs::write(dir.join(FILE), list.serialize()).map_err(|e| format!("{FILE}: {e}"))
}
