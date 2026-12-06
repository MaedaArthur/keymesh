//! `~/.config/keymesh/config.toml`: read leniently, field by field, so one
//! bad value falls back to its default instead of discarding the file.

use std::fs;
use std::path::{Path, PathBuf};

use keymesh_sound::ToneConfig;
use keymesh_variation::VariationConfig;
use serde::{Deserialize, Serialize};
use toml::{Table, Value};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub enabled: bool,
    /// 0.0..=1.0
    pub volume: f32,
    /// Embedded pack name or a folder in `~/.config/keymesh/packs`.
    pub pack: String,
    /// Launch keymesh when the user logs in. The installer may write this
    /// line before the first launch; the app makes the OS match it.
    pub start_at_login: bool,
    pub variation: VariationConfig,
    pub tone: ToneConfig,
    pub pointer: PointerConfig,
}

/// Sounds for mouse and trackpad clicks. Off unless turned on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PointerConfig {
    pub enabled: bool,
    /// Embedded click pack (`pointer/<name>`) or a folder under
    /// `~/.config/keymesh/packs/pointer/`.
    pub mouse: String,
    pub trackpad: String,
}

impl Default for PointerConfig {
    fn default() -> Self {
        PointerConfig { enabled: false, mouse: "pointer/mouse".into(), trackpad: "pointer/trackpad-air".into() }
    }
}

impl Default for Config {
    fn default() -> Self {
        Config {
            enabled: true,
            volume: 0.75,
            pack: "cream".into(),
            start_at_login: false,
            variation: VariationConfig::default(),
            tone: ToneConfig::default(),
            pointer: PointerConfig::default(),
        }
    }
}

/// `~/.config/keymesh` on macOS and Linux; `%APPDATA%\keymesh` on Windows.
pub fn dir() -> PathBuf {
    if cfg!(target_os = "windows") {
        return dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join("keymesh");
    }
    dirs::home_dir().unwrap_or_else(|| PathBuf::from(".")).join(".config").join("keymesh")
}

pub fn path() -> PathBuf {
    dir().join("config.toml")
}

/// The config plus one message per problem found. Creates the file with
/// defaults if it doesn't exist yet.
pub fn load(path: &Path) -> (Config, Vec<String>) {
    match fs::read_to_string(path) {
        Ok(text) => parse(&text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let config = Config::default();
            let mut warnings = Vec::new();
            if let Err(e) = save(path, &config) {
                warnings.push(format!("could not create {}: {e}", path.display()));
            }
            (config, warnings)
        }
        Err(e) => (Config::default(), vec![format!("could not read {}: {e}", path.display())]),
    }
}

pub fn save(path: &Path, config: &Config) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let body = toml::to_string_pretty(config).map_err(std::io::Error::other)?;
    fs::write(path, format!("{HEADER}\n{body}"))
}

const HEADER: &str = "# keymesh settings. Edit, then pick \"Reload config\" in the menu.\n\
# Any invalid value falls back to its default; the menu tells you which line.";

pub fn parse(text: &str) -> (Config, Vec<String>) {
    let user: Table = match text.parse() {
        Ok(t) => t,
        Err(e) => return (Config::default(), vec![format!("config.toml: {}", one_line(&e.to_string()))]),
    };
    let Ok(Value::Table(mut merged)) = Value::try_from(Config::default()) else {
        unreachable!("Config serializes to a table");
    };
    let mut warnings = Vec::new();
    merge(&mut merged, &user, "", text, &mut warnings);

    let mut config: Config = Value::Table(merged).try_into().unwrap_or_default();
    if !(0.0..=1.0).contains(&config.volume) {
        warnings.push(format!("{}: volume must be between 0 and 1", locate(text, "", "volume")));
        config.volume = config.volume.clamp(0.0, 1.0);
    }
    (config, warnings)
}

/// Settings keymesh used to write and no longer reads. Files written by an
/// older version still have them, so they're skipped without a warning.
const RETIRED: &[&str] = &[
    // Fusion of near-simultaneous strokes: without the shared body it only
    // muted the second key of a chord (space with a letter).
    "variation.fusion_full_ms",
    "variation.fusion_none_ms",
    "tone.fusion_click_db",
];

/// Copies values from `user` into `base` where the key exists and the type
/// matches (integers accepted for floats); reports everything else.
fn merge(base: &mut Table, user: &Table, section: &str, text: &str, warnings: &mut Vec<String>) {
    for (key, value) in user {
        let name = if section.is_empty() { key.clone() } else { format!("{section}.{key}") };
        if RETIRED.contains(&name.as_str()) {
            continue;
        }
        let at = locate(text, section, key);
        match (base.get_mut(key), value) {
            (None, _) => warnings.push(format!("{at}: unknown setting `{name}`")),
            (Some(Value::Table(b)), Value::Table(u)) => merge(b, u, &name, text, warnings),
            (Some(slot @ Value::Float(_)), Value::Integer(i)) => *slot = Value::Float(*i as f64),
            (Some(slot), v) if slot.same_type(v) => *slot = v.clone(),
            (Some(slot), _) => {
                warnings.push(format!("{at}: `{name}` should be a {}, using the default", slot.type_str()))
            }
        }
    }
}

/// "line N" of `key` inside `[section]`, best effort.
fn locate(text: &str, section: &str, key: &str) -> String {
    let mut current = String::new();
    for (n, line) in text.lines().enumerate() {
        let t = line.trim();
        if let Some(h) = t.strip_prefix('[').and_then(|r| r.strip_suffix(']')) {
            current = h.trim().to_string();
        } else if current == section
            && t.split('=').next().map(str::trim) == Some(key)
        {
            return format!("line {}", n + 1);
        }
    }
    "config.toml".into()
}

fn one_line(s: &str) -> String {
    s.lines().next().unwrap_or(s).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_round_trip() {
        let text = toml::to_string_pretty(&Config::default()).unwrap();
        let (config, warnings) = parse(&text);
        assert_eq!(config, Config::default());
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[test]
    fn bad_field_falls_back_and_reports_its_line() {
        let text = "volume = 0.5\n\n[variation]\nspace = \"loud\"\ntremor = 0.03\n";
        let (config, warnings) = parse(text);
        assert_eq!(config.volume, 0.5);
        assert_eq!(config.variation.space, VariationConfig::default().space);
        assert_eq!(config.variation.tremor, 0.03);
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].starts_with("line 4"), "{}", warnings[0]);
    }

    #[test]
    fn integers_are_accepted_for_floats() {
        let (config, warnings) = parse("volume = 1\n[tone]\nvolume_db = 4\n");
        assert_eq!(config.volume, 1.0);
        assert_eq!(config.tone.volume_db, 4.0);
        assert!(warnings.is_empty());
    }

    #[test]
    fn unknown_keys_and_syntax_errors_are_reported() {
        let (_, w) = parse("[variation]\nspcae = 0.2\n");
        assert!(w[0].contains("unknown setting `variation.spcae`") && w[0].starts_with("line 2"));
        let (config, w) = parse("volume = = 3");
        assert_eq!(config, Config::default());
        assert_eq!(w.len(), 1);
    }

    #[test]
    fn retired_settings_are_ignored_quietly() {
        let text = "[variation]\nfusion_full_ms = 10.0\nfusion_none_ms = 30.0\n[tone]\nfusion_click_db = -18.0\n";
        let (config, warnings) = parse(text);
        assert_eq!(config, Config::default());
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[test]
    fn installer_file_with_only_start_at_login() {
        // What the install script writes when there's no config yet.
        for (text, on) in [
            ("start_at_login = true\n", true),
            ("# Written by the keymesh installer.\nstart_at_login = false\n", false),
        ] {
            let (config, warnings) = parse(text);
            assert_eq!(config, Config { start_at_login: on, ..Config::default() });
            assert!(warnings.is_empty(), "{warnings:?}");
        }
    }

    #[test]
    fn out_of_range_volume_is_clamped() {
        let (config, w) = parse("volume = 3.0\n");
        assert_eq!(config.volume, 1.0);
        assert!(w[0].starts_with("line 1"));
    }
}
