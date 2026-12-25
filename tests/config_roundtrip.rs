use snapzones::config::schema::Config;
use snapzones::config::storage::{
    load_or_create_at, resolve_layout_for_monitor, save_config_at, set_layout_for_monitor,
};
use snapzones::layout::{LAYOUT_COLUMNS, LAYOUT_PRIORITY_GRID, LAYOUT_ROWS};

#[test]
fn default_config_roundtrips_toml_atomically() {
    let path = std::env::temp_dir().join("snapzones_test_config.toml");
    let _ = std::fs::remove_file(&path);

    let mut cfg = load_or_create_at(&path).expect("creates default config");
    assert_eq!(cfg.default_horizontal_layout, LAYOUT_PRIORITY_GRID);
    assert_eq!(cfg.default_vertical_layout, LAYOUT_ROWS);

    set_layout_for_monitor(&mut cfg, "DISPLAY#GSM0001", LAYOUT_COLUMNS);
    save_config_at(&path, &cfg).expect("atomic save");

    let reloaded = load_or_create_at(&path).expect("reload saved config");
    let resolved = resolve_layout_for_monitor(&reloaded, "DISPLAY#GSM0001", false);
    assert_eq!(resolved.id, LAYOUT_COLUMNS);

    assert_eq!(
        resolve_layout_for_monitor(&reloaded, "UNKNOWN_VERT", true).id,
        LAYOUT_ROWS
    );
    assert_eq!(
        resolve_layout_for_monitor(&reloaded, "UNKNOWN_HORIZ", false).id,
        LAYOUT_PRIORITY_GRID
    );

    let _ = std::fs::remove_file(&path);
}

#[test]
fn wildcard_exclusions_match_case_insensitively() {
    let cfg = Config::default();
    assert!(cfg.exclusions.matches_process("searchhost.exe"));
    assert!(cfg.exclusions.matches_process("SEARCHHOST.EXE"));
    assert!(!cfg.exclusions.matches_process("notepad.exe"));
    assert!(cfg.exclusions.matches_class("shell_traywnd"));
}
