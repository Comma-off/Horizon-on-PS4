//! Horizon's list of mods on the console, kept as the launcher keeps it on a PC
//! (`launcher/src/browser/horizon/list.rs`): the signed registry list names the index by its
//! SHA-256, and only an index with that SHA-256 is stored for the game to read.
#![forbid(unsafe_code)]

use horizon_platform::mod_package::index::record::{self, MAX_INDEX, Pin, Record};
use horizon_release_sign::dist::{self, Body, Kind};
use horizon_release_sign::dist_store::{self, Anchor};
use horizon_release_sign::sha256_hex;
use std::io::Read;
use std::path::Path;
use std::time::Duration;

/// Where the signed lists verified last are kept, in the game folder.
const LISTS: &str = "dist";

/// Adds the mods built into the program, all off until the player turns them on.
pub fn register() {
    use horizon_not_enough_tooltips::{BUILT, MANIFEST_TOML, entry};
    horizon_ps4::home::mods::add_built_in(MANIFEST_TOML);
    horizon_game::register_builtin_mod(horizon_game::BuiltinMod {
        built: BUILT,
        manifest_toml: MANIFEST_TOML,
        entry,
        legacy_preferences: |_, _, _| {},
    });
}

/// Brings the verified index in `home` up to date.
pub fn refresh(home: &Path) -> Result<(), String> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(20))
        .https_only(true)
        .user_agent(concat!("horizon-on-ps4/", env!("CARGO_PKG_VERSION")))
        .build();
    let get = |url: &str, cap: usize| get(&agent, url, cap);
    let bases: Vec<String> = horizon_addresses::DIST_BASES.iter().map(|b| (*b).into()).collect();
    refresh_from(home, &Anchor::built_in(), &bases, &get)
}

fn refresh_from(
    home: &Path,
    anchor: &Anchor<'_>,
    bases: &[String],
    get: &dyn Fn(&str, usize) -> Result<Vec<u8>, String>,
) -> Result<(), String> {
    let failed = std::cell::RefCell::new(None);
    let asked = |url: &str, cap: usize| {
        get(url, cap).inspect_err(|e| *failed.borrow_mut() = Some(e.clone()))
    };
    let snapshot = dist_store::refresh(&home.join(LISTS), anchor, bases, asked)?.snapshot;
    let list = snapshot
        .list(Kind::Registry)
        .map_err(|e| failed.borrow_mut().take().unwrap_or(e))?;
    let Body::Registry(registry) = &list.body else {
        return Err("Horizon's list of mods is another list.".into());
    };
    let pin = Pin { sha256: registry.index.sha256.clone(), size: registry.index.size };
    let record = Record { epoch: list.epoch, seq: list.seq, index: pin.clone() };
    if pin.size > MAX_INDEX {
        return Err("Horizon's list of mods is too large.".into());
    }
    let mut why = String::from("The list of mods names no server.");
    let index = match record::read(home, Some(&pin)) {
        Ok(_) if record::stored(home).ok().flatten().as_ref() == Some(&record) => return Ok(()),
        Ok(text) => Some(text.into_bytes()),
        Err(_) => registry.bases.iter().find_map(|base| {
            match get(&dist::fill(base, "objects", &pin.sha256), pin.size as usize) {
                Ok(b) if b.len() as u64 == pin.size && sha256_hex(&b) == pin.sha256 => Some(b),
                Ok(_) => {
                    why = "The list of mods arrived damaged.".into();
                    None
                }
                Err(e) => {
                    why = e;
                    None
                }
            }
        }),
    };
    record::store(home, &record, &index.ok_or(why)?)
}

/// `url`'s body, at most one byte more than `cap`: what reads it refuses one that long.
fn get(agent: &ureq::Agent, url: &str, cap: usize) -> Result<Vec<u8>, String> {
    let response = agent.get(url).call().map_err(|e| match e {
        ureq::Error::Status(code, _) => format!("Horizon's server answered {code}."),
        ureq::Error::Transport(e) => {
            format!("Horizon's server can't be reached ({:?}). Is the console online?", e.kind())
        }
    })?;
    let mut body = Vec::new();
    response
        .into_reader()
        .take(cap as u64 + 1)
        .read_to_end(&mut body)
        .map_err(|_| "The connection was lost.".to_owned())?;
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_home_screen_lists_the_mods_built_in() {
        register();
        let mods = horizon_ps4::home::mods::installed(Path::new("/nowhere"));
        let listed: Vec<_> = mods.iter().map(|m| (m.name.as_str(), m.on)).collect();
        assert_eq!(listed, [("Not Enough Tooltips", false)]);
    }
}
