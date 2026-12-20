//! The mods that can be downloaded, as the home screen needs them. What fetches them is the
//! game's own registry code (`horizon-game`), so this crate stays free of the engine.

use std::sync::atomic::AtomicBool;

/// A mod this console can download and run.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Offer {
    pub id: String,
    pub name: String,
    pub summary: String,
    pub description: String,
    pub authors: String,
    pub version: String,
    /// The download, in bytes.
    pub size: u64,
    /// The version installed here.
    pub installed: Option<String>,
    /// The names of the other mods it can't do without, which are installed with it.
    pub needs: Vec<String>,
}

impl Offer {
    pub fn has_update(&self) -> bool {
        self.installed.as_ref().is_some_and(|have| *have != self.version)
    }
}

/// Where mods and shader packs come from, in the order of the Mods page.
pub const SOURCES: [(&str, &str); 3] = [
    ("Get Horizon mods", "Made for Horizon: new blocks, items and structures"),
    ("Get Fabric mods", "From Modrinth: new structures, landscapes and blocks"),
    ("Get shader packs", "From Modrinth: light, shadows and water. They make the game slower"),
];

pub trait Store {
    /// The mods, most downloaded first. `progress` gets what is being done.
    fn list(
        &self,
        cancel: &AtomicBool,
        progress: &(dyn Fn(String) + Sync),
    ) -> Result<Vec<Offer>, String>;

    /// Installs or updates a mod and what it needs, turns them on, and gives their IDs.
    fn install(
        &self,
        id: &str,
        cancel: &AtomicBool,
        progress: &(dyn Fn(String) + Sync),
    ) -> Result<Vec<String>, String>;

    /// Removes a mod and turns it off.
    fn remove(&self, id: &str) -> Result<(), String>;
}

/// `bytes` for people: "85 KB", "4.5 MB".
pub fn size(bytes: u64) -> String {
    match bytes {
        0..1_000_000 => format!("{} KB", bytes.div_ceil(1000).max(1)),
        _ => format!("{:.1} MB", bytes as f64 / 1e6),
    }
}

/// A description's Markdown as plain paragraphs: without its marks, pictures and link addresses.
pub fn plain(markdown: &str) -> Vec<String> {
    let mut paragraphs = vec![String::new()];
    for line in markdown.lines().map(str::trim) {
        let item = line.starts_with("- ") || line.starts_with("* ");
        let heading = line.starts_with('#');
        let table = line.starts_with('|') || line.starts_with("```");
        let text = words(line.trim_start_matches(['#', '>', ' ']).trim_start_matches(['-', '*']).trim());
        if line.is_empty() || item || heading || table {
            paragraphs.push(String::new());
        }
        if text.is_empty() || table {
            continue;
        }
        let last = paragraphs.last_mut().expect("never empty");
        if !last.is_empty() {
            last.push(' ');
        } else if item {
            last.push_str("• ");
        }
        last.push_str(&text);
        if heading {
            paragraphs.push(String::new());
        }
    }
    paragraphs.retain(|p| !p.is_empty());
    paragraphs
}

/// `[text](address)` as `text`, `![picture](address)` as nothing, and no `**` or backticks.
fn words(line: &str) -> String {
    let mut out = String::new();
    let mut rest = line;
    while let Some(open) = rest.find('[') {
        let link = rest[open..].find("](").and_then(|middle| {
            let end = rest[open + middle..].find(')')?;
            Some((&rest[open + 1..open + middle], open + middle + end + 1))
        });
        let Some((text, end)) = link else { break };
        match rest[..open].strip_suffix('!') {
            Some(before) => out.push_str(before),
            None => {
                out.push_str(&rest[..open]);
                out.push_str(text);
            }
        }
        rest = &rest[end..];
    }
    out.push_str(rest);
    out.replace("**", "").replace('`', "").trim().to_owned()
}
