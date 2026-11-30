//! Finding and loading packs: the ones built into the app (`packs/`) plus
//! folders under `~/.config/keymesh/packs/<id>/pack.toml`, which win on a
//! shared id. `packs/catalog.toml` sorts the built-in ones into a few
//! categories by how they sound (thocky, clacky, …), which the menu follows.

use std::io;
use std::path::PathBuf;

use include_dir::{Dir, include_dir};
use keymesh_sound::{PackError, SamplePack, ToneConfig};

static PACKS: Dir<'_> = include_dir!("$CARGO_MANIFEST_DIR/../packs");

pub const DEFAULT: &str = "cream";

/// A pack as the menu shows it.
pub struct PackInfo {
    pub id: String,
    pub name: String,
}

/// A group of packs that sound alike, as the menu shows it.
pub struct Category {
    pub name: String,
    /// A few words on the sound, under the category name.
    pub about: String,
    pub packs: Vec<PackInfo>,
}

/// Packs of your own (recorded or added) that the catalog doesn't list.
const YOURS: &str = "Your packs";

#[derive(serde::Deserialize)]
struct CatalogFile {
    category: Vec<CategoryEntry>,
}

#[derive(serde::Deserialize)]
struct CategoryEntry {
    name: String,
    about: String,
    switches: Vec<String>,
}

fn user_dir() -> PathBuf {
    crate::config::dir().join("packs")
}

fn embedded_file(id: &str, path: &str) -> Option<&'static [u8]> {
    PACKS.get_file(format!("{id}/{path}")).map(|f| f.contents())
}

fn embedded_ids() -> Vec<String> {
    PACKS
        .dirs()
        .filter_map(|d| d.path().file_name()?.to_str().map(str::to_owned))
        .filter(|id| embedded_file(id, "pack.toml").is_some())
        .collect()
}

fn user_ids() -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(user_dir()) else { return Vec::new() };
    entries
        .flatten()
        .filter(|e| e.path().join("pack.toml").is_file())
        .filter_map(|e| e.file_name().into_string().ok())
        .collect()
}

fn catalog_file() -> Vec<CategoryEntry> {
    PACKS
        .get_file("catalog.toml")
        .and_then(|f| f.contents_utf8())
        .and_then(|text| toml::from_str::<CatalogFile>(text).ok())
        .map(|c| c.category)
        .unwrap_or_default()
}

/// Click packs (`pointer/<name>`), embedded and your own, by name.
pub fn pointer_catalog() -> Vec<PackInfo> {
    let mut ids: Vec<String> = PACKS
        .get_dir("pointer")
        .map(|d| {
            d.dirs()
                .filter_map(|d| d.path().file_name()?.to_str().map(|n| format!("pointer/{n}")))
                .filter(|id| embedded_file(id, "pack.toml").is_some())
                .collect()
        })
        .unwrap_or_default();
    if let Ok(entries) = std::fs::read_dir(user_dir().join("pointer")) {
        for e in entries.flatten() {
            let id = format!("pointer/{}", e.file_name().to_string_lossy());
            if e.path().join("pack.toml").is_file() && !ids.contains(&id) {
                ids.push(id);
            }
        }
    }
    let mut packs: Vec<PackInfo> = ids.into_iter().map(|id| PackInfo { name: display_name(&id), id }).collect();
    packs.sort_by_key(|p| p.name.to_lowercase());
    packs
}

/// The pack's display name from its manifest, or its id.
fn display_name(id: &str) -> String {
    let user = std::fs::read_to_string(user_dir().join(id).join("pack.toml")).ok();
    let text = user.or_else(|| embedded_file(id, "pack.toml").and_then(|b| String::from_utf8(b.to_vec()).ok()));
    text.and_then(|t| t.parse::<toml::Table>().ok())
        .and_then(|t| t.get("name").and_then(|v| v.as_str()).map(str::to_owned))
        .unwrap_or_else(|| id.to_string())
}

/// Every available pack, by category in catalog order; packs the catalog
/// doesn't list (your own, or a new one not sorted yet) come last.
pub fn catalog() -> Vec<Category> {
    let mut ids = embedded_ids();
    for id in user_ids() {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    let info = |id: &String| PackInfo { id: id.clone(), name: display_name(id) };
    let entries = catalog_file();
    let mut categories: Vec<Category> = entries
        .iter()
        .map(|c| Category {
            name: c.name.clone(),
            about: c.about.clone(),
            packs: c.switches.iter().filter(|id| ids.contains(id)).map(info).collect(),
        })
        .filter(|c| !c.packs.is_empty())
        .collect();
    let mut rest: Vec<PackInfo> =
        ids.iter().filter(|id| !entries.iter().any(|c| c.switches.contains(id))).map(info).collect();
    if !rest.is_empty() {
        rest.sort_by_key(|p| p.name.to_lowercase());
        categories.push(Category { name: YOURS.into(), about: "Recorded or added by you".into(), packs: rest });
    }
    categories
}

pub fn load(id: &str, tone: ToneConfig, seed: u64) -> Result<SamplePack, PackError> {
    let folder = user_dir().join(id);
    if folder.join("pack.toml").is_file() {
        return SamplePack::from_dir(&folder, tone, seed);
    }
    if embedded_file(id, "pack.toml").is_none() {
        return Err(PackError::Io(
            folder.join("pack.toml").display().to_string(),
            io::Error::new(io::ErrorKind::NotFound, "pack not found"),
        ));
    }
    let read = |path: &str| -> io::Result<Vec<u8>> {
        embedded_file(id, path)
            .map(<[u8]>::to_vec)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "not in embedded pack"))
    };
    SamplePack::load(&read, tone, seed)
}

/// The requested pack, or the embedded default plus a warning if it fails.
pub fn load_or_default(id: &str, tone: ToneConfig, seed: u64) -> (SamplePack, Option<String>) {
    match load(id, tone.clone(), seed) {
        Ok(pack) => (pack, None),
        Err(e) => {
            let pack = load(DEFAULT, tone, seed).expect("embedded pack is valid");
            (pack, Some(format!("pack `{id}` failed ({e}); using {DEFAULT}")))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_embedded_pack_loads() {
        for id in embedded_ids() {
            let read = |path: &str| -> io::Result<Vec<u8>> {
                embedded_file(&id, path).map(<[u8]>::to_vec).ok_or_else(|| io::ErrorKind::NotFound.into())
            };
            SamplePack::load(&read, ToneConfig::default(), 0).unwrap_or_else(|e| panic!("{id}: {e}"));
        }
    }

    #[test]
    fn the_default_click_packs_are_embedded_and_load() {
        let pointer = crate::config::PointerConfig::default();
        for id in [pointer.mouse, pointer.trackpad] {
            assert!(embedded_file(&id, "pack.toml").is_some(), "{id} isn't in packs/");
            let read = |path: &str| -> io::Result<Vec<u8>> {
                embedded_file(&id, path).map(<[u8]>::to_vec).ok_or_else(|| io::ErrorKind::NotFound.into())
            };
            SamplePack::load(&read, ToneConfig::default(), 0).unwrap_or_else(|e| panic!("{id}: {e}"));
        }
        // Click packs aren't switches: they stay out of the Switch menu.
        assert!(!embedded_ids().iter().any(|id| id.starts_with("pointer")));
        let clicks: Vec<String> = pointer_catalog().into_iter().map(|p| p.id).collect();
        assert!(clicks.contains(&"pointer/trackpad-air".to_string()) && clicks.contains(&"pointer/mouse".to_string()));
    }

    #[test]
    fn catalog_sorts_every_embedded_pack_once() {
        let ids = embedded_ids();
        let entries = catalog_file();
        assert!((4..=7).contains(&entries.len()), "keep categories few: {}", entries.len());
        let listed: Vec<&String> = entries.iter().flat_map(|c| &c.switches).collect();
        for id in &ids {
            let times = listed.iter().filter(|l| **l == id).count();
            assert_eq!(times, 1, "{id} should be in exactly one category, is in {times}");
        }
        for id in &listed {
            assert!(ids.contains(id), "catalog names {id}, which isn't in packs/");
        }
        for c in &entries {
            assert!((3..=8).contains(&c.switches.len()), "{} has {} switches; aim for 3–8", c.name, c.switches.len());
        }
        assert!(listed.contains(&&DEFAULT.to_string()));
    }
}
