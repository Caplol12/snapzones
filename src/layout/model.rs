use serde::{Deserialize, Serialize};

/// Exact basis-point scale mirrored from PowerToys `GridLayoutModel.GridMultiplier`.
/// Using integer basis points prevents floating-point drift and 1px seams between adjacent zones.
pub const GRID_MULTIPLIER: u32 = 10_000;

/// Integer screen-coordinate rectangle (`right` and `bottom` are exclusive).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PixelRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl PixelRect {
    #[inline]
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    #[inline]
    pub const fn width(self) -> i32 {
        self.right.saturating_sub(self.left)
    }

    #[inline]
    pub const fn height(self) -> i32 {
        self.bottom.saturating_sub(self.top)
    }

    #[inline]
    pub const fn is_empty(self) -> bool {
        self.width() <= 0 || self.height() <= 0
    }

    #[inline]
    pub const fn center(self) -> (i32, i32) {
        (
            self.left + self.width() / 2,
            self.top + self.height() / 2,
        )
    }

    #[inline]
    pub fn area(self) -> i64 {
        i64::from(self.width().max(0)) * i64::from(self.height().max(0))
    }

    #[inline]
    pub const fn contains(self, x: i32, y: i32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }

    #[inline]
    pub const fn contains_with_margin(self, x: i32, y: i32, margin: i32) -> bool {
        x >= self.left.saturating_sub(margin)
            && x <= self.right.saturating_add(margin)
            && y >= self.top.saturating_sub(margin)
            && y <= self.bottom.saturating_add(margin)
    }

    #[inline]
    pub fn union(self, other: Self) -> Self {
        Self {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }

    #[inline]
    pub fn inset(self, dx: i32, dy: i32) -> Self {
        let mut out = Self {
            left: self.left.saturating_add(dx),
            top: self.top.saturating_add(dy),
            right: self.right.saturating_sub(dx),
            bottom: self.bottom.saturating_sub(dy),
        };
        if out.right < out.left {
            let mid = self.left + self.width() / 2;
            out.left = mid;
            out.right = mid;
        }
        if out.bottom < out.top {
            let mid = self.top + self.height() / 2;
            out.top = mid;
            out.bottom = mid;
        }
        out
    }
}

/// Resolution-independent normalized rectangle in `[0.0, 1.0]` work-area coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NormalizedRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl NormalizedRect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub fn clamped(self) -> Self {
        let w = self.w.clamp(0.05, 1.0);
        let h = self.h.clamp(0.05, 1.0);
        let x = self.x.clamp(0.0, 1.0 - w);
        let y = self.y.clamp(0.0, 1.0 - h);
        Self { x, y, w, h }
    }
}

/// Grid-based layout modeled after PowerToys `GridLayoutModel`.
/// `row_percents` and `col_percents` sum to [`GRID_MULTIPLIER`] (`10_000`).
/// `cell_child_map[row][col]` stores the 0-based zone index; repeated indices span adjacent cells.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GridLayout {
    pub rows: usize,
    pub cols: usize,
    pub row_percents: Vec<u32>,
    pub col_percents: Vec<u32>,
    pub cell_child_map: Vec<Vec<usize>>,
    #[serde(default = "default_true")]
    pub show_spacing: bool,
    #[serde(default = "default_spacing")]
    pub spacing_px: i32,
}

const fn default_true() -> bool {
    true
}

const fn default_spacing() -> i32 {
    8
}

impl GridLayout {
    /// Creates an evenly divided `rows x cols` grid with distinct zone indices.
    pub fn uniform(rows: usize, cols: usize, spacing_px: i32) -> Self {
        let rows = rows.max(1);
        let cols = cols.max(1);
        let row_percents = distribute_evenly(rows);
        let col_percents = distribute_evenly(cols);
        let mut cell_child_map = Vec::with_capacity(rows);
        let mut idx = 0;
        for _ in 0..rows {
            let mut row = Vec::with_capacity(cols);
            for _ in 0..cols {
                row.push(idx);
                idx += 1;
            }
            cell_child_map.push(row);
        }
        Self {
            rows,
            cols,
            row_percents,
            col_percents,
            cell_child_map,
            show_spacing: spacing_px > 0,
            spacing_px: spacing_px.max(0),
        }
    }

    /// Validates dimensions and normalizes percentage sums to [`GRID_MULTIPLIER`].
    pub fn normalized(&self) -> Self {
        let rows = self.rows.max(1);
        let cols = self.cols.max(1);
        let row_percents = normalize_percents(&self.row_percents, rows);
        let col_percents = normalize_percents(&self.col_percents, cols);

        let mut map = Vec::with_capacity(rows);
        for r in 0..rows {
            let mut row = Vec::with_capacity(cols);
            for c in 0..cols {
                let v = self
                    .cell_child_map
                    .get(r)
                    .and_then(|rr| rr.get(c))
                    .copied()
                    .unwrap_or(r * cols + c);
                row.push(v);
            }
            map.push(row);
        }

        let mut out = Self {
            rows,
            cols,
            row_percents,
            col_percents,
            cell_child_map: map,
            show_spacing: self.show_spacing,
            spacing_px: self.spacing_px.clamp(0, 64),
        };
        out.compact_zone_indices();
        out
    }

    /// Returns the distinct zone count in this grid.
    pub fn zone_count(&self) -> usize {
        self.cell_child_map
            .iter()
            .flat_map(|r| r.iter())
            .copied()
            .max()
            .map_or(0, |m| m + 1)
    }

    /// Splits the given zone vertically (creating left/right sibling zones).
    pub fn split_zone_vertical(&mut self, zone_idx: usize) {
        let Some((r0, c0, r1, c1)) = self.zone_cell_bounds(zone_idx) else {
            return;
        };
        let new_zone = self.zone_count();
        if c0 == c1 {
            // Subdivide this single column into two equal halves.
            let old_w = self.col_percents[c0];
            let left_w = (old_w / 2).max(200);
            let right_w = old_w.saturating_sub(left_w).max(200);
            self.col_percents[c0] = left_w;
            self.col_percents.insert(c0 + 1, right_w);
            self.cols += 1;
            self.normalize_sums_in_place();
            for r in 0..self.rows {
                let dup = self.cell_child_map[r][c0];
                let val = if r >= r0 && r <= r1 && dup == zone_idx {
                    new_zone
                } else {
                    dup
                };
                self.cell_child_map[r].insert(c0 + 1, val);
            }
        } else {
            let split_col = c0 + (c1 - c0).div_ceil(2);
            for row in &mut self.cell_child_map[r0..=r1] {
                for cell in &mut row[split_col..=c1] {
                    if *cell == zone_idx {
                        *cell = new_zone;
                    }
                }
            }
        }
        self.compact_zone_indices();
    }

    /// Splits the given zone horizontally (creating top/bottom sibling zones).
    pub fn split_zone_horizontal(&mut self, zone_idx: usize) {
        let Some((r0, c0, r1, c1)) = self.zone_cell_bounds(zone_idx) else {
            return;
        };
        let new_zone = self.zone_count();
        if r0 == r1 {
            let old_h = self.row_percents[r0];
            let top_h = (old_h / 2).max(200);
            let bot_h = old_h.saturating_sub(top_h).max(200);
            self.row_percents[r0] = top_h;
            self.row_percents.insert(r0 + 1, bot_h);
            self.rows += 1;
            self.normalize_sums_in_place();
            let mut new_row = self.cell_child_map[r0].clone();
            for c in c0..=c1 {
                if self.cell_child_map[r0][c] == zone_idx {
                    new_row[c] = new_zone;
                }
            }
            self.cell_child_map.insert(r0 + 1, new_row);
        } else {
            let split_row = r0 + (r1 - r0).div_ceil(2);
            for row in &mut self.cell_child_map[split_row..=r1] {
                for cell in &mut row[c0..=c1] {
                    if *cell == zone_idx {
                        *cell = new_zone;
                    }
                }
            }
        }
        self.compact_zone_indices();
    }

    /// Merges `zone_idx` into the best adjacent sibling zone (or removes an empty row/col).
    pub fn delete_zone(&mut self, zone_idx: usize) -> bool {
        if self.zone_count() <= 1 {
            return false;
        }
        let Some((r0, c0, r1, c1)) = self.zone_cell_bounds(zone_idx) else {
            return false;
        };

        // Pick an adjacent neighbor to absorb this zone's cells.
        let replacement = if c0 > 0 {
            Some(self.cell_child_map[r0][c0 - 1])
        } else if c1 + 1 < self.cols {
            Some(self.cell_child_map[r0][c1 + 1])
        } else if r0 > 0 {
            Some(self.cell_child_map[r0 - 1][c0])
        } else if r1 + 1 < self.rows {
            Some(self.cell_child_map[r1 + 1][c0])
        } else {
            None
        };

        let Some(target) = replacement else {
            return false;
        };

        for row in &mut self.cell_child_map[r0..=r1] {
            for cell in &mut row[c0..=c1] {
                if *cell == zone_idx {
                    *cell = target;
                }
            }
        }
        self.prune_redundant_tracks();
        self.compact_zone_indices();
        true
    }

    /// Moves vertical divider `divider_idx` (`0..cols-1`) to normalized position `ratio` in `(0, 1)`.
    pub fn set_col_divider(&mut self, divider_idx: usize, ratio: f32) {
        if divider_idx + 1 >= self.cols {
            return;
        }
        let target = (ratio.clamp(0.0, 1.0) * GRID_MULTIPLIER as f32).round() as u32;
        let min_span = 500u32; // 5% minimum zone width
        let prefix: u32 = self.col_percents[..divider_idx].iter().sum();
        let pair_sum = self.col_percents[divider_idx] + self.col_percents[divider_idx + 1];
        if pair_sum <= min_span * 2 {
            return;
        }
        let min_pos = prefix + min_span;
        let max_pos = prefix + pair_sum - min_span;
        let clamped = target.clamp(min_pos, max_pos);
        self.col_percents[divider_idx] = clamped - prefix;
        self.col_percents[divider_idx + 1] = prefix + pair_sum - clamped;
    }

    /// Moves horizontal divider `divider_idx` (`0..rows-1`) to normalized position `ratio` in `(0, 1)`.
    pub fn set_row_divider(&mut self, divider_idx: usize, ratio: f32) {
        if divider_idx + 1 >= self.rows {
            return;
        }
        let target = (ratio.clamp(0.0, 1.0) * GRID_MULTIPLIER as f32).round() as u32;
        let min_span = 500u32; // 5% minimum zone height
        let prefix: u32 = self.row_percents[..divider_idx].iter().sum();
        let pair_sum = self.row_percents[divider_idx] + self.row_percents[divider_idx + 1];
        if pair_sum <= min_span * 2 {
            return;
        }
        let min_pos = prefix + min_span;
        let max_pos = prefix + pair_sum - min_span;
        let clamped = target.clamp(min_pos, max_pos);
        self.row_percents[divider_idx] = clamped - prefix;
        self.row_percents[divider_idx + 1] = prefix + pair_sum - clamped;
    }

    fn zone_cell_bounds(&self, zone_idx: usize) -> Option<(usize, usize, usize, usize)> {
        let mut found = false;
        let (mut r0, mut c0, mut r1, mut c1) = (usize::MAX, usize::MAX, 0, 0);
        for (r, row) in self.cell_child_map.iter().enumerate() {
            for (c, &val) in row.iter().enumerate() {
                if val == zone_idx {
                    found = true;
                    r0 = r0.min(r);
                    c0 = c0.min(c);
                    r1 = r1.max(r);
                    c1 = c1.max(c);
                }
            }
        }
        found.then_some((r0, c0, r1, c1))
    }

    fn prune_redundant_tracks(&mut self) {
        // Collapse adjacent columns that are completely identical.
        let mut c = 0;
        while c + 1 < self.cols {
            let identical = (0..self.rows)
                .all(|r| self.cell_child_map[r][c] == self.cell_child_map[r][c + 1]);
            if identical {
                self.col_percents[c] += self.col_percents[c + 1];
                self.col_percents.remove(c + 1);
                for row in &mut self.cell_child_map {
                    row.remove(c + 1);
                }
                self.cols -= 1;
            } else {
                c += 1;
            }
        }

        // Collapse adjacent rows that are completely identical.
        let mut r = 0;
        while r + 1 < self.rows {
            if self.cell_child_map[r] == self.cell_child_map[r + 1] {
                self.row_percents[r] += self.row_percents[r + 1];
                self.row_percents.remove(r + 1);
                self.cell_child_map.remove(r + 1);
                self.rows -= 1;
            } else {
                r += 1;
            }
        }
    }

    fn compact_zone_indices(&mut self) {
        let mut remap = Vec::new();
        for r in 0..self.rows {
            for c in 0..self.cols {
                let id = self.cell_child_map[r][c];
                let new_id = if let Some(pos) = remap.iter().position(|&x| x == id) {
                    pos
                } else {
                    remap.push(id);
                    remap.len() - 1
                };
                self.cell_child_map[r][c] = new_id;
            }
        }
    }

    fn normalize_sums_in_place(&mut self) {
        self.row_percents = normalize_percents(&self.row_percents, self.rows);
        self.col_percents = normalize_percents(&self.col_percents, self.cols);
    }
}

/// Free-form layout where each zone is an independent normalized rectangle (e.g. `Focus`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CanvasLayout {
    pub zones: Vec<NormalizedRect>,
    #[serde(default)]
    pub show_spacing: bool,
    #[serde(default)]
    pub spacing_px: i32,
}

impl CanvasLayout {
    pub fn add_default_zone(&mut self) {
        let step = (self.zones.len() as f32 % 5.0) * 0.04;
        self.zones.push(
            NormalizedRect::new(0.15 + step, 0.15 + step, 0.45, 0.50).clamped(),
        );
    }

    pub fn remove_zone(&mut self, index: usize) -> bool {
        if self.zones.len() <= 1 || index >= self.zones.len() {
            return false;
        }
        self.zones.remove(index);
        true
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum LayoutKind {
    None,
    Grid(GridLayout),
    Canvas(CanvasLayout),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LayoutDefinition {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub is_builtin: bool,
    pub kind: LayoutKind,
}

impl LayoutDefinition {
    pub fn spacing_px(&self) -> i32 {
        match &self.kind {
            LayoutKind::None => 0,
            LayoutKind::Grid(g) if g.show_spacing => g.spacing_px,
            LayoutKind::Canvas(c) if c.show_spacing => c.spacing_px,
            _ => 0,
        }
    }

    pub fn zone_count(&self) -> usize {
        match &self.kind {
            LayoutKind::None => 0,
            LayoutKind::Grid(g) => g.zone_count(),
            LayoutKind::Canvas(c) => c.zones.len(),
        }
    }
}

/// Tie-breaking strategy when the cursor lies inside overlapping zones (mirrored from `Layout.cpp`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlappingAlgorithm {
    #[default]
    Smallest,
    Largest,
    Positional,
    ClosestCenter,
}

fn distribute_evenly(count: usize) -> Vec<u32> {
    let base = GRID_MULTIPLIER / count as u32;
    let rem = GRID_MULTIPLIER % count as u32;
    (0..count)
        .map(|i| base + u32::from((i as u32) < rem))
        .collect()
}

fn normalize_percents(raw: &[u32], expected_len: usize) -> Vec<u32> {
    if raw.len() != expected_len || raw.iter().all(|&v| v == 0) {
        return distribute_evenly(expected_len);
    }
    let sum: u64 = raw.iter().map(|&v| u64::from(v.max(1))).sum();
    let mut scaled: Vec<u32> = raw
        .iter()
        .map(|&v| ((u64::from(v.max(1)) * u64::from(GRID_MULTIPLIER)) / sum).max(1) as u32)
        .collect();
    let current: i64 = scaled.iter().map(|&v| i64::from(v)).sum();
    let diff = i64::from(GRID_MULTIPLIER) - current;
    if let Some(last) = scaled.last_mut() {
        let adjusted = (i64::from(*last) + diff).max(1) as u32;
        *last = adjusted;
    }
    scaled
}
