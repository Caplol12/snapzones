use crate::layout::model::{
    GRID_MULTIPLIER, GridLayout, LayoutDefinition, LayoutKind, OverlappingAlgorithm, PixelRect,
};

/// Projects a layout definition into physical screen-space rectangles inside `work_area`.
/// `dpi_scale` is `monitor_dpi / 96.0` (e.g. `1.0`, `1.25`, `1.5`, `2.0`).
pub fn project_zones(layout: &LayoutDefinition, work_area: PixelRect, dpi_scale: f32) -> Vec<PixelRect> {
    if work_area.is_empty() {
        return Vec::new();
    }
    let scale = dpi_scale.max(0.5);

    match &layout.kind {
        LayoutKind::None => Vec::new(),
        LayoutKind::Grid(grid) => project_grid(grid, work_area, scale),
        LayoutKind::Canvas(canvas) => {
            let w = work_area.width() as f32;
            let h = work_area.height() as f32;
            let half_gap = if canvas.show_spacing {
                ((canvas.spacing_px as f32 * scale) * 0.5).round() as i32
            } else {
                0
            };

            canvas
                .zones
                .iter()
                .map(|z| {
                    let c = z.clamped();
                    let rect = PixelRect::new(
                        work_area.left + (c.x * w).round() as i32,
                        work_area.top + (c.y * h).round() as i32,
                        work_area.left + ((c.x + c.w) * w).round() as i32,
                        work_area.top + ((c.y + c.h) * h).round() as i32,
                    );
                    if half_gap > 0 {
                        rect.inset(half_gap, half_gap)
                    } else {
                        rect
                    }
                })
                .collect()
        }
    }
}

fn project_grid(grid: &GridLayout, work_area: PixelRect, dpi_scale: f32) -> Vec<PixelRect> {
    let g = grid.normalized();
    let total_w = i64::from(work_area.width());
    let total_h = i64::from(work_area.height());

    let spacing = if g.show_spacing {
        (g.spacing_px as f32 * dpi_scale).round() as i32
    } else {
        0
    };
    let half_gap = spacing / 2;
    let outer_pad = spacing;

    let inner_left = work_area.left + outer_pad;
    let inner_top = work_area.top + outer_pad;
    let inner_w = (total_w - i64::from(outer_pad * 2)).max(1);
    let inner_h = (total_h - i64::from(outer_pad * 2)).max(1);

    // Cumulative edge coordinates eliminate 1px gaps between adjacent columns/rows.
    let mut x_edges = Vec::with_capacity(g.cols + 1);
    let mut acc_x = 0u64;
    x_edges.push(inner_left);
    for (idx, &pct) in g.col_percents.iter().enumerate() {
        acc_x += u64::from(pct);
        let x = if idx + 1 == g.cols {
            inner_left + inner_w as i32
        } else {
            inner_left + ((acc_x as i64 * inner_w) / i64::from(GRID_MULTIPLIER)) as i32
        };
        x_edges.push(x);
    }

    let mut y_edges = Vec::with_capacity(g.rows + 1);
    let mut acc_y = 0u64;
    y_edges.push(inner_top);
    for (idx, &pct) in g.row_percents.iter().enumerate() {
        acc_y += u64::from(pct);
        let y = if idx + 1 == g.rows {
            inner_top + inner_h as i32
        } else {
            inner_top + ((acc_y as i64 * inner_h) / i64::from(GRID_MULTIPLIER)) as i32
        };
        y_edges.push(y);
    }

    let zone_count = g.zone_count();
    let mut bounds: Vec<Option<(usize, usize, usize, usize)>> = vec![None; zone_count];

    for (r, row) in g.cell_child_map.iter().enumerate() {
        for (c, &zone_id) in row.iter().enumerate() {
            if let Some(entry) = bounds.get_mut(zone_id) {
                *entry = Some(match *entry {
                    None => (r, c, r, c),
                    Some((r0, c0, r1, c1)) => (r0.min(r), c0.min(c), r1.max(r), c1.max(c)),
                });
            }
        }
    }

    bounds
        .into_iter()
        .flatten()
        .map(|(r0, c0, r1, c1)| {
            // Apply half-gap only on interior edges so outer edges align uniformly with `outer_pad`.
            let left = x_edges[c0] + if c0 > 0 { half_gap } else { 0 };
            let right = x_edges[c1 + 1] - if c1 + 1 < g.cols { half_gap } else { 0 };
            let top = y_edges[r0] + if r0 > 0 { half_gap } else { 0 };
            let bottom = y_edges[r1 + 1] - if r1 + 1 < g.rows { half_gap } else { 0 };
            PixelRect::new(left, top, right.max(left + 1), bottom.max(top + 1))
        })
        .collect()
}

/// Resolves hovered zone indices at `(x, y)` using PowerToys `Layout::ZonesFromPoint` rules:
/// 1. Capture zones expanded by `sensitivity_radius`, and track strict containment.
/// 2. Guard against capturing a single zone when the cursor is only inside outer gap padding.
/// 3. Break overlapping-zone ties using `algo`.
pub fn zones_from_point(
    zones: &[PixelRect],
    x: i32,
    y: i32,
    sensitivity_radius: i32,
    algo: OverlappingAlgorithm,
) -> Vec<usize> {
    if zones.is_empty() {
        return Vec::new();
    }
    let radius = sensitivity_radius.max(0);
    let mut captured = Vec::new();
    let mut strictly_captured = Vec::new();

    for (idx, &rect) in zones.iter().enumerate() {
        if rect.contains_with_margin(x, y, radius) {
            captured.push(idx);
        }
        if rect.contains(x, y) {
            strictly_captured.push(idx);
        }
    }

    if captured.len() == 1 && strictly_captured.is_empty() {
        return Vec::new();
    }
    if captured.len() <= 1 {
        return captured;
    }

    // Check if any two captured zones actually overlap beyond the sensitivity margin.
    let mut overlap = false;
    'outer: for i in 0..captured.len() {
        for j in (i + 1)..captured.len() {
            let a = zones[captured[i]];
            let b = zones[captured[j]];
            if a.top.max(b.top) + radius < a.bottom.min(b.bottom)
                && a.left.max(b.left) + radius < a.right.min(b.right)
            {
                overlap = true;
                break 'outer;
            }
        }
    }

    if !overlap {
        return captured;
    }

    let chosen = match algo {
        OverlappingAlgorithm::Smallest => captured
            .iter()
            .copied()
            .min_by_key(|&i| zones[i].area()),
        OverlappingAlgorithm::Largest => captured
            .iter()
            .copied()
            .max_by_key(|&i| zones[i].area()),
        OverlappingAlgorithm::ClosestCenter => captured.iter().copied().min_by_key(|&i| {
            let (cx, cy) = zones[i].center();
            let dx = i64::from(cx - x);
            let dy = i64::from(cy - y);
            (dx * dx + dy * dy, zones[i].area())
        }),
        OverlappingAlgorithm::Positional => {
            // Prefer the last (topmost drawn) strictly captured zone containing the cursor,
            // falling back to closest center.
            strictly_captured.last().copied().or_else(|| {
                captured.iter().copied().min_by_key(|&i| {
                    let (cx, cy) = zones[i].center();
                    let dx = i64::from(cx - x);
                    let dy = i64::from(cy - y);
                    dx * dx + dy * dy
                })
            })
        }
    };

    chosen.into_iter().collect()
}

/// Picks a single zone from `candidates` when multi-zone spanning is not active.
/// Prefers a zone strictly containing `(x, y)`, falling back to the closest center
/// (breaking ties by smallest area). Prevents accidental merging when the cursor
/// is near a shared border inside `sensitivity_radius`.
pub fn pick_single_zone(zones: &[PixelRect], candidates: &[usize], x: i32, y: i32) -> Vec<usize> {
    if candidates.len() <= 1 {
        return candidates.to_vec();
    }
    let strict: Vec<usize> = candidates
        .iter()
        .copied()
        .filter(|&i| zones.get(i).is_some_and(|r| r.contains(x, y)))
        .collect();
    let pool = if strict.is_empty() {
        candidates
    } else {
        &strict
    };
    pool.iter()
        .copied()
        .filter_map(|i| zones.get(i).map(|r| (i, *r)))
        .min_by_key(|&(_, r)| {
            let (cx, cy) = r.center();
            let dx = i64::from(cx - x);
            let dy = i64::from(cy - y);
            (dx * dx + dy * dy, r.area())
        })
        .map(|(i, _)| vec![i])
        .unwrap_or_default()
}

/// Computes the rectangular span covering `initial` and `final_zones` plus any zone completely
/// enclosed inside their bounding box (mirrored from `Layout::GetCombinedZoneRange`).
pub fn combine_zone_range(zones: &[PixelRect], initial: &[usize], current: &[usize]) -> Vec<usize> {
    let mut bbox: Option<PixelRect> = None;
    for &idx in initial.iter().chain(current.iter()) {
        if let Some(&rect) = zones.get(idx) {
            bbox = Some(match bbox {
                None => rect,
                Some(acc) => acc.union(rect),
            });
        }
    }
    let Some(bounding) = bbox else {
        return Vec::new();
    };

    zones
        .iter()
        .enumerate()
        .filter_map(|(idx, &r)| {
            (bounding.left <= r.left
                && r.right <= bounding.right
                && bounding.top <= r.top
                && r.bottom <= bounding.bottom)
                .then_some(idx)
        })
        .collect()
}

/// Returns the union rectangle enclosing all valid zone indices in `indices`.
pub fn combined_rect(zones: &[PixelRect], indices: &[usize]) -> Option<PixelRect> {
    let mut acc: Option<PixelRect> = None;
    for &idx in indices {
        if let Some(&rect) = zones.get(idx) {
            acc = Some(match acc {
                None => rect,
                Some(cur) => cur.union(rect),
            });
        }
    }
    acc
}

pub fn next_zone_index(current: Option<usize>, zone_count: usize) -> Option<usize> {
    if zone_count == 0 {
        return None;
    }
    Some(match current {
        Some(idx) => (idx + 1) % zone_count,
        None => 0,
    })
}

pub fn prev_zone_index(current: Option<usize>, zone_count: usize) -> Option<usize> {
    if zone_count == 0 {
        return None;
    }
    Some(match current {
        Some(idx) => (idx + zone_count - 1) % zone_count,
        None => zone_count - 1,
    })
}
