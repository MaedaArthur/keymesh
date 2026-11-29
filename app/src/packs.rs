//! Finding and loading packs: the ones built into the app (`packs/`) plus
//! folders under `~/.config/keymesh/packs/<id>/pack.toml`, which win on a
//! shared id. `packs/lineup.toml` picks the few the menu shows first.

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
    /// In the lineup: shown first, in lineup order.
    pub featured: bool,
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

fn lineup() -> Vec<String> {
    #[derive(serde::Deserialize)]
    struct Lineup {
        switches: Vec<String>,
    }
    PACKS
        .get_file("lineup.toml")
        .and_then(|f| f.contents_utf8())
        .and_then(|text| toml::from_str::<Lineup>(text).ok())
        .map(|l| l.switches)
        .unwrap_or_else(|| vec![DEFAULT.to_string()])
}

/// The pack's display name from its manifest, or its id.
fn display_name(id: &str) -> String {
    let user = std::fs::read_to_string(user_dir().join(id).join("pack.toml")).ok();
    let text = user.or_else(|| embedded_file(id, "pack.toml").and_then(|b| String::from_utf8(b.to_vec()).ok()));
    text.and_then(|t| t.parse::<toml::Table>().ok())
        .and_then(|t| t.get("name").and_then(|v| v.as_str()).map(str::to_owned))
        .unwrap_or_else(|| id.to_string())
}

/// Every available pack: the lineup in order, then the rest by name.
pub fn catalog() -> Vec<PackInfo> {
    let mut ids = embedded_ids();
    for id in user_ids() {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    let lineup = lineup();
    let mut featured: Vec<PackInfo> = lineup
        .iter()
        .filter(|id| ids.contains(id))
        .map(|id| PackInfo { id: id.clone(), name: display_name(id), featured: true })
        .collect();
    let mut rest: Vec<PackInfo> = ids
        .into_iter()
        .filter(|id| !lineup.contains(id))
        .map(|id| PackInfo { name: display_name(&id), id, featured: false })
        .collect();
    rest.sort_by_key(|p| p.name.to_lowercase());
    featured.extend(rest);
    featured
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
    fn lineup_names_real_embedded_packs() {
        let ids = embedded_ids();
        let lineup = lineup();
        assert!(lineup.len() >= 8 && lineup.len() <= 12, "keep the lineup short: {}", lineup.len());
        assert_eq!(lineup[0], DEFAULT);
        for id in &lineup {
            assert!(ids.contains(id), "lineup names {id}, which isn't in packs/");
        }
    }
}
