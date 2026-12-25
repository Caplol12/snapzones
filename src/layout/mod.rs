pub mod model;
pub mod presets;
pub mod resolver;

pub use model::{
    CanvasLayout, GRID_MULTIPLIER, GridLayout, LayoutDefinition, LayoutKind, NormalizedRect,
    OverlappingAlgorithm, PixelRect,
};
pub use presets::{
    LAYOUT_COLUMNS, LAYOUT_FOCUS, LAYOUT_GRID, LAYOUT_NONE, LAYOUT_PRIORITY_GRID, LAYOUT_ROWS,
    builtin_templates, find_builtin_template,
};
pub use resolver::{
    combine_zone_range, combined_rect, next_zone_index, pick_single_zone, prev_zone_index,
    project_zones, zones_from_point,
};
