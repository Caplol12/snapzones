use std::fs;
use std::path::{Path, PathBuf};

use thiserror::Error;

use crate::config::schema::Config;
use crate::layout::{LayoutDefinition, builtin_templates};

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("could not determine %APPDATA% directory")]
    MissingAppData,
    #[error("failed to read config from {path}: {source}")]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("failed to write config to {path}: {source}")]
    Write {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("failed to parse TOML config: {0}")]
    Parse(#[from] toml::de::Error),
    #[error("failed to serialize TOML config: {0}")]
    Serialize(#[from] toml::ser::Error),
}

pub fn config_dir() -> Result<PathBuf, ConfigError> {
    let base = dirs::config_dir().ok_or(ConfigError::MissingAppData)?;
    Ok(base.join("SnapZones"))
}

pub fn config_path() -> Result<PathBuf, ConfigError> {
    Ok(config_dir()?.join("config.toml"))
}

pub fn load_or_create_config() -> Result<Config, ConfigError> {
    let path = config_path()?;
    load_or_create_at(&path)
}

pub fn load_or_create_at(path: &Path) -> Result<Config, ConfigError> {
    if !path.exists() {
        let default_cfg = Config::default();
        save_config_at(path, &default_cfg)?;
        return Ok(default_cfg);
    }

    let raw = fs::read_to_string(path).map_err(|source| ConfigError::Read {
        path: path.to_path_buf(),
        source,
    })?;
    let cfg: Config = toml::from_str(&raw)?;
    Ok(cfg)
}

pub fn save_config(cfg: &Config) -> Result<(), ConfigError> {
    let path = config_path()?;
    save_config_at(&path, cfg)
}

/// Atomically writes `config.toml` via a sibling temp file + rename so concurrent readers
/// (e.g. daemon live-reload while `--editor` saves) never observe a truncated file.
pub fn save_config_at(path: &Path, cfg: &Config) -> Result<(), ConfigError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|source| ConfigError::Write {
            path: parent.to_path_buf(),
            source,
        })?;
    }

    let body = toml::to_string_pretty(cfg)?;
    let commented = format!(
        "# SnapZones configuration file\n# Reloaded automatically when saved.\n\n{body}"
    );
    let tmp = path.with_extension("toml.tmp");
    fs::write(&tmp, commented).map_err(|source| ConfigError::Write {
        path: tmp.clone(),
        source,
    })?;
    // On Windows rename fails if target exists; remove-then-rename after full flush avoids partial writes.
    if path.exists() {
        let backup = path.with_extension("toml.bak");
        let _ = fs::remove_file(&backup);
        let _ = fs::rename(path, &backup);
        if let Err(err) = fs::rename(&tmp, path) {
            let _ = fs::rename(&backup, path);
            return Err(ConfigError::Write {
                path: path.to_path_buf(),
                source: err,
            });
        }
        let _ = fs::remove_file(&backup);
    } else {
        fs::rename(&tmp, path).map_err(|source| ConfigError::Write {
            path: path.to_path_buf(),
            source,
        })?;
    }
    Ok(())
}

/// Returns all selectable layouts: built-in templates (with any saved overrides applied)
/// followed by user-defined custom layouts.
pub fn all_layouts(cfg: &Config) -> Vec<LayoutDefinition> {
    let mut out = builtin_templates(cfg.behavior.default_spacing_px);
    for slot in &mut out {
        if let Some(overridden) = cfg.builtin_overrides.get(&slot.id) {
            *slot = overridden.clone();
        }
    }
    out.extend(cfg.custom_layouts.iter().cloned());
    out
}

pub fn find_layout(cfg: &Config, id: &str) -> Option<LayoutDefinition> {
    if let Some(custom) = cfg.custom_layouts.iter().find(|l| l.id == id) {
        return Some(custom.clone());
    }
    if let Some(overridden) = cfg.builtin_overrides.get(id) {
        return Some(overridden.clone());
    }
    crate::layout::find_builtin_template(id, cfg.behavior.default_spacing_px)
}

/// Resolves the active layout for a given monitor device ID and orientation.
pub fn resolve_layout_for_monitor(
    cfg: &Config,
    device_id: &str,
    is_vertical: bool,
) -> LayoutDefinition {
    if let Some(layout_id) = cfg.monitor_layouts.get(device_id)
        && let Some(layout) = find_layout(cfg, layout_id)
    {
        return layout;
    }

    let fallback_id = if is_vertical {
        &cfg.default_vertical_layout
    } else {
        &cfg.default_horizontal_layout
    };
    find_layout(cfg, fallback_id)
        .or_else(|| crate::layout::find_builtin_template(crate::layout::LAYOUT_PRIORITY_GRID, cfg.behavior.default_spacing_px))
        .expect("built-in priority_grid template always exists")
}

pub fn set_layout_for_monitor(cfg: &mut Config, device_id: &str, layout_id: &str) {
    cfg.monitor_layouts
        .insert(device_id.to_string(), layout_id.to_string());
}

/// Generates a stable URL/TOML-safe unique slug for a new custom layout.
pub fn generate_custom_layout_id(cfg: &Config, name: &str) -> String {
    let base: String = name
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect::<String>()
        .trim_matches('_')
        .to_string();
    let stem = if base.is_empty() {
        "custom_layout".to_string()
    } else {
        base
    };
    if !cfg.custom_layouts.iter().any(|l| l.id == stem) {
        return stem;
    }
    for n in 2..1000 {
        let candidate = format!("{stem}_{n}");
        if !cfg.custom_layouts.iter().any(|l| l.id == candidate) {
            return candidate;
        }
    }
    format!("{stem}_{}", cfg.custom_layouts.len() + 1)
}
