use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontId, Layout, Pos2, Rect, Sense, Stroke,
    StrokeKind, Vec2,
};

use crate::config::storage::{
    all_layouts, generate_custom_layout_id, load_or_create_config, resolve_layout_for_monitor,
    save_config, set_layout_for_monitor,
};
use crate::config::{Config, SnapModifier, ThemePreset};
use crate::layout::{
    CanvasLayout, GridLayout, LayoutDefinition, LayoutKind, NormalizedRect, OverlappingAlgorithm,
    PixelRect, project_zones,
};

#[derive(Debug, Clone)]
pub struct EditorMonitorInfo {
    pub index_1based: usize,
    pub device_id: String,
    pub width: i32,
    pub height: i32,
    pub dpi_percent: u32,
    pub is_vertical: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EditorTab {
    Layouts,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NewLayoutType {
    Grid,
    Canvas,
}

struct CreateModal {
    name: String,
    kind: NewLayoutType,
    rows: usize,
    cols: usize,
}

struct CanvasEditorState {
    layout: LayoutDefinition,
    selected_zone: Option<usize>,
    dragging_divider: Option<(bool, usize)>, // (is_vertical, divider_index)
    dragging_canvas_zone: Option<(usize, bool, Pos2, NormalizedRect)>, // (idx, is_resize, start_pos, start_rect)
}

pub fn run_editor() -> anyhow::Result<()> {
    let cfg = load_or_create_config().unwrap_or_default();
    let monitors = query_editor_monitors();
    let accent = resolve_editor_accent(&cfg);

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("SnapZones Editor")
            .with_inner_size([1060.0, 620.0])
            .with_min_inner_size([820.0, 500.0]),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };

    eframe::run_native(
        "SnapZones Editor",
        options,
        Box::new(move |cc| {
            apply_dark_theme(&cc.egui_ctx, accent);
            Ok(Box::new(SnapZonesEditorApp::new(cfg, monitors, accent)))
        }),
    )
    .map_err(|e| anyhow::anyhow!("Layout Editor failed: {e}"))?;

    Ok(())
}

struct SnapZonesEditorApp {
    cfg: Config,
    monitors: Vec<EditorMonitorInfo>,
    selected_monitor: usize,
    tab: EditorTab,
    accent: Color32,
    status_toast: Option<String>,
    editing: Option<CanvasEditorState>,
    create_modal: Option<CreateModal>,
    startup_enabled: bool,
    new_exclusion_exe: String,
    new_exclusion_class: String,
}

impl SnapZonesEditorApp {
    fn new(cfg: Config, monitors: Vec<EditorMonitorInfo>, accent: Color32) -> Self {
        Self {
            cfg,
            monitors,
            selected_monitor: 0,
            tab: EditorTab::Layouts,
            accent,
            status_toast: None,
            editing: None,
            create_modal: None,
            startup_enabled: query_startup_enabled(),
            new_exclusion_exe: String::new(),
            new_exclusion_class: String::new(),
        }
    }

    fn current_monitor(&self) -> &EditorMonitorInfo {
        &self.monitors[self.selected_monitor.min(self.monitors.len().saturating_sub(1))]
    }

    fn active_layout_id(&self) -> String {
        let mon = self.current_monitor();
        resolve_layout_for_monitor(&self.cfg, &mon.device_id, mon.is_vertical).id
    }

    fn save_and_signal(&mut self, msg: &str) {
        match save_config(&self.cfg) {
            Ok(()) => {
                signal_daemon_reload();
                self.status_toast = Some(msg.to_string());
            }
            Err(err) => {
                self.status_toast = Some(format!("Save error: {err}"));
            }
        }
    }
}

impl eframe::App for SnapZonesEditorApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let bg = Color32::from_rgb(24, 25, 28);
        let frame_style = egui::Frame::NONE.fill(bg).inner_margin(egui::Margin::same(24));

        egui::CentralPanel::default().frame(frame_style).show(ui, |ui| {
            // Top bar: tab switch left, monitor selector centered (matching FancyZones Editor), status toast right.
            self.render_header(ui);
            ui.add_space(16.0);

            if self.editing.is_some() {
                self.render_layout_designer(ui);
            } else {
                match self.tab {
                    EditorTab::Layouts => self.render_layouts_browser(ui),
                    EditorTab::Settings => self.render_settings_tab(ui),
                }
            }
        });

        let ctx = ui.ctx().clone();
        self.render_create_modal(&ctx);
    }
}

impl SnapZonesEditorApp {
    fn render_header(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let layouts_active = self.tab == EditorTab::Layouts && self.editing.is_none();
            if ui
                .selectable_label(layouts_active, egui::RichText::new("Layouts").size(15.0))
                .clicked()
            {
                self.editing = None;
                self.tab = EditorTab::Layouts;
            }
            if ui
                .selectable_label(
                    self.tab == EditorTab::Settings && self.editing.is_none(),
                    egui::RichText::new("Settings").size(15.0),
                )
                .clicked()
            {
                self.editing = None;
                self.tab = EditorTab::Settings;
            }

            if let Some(ref toast) = self.status_toast {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(egui::RichText::new(toast).color(self.accent).size(12.5));
                });
            }
        });

        if self.editing.is_none() {
            ui.add_space(8.0);
            // Centered monitor card(s) echoing the reference screenshot.
            ui.vertical_centered(|ui| {
                ui.horizontal(|ui| {
                    let card_w = 132.0;
                    let total_w = self.monitors.len() as f32 * (card_w + 12.0) - 12.0;
                    let pad = ((ui.available_width() - total_w) * 0.5).max(0.0);
                    ui.add_space(pad);

                    for idx in 0..self.monitors.len() {
                        let mon = self.monitors[idx].clone();
                        let selected = idx == self.selected_monitor;
                        let (rect, resp) =
                            ui.allocate_exact_size(Vec2::new(card_w, 72.0), Sense::click());
                        let fill = if selected {
                            Color32::from_rgb(44, 46, 52)
                        } else {
                            Color32::from_rgb(34, 36, 40)
                        };
                        let border = if selected {
                            Stroke::new(1.8, self.accent)
                        } else {
                            Stroke::new(1.0, Color32::from_rgb(66, 68, 76))
                        };
                        ui.painter()
                            .rect(rect, CornerRadius::same(6), fill, border, StrokeKind::Inside);
                        ui.painter().text(
                            Pos2::new(rect.center().x, rect.top() + 24.0),
                            Align2::CENTER_CENTER,
                            mon.index_1based.to_string(),
                            FontId::proportional(24.0),
                            Color32::from_rgb(235, 238, 244),
                        );
                        ui.painter().text(
                            Pos2::new(rect.center().x, rect.top() + 47.0),
                            Align2::CENTER_CENTER,
                            format!("{} × {}", mon.width, mon.height),
                            FontId::proportional(11.0),
                            Color32::from_rgb(160, 165, 175),
                        );
                        ui.painter().text(
                            Pos2::new(rect.center().x, rect.top() + 61.0),
                            Align2::CENTER_CENTER,
                            format!("{}%", mon.dpi_percent),
                            FontId::proportional(10.5),
                            Color32::from_rgb(130, 136, 148),
                        );
                        if resp.clicked() {
                            self.selected_monitor = idx;
                        }
                        ui.add_space(12.0);
                    }
                });
            });
        }
    }

    fn render_layouts_browser(&mut self, ui: &mut egui::Ui) {
        let active_id = self.active_layout_id();
        let layouts = all_layouts(&self.cfg);
        let (templates, custom): (Vec<_>, Vec<_>) =
            layouts.into_iter().partition(|l| l.is_builtin);

        // Templates row
        ui.label(
            egui::RichText::new("Templates")
                .size(20.0)
                .strong()
                .color(Color32::from_rgb(240, 242, 246)),
        );
        ui.add_space(12.0);

        let mut assign_id: Option<String> = None;
        let mut edit_target: Option<LayoutDefinition> = None;
        let mut delete_custom_id: Option<String> = None;
        let mut duplicate_target: Option<LayoutDefinition> = None;

        egui::ScrollArea::horizontal()
            .id_salt("templates_row")
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    for tpl in &templates {
                        let (clicked, edit_clicked) =
                            self.draw_layout_card(ui, tpl, tpl.id == active_id, false);
                        if edit_clicked {
                            edit_target = Some(tpl.clone());
                        } else if clicked {
                            assign_id = Some(tpl.id.clone());
                        }
                        ui.add_space(12.0);
                    }
                });
            });

        ui.add_space(26.0);

        // Custom section
        ui.label(
            egui::RichText::new("Custom")
                .size(20.0)
                .strong()
                .color(Color32::from_rgb(240, 242, 246)),
        );
        ui.add_space(12.0);

        if custom.is_empty() {
            ui.allocate_ui_with_layout(
                Vec2::new(ui.available_width(), (ui.available_height() - 60.0).max(120.0)),
                Layout::top_down(Align::Center),
                |ui| {
                    ui.add_space(36.0);
                    let (icon_rect, _) =
                        ui.allocate_exact_size(Vec2::new(40.0, 44.0), Sense::hover());
                    let stroke = Stroke::new(1.5, Color32::from_rgb(105, 110, 120));
                    ui.painter().rect_stroke(
                        icon_rect,
                        CornerRadius::same(3),
                        stroke,
                        StrokeKind::Inside,
                    );
                    ui.painter().line_segment(
                        [
                            Pos2::new(icon_rect.center().x, icon_rect.top()),
                            Pos2::new(icon_rect.center().x, icon_rect.bottom()),
                        ],
                        stroke,
                    );
                    ui.painter().line_segment(
                        [
                            Pos2::new(icon_rect.center().x, icon_rect.center().y),
                            Pos2::new(icon_rect.right(), icon_rect.center().y),
                        ],
                        stroke,
                    );
                    ui.add_space(10.0);
                    ui.label(
                        egui::RichText::new("Create or duplicate a layout to get started")
                            .color(Color32::from_rgb(138, 143, 154))
                            .size(13.0),
                    );
                },
            );
        } else {
            egui::ScrollArea::vertical()
                .max_height((ui.available_height() - 56.0).max(140.0))
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        for item in &custom {
                            ui.vertical(|ui| {
                                let (clicked, edit_clicked) =
                                    self.draw_layout_card(ui, item, item.id == active_id, true);
                                if edit_clicked {
                                    edit_target = Some(item.clone());
                                } else if clicked {
                                    assign_id = Some(item.id.clone());
                                }
                                ui.horizontal(|ui| {
                                    if ui.small_button("Duplicate").clicked() {
                                        duplicate_target = Some(item.clone());
                                    }
                                    if ui.small_button("Delete").clicked() {
                                        delete_custom_id = Some(item.id.clone());
                                    }
                                });
                            });
                            ui.add_space(12.0);
                        }
                    });
                });
        }

        // Bottom-right "+ Create new layout" button matching screenshot.
        ui.with_layout(Layout::bottom_up(Align::Max), |ui| {
            let btn = egui::Button::new(
                egui::RichText::new("+  Create new layout")
                    .color(Color32::WHITE)
                    .size(13.5),
            )
            .fill(self.accent)
            .corner_radius(CornerRadius::same(5))
            .min_size(Vec2::new(160.0, 34.0));
            if ui.add(btn).clicked() {
                self.create_modal = Some(CreateModal {
                    name: format!("Custom {}", self.cfg.custom_layouts.len() + 1),
                    kind: NewLayoutType::Grid,
                    rows: 2,
                    cols: 3,
                });
            }
        });

        if let Some(id) = assign_id {
            let dev_id = self.current_monitor().device_id.clone();
            set_layout_for_monitor(&mut self.cfg, &dev_id, &id);
            self.save_and_signal("Layout applied");
        }
        if let Some(target) = edit_target {
            self.editing = Some(CanvasEditorState {
                layout: target,
                selected_zone: Some(0),
                dragging_divider: None,
                dragging_canvas_zone: None,
            });
        }
        if let Some(dup) = duplicate_target {
            let new_name = format!("{} (Copy)", dup.name);
            let id = generate_custom_layout_id(&self.cfg, &new_name);
            self.cfg.custom_layouts.push(LayoutDefinition {
                id,
                name: new_name,
                is_builtin: false,
                kind: dup.kind,
            });
            self.save_and_signal("Duplicated layout");
        }
        if let Some(del_id) = delete_custom_id {
            self.cfg.custom_layouts.retain(|l| l.id != del_id);
            self.cfg.monitor_layouts.retain(|_, v| v != &del_id);
            self.save_and_signal("Deleted layout");
        }
    }

    fn draw_layout_card(
        &self,
        ui: &mut egui::Ui,
        layout: &LayoutDefinition,
        is_active: bool,
        _is_custom: bool,
    ) -> (bool, bool) {
        let card_size = Vec2::new(152.0, 126.0);
        let (rect, resp) = ui.allocate_exact_size(card_size, Sense::click());

        let bg = if is_active {
            Color32::from_rgb(42, 46, 54)
        } else if resp.hovered() {
            Color32::from_rgb(44, 46, 51)
        } else {
            Color32::from_rgb(35, 36, 40)
        };
        let border = if is_active {
            Stroke::new(2.0, self.accent)
        } else {
            Stroke::new(1.0, Color32::from_rgb(56, 58, 66))
        };

        let p = ui.painter();
        p.rect(rect, CornerRadius::same(6), bg, border, StrokeKind::Inside);

        // Title top-left
        p.text(
            Pos2::new(rect.left() + 12.0, rect.top() + 18.0),
            Align2::LEFT_CENTER,
            &layout.name,
            FontId::proportional(13.0),
            Color32::from_rgb(232, 236, 242),
        );

        // Pencil edit button top-right (hidden for `No layout`)
        let mut edit_clicked = false;
        if !matches!(layout.kind, LayoutKind::None) {
            let edit_rect = Rect::from_min_size(
                Pos2::new(rect.right() - 28.0, rect.top() + 6.0),
                Vec2::new(22.0, 22.0),
            );
            let eresp = ui.interact(
                edit_rect,
                ui.scope_id().with(("edit", &layout.id)),
                Sense::click(),
            );
            if eresp.hovered() {
                p.rect_filled(edit_rect, CornerRadius::same(4), Color32::from_rgb(62, 66, 76));
            }
            p.text(
                edit_rect.center(),
                Align2::CENTER_CENTER,
                "✎",
                FontId::proportional(13.5),
                if eresp.hovered() {
                    Color32::WHITE
                } else {
                    Color32::from_rgb(180, 186, 198)
                },
            );
            edit_clicked = eresp.clicked();
        }

        // Miniature preview area
        let thumb_rect = Rect::from_min_max(
            Pos2::new(rect.left() + 12.0, rect.top() + 34.0),
            Pos2::new(rect.right() - 12.0, rect.bottom() - 12.0),
        );
        let pixel_thumb = PixelRect::new(
            thumb_rect.left().round() as i32,
            thumb_rect.top().round() as i32,
            thumb_rect.right().round() as i32,
            thumb_rect.bottom().round() as i32,
        );
        let zones = project_zones(layout, pixel_thumb, 0.25);

        if zones.is_empty() {
            p.rect_filled(
                thumb_rect,
                CornerRadius::same(3),
                Color32::from_rgb(48, 50, 56),
            );
        } else {
            for z in zones {
                let zr = Rect::from_min_max(
                    Pos2::new(z.left as f32, z.top as f32),
                    Pos2::new(z.right as f32, z.bottom as f32),
                );
                let fill = if matches!(layout.kind, LayoutKind::Canvas(_)) {
                    Color32::from_rgb(28, 30, 34)
                } else {
                    Color32::from_rgb(54, 56, 63)
                };
                p.rect(
                    zr,
                    CornerRadius::same(2),
                    fill,
                    Stroke::new(1.0, Color32::from_rgb(80, 84, 94)),
                    StrokeKind::Inside,
                );
            }
        }

        (resp.clicked() && !edit_clicked, edit_clicked)
    }

    fn render_layout_designer(&mut self, ui: &mut egui::Ui) {
        let mut close_without_save = false;
        let mut save_and_close = false;
        let mon = self.current_monitor().clone();

        let Some(ref mut state) = self.editing else {
            return;
        };

        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Editing:").color(Color32::from_rgb(160, 165, 175)));
            ui.text_edit_singleline(&mut state.layout.name);

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add(
                        egui::Button::new(egui::RichText::new("Save & Apply").color(Color32::WHITE))
                            .fill(self.accent),
                    )
                    .clicked()
                {
                    save_and_close = true;
                }
                if ui.button("Cancel").clicked() {
                    close_without_save = true;
                }
            });
        });

        ui.add_space(10.0);

        // Contextual zone editing toolbar.
        match &mut state.layout.kind {
            LayoutKind::Grid(grid) => {
                ui.horizontal(|ui| {
                    ui.checkbox(&mut grid.show_spacing, "Space around zones");
                    if grid.show_spacing {
                        ui.add(egui::Slider::new(&mut grid.spacing_px, 0..=48).text("px"));
                    }
                    ui.separator();
                    if ui.button("Split Vertical").clicked()
                        && let Some(sel) = state.selected_zone
                    {
                        grid.split_zone_vertical(sel);
                    }
                    if ui.button("Split Horizontal").clicked()
                        && let Some(sel) = state.selected_zone
                    {
                        grid.split_zone_horizontal(sel);
                    }
                    if ui.button("Delete Zone").clicked()
                        && let Some(sel) = state.selected_zone
                        && grid.delete_zone(sel)
                    {
                        state.selected_zone = Some(0);
                    }
                });
            }
            LayoutKind::Canvas(canvas) => {
                ui.horizontal(|ui| {
                    ui.checkbox(&mut canvas.show_spacing, "Spacing");
                    if canvas.show_spacing {
                        ui.add(egui::Slider::new(&mut canvas.spacing_px, 0..=48).text("px"));
                    }
                    ui.separator();
                    if ui.button("+ Add Zone").clicked() {
                        canvas.add_default_zone();
                        state.selected_zone = Some(canvas.zones.len() - 1);
                    }
                    if ui.button("Delete Selected").clicked()
                        && let Some(sel) = state.selected_zone
                        && canvas.remove_zone(sel)
                    {
                        state.selected_zone = Some(0);
                    }
                });
            }
            LayoutKind::None => {}
        }

        ui.add_space(12.0);

        // Aspect-ratio-matched monitor preview surface.
        let avail = ui.available_size();
        let aspect = (mon.width as f32 / mon.height.max(1) as f32).clamp(0.5, 3.5);
        let max_w = (avail.x - 16.0).max(200.0);
        let max_h = (avail.y - 24.0).max(160.0);
        let (cw, ch) = if max_w / max_h > aspect {
            (max_h * aspect, max_h)
        } else {
            (max_w, max_w / aspect)
        };
        let (canvas_rect, resp) = ui.allocate_exact_size(Vec2::new(cw, ch), Sense::click_and_drag());
        let p = ui.painter();
        p.rect(
            canvas_rect,
            CornerRadius::same(8),
            Color32::from_rgb(20, 21, 24),
            Stroke::new(1.5, Color32::from_rgb(72, 76, 86)),
            StrokeKind::Inside,
        );

        let pr = PixelRect::new(
            canvas_rect.left().round() as i32,
            canvas_rect.top().round() as i32,
            canvas_rect.right().round() as i32,
            canvas_rect.bottom().round() as i32,
        );
        let projected = project_zones(&state.layout, pr, 0.5);

        for (idx, z) in projected.iter().enumerate() {
            let zr = Rect::from_min_max(
                Pos2::new(z.left as f32, z.top as f32),
                Pos2::new(z.right as f32, z.bottom as f32),
            );
            let is_sel = state.selected_zone == Some(idx);
            let fill = if is_sel {
                Color32::from_rgba_unmultiplied(self.accent.r(), self.accent.g(), self.accent.b(), 65)
            } else {
                Color32::from_rgba_unmultiplied(64, 68, 78, 130)
            };
            let stroke = if is_sel {
                Stroke::new(2.0, self.accent)
            } else {
                Stroke::new(1.2, Color32::from_rgb(120, 126, 138))
            };
            p.rect(zr, CornerRadius::same(6), fill, stroke, StrokeKind::Inside);
            p.text(
                zr.center(),
                Align2::CENTER_CENTER,
                format!("{}", idx + 1),
                FontId::proportional(24.0),
                Color32::WHITE,
            );

            // Resize grip handle for Canvas zones.
            if matches!(state.layout.kind, LayoutKind::Canvas(_)) {
                let grip = Rect::from_min_max(
                    Pos2::new(zr.right() - 16.0, zr.bottom() - 16.0),
                    Pos2::new(zr.right() - 3.0, zr.bottom() - 3.0),
                );
                p.rect_filled(grip, CornerRadius::same(2), self.accent);
            }
        }

        // Interactive Grid dividers OR Canvas drag/resize handling.
        let pointer = ui.input(|i| i.pointer.interact_pos());
        match &mut state.layout.kind {
            LayoutKind::Grid(grid) => {
                // Draw divider grab bars.
                let mut x_acc = 0u32;
                for &pct in grid.col_percents.iter().take(grid.cols.saturating_sub(1)) {
                    x_acc += pct;
                    let x = canvas_rect.left() + (x_acc as f32 / 10_000.0) * canvas_rect.width();
                    p.line_segment(
                        [Pos2::new(x, canvas_rect.top()), Pos2::new(x, canvas_rect.bottom())],
                        Stroke::new(1.5, Color32::from_rgba_unmultiplied(255, 255, 255, 45)),
                    );
                }
                let mut y_acc = 0u32;
                for &pct in grid.row_percents.iter().take(grid.rows.saturating_sub(1)) {
                    y_acc += pct;
                    let y = canvas_rect.top() + (y_acc as f32 / 10_000.0) * canvas_rect.height();
                    p.line_segment(
                        [Pos2::new(canvas_rect.left(), y), Pos2::new(canvas_rect.right(), y)],
                        Stroke::new(1.5, Color32::from_rgba_unmultiplied(255, 255, 255, 45)),
                    );
                }

                if resp.drag_started()
                    && let Some(pos) = pointer
                {
                    let mut hit = None;
                    let mut acc = 0u32;
                    for (c, &pct) in grid
                        .col_percents
                        .iter()
                        .take(grid.cols.saturating_sub(1))
                        .enumerate()
                    {
                        acc += pct;
                        let x = canvas_rect.left() + (acc as f32 / 10_000.0) * canvas_rect.width();
                        if (pos.x - x).abs() <= 8.0 {
                            hit = Some((true, c));
                            break;
                        }
                    }
                    if hit.is_none() {
                        let mut acc_y = 0u32;
                        for (r, &pct) in grid
                            .row_percents
                            .iter()
                            .take(grid.rows.saturating_sub(1))
                            .enumerate()
                        {
                            acc_y += pct;
                            let y =
                                canvas_rect.top() + (acc_y as f32 / 10_000.0) * canvas_rect.height();
                            if (pos.y - y).abs() <= 8.0 {
                                hit = Some((false, r));
                                break;
                            }
                        }
                    }
                    state.dragging_divider = hit;
                }
                if resp.dragged()
                    && let (Some((is_vert, idx)), Some(pos)) = (state.dragging_divider, pointer)
                {
                    if is_vert {
                        let ratio = (pos.x - canvas_rect.left()) / canvas_rect.width();
                        grid.set_col_divider(idx, ratio);
                    } else {
                        let ratio = (pos.y - canvas_rect.top()) / canvas_rect.height();
                        grid.set_row_divider(idx, ratio);
                    }
                }
                if resp.drag_stopped() {
                    state.dragging_divider = None;
                }
            }
            LayoutKind::Canvas(canvas) => {
                if resp.drag_started()
                    && let Some(pos) = pointer
                {
                    // Hit-test topmost zone first.
                    for idx in (0..projected.len()).rev() {
                        let z = projected[idx];
                        let zr = Rect::from_min_max(
                            Pos2::new(z.left as f32, z.top as f32),
                            Pos2::new(z.right as f32, z.bottom as f32),
                        );
                        if zr.contains(pos) {
                            let is_resize = pos.x >= zr.right() - 20.0 && pos.y >= zr.bottom() - 20.0;
                            state.selected_zone = Some(idx);
                            state.dragging_canvas_zone =
                                Some((idx, is_resize, pos, canvas.zones[idx]));
                            break;
                        }
                    }
                }
                if resp.dragged()
                    && let (Some((idx, is_resize, start_pos, start_rect)), Some(pos)) =
                        (state.dragging_canvas_zone, pointer)
                    && let Some(zone) = canvas.zones.get_mut(idx)
                {
                    let dx = (pos.x - start_pos.x) / canvas_rect.width();
                    let dy = (pos.y - start_pos.y) / canvas_rect.height();
                    if is_resize {
                        *zone = NormalizedRect::new(
                            start_rect.x,
                            start_rect.y,
                            start_rect.w + dx,
                            start_rect.h + dy,
                        )
                        .clamped();
                    } else {
                        *zone = NormalizedRect::new(
                            start_rect.x + dx,
                            start_rect.y + dy,
                            start_rect.w,
                            start_rect.h,
                        )
                        .clamped();
                    }
                }
                if resp.drag_stopped() {
                    state.dragging_canvas_zone = None;
                }
            }
            LayoutKind::None => {}
        }

        if resp.clicked()
            && let Some(pos) = pointer
            && let Some(hit) = projected
                .iter()
                .enumerate()
                .rev()
                .find(|(_, z)| z.contains(pos.x.round() as i32, pos.y.round() as i32))
                .map(|(i, _)| i)
        {
            state.selected_zone = Some(hit);
        }

        if close_without_save {
            self.editing = None;
        } else if save_and_close
            && let Some(finished) = self.editing.take()
        {
            let layout = finished.layout;
            let dev_id = self.current_monitor().device_id.clone();
            if layout.is_builtin {
                self.cfg
                    .builtin_overrides
                    .insert(layout.id.clone(), layout.clone());
            } else if let Some(slot) = self
                .cfg
                .custom_layouts
                .iter_mut()
                .find(|l| l.id == layout.id)
            {
                *slot = layout.clone();
            } else {
                self.cfg.custom_layouts.push(layout.clone());
            }
            set_layout_for_monitor(&mut self.cfg, &dev_id, &layout.id);
            self.save_and_signal("Saved & applied layout");
        }
    }

    fn render_settings_tab(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.heading("Snapping Behavior");
            ui.add_space(6.0);
            egui::ComboBox::from_label("Drag activation modifier")
                .selected_text(format!("{:?}", self.cfg.behavior.snap_modifier))
                .show_ui(ui, |ui| {
                    for m in [
                        SnapModifier::Shift,
                        SnapModifier::Ctrl,
                        SnapModifier::Alt,
                        SnapModifier::Always,
                    ] {
                        ui.selectable_value(
                            &mut self.cfg.behavior.snap_modifier,
                            m,
                            format!("{m:?}"),
                        );
                    }
                });
            ui.checkbox(
                &mut self.cfg.behavior.invert_modifier,
                "Show zones immediately on drag (modifier hides them)",
            );
            ui.checkbox(
                &mut self.cfg.behavior.span_with_ctrl,
                "Hold Ctrl + modifier to span multiple zones",
            );
            ui.checkbox(
                &mut self.cfg.behavior.span_with_middle_click,
                "Use middle-click mouse button to toggle multiple zones spanning",
            );
            ui.checkbox(
                &mut self.cfg.behavior.span_by_drag_crossing,
                "Span automatically when dragging across adjacent zone borders",
            );
            ui.checkbox(
                &mut self.cfg.behavior.restore_size_on_unsnap,
                "Restore original window size when unsnapped",
            );
            ui.checkbox(
                &mut self.cfg.behavior.show_zone_numbers,
                "Show zone index numbers on overlay",
            );
            ui.checkbox(
                &mut self.cfg.behavior.fade_animation,
                "Smooth fade-in / fade-out overlay animation",
            );
            ui.add(
                egui::Slider::new(&mut self.cfg.behavior.default_spacing_px, 0..=40)
                    .text("Default zone spacing (px)"),
            );
            ui.add(
                egui::Slider::new(&mut self.cfg.behavior.sensitivity_radius_px, 0..=60)
                    .text("Border sensitivity radius (px)"),
            );
            egui::ComboBox::from_label("Overlapping zones algorithm")
                .selected_text(format!("{:?}", self.cfg.behavior.overlapping_algorithm))
                .show_ui(ui, |ui| {
                    for algo in [
                        OverlappingAlgorithm::Smallest,
                        OverlappingAlgorithm::Largest,
                        OverlappingAlgorithm::Positional,
                        OverlappingAlgorithm::ClosestCenter,
                    ] {
                        ui.selectable_value(
                            &mut self.cfg.behavior.overlapping_algorithm,
                            algo,
                            format!("{algo:?}"),
                        );
                    }
                });

            ui.add_space(16.0);
            ui.heading("Appearance & Startup");
            ui.add_space(6.0);
            egui::ComboBox::from_label("Overlay theme")
                .selected_text(format!("{:?}", self.cfg.theme.preset))
                .show_ui(ui, |ui| {
                    for preset in [
                        ThemePreset::Dark,
                        ThemePreset::MinimalBlueprint,
                        ThemePreset::Custom,
                    ] {
                        ui.selectable_value(&mut self.cfg.theme.preset, preset, format!("{preset:?}"));
                    }
                });
            ui.checkbox(
                &mut self.cfg.theme.match_windows_accent,
                "Match Windows accent color",
            );
            ui.text_edit_singleline(&mut self.cfg.theme.custom_accent);
            ui.add(egui::Slider::new(&mut self.cfg.theme.zone_opacity, 0.05..=0.8).text("Idle fill opacity"));
            ui.add(egui::Slider::new(&mut self.cfg.theme.highlight_opacity, 0.1..=0.9).text("Hover fill opacity"));
            ui.add(egui::Slider::new(&mut self.cfg.theme.corner_radius, 0.0..=24.0).text("Corner radius (px)"));

            if ui
                .checkbox(&mut self.startup_enabled, "Start SnapZones with Windows")
                .changed()
            {
                apply_startup_enabled(self.startup_enabled);
            }

            ui.add_space(16.0);
            ui.heading("Exclusions");
            ui.checkbox(&mut self.cfg.exclusions.ignore_fullscreen, "Ignore fullscreen apps & games");
            ui.checkbox(&mut self.cfg.exclusions.ignore_non_resizable, "Ignore non-resizable dialogs");
            ui.horizontal(|ui| {
                ui.text_edit_singleline(&mut self.new_exclusion_exe);
                if ui.button("Add EXE").clicked() && !self.new_exclusion_exe.trim().is_empty() {
                    self.cfg
                        .exclusions
                        .process_names
                        .push(self.new_exclusion_exe.trim().to_string());
                    self.new_exclusion_exe.clear();
                }
            });
            let mut rem_exe = None;
            ui.horizontal_wrapped(|ui| {
                for (i, exe) in self.cfg.exclusions.process_names.iter().enumerate() {
                    if ui.small_button(format!("{exe} ×")).clicked() {
                        rem_exe = Some(i);
                    }
                }
            });
            if let Some(i) = rem_exe {
                self.cfg.exclusions.process_names.remove(i);
            }

            ui.horizontal(|ui| {
                ui.text_edit_singleline(&mut self.new_exclusion_class);
                if ui.button("Add Class").clicked() && !self.new_exclusion_class.trim().is_empty() {
                    self.cfg
                        .exclusions
                        .window_classes
                        .push(self.new_exclusion_class.trim().to_string());
                    self.new_exclusion_class.clear();
                }
            });
            let mut rem_cls = None;
            ui.horizontal_wrapped(|ui| {
                for (i, cls) in self.cfg.exclusions.window_classes.iter().enumerate() {
                    if ui.small_button(format!("{cls} ×")).clicked() {
                        rem_cls = Some(i);
                    }
                }
            });
            if let Some(i) = rem_cls {
                self.cfg.exclusions.window_classes.remove(i);
            }

            ui.add_space(16.0);
            if ui
                .add(
                    egui::Button::new(egui::RichText::new("Save Settings").color(Color32::WHITE))
                        .fill(self.accent)
                        .min_size(Vec2::new(140.0, 32.0)),
                )
                .clicked()
            {
                self.save_and_signal("Settings saved & applied");
            }
        });
    }

    fn render_create_modal(&mut self, ctx: &egui::Context) {
        let mut create_now = false;
        let mut cancel = false;

        if let Some(ref mut modal) = self.create_modal {
            egui::Window::new("Create new layout")
                .collapsible(false)
                .resizable(false)
                .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.label("Name");
                    ui.text_edit_singleline(&mut modal.name);
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.radio_value(&mut modal.kind, NewLayoutType::Grid, "Grid");
                        ui.radio_value(&mut modal.kind, NewLayoutType::Canvas, "Canvas (free-form)");
                    });
                    if modal.kind == NewLayoutType::Grid {
                        ui.horizontal(|ui| {
                            ui.add(egui::Slider::new(&mut modal.rows, 1..=6).text("Rows"));
                            ui.add(egui::Slider::new(&mut modal.cols, 1..=6).text("Columns"));
                        });
                    }
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if ui
                            .add(
                                egui::Button::new(egui::RichText::new("Create").color(Color32::WHITE))
                                    .fill(self.accent),
                            )
                            .clicked()
                        {
                            create_now = true;
                        }
                        if ui.button("Cancel").clicked() {
                            cancel = true;
                        }
                    });
                });
        }

        if cancel {
            self.create_modal = None;
        } else if create_now
            && let Some(modal) = self.create_modal.take()
        {
            let name = if modal.name.trim().is_empty() {
                "Custom Layout".to_string()
            } else {
                modal.name.trim().to_string()
            };
            let id = generate_custom_layout_id(&self.cfg, &name);
            let kind = match modal.kind {
                NewLayoutType::Grid => LayoutKind::Grid(GridLayout::uniform(
                    modal.rows,
                    modal.cols,
                    self.cfg.behavior.default_spacing_px,
                )),
                NewLayoutType::Canvas => LayoutKind::Canvas(CanvasLayout {
                    zones: vec![NormalizedRect::new(0.12, 0.12, 0.55, 0.72)],
                    show_spacing: false,
                    spacing_px: 0,
                }),
            };
            let layout = LayoutDefinition {
                id,
                name,
                is_builtin: false,
                kind,
            };
            self.editing = Some(CanvasEditorState {
                layout,
                selected_zone: Some(0),
                dragging_divider: None,
                dragging_canvas_zone: None,
            });
        }
    }
}

fn apply_dark_theme(ctx: &egui::Context, accent: Color32) {
    let mut visuals = egui::Visuals::dark();
    visuals.override_text_color = Some(Color32::from_rgb(235, 238, 244));
    visuals.window_fill = Color32::from_rgb(30, 32, 36);
    visuals.panel_fill = Color32::from_rgb(24, 25, 28);
    visuals.selection.bg_fill = accent;
    visuals.widgets.active.bg_fill = accent;
    ctx.set_visuals(visuals);
}

#[cfg(windows)]
fn query_editor_monitors() -> Vec<EditorMonitorInfo> {
    let mons = crate::win32::monitor::enumerate_monitors();
    if mons.is_empty() {
        return vec![EditorMonitorInfo {
            index_1based: 1,
            device_id: "default".into(),
            width: 1920,
            height: 1080,
            dpi_percent: 100,
            is_vertical: false,
        }];
    }
    mons.into_iter()
        .map(|m| {
            let dpi_percent = m.dpi_percent();
            let is_vertical = m.is_vertical();
            EditorMonitorInfo {
                index_1based: m.index_1based,
                device_id: m.device_id,
                width: m.full_rect.width(),
                height: m.full_rect.height(),
                dpi_percent,
                is_vertical,
            }
        })
        .collect()
}

#[cfg(not(windows))]
fn query_editor_monitors() -> Vec<EditorMonitorInfo> {
    vec![EditorMonitorInfo {
        index_1based: 1,
        device_id: "default".into(),
        width: 1920,
        height: 1080,
        dpi_percent: 100,
        is_vertical: false,
    }]
}

#[cfg(windows)]
fn resolve_editor_accent(cfg: &Config) -> Color32 {
    let (r, g, b) = crate::win32::theme::resolve_accent_rgb(&cfg.theme);
    Color32::from_rgb(r, g, b)
}

#[cfg(not(windows))]
fn resolve_editor_accent(cfg: &Config) -> Color32 {
    let (r, g, b) =
        crate::config::ThemeConfig::parse_hex_rgb(&cfg.theme.custom_accent).unwrap_or((0x3B, 0x9E, 0xFF));
    Color32::from_rgb(r, g, b)
}

#[cfg(windows)]
fn signal_daemon_reload() {
    crate::win32::signal_reload_event();
}

#[cfg(not(windows))]
fn signal_daemon_reload() {}

#[cfg(windows)]
fn query_startup_enabled() -> bool {
    crate::win32::startup::is_startup_enabled()
}

#[cfg(not(windows))]
fn query_startup_enabled() -> bool {
    false
}

#[cfg(windows)]
fn apply_startup_enabled(enable: bool) {
    let _ = crate::win32::startup::set_startup_enabled(enable);
}

#[cfg(not(windows))]
fn apply_startup_enabled(_enable: bool) {}
