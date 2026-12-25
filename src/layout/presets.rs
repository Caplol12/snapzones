use crate::layout::model::{CanvasLayout, GridLayout, LayoutDefinition, LayoutKind, NormalizedRect};

pub const LAYOUT_NONE: &str = "none";
pub const LAYOUT_FOCUS: &str = "focus";
pub const LAYOUT_COLUMNS: &str = "columns";
pub const LAYOUT_ROWS: &str = "rows";
pub const LAYOUT_GRID: &str = "grid";
pub const LAYOUT_PRIORITY_GRID: &str = "priority_grid";

/// Built-in templates mirroring PowerToys FancyZones Editor (`No layout`, `Focus`,
/// `Columns`, `Rows`, `Grid`, `Priority Grid`).
pub fn builtin_templates(default_spacing_px: i32) -> Vec<LayoutDefinition> {
    let spacing = default_spacing_px.clamp(0, 64);

    vec![
        LayoutDefinition {
            id: LAYOUT_NONE.to_string(),
            name: "No layout".to_string(),
            is_builtin: true,
            kind: LayoutKind::None,
        },
        // Cascading overlapping zones inspired by PowerToys Focus template.
        LayoutDefinition {
            id: LAYOUT_FOCUS.to_string(),
            name: "Focus".to_string(),
            is_builtin: true,
            kind: LayoutKind::Canvas(CanvasLayout {
                zones: vec![
                    NormalizedRect::new(0.08, 0.08, 0.62, 0.68),
                    NormalizedRect::new(0.19, 0.16, 0.62, 0.68),
                    NormalizedRect::new(0.30, 0.24, 0.62, 0.68),
                ],
                show_spacing: false,
                spacing_px: 0,
            }),
        },
        LayoutDefinition {
            id: LAYOUT_COLUMNS.to_string(),
            name: "Columns".to_string(),
            is_builtin: true,
            kind: LayoutKind::Grid(GridLayout::uniform(1, 3, spacing)),
        },
        LayoutDefinition {
            id: LAYOUT_ROWS.to_string(),
            name: "Rows".to_string(),
            is_builtin: true,
            kind: LayoutKind::Grid(GridLayout::uniform(3, 1, spacing)),
        },
        LayoutDefinition {
            id: LAYOUT_GRID.to_string(),
            name: "Grid".to_string(),
            is_builtin: true,
            kind: LayoutKind::Grid(GridLayout::uniform(2, 2, spacing)),
        },
        // Matches PowerToys Priority Grid 3-column weighting: 25% / 50% / 25%.
        LayoutDefinition {
            id: LAYOUT_PRIORITY_GRID.to_string(),
            name: "Priority Grid".to_string(),
            is_builtin: true,
            kind: LayoutKind::Grid(GridLayout {
                rows: 1,
                cols: 3,
                row_percents: vec![10_000],
                col_percents: vec![2_500, 5_000, 2_500],
                cell_child_map: vec![vec![0, 1, 2]],
                show_spacing: spacing > 0,
                spacing_px: spacing,
            }),
        },
    ]
}

pub fn find_builtin_template(id: &str, default_spacing_px: i32) -> Option<LayoutDefinition> {
    builtin_templates(default_spacing_px)
        .into_iter()
        .find(|l| l.id == id)
}
