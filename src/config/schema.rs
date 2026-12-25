use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::layout::{
    LAYOUT_PRIORITY_GRID, LAYOUT_ROWS, LayoutDefinition, OverlappingAlgorithm,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SnapModifier {
    #[default]
    Shift,
    Ctrl,
    Alt,
    Always,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemePreset {
    #[default]
    Dark,
    MinimalBlueprint,
    Custom,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ThemeConfig {
    pub preset: ThemePreset,
    /// If true, pulls Windows DWM accent color instead of `custom_accent`.
    pub match_windows_accent: bool,
    /// Hex color like `#3B9EFF`.
    pub custom_accent: String,
    /// Idle zone fill alpha (`0.0..=1.0`).
    pub zone_opacity: f32,
    /// Hovered zone fill alpha (`0.0..=1.0`).
    pub highlight_opacity: f32,
    /// Corner radius in DIPs (96 DPI units).
    pub corner_radius: f32,
}

impl Default for ThemeConfig {
    fn default() -> Self {
        Self {
            preset: ThemePreset::Dark,
            match_windows_accent: true,
            custom_accent: "#3B9EFF".to_string(),
            zone_opacity: 0.24,
            highlight_opacity: 0.42,
            corner_radius: 10.0,
        }
    }
}

impl ThemeConfig {
    pub fn parse_hex_rgb(hex: &str) -> Option<(u8, u8, u8)> {
        let s = hex.trim().trim_start_matches('#');
        if s.len() != 6 {
            return None;
        }
        let r = u8::from_str_radix(&s[0..2], 16).ok()?;
        let g = u8::from_str_radix(&s[2..4], 16).ok()?;
        let b = u8::from_str_radix(&s[4..6], 16).ok()?;
        Some((r, g, b))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BehaviorConfig {
    pub snap_modifier: SnapModifier,
    /// If true, zones appear immediately on drag and holding the modifier suppresses them.
    pub invert_modifier: bool,
    /// Hold Ctrl alongside drag modifier to span across multiple zones.
    pub span_with_ctrl: bool,
    /// Toggle multi-zone spanning with middle mouse button while dragging.
    pub span_with_middle_click: bool,
    /// Automatically span across adjacent zones when cursor crosses zone boundaries.
    pub span_by_drag_crossing: bool,
    /// Restore original window size when dragged out of a snapped zone.
    pub restore_size_on_unsnap: bool,
    /// Display 1-based zone index badge in the center of each zone.
    pub show_zone_numbers: bool,
    /// Smooth fade-in/fade-out animation on overlay show/hide.
    pub fade_animation: bool,
    pub fade_in_ms: u32,
    pub fade_out_ms: u32,
    /// Border sensitivity radius (DIPs) for hitting adjacent zones.
    pub sensitivity_radius_px: i32,
    /// Default gap between zones for built-in templates (DIPs).
    pub default_spacing_px: i32,
    pub overlapping_algorithm: OverlappingAlgorithm,
    /// Wrap keyboard next/prev zone navigation onto adjacent monitors.
    pub cycle_across_monitors: bool,
    /// Start paused on launch.
    pub start_paused: bool,
}

impl Default for BehaviorConfig {
    fn default() -> Self {
        Self {
            snap_modifier: SnapModifier::Shift,
            invert_modifier: false,
            span_with_ctrl: true,
            span_with_middle_click: true,
            span_by_drag_crossing: false,
            restore_size_on_unsnap: true,
            show_zone_numbers: true,
            fade_animation: true,
            fade_in_ms: 160,
            fade_out_ms: 120,
            sensitivity_radius_px: 20,
            default_spacing_px: 8,
            overlapping_algorithm: OverlappingAlgorithm::Smallest,
            cycle_across_monitors: true,
            start_paused: false,
        }
    }
}

/// Global hotkey descriptor serialized cleanly as strings like `"Win+Shift+~"`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HotkeySpec {
    pub win: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    /// Key name (`"~"`, `"Z"`, `"Right"`, `"Left"`, `"R"`, `"F1"`, etc.).
    pub key: String,
}

impl HotkeySpec {
    pub fn display(&self) -> String {
        let mut parts = Vec::new();
        if self.win {
            parts.push("Win".to_string());
        }
        if self.ctrl {
            parts.push("Ctrl".to_string());
        }
        if self.alt {
            parts.push("Alt".to_string());
        }
        if self.shift {
            parts.push("Shift".to_string());
        }
        parts.push(self.key.clone());
        parts.join(" + ")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HotkeysConfig {
    pub enabled: bool,
    pub open_editor: HotkeySpec,
    pub quick_switcher: HotkeySpec,
    pub next_zone: HotkeySpec,
    pub prev_zone: HotkeySpec,
    pub restore_size: HotkeySpec,
    /// Enables `Win + Alt + 1..9` direct snap to zone index.
    pub enable_number_hotkeys: bool,
}

impl Default for HotkeysConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            open_editor: HotkeySpec {
                win: true,
                ctrl: false,
                alt: false,
                shift: true,
                key: "~".to_string(),
            },
            quick_switcher: HotkeySpec {
                win: true,
                ctrl: false,
                alt: true,
                shift: false,
                key: "Z".to_string(),
            },
            next_zone: HotkeySpec {
                win: true,
                ctrl: false,
                alt: true,
                shift: false,
                key: "Right".to_string(),
            },
            prev_zone: HotkeySpec {
                win: true,
                ctrl: false,
                alt: true,
                shift: false,
                key: "Left".to_string(),
            },
            restore_size: HotkeySpec {
                win: true,
                ctrl: false,
                alt: true,
                shift: false,
                key: "R".to_string(),
            },
            enable_number_hotkeys: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExclusionsConfig {
    /// Executable file names (case-insensitive, supports `*` wildcards).
    pub process_names: Vec<String>,
    /// Win32 window class names (case-insensitive exact match).
    pub window_classes: Vec<String>,
    pub ignore_fullscreen: bool,
    pub ignore_non_resizable: bool,
    pub allow_snap_child_windows: bool,
}

impl Default for ExclusionsConfig {
    fn default() -> Self {
        Self {
            process_names: vec![
                "SearchHost.exe".to_string(),
                "StartMenuExperienceHost.exe".to_string(),
                "ShellExperienceHost.exe".to_string(),
                "TextInputHost.exe".to_string(),
                "LockApp.exe".to_string(),
                "GameOverlayUI.exe".to_string(),
            ],
            window_classes: vec![
                "Shell_TrayWnd".to_string(),
                "Shell_SecondaryTrayWnd".to_string(),
                "Progman".to_string(),
                "WorkerW".to_string(),
                "Windows.UI.Core.CoreWindow".to_string(),
                "MultitaskingViewFrame".to_string(),
                "NotifyIconOverflowWindow".to_string(),
            ],
            ignore_fullscreen: true,
            ignore_non_resizable: true,
            allow_snap_child_windows: false,
        }
    }
}

impl ExclusionsConfig {
    pub fn matches_process(&self, exe_name: &str) -> bool {
        let lower = exe_name.to_ascii_lowercase();
        self.process_names
            .iter()
            .any(|pat| wildcard_match_ci(&pat.to_ascii_lowercase(), &lower))
    }

    pub fn matches_class(&self, class_name: &str) -> bool {
        self.window_classes
            .iter()
            .any(|c| c.eq_ignore_ascii_case(class_name))
    }
}

/// Simple `*` / `?` wildcard matcher on lowercase ASCII slices.
pub fn wildcard_match_ci(pattern: &str, text: &str) -> bool {
    let p = pattern.as_bytes();
    let t = text.as_bytes();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star_idx, mut match_idx) = (None, 0usize);

    while ti < t.len() {
        if pi < p.len() && (p[pi] == b'?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == b'*' {
            star_idx = Some(pi);
            match_idx = ti;
            pi += 1;
        } else if let Some(s) = star_idx {
            pi = s + 1;
            match_idx += 1;
            ti = match_idx;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == b'*' {
        pi += 1;
    }
    pi == p.len()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MonitorAssignment {
    pub device_id: String,
    pub layout_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub version: u32,
    pub behavior: BehaviorConfig,
    pub theme: ThemeConfig,
    pub hotkeys: HotkeysConfig,
    pub exclusions: ExclusionsConfig,
    pub default_horizontal_layout: String,
    pub default_vertical_layout: String,
    /// Per-monitor active layout keyed by stable Win32 monitor device ID.
    pub monitor_layouts: BTreeMap<String, String>,
    /// Customized overrides for built-in template IDs (e.g. edited spacing/dividers).
    pub builtin_overrides: BTreeMap<String, LayoutDefinition>,
    /// User-created named custom layouts.
    pub custom_layouts: Vec<LayoutDefinition>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            version: 1,
            behavior: BehaviorConfig::default(),
            theme: ThemeConfig::default(),
            hotkeys: HotkeysConfig::default(),
            exclusions: ExclusionsConfig::default(),
            default_horizontal_layout: LAYOUT_PRIORITY_GRID.to_string(),
            default_vertical_layout: LAYOUT_ROWS.to_string(),
            monitor_layouts: BTreeMap::new(),
            builtin_overrides: BTreeMap::new(),
            custom_layouts: Vec::new(),
        }
    }
}
