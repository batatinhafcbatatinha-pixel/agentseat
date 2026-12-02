use agentseat::config::{parse_color, BorderLevel, Config};
use std::path::PathBuf;

fn temp_path(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("agentseat-config-test-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("config.json")
}

#[test]
fn defaults_match_spec() {
    let c = Config::default();
    assert_eq!(c.border_color, "#FF8C00");
    assert_eq!(c.border_level, BorderLevel::Normal);
    assert_eq!(c.grace_ms, 3000);
    assert_eq!(c.capture_fps, 15);
    assert_eq!(c.clip_fps, 4);
    assert_eq!(c.clip_seconds, 10);
}

#[test]
fn roundtrip_save_load() {
    let path = temp_path("roundtrip");
    let c = Config {
        border_color: "azul".into(),
        border_level: BorderLevel::Forte,
        grace_ms: 1234,
        capture_fps: 30,
        clip_fps: 2,
        clip_seconds: 5,
        allow_anticheat: true,
    };
    c.save(&path).unwrap();
    assert_eq!(Config::load(&path), c);
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn broken_file_gives_default() {
    let path = temp_path("broken");
    std::fs::write(&path, "{ not json").unwrap();
    assert_eq!(Config::load(&path), Config::default());
    let missing = path.with_file_name("missing.json");
    assert_eq!(Config::load(&missing), Config::default());
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn partial_file_keeps_defaults() {
    let path = temp_path("partial");
    std::fs::write(&path, r#"{"grace_ms":5000,"unknown_field":true}"#).unwrap();
    let c = Config::load(&path);
    assert_eq!(c.grace_ms, 5000);
    assert_eq!(c.border_level, BorderLevel::Normal);
    assert_eq!(c.border_color, "#FF8C00");
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn colors() {
    assert_eq!(parse_color("azul"), Some((0x1E, 0x90, 0xFF)));
    assert_eq!(parse_color("#00ff00"), Some((0, 255, 0)));
    assert_eq!(parse_color("FF8C00"), Some((0xFF, 0x8C, 0x00)));
    assert_eq!(parse_color("laranja"), Some((0xFF, 0x8C, 0x00)));
    assert_eq!(parse_color("blue"), Some((0x1E, 0x90, 0xFF)));
    assert_eq!(parse_color("Orange"), parse_color("laranja"));
    assert_eq!(parse_color("purple"), parse_color("roxo"));
    assert_eq!(parse_color("xyz"), None);
    assert_eq!(parse_color("#12345"), None);
}

#[test]
fn thickness_per_level() {
    assert_eq!(BorderLevel::Off.thickness(), 0);
    assert_eq!(BorderLevel::Sutil.thickness(), 2);
    assert_eq!(BorderLevel::Normal.thickness(), 4);
    assert_eq!(BorderLevel::Forte.thickness(), 6);
    let json = serde_json::to_string(&BorderLevel::Sutil).unwrap();
    assert_eq!(json, "\"sutil\"");
}

#[test]
fn border_level_english_names() {
    let l: BorderLevel = serde_json::from_str("\"subtle\"").unwrap();
    assert_eq!(l, BorderLevel::Sutil);
    let l: BorderLevel = serde_json::from_str("\"strong\"").unwrap();
    assert_eq!(l, BorderLevel::Forte);
}
