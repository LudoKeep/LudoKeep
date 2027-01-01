use super::home::{clipped, picture, relative};
use super::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Page {
    Overview,
    Saves,
    Files,
    Engines,
    Artwork,
    Mods,
    Configuration,
    Activity,
}
impl App {
    pub(crate) fn open_game(&mut self, i: usize, page: Page) {
        self.view.game = Some((i, page));
        self.selected = i;
        self.cloud.page = None;
        if page == Page::Saves {
            self.show_save_page(i);
        }
    }
    pub(super) fn launch_action(&mut self, i: usize) {
        if !self.visible_in_library(i) {
            self.notice = "Select this game’s original storage source before installing.".into();
            return;
        }
        if self.running(i) {
            self.quit_game(i);
            return;
        }
        if self.cloud.engaged() {
            self.notice = "A game or cloud save operation is already running.".into();
            return;
        }
        self.selected = i;
        let g = &self.db.games[i];
        if self.needs_install(i) {
            self.open_restore(i);
        } else if g.ready() {
            self.request_play(i);
        } else if crate::engines::available(&g.data) {
            self.open_game(i, Page::Engines);
            self.find_engine();
        } else {
            self.edit = Some((i, g.clone()));
        }
    }
    fn play_control(&mut self, ui: &mut Ui, r: Rect, i: usize) -> bool {
        if let Some(label) = self.save_activity(i) {
            sync_control(ui, r, label);
            return false;
        }
        let text = self.play_label(i).unwrap_or(match self.install_state(i).0 {
            "Cloud only" => "Install",
            "Needs engine" => "Install engine",
            "Installed" => "Play",
            "Data only" => "Find engine",
            _ => "Set up",
        });
        let id = if self.running(i) {
            "quit"
        } else if text == "Play" {
            "play"
        } else {
            "setup"
        };
        let res = action(ui, r, id, '\u{e3d4}', text, true);
        res.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), text));
        if res.clicked() {
            self.launch_action(i);
            return true;
        }
        false
    }
    fn favorite_control(&mut self, ui: &mut Ui, r: Rect, i: usize) {
        let favorite = self.db.games[i].favorite;
        if favorite_button(ui, r, i, favorite).clicked() {
            self.db.games[i].favorite = !favorite;
            self.save();
        }
    }
    pub(super) fn banner(&mut self, ui: &mut Ui, r: Rect, i: usize) {
        let p = ui.painter_at(r);
        picture(&p, r, &self.artwork(ui.ctx(), i, false), 15);
        fade(&p, r, true, 253, 0);
        fade(&p, r, false, 0, 115);
        let game = &self.db.games[i];
        let x = r.left() + 21.;
        let y = r.bottom() - 57.;
        let title = &game.title;
        let size = (r.width() * 0.059)
            .clamp(26., 43.)
            .min((r.height() - 125.) / 1.25);
        let tr = Rect::from_min_size(
            pos2(x, y - size * 1.25 - 42.),
            vec2(r.width() - 42., size * 1.25),
        );
        label(
            &p,
            pos2(x, y - 33.),
            &format!(
                "{}   ·   {} played",
                relative(game.history.last),
                metadata::duration(game.history.millis)
            ),
            14.,
            INK,
        );
        label(
            &p,
            tr.min - vec2(0., 20.),
            if self.running(i) {
                "Now playing"
            } else {
                "Recently played"
            },
            14.,
            LIME,
        );
        clipped(&p, tr, title, size, INK);
        if hover(
            ui,
            Rect::from_min_max(r.min, pos2(r.right(), y - 2.)),
            "featured",
        )
        .clicked()
        {
            self.open_game(i, Page::Overview);
            return;
        }
        let play = Rect::from_min_size(pos2(x, y), vec2(156., 39.));
        if self.play_control(ui, play, i) {
            return;
        }
        let star = Rect::from_min_size(play.right_top() + vec2(10., 0.), Vec2::splat(39.));
        self.favorite_control(ui, star, i);
        if action(
            ui,
            Rect::from_min_size(star.right_top() + vec2(10., 0.), Vec2::splat(39.)),
            "more",
            '…',
            "",
            false,
        )
        .on_hover_text("Game details")
        .clicked()
        {
            self.open_game(i, Page::Overview);
        }
    }
    fn engine_picker(&mut self, ui: &mut Ui, i: usize, engine: Rect) {
        let game = &self.db.games[i];
        let h = engine.height();
        let mut next = game.active;
        let mut manage = false;
        {
            let mut ui = ui.new_child(UiBuilder::new().max_rect(engine));
            ui.spacing_mut().interact_size.y = h;
            ui.add_enabled_ui(!self.cloud.engaged(), |ui| {
                let name = game.engines.get(game.active.wrapping_sub(1)).map_or(
                    if installed(&game.launch) {
                        if game.mac_game() {
                            "Mac app"
                        } else {
                            "Original launcher"
                        }
                    } else {
                        "Choose engine"
                    },
                    |e| e.name.split("  ·  ").next().unwrap_or(&e.name),
                );
                ComboBox::from_id_salt(("launch", i))
                    .width(engine.width())
                    .truncate()
                    .selected_text(name)
                    .show_ui(ui, |ui| {
                        if arch::native(&arch::target(&game.launch)) {
                            ui.selectable_value(
                                &mut next,
                                0,
                                if game.mac_game() {
                                    "Mac app"
                                } else {
                                    "Original launcher"
                                },
                            );
                        }
                        for (j, e) in game
                            .engines
                            .iter()
                            .enumerate()
                            .filter(|(_, e)| e.visible(self.db.show_foreign))
                        {
                            ui.selectable_value(&mut next, j + 1, &e.name);
                        }
                        ui.separator();
                        manage = ui.button("Engine settings").clicked();
                    });
            });
        }
        if manage {
            self.open_game(i, Page::Engines);
        } else if next != game.active {
            self.cloud = Default::default();
            self.db.games[i].active = next;
            self.save();
            if self.view.game == Some((i, Page::Saves)) {
                self.show_save_page(i);
            }
        }
    }
    pub(super) fn game_page(&mut self, ui: &mut Ui, i: usize, page: Page) {
        let popup_open = ui.memory(|m| m.any_popup_open());
        if page == Page::Engines
            && !popup_open
            && ui.is_enabled()
            && ui.input(|input| input.key_pressed(Key::Escape))
        {
            if self.manager.take().is_some() || self.engines_ui.folder.take().is_some() {
                return;
            }
            if self.market.open {
                self.close_market();
                return;
            }
        }
        let available = ui.available_size();
        let (area, _) = ui.allocate_exact_size(available, Sense::hover());
        let width = (area.width() * 0.205).clamp(208., 262.);
        let (side, main) = area.split_left_right_at_x(area.left() + width);
        let mut sidebar =
            ui.new_child(UiBuilder::new().id_salt(("game-sidebar", i)).max_rect(side));
        sidebar.set_clip_rect(side.intersect(ui.clip_rect()));
        if page == Page::Engines && (self.manager.is_some() || self.engines_ui.folder.is_some()) {
            sidebar.disable();
        }
        self.game_sidebar(&mut sidebar, side, i, page);
        if self.view.game != Some((i, page)) {
            return;
        }
        if ui.is_enabled()
            && self.cloud.dialog.is_none()
            && self.edit.is_none()
            && !self.market.open
            && self.manager.is_none()
            && self.engines_ui.folder.is_none()
            && !popup_open
            && !ui.memory(|m| m.any_popup_open())
            && !self.review_open()
            && ui.input(|k| k.key_pressed(Key::Escape))
        {
            if self.restore.take().is_none() {
                self.view.game = None;
                self.cloud.page = None;
            }
            return;
        }
        let mut body = ui.new_child(
            UiBuilder::new()
                .id_salt(("game-body", i, page))
                .max_rect(main),
        );
        body.set_clip_rect(main.intersect(ui.clip_rect()));
        self.game_content(&mut body, i, page);
    }
    fn game_content(&mut self, ui: &mut Ui, i: usize, page: Page) {
        if self.restore_page(ui, i, page) {
            return;
        }
        if page == Page::Saves {
            self.save_page(ui);
            return;
        }
        let g = self.db.games[i].clone();
        if page == Page::Engines {
            self.engine_panel(ui, i, &g);
            return;
        }
        let pad = if ui.available_width() < 780. { 18 } else { 30 };
        ScrollArea::vertical().id_salt((i, page)).show(ui, |ui| {
            Frame::NONE
                .inner_margin(Margin::symmetric(pad, 24))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width() - 8.);
                    match page {
                        Page::Mods => self.mods_page(ui, i),
                        Page::Files => self.game_files(ui, i, &g),
                        Page::Artwork => {
                            ui.horizontal(|ui| {
                                ui.heading("Artwork");
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui
                                        .add_enabled(
                                            !self.cloud.engaged(),
                                            Button::new("Advanced…"),
                                        )
                                        .clicked()
                                    {
                                        self.edit = Some((i, g.clone()));
                                    }
                                });
                            });
                            if self.meta.recent == Some(i) {
                                ui.label(&self.meta.message);
                            }
                            let w = ui.available_width();
                            let h = (w * 0.28).min(310.);
                            let (r, _) = ui.allocate_exact_size(vec2(w, h + 32.), Sense::hover());
                            let cover = Rect::from_min_size(r.min, vec2(h * 0.75, h));
                            let banner = Rect::from_min_max(
                                cover.right_top() + vec2(22., 0.),
                                pos2(r.right(), cover.bottom()),
                            );
                            for (rect, is_cover, name) in
                                [(cover, true, "Cover"), (banner, false, "Banner")]
                            {
                                picture(
                                    ui.painter(),
                                    rect,
                                    &self.artwork(ui.ctx(), i, is_cover),
                                    12,
                                );
                                label(
                                    ui.painter(),
                                    rect.left_bottom() + vec2(0., 9.),
                                    name,
                                    15.,
                                    INK,
                                );
                            }
                            self.asset_rows(ui, i, false);
                            if ui
                                .add_enabled(
                                    (g.art.is_file() || g.cover.is_file()) && !self.cloud.engaged(),
                                    Button::new("Back up artwork"),
                                )
                                .clicked()
                            {
                                self.enqueue_art(&g);
                                self.save();
                                self.transfer_open();
                            }
                        }
                        Page::Configuration => self.configuration_page(ui, i, &g),
                        Page::Activity => self.activity_page(ui, &g),
                        Page::Overview => {
                            self.overview_banner(ui, i);
                            ui.add_space(16.);
                            self.overview(ui, i, &g);
                        }
                        Page::Engines | Page::Saves => unreachable!(),
                    }
                });
        });
    }
}

const SECTIONS: [(Page, &str, char); 8] = [
    (Page::Overview, "Overview", '\u{e2ce}'),
    (Page::Files, "Files & backups", '\u{e256}'),
    (Page::Saves, "Cloud saves", '\u{e1aa}'),
    (Page::Engines, "Engines", '\u{e610}'),
    (Page::Mods, "Mods", '\u{e32e}'),
    (Page::Artwork, "Artwork", '\u{e2ca}'),
    (Page::Configuration, "Configuration", '\u{e434}'),
    (Page::Activity, "Activity", '\u{e19a}'),
];
impl App {
    pub(super) fn simple_launch(&self, i: usize) -> bool {
        let g = &self.db.games[i];
        if g.simple_mac_game() {
            return true;
        }
        // On a new device a store folder only has a descriptor until restore.
        cfg!(target_os = "macos")
            && g.active == 0
            && g.engines.is_empty()
            && !g.sync_data.is_empty()
            && g.launch.as_os_str().is_empty()
            && !g.data.exists()
            && self
                .snapshots
                .iter()
                .any(|s| s.listed_id == g.sync_data && s.contains_app())
    }
    fn game_sidebar(&mut self, ui: &mut Ui, area: Rect, i: usize, page: Page) {
        let p = ui.painter_at(area);
        p.rect_filled(area, 0., Color32::from_rgb(21, 22, 25));
        p.vline(
            area.right() - 0.5,
            area.y_range(),
            Stroke::new(1_f32, BORDER),
        );
        let tight = area.width() < 225. || area.height() < 700.;
        let pad = if tight { 14. } else { 18. };
        let x = area.left() + pad;
        let width = area.width() - 2. * pad;
        let top = area.top() + 12.;
        let back = Rect::from_min_size(pos2(x - 2., top), vec2(74., 32.));
        let home = hover(ui, back, "back").on_hover_text("Back to Home  ·  Esc");
        let color = if home.hovered() { LIME } else { INK };
        let arrow = back.left_center() + vec2(10., 0.);
        let stroke = Stroke::new(1.7_f32, color);
        p.line_segment([arrow - vec2(7., 0.), arrow + vec2(8., 0.)], stroke);
        for d in [-1., 1.] {
            p.line_segment([arrow - vec2(7., 0.), arrow + vec2(-1., 6. * d)], stroke);
        }
        p.text(
            back.left_center() + vec2(26., 0.),
            Align2::LEFT_CENTER,
            "Home",
            face("medium", 14.),
            color,
        );
        home.widget_info(|| {
            WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), "Back to Home")
        });
        if home.clicked() {
            self.restore = None;
            self.view.game = None;
            self.cloud.page = None;
            return;
        }
        self.manage_game(
            ui,
            i,
            Rect::from_min_size(pos2(x + width - 98., top), vec2(98., 32.)),
        );
        let simple = self.simple_launch(i);
        let row = ((area.height() - 355.) / 8.).clamp(33., 45.);
        let h = if tight { 38. } else { 43. };
        let title = &self.db.games[i].title;
        let mut job = epaint::text::LayoutJob::simple(
            title.clone(),
            face("display", if tight { 17. } else { 20. }),
            INK,
            width,
        );
        job.wrap.max_rows = 2;
        let gal = p.layout_job(job);
        let title_h = gal.size().y;
        let cover_top = top + 46.;
        let art_h = (area.bottom() - cover_top - title_h - h - 8. * row - 96.).min(width * 1.06);
        let mut y = cover_top;
        if art_h >= 66. {
            let rect = Rect::from_min_size(pos2(x, y), vec2(width, art_h));
            let cover = self.artwork(ui.ctx(), i, true);
            if cover.aspect_ratio() < 0.9 && rect.aspect_ratio() > cover.aspect_ratio() * 1.18 {
                picture(&p, rect, &self.artwork(ui.ctx(), i, false), 11);
                p.rect_filled(rect, 11., Color32::from_black_alpha(135));
                let size = vec2(cover.aspect_ratio() * rect.height(), rect.height());
                picture(&p, Rect::from_center_size(rect.center(), size), &cover, 5);
            } else {
                picture(&p, rect, &cover, 11);
            }
            p.rect_stroke(
                rect,
                11.,
                Stroke::new(1_f32, Color32::from_white_alpha(24)),
                StrokeKind::Inside,
            );
            y = rect.bottom() + 12.;
        }
        p.galley(pos2(x, y), gal, INK);
        ui.interact(
            Rect::from_min_size(pos2(x, y), vec2(width, title_h)),
            ui.id().with("game-name"),
            Sense::hover(),
        )
        .on_hover_text(&self.db.games[i].title);
        y += title_h + 13.;
        let play = Rect::from_min_size(pos2(x, y), vec2(width - h - 8., h));
        if self.play_control(ui, play, i) {
            return;
        }
        self.favorite_control(
            ui,
            Rect::from_min_size(play.right_top() + vec2(8., 0.), Vec2::splat(h)),
            i,
        );
        y += h + 8.;
        if !simple && page != Page::Engines {
            self.engine_picker(ui, i, Rect::from_min_size(pos2(x, y), vec2(width, 33.)));
            y += 48.;
        } else {
            y += 7.;
        }
        p.hline(x..=x + width, y, Stroke::new(1_f32, BORDER));
        y += 10.;
        let nav = Rect::from_min_max(pos2(area.left(), y), area.max);
        let mut nav_ui = ui.new_child(UiBuilder::new().max_rect(nav));
        ScrollArea::vertical()
            .id_salt("sections")
            .auto_shrink([false, true])
            .show(&mut nav_ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.;
                for (key, name, ch) in SECTIONS {
                    if simple && key == Page::Engines {
                        continue;
                    }
                    let (slot, res) =
                        ui.allocate_exact_size(vec2(ui.available_width(), row), Sense::click());
                    let r = slot.shrink2(vec2(9., 2.));
                    let active = page == key;
                    let res = res.on_hover_cursor(CursorIcon::PointingHand);
                    let p = ui.painter();
                    let warning = key == Page::Saves && self.save_warning(i).is_some();
                    let amber = Color32::from_rgb(255, 184, 85);
                    let res = if warning {
                        res.on_hover_text("New progress isn’t syncing. Open Cloud saves to review.")
                    } else {
                        res
                    };
                    let color = if warning {
                        amber
                    } else if active {
                        LIME
                    } else if res.hovered() || res.has_focus() {
                        Color32::WHITE
                    } else {
                        INK
                    };
                    if active || res.hovered() || res.has_focus() {
                        p.rect_filled(
                            r,
                            9.,
                            if active {
                                Color32::from_rgb(45, 54, 29)
                            } else {
                                BORDER
                            },
                        );
                    }
                    icon(
                        p,
                        r.left_center() + vec2(21., 0.),
                        ch,
                        20.,
                        if warning {
                            amber
                        } else if active {
                            LIME
                        } else {
                            MUTED
                        },
                    );
                    if warning {
                        let pos = r.right_center() - vec2(17., 0.);
                        p.circle_filled(pos, 8., amber);
                        p.text(pos, Align2::CENTER_CENTER, "!", face("medium", 13.), BG);
                    }
                    p.text(
                        r.left_center() + vec2(42., 0.),
                        Align2::LEFT_CENTER,
                        name,
                        face("medium", if tight { 14. } else { 15. }),
                        color,
                    );
                    res.widget_info(|| {
                        WidgetInfo::selected(
                            WidgetType::SelectableLabel,
                            ui.is_enabled(),
                            active,
                            name,
                        )
                    });
                    if res.clicked() && (!active || self.restore.is_some()) {
                        self.restore = None;
                        self.open_game(i, key);
                    }
                }
            });
    }
    fn overview_banner(&mut self, ui: &mut Ui, i: usize) {
        let width = ui.available_width();
        let (r, _) = ui.allocate_exact_size(
            vec2(width, (width * 0.28).clamp(174., 305.)),
            Sense::hover(),
        );
        let p = ui.painter_at(r);
        picture(&p, r, &self.artwork(ui.ctx(), i, false), 14);
        let mut mesh = Mesh::default();
        for (pt, alpha) in [
            (r.left_top(), 32),
            (r.right_top(), 0),
            (r.right_bottom(), 223),
            (r.left_bottom(), 249),
        ] {
            mesh.colored_vertex(pt, Color32::from_black_alpha(alpha));
        }
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 3);
        p.add(mesh);
        clipped(
            &p,
            Rect::from_min_size(r.left_bottom() + vec2(21., -103.), vec2(width - 42., 48.)),
            &self.db.games[i].title,
            (width * 0.047).clamp(26., 43.),
            INK,
        );
        if let Some((target, install)) =
            self.status_links(ui, i, r.left_bottom() + vec2(21., -46.), r.right() - 16.)
        {
            if install && self.needs_install(i) {
                self.launch_action(i)
            } else {
                self.open_game(i, target);
            }
        }
    }
}

impl App {
    fn status_links(
        &self,
        ui: &mut Ui,
        i: usize,
        origin: Pos2,
        right: f32,
    ) -> Option<(Page, bool)> {
        let (installed, ic) = self.install_state(i);
        let (backup, bc) = self.backup_summary(i);
        let (status, sc) = self.sync_status(i);
        let saves = match status {
            "Local saves only"
            | "Cloud saves"
            | "Server saves"
            | "Sync enabled"
            | "Review save folder"
            | "Connect storage"
            | "Sync paused"
            | "Waiting for first save" => status.into(),
            other => format!("Saves {}", other.to_lowercase()),
        };
        let p = ui.painter().clone();
        let mut x = origin.x;
        for (j, (name, color, page, tip)) in [
            (installed, ic, Page::Files, "Installation"),
            (backup.as_str(), bc, Page::Files, "Files & backups"),
            (saves.as_str(), sc, Page::Saves, "Cloud saves"),
        ]
        .into_iter()
        .enumerate()
        {
            let offset = if j == 0 { 21. } else { 28. };
            let w = p
                .layout_no_wrap(name.into(), face("medium", 14.), INK)
                .size()
                .x
                .min(280.);
            let r = Rect::from_min_size(
                pos2(x, origin.y),
                vec2((w + offset + 6.).min(right - x), 30.),
            );
            let res = hover(ui, r, ("detail_status", j)).on_hover_text(tip);
            if res.hovered() {
                p.rect_filled(r.expand2(vec2(4., 0.)), 7., Color32::from_white_alpha(26));
            }
            if j == 0 {
                p.circle_filled(r.left_center() + vec2(7., 0.), 5.5, color);
            } else {
                p.vline(
                    x - 16.,
                    r.y_range().shrink(7.),
                    Stroke::new(1_f32, Color32::from_white_alpha(95)),
                );
                let ch = if j == 1 {
                    '\u{e1aa}'
                } else if status == "Synced" {
                    '\u{e184}'
                } else {
                    '\u{e2fa}'
                };
                icon(&p, r.left_center() + vec2(10., 0.), ch, 20., color);
            }
            clipped(
                &p,
                Rect::from_min_max(r.min + vec2(offset, 0.), r.max),
                name,
                14.,
                if j == 2 && self.save_warning(i).is_some() {
                    color
                } else {
                    INK
                },
            );
            res.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), name));
            if res.clicked() {
                return Some((page, j == 0));
            }
            x = r.right() + 32.;
        }
        None
    }

    pub(crate) fn reveal_path(&mut self, path: &Path) {
        let result = (|| -> Result<()> {
            ensure!(
                path.is_absolute() && path.try_exists()?,
                "This location is unavailable."
            );
            #[cfg(target_os = "macos")]
            Command::new("/usr/bin/open").arg("-R").arg(path).spawn()?;
            #[cfg(target_os = "windows")]
            Command::new("explorer.exe")
                .arg("/select,")
                .arg(path)
                .spawn()?;
            #[cfg(not(any(target_os = "macos", target_os = "windows")))]
            Command::new("xdg-open")
                .arg(if path.is_dir() {
                    path
                } else {
                    path.parent().context("Missing folder")?
                })
                .spawn()?;
            Ok(())
        })();
        if let Err(e) = result {
            self.notice = format!("Could not show the location. {e}");
        }
    }

    fn manage_game(&mut self, ui: &mut Ui, i: usize, r: Rect) {
        let id = ui.make_persistent_id(("manage_game", i));
        let res = hover(ui, r, ("manage_button", i));
        if res.clicked() {
            ui.memory_mut(|m| m.toggle_popup(id));
        }
        let p = ui.painter_at(r);
        let hot = res.hovered() || ui.memory(|m| m.is_popup_open(id));
        p.rect_filled(
            r,
            11.,
            if hot {
                Color32::from_gray(56)
            } else {
                Color32::from_rgba_unmultiplied(32, 33, 36, 232)
            },
        );
        p.rect_stroke(
            r,
            11.,
            Stroke::new(1_f32, Color32::from_white_alpha(56)),
            StrokeKind::Inside,
        );
        p.text(
            r.left_center() + vec2(12., 0.),
            Align2::LEFT_CENTER,
            "Manage",
            face("medium", 14.),
            INK,
        );
        let mid = r.right_center() - vec2(15., 0.);
        p.add(Shape::line(
            vec![mid - vec2(5., 2.), mid + vec2(0., 3.), mid + vec2(5., -2.)],
            Stroke::new(1.5_f32, INK),
        ));
        res.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), "Manage"));
        eframe::egui::popup::popup_below_widget(
            ui,
            id,
            &res,
            eframe::egui::popup::PopupCloseBehavior::CloseOnClick,
            |ui| {
                ui.set_min_width(216.);
                ui.spacing_mut().item_spacing.y = 3.;
                let g = self.db.games[i].clone();
                let path = [&g.data, &g.launch, &g.archive]
                    .into_iter()
                    .find(|p| p.is_absolute() && p.exists());
                let reveal = if cfg!(target_os = "macos") {
                    "Show in Finder"
                } else {
                    "Show in folder"
                };
                if ui
                    .add_enabled(path.is_some(), Button::new(reveal))
                    .clicked()
                    && let Some(path) = path
                {
                    self.reveal_path(path);
                }
                if ui
                    .add_enabled(!self.cloud.engaged(), Button::new("Edit game…"))
                    .clicked()
                {
                    self.edit = Some((i, g.clone()));
                }
                if ui.button("Find or change match…").clicked() {
                    self.find_match(i);
                    ui.close_menu();
                }
                let lookup = if g.console_match() {
                    "Look up console details & art"
                } else if g.info.alternate {
                    "Refresh details"
                } else if g.info.matched.is_empty() {
                    "Look up on Steam"
                } else {
                    "Refresh details"
                };
                if ui.add_enabled(!self.looking_up()&&!self.cloud.engaged(),Button::new(lookup)).on_hover_text("Fill missing details, artwork and screenshots from the selected source. Keeps your edits.").clicked(){
                    self.start_lookup(i,true);
                }
                if !g.console_match() && g.info.metadata_steam().is_empty() && !g.info.alternate && ui.add_enabled(!self.looking_up()&&!self.cloud.engaged(),Button::new("Look up on Wikipedia")).on_hover_text("Send this title to Wikipedia for an exact game match and cover. Keeps your edits.").clicked(){
                    self.lookup_source(i,true,true);
                }
                if g.simple_mac_game()
                    && g.ready()
                    && ui
                        .add_enabled(
                            !self.cloud.engaged(),
                            Button::new("Add alternative engine…"),
                        )
                        .clicked()
                {
                    self.selected = i;
                    self.manager = Some(g.select_engine(i));
                }
                if ui.button("Files & backups").clicked() {
                    self.restore = None;
                    self.open_game(i, Page::Files);
                }
                #[cfg(target_os = "macos")]
                self.export_button(ui, &g);
                ui.separator();
                if self.needs_install(i) {
                    if ui
                        .add_enabled(!self.cloud.engaged(), Button::new("Install…"))
                        .clicked()
                    {
                        self.launch_action(i);
                    }
                } else {
                    self.removal_ui(ui, i, &g);
                }
            },
        );
    }
}
