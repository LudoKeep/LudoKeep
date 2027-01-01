use super::*;

#[derive(Default, Copy, Clone, PartialEq, Eq, Hash)]
pub(crate) enum StoragePage {
    #[default]
    Games,
    Recovery,
    Schedules,
    Archives,
    Connection,
}

pub(crate) type VersionKey = (String, Option<(usize, Id)>, String);
#[derive(Default)]
pub(crate) struct StorageView {
    pub versions: Option<VersionKey>,
    pub component: String,
}
fn nav_item(ui: &mut Ui, name: &str, ch: char, on: bool) -> bool {
    let (r, res) = ui.allocate_exact_size(vec2(ui.available_width(), 42.), Sense::click());
    res.widget_info(|| {
        WidgetInfo::selected(WidgetType::SelectableLabel, ui.is_enabled(), on, name)
    });
    if on || res.hovered() {
        ui.painter()
            .rect_filled(r, 10., if on { LIME } else { CARD });
    }
    let c = if on { BG } else { INK };
    let compact = r.width() < 80.;
    let center = if compact {
        r.center()
    } else {
        r.left_center() + vec2(21., 0.)
    };
    if name == "Library" || name == "Storage" {
        let stroke = Stroke::new(1.6_f32, c);
        for y in [-8., -4., 0.] {
            let a = center + vec2(-8., y + 4.);
            let b = center + vec2(8., y + 4.);
            ui.painter()
                .line(vec![a, center + vec2(0., y + 8.), b], stroke);
            if y == -8. {
                ui.painter().line(vec![a, center + vec2(0., y), b], stroke);
            }
        }
    } else {
        icon(ui.painter(), center, ch, 20., c);
    }
    if !compact {
        label(ui.painter(), r.min + vec2(42., 12.), name, 14., c);
    }
    let res = if compact {
        res.on_hover_text(name)
    } else {
        res
    };
    res.on_hover_cursor(CursorIcon::PointingHand).clicked()
}
pub(crate) const BORDER: Color32 = Color32::from_rgb(51, 53, 57);
const CARD: Color32 = Color32::from_rgb(26, 28, 31);
pub(crate) fn face(kind: &str, n: f32) -> FontId {
    FontId::new(n, FontFamily::Name(kind.into()))
}
pub fn skin(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    for (name, data) in [
        (
            "body",
            include_bytes!("../fonts/Inter-Regular.ttf").as_slice(),
        ),
        (
            "medium",
            include_bytes!("../fonts/Inter-SemiBold.ttf").as_slice(),
        ),
        (
            "display",
            include_bytes!("../fonts/Inter-ExtraBold.ttf").as_slice(),
        ),
        ("icons", include_bytes!("../fonts/Phosphor.ttf").as_slice()),
    ] {
        fonts
            .font_data
            .insert(name.into(), FontData::from_static(data).into());
        let mut set = vec![name.to_owned()];
        set.extend(fonts.families[&FontFamily::Proportional].clone());
        fonts.families.insert(FontFamily::Name(name.into()), set);
    }
    fonts
        .families
        .get_mut(&FontFamily::Proportional)
        .unwrap()
        .insert(0, "body".into());
    ctx.set_fonts(fonts);
    let mut v = Visuals::dark();
    v.panel_fill = BG;
    v.window_fill = PANEL;
    v.override_text_color = Some(INK);
    v.selection.bg_fill = Color32::from_rgb(54, 75, 29);
    v.selection.stroke = Stroke::new(1_f32, LIME);
    v.extreme_bg_color = Color32::from_gray(13);
    v.faint_bg_color = CARD;
    v.window_stroke = Stroke::new(1_f32, BORDER);
    v.window_corner_radius = 16.into();
    for (state, col) in [
        (&mut v.widgets.inactive, 38),
        (&mut v.widgets.hovered, 55),
        (&mut v.widgets.active, 64),
        (&mut v.widgets.open, 50),
    ] {
        state.corner_radius = 8.into();
        state.bg_fill = Color32::from_gray(col);
        state.weak_bg_fill = state.bg_fill;
        state.bg_stroke = Stroke::new(1_f32, Color32::from_gray(col + 14));
        state.expansion = 0.;
    }
    v.widgets.noninteractive.bg_stroke = Stroke::new(1_f32, BORDER);
    ctx.set_visuals(v);
    ctx.style_mut(|s| {
        s.spacing.button_padding = vec2(15., 9.);
        s.spacing.item_spacing = vec2(10., 9.);
        s.spacing.interact_size = vec2(42., 34.);
        s.text_styles
            .insert(TextStyle::Heading, face("display", 23.));
        s.text_styles
            .insert(TextStyle::Body, FontId::proportional(14.));
        s.text_styles.insert(TextStyle::Button, face("medium", 14.));
    });
}
pub fn popup(id: &str) -> Modal {
    Modal::new(Id::new(id))
        .frame(
            Frame::new()
                .fill(PANEL)
                .stroke(Stroke::new(1_f32, BORDER))
                .corner_radius(18.)
                .inner_margin(24.),
        )
        .backdrop_color(Color32::from_black_alpha(185))
}
pub fn primary(t: &str) -> Button<'_> {
    Button::new(RichText::new(t).color(BG))
        .fill(LIME)
        .stroke(Stroke::NONE)
}
fn label(p: &Painter, pos: Pos2, s: &str, n: f32, c: Color32) {
    p.text(
        pos,
        Align2::LEFT_TOP,
        s,
        face(if n >= 21. { "display" } else { "medium" }, n),
        c,
    );
}
fn icon(p: &Painter, pos: Pos2, ch: char, n: f32, c: Color32) {
    p.text(pos, Align2::CENTER_CENTER, ch, face("icons", n), c);
}
fn hover(ui: &mut Ui, r: Rect, key: impl std::hash::Hash) -> Response {
    ui.interact(r, ui.id().with(key), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand)
}
fn favorite_button(ui: &mut Ui, r: Rect, index: usize, selected: bool) -> Response {
    let res = hover(ui, r, ("favorite", index));
    let hot = res.hovered() || res.has_focus();
    let p = ui.painter();
    let (fill, border, star) = match (selected, hot) {
        (true, true) => (
            Color32::from_rgb(57, 70, 30),
            LIME,
            Color32::from_rgb(218, 255, 131),
        ),
        (true, false) => (
            Color32::from_rgb(37, 45, 23),
            Color32::from_rgb(103, 129, 47),
            LIME,
        ),
        (false, true) => (
            Color32::from_rgb(44, 48, 38),
            Color32::from_rgb(112, 126, 83),
            LIME,
        ),
        (false, false) => (
            Color32::from_rgba_unmultiplied(32, 33, 36, 232),
            Color32::from_white_alpha(32),
            INK,
        ),
    };
    p.rect_filled(r, 11., fill);
    p.rect_stroke(r, 11., Stroke::new(1_f32, border), StrokeKind::Inside);
    let radius = if res.is_pointer_button_down_on() {
        9.5
    } else if hot {
        11.5
    } else {
        10.75
    };
    let center = r.center() + vec2(0., 1.);
    let points = (0..10)
        .map(|i| {
            let angle = std::f32::consts::PI * (i as f32 / 5. - 0.5);
            center + Vec2::angled(angle) * radius * if i % 2 == 0 { 1. } else { 0.54 }
        })
        .collect::<Vec<_>>();
    if selected {
        // A triangle fan fills the concave star without seams between points.
        let mut mesh = Mesh::default();
        mesh.colored_vertex(center, star);
        for &point in &points {
            mesh.colored_vertex(point, star);
        }
        for i in 0..10 {
            mesh.add_triangle(0, i + 1, (i + 1) % 10 + 1);
        }
        p.add(mesh);
    }
    p.add(Shape::closed_line(
        points,
        Stroke::new(if selected { 1.25_f32 } else { 1.75_f32 }, star),
    ));
    let text = if selected {
        "Remove from Favorites"
    } else {
        "Add to Favorites"
    };
    res.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, ui.is_enabled(), selected, text));
    res.on_hover_text(text)
}
fn action(ui: &mut Ui, r: Rect, id: &str, ch: char, name: &str, primary: bool) -> Response {
    let res = hover(ui, r, id);
    let p = ui.painter();
    let fill = if id == "quit" {
        if res.hovered() {
            Color32::from_rgb(255, 167, 151)
        } else {
            Color32::from_rgb(255, 132, 115)
        }
    } else if primary {
        if res.hovered() {
            Color32::from_rgb(217, 255, 127)
        } else {
            LIME
        }
    } else if res.hovered() {
        Color32::from_gray(56)
    } else {
        Color32::from_rgba_unmultiplied(32, 33, 36, 232)
    };
    p.rect_filled(r, 11., fill);
    if !primary {
        p.rect_stroke(
            r,
            11.,
            Stroke::new(1_f32, Color32::from_white_alpha(32)),
            StrokeKind::Inside,
        );
    }
    let c = if primary { BG } else { INK };
    let gal = p.layout_no_wrap(
        name.into(),
        face(
            "medium",
            if primary && (r.width() >= 152. || name.len() < 10) {
                18.
            } else {
                14.
            },
        ),
        c,
    );
    let mid = r.center()
        - vec2(
            if name.is_empty() {
                0.
            } else {
                gal.size().x / 2. + 5.
            },
            0.,
        );
    if id == "quit" {
        p.rect_filled(Rect::from_center_size(mid, Vec2::splat(14.)), 2., c);
    } else if id == "play" {
        p.add(Shape::convex_polygon(
            vec![
                mid + vec2(-6., -9.),
                mid + vec2(9., 0.),
                mid + vec2(-6., 9.),
            ],
            c,
            Stroke::NONE,
        ));
    } else {
        match ch {
            '⇅' => {
                for d in [-1., 1.] {
                    let tip = mid + vec2(5. * d, 8. * d);
                    let stroke = Stroke::new(1.7_f32, c);
                    p.line_segment([tip, tip - vec2(0., 16. * d)], stroke);
                    for side in [-1., 1.] {
                        p.line_segment([tip, tip - vec2(4. * side, 4. * d)], stroke);
                    }
                }
            }
            '←' => {
                let stroke = Stroke::new(1.7_f32, c);
                p.line_segment([mid - vec2(8., 0.), mid + vec2(8., 0.)], stroke);
                for d in [-1., 1.] {
                    p.line_segment([mid - vec2(8., 0.), mid + vec2(-2., 6. * d)], stroke);
                }
            }
            _ => icon(p, mid, ch, 21., c),
        }
    }
    if !name.is_empty() {
        p.galley(mid + vec2(17., -gal.size().y / 2.), gal, c)
    }
    res
}
mod detail;
mod home;
mod overview;
pub(crate) use home::{clipped, picture};
#[cfg(test)]
mod tests;
pub use detail::Page;
mod engines_page;
pub(crate) use engines_page::EnginesUi;
pub(crate) fn section() -> Frame {
    Frame::new()
        .fill(PANEL)
        .corner_radius(14.)
        .inner_margin(20.)
        .stroke(Stroke::new(1_f32, BORDER))
}
impl App {
    pub(crate) fn chosen(&self) -> bool {
        self.remotes
            .iter()
            .any(|r| r.name == self.db.remote && r.allowed())
    }
    fn scan(&mut self) {
        self.scanned = true;
        self.remotes.clear();
        self.snapshots.clear();
        self.backups.clear();
        self.listed = false;
        self.start("Reading local rclone remotes", |v| {
            Ok(Task::Remotes(v.discover()?))
        });
    }
    fn remote_picker(&mut self, ui: &mut Ui, _width: f32) {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(&self.db.remote).strong().color(LIME));
            if ui
                .add_enabled(self.chosen(), primary("Browse"))
                .on_hover_text("List remote backups")
                .clicked()
            {
                self.snapshots.clear();
                self.backups.clear();
                self.listed = false;
                self.save();
                self.start("Checking storage", |v| {
                    Ok(Task::List(v.list()?, collection::list(&v)?))
                });
            }
            if ui
                .button("Rescan")
                .on_hover_text("Reload the local rclone configuration")
                .clicked()
            {
                self.scan()
            }
        });
        if !self.chosen() && !self.db.remote.is_empty() {
            ui.colored_label(
                MUTED,
                "Previously selected vault unavailable. Select a crypt remote.",
            );
        }
        if !self.remotes.iter().any(|r| r.allowed()) && self.pending.is_none() {
            ui.label("Connect storage to start an encrypted library.");
        }
        self.setup_button(ui);
        ui.collapsing("Change library",|ui|{
            ui.label("Existing backups and schedules stay with their original vault. New imports use the new library.");
            self.vault_options(ui);
        });
        self.rclone_settings(ui);
    }

    fn rclone_settings(&mut self, ui: &mut Ui) {
        let prev = self.db.bin.clone();
        ui.collapsing("rclone settings", |ui| {
            ui.add_enabled_ui(self.pending.is_none() && !self.importing(), |ui| {
                if self.db.bin.as_os_str().is_empty() {
                    if Library::bundled_rclone().is_some() {
                        ui.label("Using the rclone included with LudoKeep.");
                    } else {
                        ui.label("This build uses your system installation of rclone.");
                    }
                    if ui.button("Choose a custom executable…").clicked()
                        && let Some(path) = rfd::FileDialog::new().pick_file()
                    {
                        self.db.bin = path;
                    }
                } else {
                    field(
                        ui,
                        "Custom executable · clear to use the default",
                        &mut self.db.bin,
                        &[],
                    );
                }
            });
        });
        if prev != self.db.bin {
            self.save();
            self.scan();
        }
    }

    pub(crate) fn storage_library(&mut self) {
        self.tab = 4;
        self.storage_page = StoragePage::Games;
        self.storage_view.versions = None;
    }
    pub(crate) fn utility_page(&mut self, ui: &mut Ui) {
        use StoragePage::*;
        self.view.game = None;
        self.cloud.page = None;
        if self.tab == 5 && self.view.home_transfers {
            self.home_shell(ui, true);
            return;
        }
        self.view.home_transfers = false;
        if self.tab == 6 {
            self.storage_library();
        }
        let area = ui.available_rect_before_wrap();
        let compact = area.width() < 1000.;
        let w = if compact { 194. } else { 228. };
        let side = Rect::from_min_size(area.min, vec2(w, area.height()));
        let p = ui.painter_at(side);
        p.rect_filled(side, 0., Color32::from_rgb(21, 22, 25));
        p.vline(
            side.right() - 1.,
            side.y_range(),
            Stroke::new(1_f32, BORDER),
        );
        let mut rail = ui.new_child(
            UiBuilder::new()
                .id_salt("utility-nav")
                .max_rect(side.shrink2(vec2(10., 12.))),
        );
        rail.set_clip_rect(side.intersect(ui.clip_rect()));
        ScrollArea::vertical()
            .id_salt("nav-scroll")
            .show(&mut rail, |ui| {
                ui.spacing_mut().item_spacing.y = 4.;
                if nav_item(ui, "Home", '\u{e058}', false) {
                    self.tab = 0;
                }
                ui.add_space(10.);
                ui.horizontal(|ui| {
                    ui.add_space(10.);
                    ui.label(RichText::new("Storage").font(face("display", 25.)));
                });
                ui.add_space(9.);
                for (tab, page, name, ch) in [
                    (4, Games, "Library", '\u{e3dc}'),
                    (4, Recovery, "Recovery points", '\u{e19a}'),
                    (4, Archives, "Archives", '\u{e00c}'),
                    (5, Games, "Transfers", '\u{e094}'),
                    (4, Schedules, "Schedules", '\u{e108}'),
                    (4, Connection, "Connection", '\u{e1aa}'),
                    (7, Games, "Settings", '\u{e270}'),
                ] {
                    if page == Schedules {
                        ui.add_space(7.);
                        ui.separator();
                        ui.add_space(7.);
                    }
                    if nav_item(
                        ui,
                        name,
                        ch,
                        self.tab == tab && (tab != 4 || self.storage_page == page),
                    ) {
                        self.storage_view.versions = None;
                        self.tab = tab;
                        self.storage_page = page;
                    }
                }
                ui.add_space((ui.available_height() - 66.).max(10.));
                ui.separator();
                ui.add(
                    Label::new(
                        RichText::new(if self.db.remote.is_empty() {
                            "No storage selected"
                        } else {
                            &self.db.remote
                        })
                        .strong(),
                    )
                    .truncate(),
                )
                .on_hover_text(&self.db.remote);
                let (text, c) = self.storage_connection();
                ui.colored_label(c, text)
                    .on_hover_text(self.live.tooltip(&self.db.remote));
            });
        let body = Rect::from_min_max(side.right_top(), area.max);
        let mut content = ui.new_child(
            UiBuilder::new()
                .id_salt(("utility", self.tab, self.storage_page))
                .max_rect(body),
        );
        content.set_clip_rect(body.intersect(ui.clip_rect()));
        match self.tab {
            7 => self.settings_page(&mut content),
            5 => self.transfers_page(&mut content),
            4 => self.storage(&mut content),
            _ => {}
        }
    }
    fn storage(&mut self, ui: &mut Ui) {
        use StoragePage::*;
        let page = self.storage_page;
        if page != Games {
            self.storage_view.versions = None;
        }
        let detail = self.storage_view.versions.clone();
        Frame::NONE
            .inner_margin(Margin::symmetric(
                if ui.available_width() < 720. { 16 } else { 28 },
                22,
            ))
            .show(ui, |ui| {
                ScrollArea::vertical()
                    .id_salt(("storage", page, &detail))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        let width = ui.available_width() - 42.;
                        if page == Games {
                            if let Some(key) = detail {
                                self.cloud_versions(ui, key);
                            } else {
                                self.library_health(ui);
                            }
                            return;
                        }
                        let title = match page {
                            Schedules => "Backup schedules",
                            Archives => "Archives",
                            Connection => "Connection",
                            Recovery => "Recovery points",
                            Games => unreachable!(),
                        };
                        ui.label(RichText::new(title).font(face("display", 27.)));
                        ui.add_space(12.);
                        ui.add_enabled_ui(self.pending.is_none() && !self.cloud.engaged(), |ui| {
                            if page == Archives {
                                self.local_panel(ui, width);
                                self.remote_panel(ui, width);
                            } else {
                                section().show(ui, |ui| {
                                    ui.set_width(width);
                                    match page {
                                        Connection => self.remote_picker(ui, width),
                                        Recovery => self.recovery_ui(ui, self.chosen()),
                                        Schedules => self.collection_panel(ui, self.chosen()),
                                        _ => unreachable!(),
                                    }
                                });
                            }
                        });
                    });
            });
    }
    pub fn settings_page(&mut self, ui: &mut Ui) {
        ScrollArea::vertical().id_salt("preferences").show(ui,|ui|{
            Frame::NONE.inner_margin(Margin::symmetric(26,16)).show(ui,|ui|{
                ui.set_width(ui.available_width()-10.);
                ui.label(RichText::new("Settings").font(face("display",28.)));
                #[cfg(all(target_os = "macos", feature = "sparkle"))]
                crate::sparkle::settings(ui);
                ui.add_space(10.);
                let mut changed=false;
                section().show(ui,|ui|{
                    ui.set_width(ui.available_width());
                    ui.heading("Library & discovery");
                    changed|=self.metadata_toggle(ui);
                    ui.colored_label(MUTED,"Sends game titles or Steam IDs to Steam. Matched artwork can download separately during import.");
                    changed|=ui.checkbox(&mut self.db.show_foreign,"Show engines for other platforms").changed();
                    changed|=ui.checkbox(&mut self.db.list_view,"Use list view on Home").changed();
                    ui.add_enabled_ui(self.pending.is_none()&&!self.cloud.engaged(),|ui|self.catalog_ui(ui));
                });
                section().show(ui,|ui|{
                    ui.set_width(ui.available_width());
                    ui.heading("Backup & recovery");
                    let mut on=!self.db.pause_assets;
                    if ui.checkbox(&mut on,"Check approved game folders, artwork, engines and mods while idle").changed(){
                        self.db.pause_assets = !on;
                        self.live.request_asset_check();
                        changed=true;
                    }
                    ui.colored_label(MUTED,"Requires library sync. Choose original folders in Files & backups. Save sync is configured per launcher.");
                });
                if changed{self.save();}
            });
        });
    }
}

impl App {
    fn local_panel(&mut self, ui: &mut Ui, width: f32) {
        section().show(ui, |ui| {
            ui.set_width(width);
            ui.heading("Local archives");
            ui.label(
                RichText::new("Back up game data and engine archives independently.").color(MUTED),
            );
            if self.db.games.is_empty() && ui.button("Add game").clicked() {
                self.add()
            }
            for i in 0..self.db.games.len() {
                let g = self.db.games[i].clone();
                let mut files = vec![(g.title.clone(), g.archive.clone())];
                files.extend(
                    g.engines
                        .iter()
                        .filter(|e| e.archive.is_file())
                        .map(|e| (format!("{} - {}", g.title, e.name), e.archive.clone())),
                );
                for (title, path) in files {
                    ui.separator();
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.set_width((width - 226.).max(160.));
                            ui.add(
                                Label::new(RichText::new(&title).font(face("medium", 15.)))
                                    .truncate(),
                            );
                            let desc = if let Ok(meta) = path.metadata() {
                                format!(
                                    "{}    ·    {:.2} GB",
                                    path.file_name().unwrap_or_default().to_string_lossy(),
                                    meta.len() as f64 / 1e9
                                )
                            } else {
                                "No archive selected".into()
                            };
                            ui.add(Label::new(RichText::new(desc).color(MUTED)).truncate())
                                .on_hover_text(path.display().to_string());
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui
                                .add_enabled(
                                    path.is_file() && self.chosen(),
                                    Button::new("Back up"),
                                )
                                .on_disabled_hover_text(
                                    "Choose an archive and a crypt remote first.",
                                )
                                .clicked()
                            {
                                self.save();
                                self.start("Uploading and verifying archive", move |v| {
                                    Ok(Task::Uploaded(v.upload(&title, &path)?))
                                })
                            }
                            if ui.button("Edit").clicked() {
                                self.edit = Some((i, g.clone()));
                            }
                        });
                    });
                }
            }
        });
        ui.add_space(5.);
    }
    fn remote_panel(&mut self, ui: &mut Ui, width: f32) {
        section().show(ui, |ui| {
            ui.set_width(width);
            ui.heading("Remote archives");
            if self.backups.is_empty() {
                ui.label(
                    RichText::new(if self.listed {
                        "No backups yet in this vault."
                    } else {
                        "Checking your library for archives…"
                    })
                    .color(MUTED),
                );
            } else {
                ui.label(
                    RichText::new(
                        "Restores are verified before saving. Existing files are protected.",
                    )
                    .color(MUTED),
                );
            }
            for b in self.backups.clone() {
                ui.separator();
                ui.horizontal(|ui| {
                    if ui.button("Restore…").clicked()
                        && let Some(p) = rfd::FileDialog::new()
                            .set_file_name(format!("{}.{}", b.title, b.kind))
                            .save_file()
                    {
                        let item = b.clone();
                        self.start("Downloading and verifying archive", move |v| {
                            v.restore(&item, &p)?;
                            Ok(Task::Restored)
                        });
                    }
                    ui.add(
                        Label::new(format!(
                            "{}   ·   {}   ·   {}",
                            b.title,
                            b.kind,
                            &b.hash[..12]
                        ))
                        .truncate(),
                    )
                    .on_hover_text(&b.hash);
                });
            }
        });
    }
}
impl App {
    fn vault_options(&mut self, ui: &mut Ui) {
        let mut found = false;
        for r in self
            .remotes
            .iter()
            .filter(|r| r.allowed() && r.name != self.db.remote)
        {
            found = true;
            ui.selectable_value(
                &mut self.transfers.choice,
                r.name.clone(),
                format!("{}     ·     encrypted", r.name),
            );
        }
        if !found && self.pending.is_none() {
            ui.label("No other encrypted libraries found.");
        }
        ui.horizontal(|ui| {
            let choice = self.transfers.choice.clone();
            let valid = choice != self.db.remote
                && self.remotes.iter().any(|r| r.allowed() && r.name == choice);
            if ui
                .add_enabled(
                    valid && self.pending.is_none() && !self.importing(),
                    primary("Use this library"),
                )
                .clicked()
            {
                self.connect_library(choice);
            }
            if ui
                .add_enabled(self.pending.is_none(), Button::new("Rescan"))
                .clicked()
            {
                self.scan();
            }
        });
    }
    pub(crate) fn connect_library(&mut self, choice: String) {
        let source = self.path.clone();
        self.start("Checking encrypted library", move |mut v| {
            v.name = choice;
            sync_stage::verify_profile(&source, &v)?;
            let b = v.list()?;
            let items = collection::list(&v)?;
            Ok(Task::Connected(v.name, b, items))
        });
    }
    pub fn setup_library(&mut self, ctx: &Context) {
        if !self.scanned && self.pending.is_none() {
            self.scan();
        }
        CentralPanel::default().frame(Frame::NONE.fill(BG)).show(ctx,|ui|{
            let r=ui.max_rect();
            let p=ui.painter_at(r);
            paint_image(&p,r,&self.default);
            fade(&p,r,true,247,100);
            fade(&p,r,false,60,192);
            let area=Rect::from_min_size(r.min+vec2(48.,42.),vec2(487.,r.height()-84.));
            ui.scope_builder(UiBuilder::new().max_rect(area),|ui|{
                ui.label(RichText::new("LudoKeep").font(face("display",32.)).color(LIME));
                ui.add_space(28.);
                section().show(ui,|ui|{
                    ui.set_width(440.);
                    ui.label(RichText::new("Choose your library").font(face("display",27.)));
                    ui.label("Choose storage once. Every game and engine you import will be backed up here in the background.");
                    ui.add_space(10.);
                    ScrollArea::vertical().max_height((r.height()-390.).max(95.)).show(ui,|ui|{
                        self.setup_button(ui);
                        self.vault_options(ui);
                        self.rclone_settings(ui);
                    });
                    if self.pending.is_some(){ui.horizontal(|ui|{ui.spinner();ui.label(&self.busy);});}
                    if !self.notice.is_empty(){ui.colored_label(Color32::LIGHT_RED,&self.notice);}
                });
            });
        });
    }
}

// Animate only the two arrowheads and their arcs, keeping the cloud stationary.
fn sync_glyph(p: &Painter, center: Pos2, time: f64) {
    let stroke = Stroke::new(1.65_f32, LIME);
    let at = |x, y| center + vec2(x, y);
    let curve = |points| {
        p.add(epaint::CubicBezierShape::from_points_stroke(
            points,
            false,
            Color32::TRANSPARENT,
            stroke,
        ));
    };
    curve([at(-7., 8.), at(-14.5, 8.), at(-15., -2.5), at(-7.6, -3.)]);
    curve([at(-7.6, -3.), at(-5.5, -12.), at(7.5, -11.), at(8.4, -2.6)]);
    curve([at(8.4, -2.6), at(15., -1.5), at(14., 8.), at(7.5, 8.)]);
    p.line_segment([at(7.5, 8.), at(-7., 8.)], stroke);
    let phase = (time.rem_euclid(2.4) / 2.4 * std::f64::consts::TAU) as f32;
    let stroke = Stroke::new(1.4_f32, LIME);
    for end in [phase, phase + std::f32::consts::PI] {
        let tip = center + Vec2::angled(end) * 4.;
        let arc = (0..=12)
            .map(|j| center + Vec2::angled(end - 2.12 * (1. - j as f32 / 12.)) * 4.)
            .collect();
        p.add(Shape::line(arc, stroke));
        let back = Vec2::angled(end - std::f32::consts::FRAC_PI_2) * 2.1;
        let side = Vec2::angled(end) * 1.7;
        p.add(Shape::line(
            vec![tip + back + side, tip, tip + back - side],
            stroke,
        ));
    }
}

fn sync_control(ui: &mut Ui, r: Rect, label: &str) {
    let res = ui.interact(r, ui.id().with("save-activity"), Sense::hover());
    res.widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, label));
    res.on_hover_text(label);
    if !ui.is_rect_visible(r) {
        return;
    }
    let p = ui.painter_at(r);
    let compact = r.width() < 100.;
    let rounding = if compact { r.height() / 2. } else { 11. };
    p.rect_filled(r, rounding, Color32::from_rgb(25, 36, 14));
    p.rect_stroke(
        r,
        rounding,
        Stroke::new(1_f32, Color32::from_rgb(100, 132, 37)),
        StrokeKind::Inside,
    );
    let mut center = r.center();
    if !compact {
        let gal = p.layout_no_wrap(
            label.into(),
            face("medium", if r.width() < 140. { 16. } else { 18. }),
            LIME,
        );
        center.x -= (gal.size().x + 9.) / 2.;
        p.galley(center + vec2(22., -gal.size().y / 2.), gal, LIME);
    }
    sync_glyph(&p, center, ui.input(|i| i.time));
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(25));
}
