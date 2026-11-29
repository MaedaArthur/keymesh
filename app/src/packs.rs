//! Finding and loading packs: the embedded ones plus folders under
//! `~/.config/keymesh/packs/<name>/pack.toml`.

use std::io;
use std::path::PathBuf;

use include_dir::{Dir, include_dir};
use keymesh_sound::{PackError, SamplePack, ToneConfig};

static CREAM: Dir<'_> = include_dir!("$CARGO_MANIFEST_DIR/../packs/cream");

pub const DEFAULT: &str = "cream";

fn embedded(name: &str) -> Option<&'static Dir<'static>> {
    match name {
        "cream" => Some(&CREAM),
        _ => None,
    }
}

fn user_dir() -> PathBuf {
    crate::config::dir().join("packs")
}

/// Every pack name available, embedded first.
pub fn list() -> Vec<String> {
    let mut names = vec![DEFAULT.to_string()];
    if let Ok(entries) = std::fs::read_dir(user_dir()) {
        let mut user: Vec<String> = entries
            .flatten()
            .filter(|e| e.path().join("pack.toml").is_file())
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| !names.contains(n))
            .collect();
        user.sort();
        names.extend(user);
    }
    names
}

pub fn load(name: &str, tone: ToneConfig, seed: u64) -> Result<SamplePack, PackError> {
    let folder = user_dir().join(name);
    if folder.join("pack.toml").is_file() {
        return SamplePack::from_dir(&folder, tone, seed);
    }
    match embedded(name) {
        Some(dir) => {
            let read = |path: &str| -> io::Result<Vec<u8>> {
                dir.get_file(path)
                    .map(|f| f.contents().to_vec())
                    .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "not in embedded pack"))
            };
            SamplePack::load(&read, tone, seed)
        }
        None => Err(PackError::Io(
            folder.join("pack.toml").display().to_string(),
            io::Error::new(io::ErrorKind::NotFound, "pack not found"),
        )),
    }
}

/// The requested pack, or the embedded default plus a warning if it fails.
pub fn load_or_default(name: &str, tone: ToneConfig, seed: u64) -> (SamplePack, Option<String>) {
    match load(name, tone.clone(), seed) {
        Ok(pack) => (pack, None),
        Err(e) => {
            let pack = load(DEFAULT, tone, seed).expect("embedded pack is valid");
            (pack, Some(format!("pack `{name}` failed ({e}); using {DEFAULT}")))
        }
    }
}
