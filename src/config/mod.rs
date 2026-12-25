pub mod schema;
pub mod storage;

pub use schema::{
    BehaviorConfig, Config, ExclusionsConfig, HotkeySpec, HotkeysConfig, MonitorAssignment,
    SnapModifier, ThemeConfig, ThemePreset,
};
pub use storage::{
    config_dir, config_path, load_or_create_config, resolve_layout_for_monitor, save_config,
    set_layout_for_monitor,
};
