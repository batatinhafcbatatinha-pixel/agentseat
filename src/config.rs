//! User configuration: border style, takeover grace and capture rates.
//! Stored as JSON in `%APPDATA%\agentseat\config.json`.
use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};

/// How visible the border around the AI's seat is.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum BorderLevel {
    Off,
    #[serde(alias = "subtle")]
    Sutil,
    #[default]
    Normal,
    #[serde(alias = "strong")]
    Forte,
}

impl BorderLevel {
    /// Border thickness in physical pixels.
    pub fn thickness(self) -> i32 {
        match self {
            BorderLevel::Off => 0,
            BorderLevel::Sutil => 2,
            BorderLevel::Normal => 4,
            BorderLevel::Forte => 6,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct Config {
    pub border_color: String,
    pub border_level: BorderLevel,
    pub grace_ms: u64,
    pub capture_fps: u32,
    pub clip_fps: u32,
    pub clip_seconds: u32,
    /// Lets the game lane enter games with a known anti-cheat (ban risk). Only the person sets it, by editing
    /// the file: no tool changes it, and it is read from disk at every injection.
    pub allow_anticheat: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            border_color: "#FF8C00".to_string(),
            border_level: BorderLevel::Normal,
            grace_ms: 3000,
            capture_fps: 15,
            clip_fps: 4,
            clip_seconds: 10,
            allow_anticheat: false,
        }
    }
}

impl Config {
    /// Loads the config; a missing or unreadable file gives the default.
    pub fn load(path: &Path) -> Config {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    /// Saves atomically: writes a temp file next to the target, then renames it.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let json = serde_json::to_string_pretty(self).map_err(io::Error::other)?;
        let mut tmp = path.as_os_str().to_owned();
        tmp.push(".tmp");
        let tmp = PathBuf::from(tmp);
        std::fs::write(&tmp, json)?;
        std::fs::rename(&tmp, path)
    }
}

/// Named colors accepted by `parse_color`, in English and in Portuguese.
const NAMED_COLORS: &[(&str, (u8, u8, u8))] = &[
    ("laranja", (0xFF, 0x8C, 0x00)),
    ("vermelho", (0xE5, 0x39, 0x35)),
    ("verde", (0x43, 0xA0, 0x47)),
    ("azul", (0x1E, 0x90, 0xFF)),
    ("roxo", (0x8E, 0x24, 0xAA)),
    ("amarelo", (0xFD, 0xD8, 0x35)),
    ("branco", (0xFF, 0xFF, 0xFF)),
    ("ciano", (0x00, 0xBC, 0xD4)),
    ("rosa", (0xEC, 0x40, 0x7A)),
    ("orange", (0xFF, 0x8C, 0x00)),
    ("red", (0xE5, 0x39, 0x35)),
    ("green", (0x43, 0xA0, 0x47)),
    ("blue", (0x1E, 0x90, 0xFF)),
    ("purple", (0x8E, 0x24, 0xAA)),
    ("yellow", (0xFD, 0xD8, 0x35)),
    ("white", (0xFF, 0xFF, 0xFF)),
    ("cyan", (0x00, 0xBC, 0xD4)),
    ("pink", (0xEC, 0x40, 0x7A)),
];

/// Parses `#RRGGBB`, `RRGGBB` or a color name (English or Portuguese).
pub fn parse_color(s: &str) -> Option<(u8, u8, u8)> {
    let s = s.trim();
    let lower = s.to_lowercase();
    if let Some((_, rgb)) = NAMED_COLORS.iter().find(|(n, _)| *n == lower) {
        return Some(*rgb);
    }
    let hex = s.strip_prefix('#').unwrap_or(s);
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
    Some((byte(0)?, byte(2)?, byte(4)?))
}

/// `%APPDATA%\agentseat\config.json` (falls back to the current directory without APPDATA).
pub fn config_path() -> PathBuf {
    let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    base.join("agentseat").join("config.json")
}
