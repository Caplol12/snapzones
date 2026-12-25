use snapzones::layout::{
    GRID_MULTIPLIER, GridLayout, LAYOUT_COLUMNS, LAYOUT_FOCUS, LAYOUT_GRID, LAYOUT_NONE,
    LAYOUT_PRIORITY_GRID, LAYOUT_ROWS, OverlappingAlgorithm, PixelRect, builtin_templates,
    combine_zone_range, combined_rect, find_builtin_template, next_zone_index, pick_single_zone,
    prev_zone_index, project_zones, zones_from_point,
};

#[test]
fn builtin_templates_match_fancyzones_set() {
    let templates = builtin_templates(8);
    let ids: Vec<&str> = templates.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(
        ids,
        vec![
            LAYOUT_NONE,
            LAYOUT_FOCUS,
            LAYOUT_COLUMNS,
            LAYOUT_ROWS,
            LAYOUT_GRID,
            LAYOUT_PRIORITY_GRID,
        ]
    );
}

#[test]
fn priority_grid_projects_exact_no_seam_bounds() {
    let work = PixelRect::new(0, 0, 1920, 1040);
    let layout = find_builtin_template(LAYOUT_PRIORITY_GRID, 0).unwrap();
    let zones = project_zones(&layout, work, 1.0);
    assert_eq!(zones.len(), 3);
    assert_eq!(zones[0], PixelRect::new(0, 0, 480, 1040));
    assert_eq!(zones[1], PixelRect::new(480, 0, 1440, 1040));
    assert_eq!(zones[2], PixelRect::new(1440, 0, 1920, 1040));
}

#[test]
fn grid_divider_and_split_preserve_basis_point_sum() {
    let mut g = GridLayout::uniform(1, 2, 8);
    g.set_col_divider(0, 0.35);
    assert_eq!(g.col_percents.iter().sum::<u32>(), GRID_MULTIPLIER);
    assert_eq!(g.col_percents[0], 3500);
    assert_eq!(g.col_percents[1], 6500);

    g.split_zone_horizontal(1);
    assert_eq!(g.rows, 2);
    assert_eq!(g.zone_count(), 3);
    assert_eq!(g.row_percents.iter().sum::<u32>(), GRID_MULTIPLIER);
    assert!(g.delete_zone(2));
    assert_eq!(g.zone_count(), 2);
}

#[test]
fn dpi_scaled_spacing_applies_uniformly() {
    let work = PixelRect::new(0, 0, 2560, 1440);
    let layout = find_builtin_template(LAYOUT_COLUMNS, 10).unwrap();
    let zones = project_zones(&layout, work, 1.5);
    assert_eq!(zones.len(), 3);
    assert_eq!(zones[0].left, 15);
    assert_eq!(zones[2].right, 2545);
    let gap = zones[1].left - zones[0].right;
    assert!((14..=16).contains(&gap), "unexpected gap {gap}");
}

#[test]
fn hit_testing_strict_margin_and_overlap_tie_break() {
    let work = PixelRect::new(0, 0, 1920, 1080);
    let cols = find_builtin_template(LAYOUT_COLUMNS, 20).unwrap();
    let zones = project_zones(&cols, work, 1.0);
    assert!(zones_from_point(&zones, 5, 500, 20, OverlappingAlgorithm::Smallest).is_empty());
    assert_eq!(
        zones_from_point(&zones, 960, 540, 20, OverlappingAlgorithm::Smallest),
        vec![1]
    );

    let focus = find_builtin_template(LAYOUT_FOCUS, 0).unwrap();
    let fzones = project_zones(&focus, work, 1.0);
    let hit = zones_from_point(&fzones, 960, 540, 10, OverlappingAlgorithm::Positional);
    assert_eq!(hit, vec![2]);
}

#[test]
fn border_adjacent_non_spanning_picks_single_zone() {
    // Reproduces 1366x728 Rows layout with spacing=8px and sensitivity_radius=20px.
    let work = PixelRect::new(0, 0, 1366, 728);
    let rows = find_builtin_template(LAYOUT_ROWS, 8).unwrap();
    let zones = project_zones(&rows, work, 1.0);
    assert_eq!(zones.len(), 3);

    // Cursor at y=258 is strictly inside row 1 (top=249), yet within 20px of row 0 (bottom=241).
    let raw = zones_from_point(&zones, 500, 258, 20, OverlappingAlgorithm::Smallest);
    assert_eq!(raw, vec![0, 1]);
    assert_eq!(pick_single_zone(&zones, &raw, 500, 258), vec![1]);

    // Cursor inside the 8px gap picks the nearest single zone instead of merging.
    let gap_raw = zones_from_point(&zones, 500, 246, 20, OverlappingAlgorithm::Smallest);
    assert_eq!(pick_single_zone(&zones, &gap_raw, 500, 246).len(), 1);
}

#[test]
fn multi_zone_spanning_encloses_intermediate_zone() {
    let work = PixelRect::new(0, 0, 1920, 1080);
    let cols = find_builtin_template(LAYOUT_COLUMNS, 8).unwrap();
    let zones = project_zones(&cols, work, 1.0);
    let span = combine_zone_range(&zones, &[0], &[2]);
    assert_eq!(span, vec![0, 1, 2]);
    let combined = combined_rect(&zones, &span).unwrap();
    assert_eq!(combined.left, zones[0].left);
    assert_eq!(combined.right, zones[2].right);
}

#[test]
fn keyboard_cycle_wraps() {
    assert_eq!(next_zone_index(Some(2), 3), Some(0));
    assert_eq!(prev_zone_index(Some(0), 3), Some(2));
    assert_eq!(next_zone_index(None, 3), Some(0));
    assert_eq!(prev_zone_index(None, 3), Some(2));
}
