use super::*;
impl App {
    fn search(&mut self, ui: &mut Ui, search: Rect) {
        let p = ui.painter().clone();
        p.rect_filled(search, 11., PANEL);
        p.rect_stroke(search, 11., Stroke::new(1_f32, BORDER), StrokeKind::Inside);
        icon(
            &p,
            search.left_center() + vec2(22., 0.),
            '\u{e30c}',
            19.,
            MUTED,
        );
        let field = Rect::from_min_max(search.min + vec2(42., 2.), search.max - vec2(28., 2.));
        let input = ui.put(
            field,
            TextEdit::singleline(&mut self.query)
                .frame(false)
                .hint_text("Search games, tags and studios")
                .vertical_align(Align::Center)
                .desired_width(field.width()),
        );
        if self.cloud.dialog.is_none()
            && self.edit.is_none()
            && self.manager.is_none()
            && ui.input(|i| i.modifiers.command && i.key_pressed(Key::F))
        {
            input.request_focus()
        }
        if self.query.is_empty() && search.width() > 390. && !input.has_focus() {
            ui.painter().text(
                search.right_center() - vec2(14., 0.),
                Align2::RIGHT_CENTER,
                if cfg!(target_os = "macos") {
                    "⌘ F"
                } else {
                    "Ctrl F"
                },
                face("body", 12.),
                MUTED,
            );
        }
        if !self.query.is_empty() {
            let x = Rect::from_center_size(search.right_center() - vec2(17., 0.), vec2(26., 30.));
            label(&p, x.min + vec2(6., 4.), "×", 17., MUTED);
            if hover(ui, x, "clear").clicked() {
                self.query.clear();
            }
        }
    }
    pub fn library(&mut self, ui: &mut Ui) {
        if let Some((i, page)) = self.view.game {
            if i < self.db.games.len() && self.visible_in_library(i) {
                self.selected = i;
                self.game_page(ui, i, page);
                return;
            }
            self.view.game = None;
        }
        self.cloud.page = None;
        self.view.home_transfers = false;
        self.home_shell(ui, false);
    }

    pub(super) fn home_shell(&mut self, ui: &mut Ui, transfers: bool) {
        let area = ui.available_rect_before_wrap();
        let narrow = area.width() < 1000.;
        let compact = if narrow {
            !self.db.expand_compact_home
        } else {
            self.db.collapse_home
        };
        let width = if compact { 70. } else { 214. };
        let side = Rect::from_min_size(area.min, vec2(width, area.height()));
        let p = ui.painter_at(side);
        p.rect_filled(side, 0., Color32::from_rgb(20, 22, 24));
        p.vline(
            side.right() - 1.,
            side.y_range(),
            Stroke::new(1_f32, BORDER),
        );
        castle(
            &p,
            side.min + vec2(if compact { 20. } else { 21. }, 19.),
            2.7,
        );
        if !compact {
            label(&p, side.min + vec2(61., 20.), "LudoKeep", 21., INK);
        }
        let toggle = Rect::from_center_size(
            if compact {
                side.center_top() + vec2(0., 70.)
            } else {
                side.right_top() + vec2(-25., 34.)
            },
            Vec2::splat(32.),
        );
        let res = hover(ui, toggle, "toggle-home-sidebar");
        let tip = if compact {
            "Expand sidebar"
        } else {
            "Collapse sidebar"
        };
        res.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), tip));
        let stroke = Stroke::new(1.5_f32, if res.hovered() { LIME } else { MUTED });
        let glyph = Rect::from_center_size(toggle.center(), vec2(18., 15.));
        p.rect_stroke(glyph, 3., stroke, StrokeKind::Inside);
        p.vline(glyph.left() + 6., glyph.y_range(), stroke);
        let shortcut = if cfg!(target_os = "macos") {
            "⌘S"
        } else {
            "Ctrl+S"
        };
        let can_toggle = ui.is_enabled()
            && self.view.groups.is_none()
            && !self.view.filter
            && self.edit.is_none()
            && self.cloud.dialog.is_none()
            && self.manager.is_none()
            && self.view.details.is_none();
        if res.on_hover_text(format!("{tip}   {shortcut}")).clicked()
            || (can_toggle && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::S)))
        {
            if narrow {
                self.db.expand_compact_home = compact;
            } else {
                self.db.collapse_home = !compact;
            }
            self.save();
            ui.ctx().request_repaint();
        }
        let pad = if compact { 10. } else { 13. };
        let top = side.top() + if compact { 97. } else { 77. };
        let nav = Rect::from_min_max(
            pos2(side.left() + pad, top),
            side.right_bottom() - vec2(pad, 134.),
        );
        let mut rail = ui.new_child(UiBuilder::new().id_salt("home-nav").max_rect(nav));
        rail.set_clip_rect(nav.intersect(ui.clip_rect()));
        ScrollArea::vertical()
            .id_salt("sections")
            .show(&mut rail, |ui| {
                ui.spacing_mut().item_spacing.y = 6.;
                let all = !self.view.favorites && self.view.collection.is_empty();
                if nav_item(ui, "Home", '\u{e2c2}', !transfers && all) {
                    self.tab = 0;
                    self.view.reset();
                    self.query.clear();
                    self.view.recent_index = 0;
                }
                if nav_item(
                    ui,
                    "Favorites",
                    '\u{e46a}',
                    !transfers && self.view.favorites,
                ) {
                    self.tab = 0;
                    self.view.reset();
                    self.view.favorites = true;
                    self.query.clear();
                }
                let current =
                    !transfers && !self.view.collection.is_empty() && !self.view.favorites;
                let y = ui.cursor().top();
                if nav_item(ui, "Collections", '\u{e256}', current) {
                    if compact {
                        self.view.groups = Some(Default::default());
                    } else {
                        self.view.collections_open = !self.view.collections_open;
                    }
                }
                if !compact {
                    label(
                        ui.painter(),
                        pos2(nav.right() - 23., y + 10.),
                        if self.view.collections_open {
                            "⌄"
                        } else {
                            "›"
                        },
                        16.,
                        if current { BG } else { INK },
                    );
                    if self.view.collections_open {
                        self.home_collections(ui);
                    }
                }
                ui.add_space(5.);
                ui.separator();
                ui.add_space(5.);
                if nav_item(ui, "Storage", '\u{e1aa}', false) {
                    self.storage_library();
                }
                let y = ui.cursor().top();
                if nav_item(ui, "Transfers", '\u{e094}', transfers) {
                    self.view.home_transfers = true;
                    self.transfer_open();
                }
                let count = self.transfer_count();
                if count > 0 {
                    let c = if transfers { BG } else { LIME };
                    if compact {
                        ui.painter()
                            .circle_filled(pos2(nav.right() - 8., y + 8.), 4., c);
                    } else {
                        ui.painter().text(
                            pos2(nav.right() - 12., y + 21.),
                            Align2::RIGHT_CENTER,
                            count,
                            face("medium", 13.),
                            c,
                        );
                    }
                }
            });
        let bottom = Rect::from_min_max(
            side.left_bottom() + vec2(pad, -130.),
            side.right_bottom() - vec2(pad, 12.),
        );
        let mut footer = ui.new_child(UiBuilder::new().id_salt("home-footer").max_rect(bottom));
        if nav_item(&mut footer, "Settings", '\u{e270}', false) {
            self.tab = 7;
        }
        let card = Rect::from_min_size(bottom.min + vec2(0., 54.), vec2(bottom.width(), 60.));
        let status =
            hover(ui, card, "home-connection").on_hover_text(self.live.tooltip(&self.db.remote));
        let (text, color) = self.storage_connection();
        p.rect_filled(
            card,
            11.,
            if status.hovered() {
                BORDER
            } else {
                Color32::from_rgb(31, 35, 37)
            },
        );
        icon(
            &p,
            card.left_center() + vec2(24., 0.),
            '\u{e1aa}',
            22.,
            color,
        );
        if !compact {
            clipped(
                &p,
                Rect::from_min_size(card.min + vec2(46., 10.), vec2(card.width() - 54., 21.)),
                &self.db.remote,
                13.,
                INK,
            );
            label(&p, card.min + vec2(46., 32.), text, 12., MUTED);
        }
        if status.clicked() {
            self.storage_library();
            self.storage_page = StoragePage::Connection;
        }
        let body = Rect::from_min_max(side.right_top(), area.max);
        let mut main = ui.new_child(
            UiBuilder::new()
                .id_salt(("home-content", transfers))
                .max_rect(body),
        );
        main.set_clip_rect(body.intersect(ui.clip_rect()));
        if transfers {
            self.transfers_page(&mut main);
        } else {
            self.home_content(&mut main);
        }
    }
    fn home_collections(&mut self, ui: &mut Ui) {
        let mut groups = std::collections::BTreeMap::new();
        for (i, g) in self.db.games.iter().enumerate() {
            if self.visible_in_library(i) {
                for name in metadata::names(&g.info.collections) {
                    groups
                        .entry(name.to_lowercase())
                        .or_insert_with(|| name.to_owned());
                }
            }
        }
        for name in groups.into_values() {
            let (r, res) = ui.allocate_exact_size(vec2(ui.available_width(), 28.), Sense::click());
            let active = name.eq_ignore_ascii_case(&self.view.collection);
            clipped(
                ui.painter(),
                Rect::from_min_max(r.min + vec2(23., 0.), r.max),
                &name,
                14.,
                if active || res.hovered() { LIME } else { INK },
            );
            if res
                .on_hover_text(&name)
                .on_hover_cursor(CursorIcon::PointingHand)
                .clicked()
            {
                self.view.reset();
                self.view.collection = name;
                self.query.clear();
                self.tab = 0;
            }
        }
        ui.horizontal(|ui| {
            ui.add_space(14.);
            if ui.button("Manage collections").clicked() {
                self.view.groups = Some(Default::default());
            }
        });
    }
    fn home_content(&mut self, ui: &mut Ui) {
        let pad = if ui.available_width() < 850. { 18 } else { 29 };
        Frame::NONE
            .inner_margin(Margin::symmetric(pad, 14))
            .show(ui, |ui| {
                let width = ui.available_width();
                let (r, _) = ui.allocate_exact_size(vec2(width, 42.), Sense::hover());
                let sw = (width * 0.53).clamp(328., 490.);
                self.search(ui, Rect::from_min_size(r.min, vec2(sw, 40.)));
                let end = r.right_top();
                if action(
                    ui,
                    Rect::from_min_size(end - vec2(136., 0.), vec2(136., 40.)),
                    "add",
                    '\u{e3d4}',
                    "Add game",
                    false,
                )
                .clicked()
                {
                    self.add()
                }
                ui.add_space(9.);
                if self.query.trim().is_empty()
                    && !self.view.favorites
                    && self.view.collection.is_empty()
                    && !self.view.active()
                {
                    self.recent_strip(ui);
                }

                let mut ids = self.view.ids(&self.db.games, 0, &self.query);
                ids.retain(|&i| self.visible_in_library(i));
                if self.view.availability != 0 {
                    ids.retain(|&i| {
                        let game = &self.db.games[i];
                        let cloud = self.needs_install(i) && !crate::engines::available(&game.data);
                        if self.view.availability == 3 {
                            cloud
                        } else {
                            !cloud && game.ready()
                        }
                    });
                }
                self.shelf_controls(ui, ids.len());
                if ids.is_empty() {
                    ui.add_space(42.);
                    ui.vertical_centered(|ui| {
                        if self.db.games.is_empty() {
                            ui.heading("Your library is ready");
                            ui.label("Import a game or browse your cloud library.");
                            if ui.add(primary("Add game")).clicked() {
                                self.add()
                            }
                            if ui.button("Storage").clicked() {
                                self.storage_library();
                            }
                        } else {
                            ui.heading("No matching games");
                            if ui.button("Show all games").clicked() {
                                self.query.clear();
                                self.view.reset();
                            }
                        }
                    });
                    return;
                }
                let list = self.db.list_view;
                let cols = if list {
                    1
                } else {
                    ((width + 16.) / if width < 810. { 157. } else { 198. })
                        .round()
                        .max(3.) as usize
                };
                let cell = (width - 8. + 16.) / cols as f32 - 16.;
                let height = if list {
                    68.
                } else {
                    (cell * 1.5 + 54.).min((ui.available_height() - 4.).max(cell + 54.))
                };
                let key = (
                    list,
                    &self.query,
                    self.view.favorites,
                    &self.view.collection,
                    &self.view.tag,
                    self.view.availability,
                    self.view.sort,
                );
                let salt = Id::new(("shelf", key));
                ScrollArea::vertical().id_salt(salt).show_rows(
                    ui,
                    height,
                    ids.len().div_ceil(cols),
                    |ui, rows| {
                        for row in rows {
                            let (line, _) =
                                ui.allocate_exact_size(vec2(width - 8., height), Sense::hover());
                            for (col, &i) in ids[row * cols..ids.len().min((row + 1) * cols)]
                                .iter()
                                .enumerate()
                            {
                                let rect = Rect::from_min_size(
                                    line.min + vec2(col as f32 * (cell + 16.), 0.),
                                    vec2(cell, height),
                                );
                                let mut tile = ui.new_child(
                                    UiBuilder::new().id_salt(("tile", i)).max_rect(rect),
                                );
                                self.tile(&mut tile, i, rect, list);
                            }
                        }
                    },
                );
            });
    }
    fn shelf_controls(&mut self, ui: &mut Ui, count: usize) {
        ui.add_space(6.);
        let compact = ui.available_width() < 1000.;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = if compact { 5. } else { 10. };
            ui.spacing_mut().button_padding.x = if compact { 8. } else { 13. };
            let heading = if self.view.favorites {
                "Favorites"
            } else if self.view.collection.is_empty() {
                "My games"
            } else {
                &self.view.collection
            };
            let size = if compact { 22. } else { 27. };
            let gal = ui
                .painter()
                .layout_no_wrap(heading.into(), face("display", size), INK);
            let (r, res) = ui.allocate_exact_size(
                vec2(gal.size().x.min(ui.available_width() - 320.) + 2., 36.),
                Sense::hover(),
            );
            clipped(ui.painter(), r, heading, size, INK);
            res.on_hover_text(heading);
            ui.colored_label(MUTED, count.to_string());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                for (list, title) in [(true, "List"), (false, "Grid")] {
                    let (r, res) = ui.allocate_exact_size(vec2(37., 34.), Sense::click());
                    let on = list == self.db.list_view;
                    let c = if on { LIME } else { INK };
                    let p = ui.painter();
                    p.rect_stroke(
                        r,
                        8.,
                        Stroke::new(1.5_f32, if on || res.hovered() { c } else { BORDER }),
                        StrokeKind::Inside,
                    );
                    for j in [-1., 1.] {
                        for k in [-1., 1.] {
                            p.rect_filled(
                                Rect::from_center_size(
                                    r.center() + vec2(j * 4.5, k * 4.5),
                                    Vec2::splat(6.),
                                ),
                                1.,
                                if list { Color32::TRANSPARENT } else { c },
                            );
                        }
                    }
                    if list {
                        for y in [-6., 0., 6.] {
                            p.hline(
                                r.x_range().shrink(10.),
                                r.center().y + y,
                                Stroke::new(1.7_f32, c),
                            );
                        }
                    }
                    if res
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .on_hover_text(title)
                        .clicked()
                        && !on
                    {
                        self.db.list_view = list;
                        self.save();
                    }
                }
                if ui
                    .button(tool_text(
                        '\u{e266}',
                        if self.view.active() || self.view.sort != 0 {
                            "Sort & filter •"
                        } else {
                            "Sort & filter"
                        },
                        false,
                    ))
                    .clicked()
                {
                    self.view.filter = true;
                }
            });
        });
        ui.add_space(7.);
    }
    fn recent_strip(&mut self, ui: &mut Ui) {
        let mut recent = library_ui::View::default().ids(&self.db.games, 6, "");
        recent.retain(|&i| self.visible_in_library(i));
        recent.truncate(4);
        if recent.is_empty() {
            return;
        }
        if self.view.recent_index >= recent.len() {
            self.view.recent_index = 0;
        }
        let i = recent[self.view.recent_index];
        let w = ui.available_width();
        let h = (ui.available_height() * 0.35).clamp(175., 260.);
        let (hero, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
        self.banner(ui, hero, i);
        if recent.len() > 1 {
            for (n, (ch, offset)) in [('‹', recent.len() - 1), ('›', 1)].into_iter().enumerate()
            {
                let next = (self.view.recent_index + offset) % recent.len();
                let rect = Rect::from_min_size(
                    hero.right_bottom() - vec2(95. - n as f32 * 41., 54.),
                    Vec2::splat(34.),
                );
                let res = hover(ui, rect, ("recent", n))
                    .on_hover_text(&self.db.games[recent[next]].title);
                ui.painter()
                    .rect_filled(rect, 9., Color32::from_black_alpha(190));
                ui.painter().text(
                    rect.center(),
                    Align2::CENTER_CENTER,
                    ch,
                    face("medium", 22.),
                    if res.hovered() { LIME } else { INK },
                );
                if res.clicked() {
                    self.view.recent_index = next;
                }
            }
        }
        ui.add_space(8.);
    }
    fn tile(&mut self, ui: &mut Ui, i: usize, r: Rect, list: bool) {
        let res = hover(ui, r, "open");
        let p = ui.painter_at(r);
        let img = if list {
            Rect::from_min_size(r.min, vec2(118., 64.))
        } else {
            Rect::from_min_size(r.min, vec2(r.width(), r.height() - 54.))
        };
        picture(&p, img, &self.artwork(ui.ctx(), i, !list), 10);
        let g = &self.db.games[i];
        let (state, color) = self.install_state(i);
        let hot = res.contains_pointer() || res.has_focus();
        if hot {
            p.rect_stroke(img, 10., Stroke::new(2_f32, LIME), StrokeKind::Inside);
        }
        let star = if list {
            r.right_center() - vec2(84., 0.)
        } else {
            img.right_top() + vec2(-21., 21.)
        };
        let play = if list {
            r.right_center() - vec2(27., 0.)
        } else {
            img.right_bottom() - vec2(26., 26.)
        };
        let title = if list {
            p.hline(r.x_range(), r.bottom(), Stroke::new(1_f32, BORDER));
            p.text(
                r.left_center() + vec2(r.width() * 0.56, 0.),
                Align2::LEFT_CENTER,
                if g.history.last == 0 {
                    "Never played".into()
                } else {
                    relative(g.history.last)
                },
                face("body", 13.),
                MUTED,
            );
            p.text(
                r.left_center() + vec2(r.width() * 0.72, 0.),
                Align2::LEFT_CENTER,
                metadata::duration(g.history.millis),
                face("body", 14.),
                INK,
            );
            Rect::from_min_size(r.min + vec2(135., 9.), vec2(r.width() * 0.56 - 145., 24.))
        } else {
            Rect::from_min_size(img.left_bottom() + vec2(2., 4.), vec2(r.width() - 4., 23.))
        };
        let display = if !list && r.width() < 226. {
            g.title
                .strip_prefix("Grand Theft Auto: ")
                .map(|name| format!("GTA {name}"))
        } else {
            None
        };
        clipped(
            &p,
            title,
            display.as_deref().unwrap_or(&g.title),
            if r.width() < 160. { 13. } else { 15. },
            INK,
        );
        icon(
            &p,
            title.left_bottom() + vec2(8., 11.),
            if state == "Cloud only" {
                '\u{e1aa}'
            } else {
                '\u{e184}'
            },
            16.,
            color,
        );
        label(&p, title.left_bottom() + vec2(22., 3.), state, 12., MUTED);
        let (backup, tint) = self.backup_summary(i);
        let badge = img.left_top() + vec2(19., 19.);
        p.circle_filled(badge, 13., Color32::from_black_alpha(205));
        icon(
            &p,
            badge,
            if tint == LIME { '\u{e1b0}' } else { '\u{e1aa}' },
            17.,
            tint,
        );
        if hover(
            ui,
            Rect::from_center_size(badge, Vec2::splat(28.)),
            "backup",
        )
        .on_hover_text(format!("Game data · {backup}\nOpen Files & backups"))
        .clicked()
        {
            self.open_game(i, Page::Files);
            return;
        }
        if (hot || list || g.favorite)
            && favorite_button(
                ui,
                Rect::from_center_size(star, Vec2::splat(34.)),
                i,
                g.favorite,
            )
            .clicked()
        {
            self.db.games[i].favorite = !g.favorite;
            self.save();
            return;
        }
        if (hot || list) && (g.ready() || self.running(i)) {
            let b = Rect::from_center_size(play, Vec2::splat(38.));
            if let Some(label) = self.save_activity(i) {
                sync_control(ui, b, label);
            } else {
                let quick = hover(ui, b, "quick");
                let stop = self.running(i);
                p.circle_filled(play, 19., BG);
                p.circle_stroke(play, 18., Stroke::new(2_f32, LIME));
                if stop {
                    p.rect_filled(Rect::from_center_size(play, Vec2::splat(12.)), 2., LIME);
                } else {
                    p.add(Shape::convex_polygon(
                        vec![
                            play + vec2(-5., -8.),
                            play + vec2(8., 0.),
                            play + vec2(-5., 8.),
                        ],
                        LIME,
                        Stroke::NONE,
                    ));
                }
                if quick
                    .on_hover_text(self.play_label(i).unwrap_or("Play"))
                    .clicked()
                {
                    self.launch_action(i);
                    return;
                }
            }
        }
        if res.on_hover_text(&g.title).clicked() {
            self.open_game(i, Page::Overview);
        }
    }
    pub(crate) fn artwork(&mut self, ctx: &Context, i: usize, cover: bool) -> TextureHandle {
        let g = &self.db.games[i];
        if cover {
            self.tiles
                .entry(i)
                .or_insert_with(|| {
                    let tile = Game {
                        art: g.cover.clone(),
                        ..Default::default()
                    };
                    load_art(ctx, &tile)
                        .or_else(|| {
                            owned::preview_path(self.path.parent()?, &g.install_id)
                                .and_then(|path| load_image(ctx, &path, 320, 480))
                        })
                        .or_else(|| load_art(ctx, g))
                        .unwrap_or_else(|| self.default.clone())
                })
                .clone()
        } else {
            self.covers
                .entry(i)
                .or_insert_with(|| load_art(ctx, g).unwrap_or_else(|| self.default.clone()))
                .clone()
        }
    }
    pub(crate) fn needs_install(&self, i: usize) -> bool {
        let game = &self.db.games[i];
        !game
            .missing_components(self.path.parent().unwrap())
            .is_empty()
            || (!game.sync_data.is_empty()
                && !crate::engines::available(game.primary_path())
                && self.live.vault.as_ref() == Some(&game.sync_vault))
    }
    pub(super) fn install_state(&self, i: usize) -> (&'static str, Color32) {
        let g = &self.db.games[i];
        if self.running(i) {
            ("Running", LIME)
        } else if self.needs_install(i) {
            if crate::engines::available(&g.data) {
                ("Needs engine", MUTED)
            } else {
                ("Cloud only", MUTED)
            }
        } else if g.ready() {
            ("Installed", LIME)
        } else if crate::engines::available(&g.data) {
            ("Data only", MUTED)
        } else if g.archive.is_file() {
            ("Archive only", MUTED)
        } else {
            ("Set up", MUTED)
        }
    }
}
pub(super) fn relative(last: u64) -> String {
    let elapsed = chrono::Utc::now().timestamp().max(0) as u64;
    match elapsed.saturating_sub(last) {
        0..60 => "Just now".into(),
        n @ 60..3600 => format!("{} min ago", n / 60),
        n @ 3600..86400 => format!("{} h ago", n / 3600),
        86400..172800 => "Yesterday".into(),
        n => format!("{} days ago", n / 86400),
    }
}
pub(crate) fn picture(p: &Painter, r: Rect, t: &TextureHandle, radius: u8) {
    let k = t.aspect_ratio() / r.aspect_ratio();
    let uv = Rect::from_center_size(pos2(0.5, 0.5), vec2((1. / k).min(1.), k.min(1.)));
    p.add(epaint::RectShape::filled(r, radius, Color32::WHITE).with_texture(t.id(), uv));
}
pub(crate) fn clipped(p: &Painter, r: Rect, text: &str, size: f32, c: Color32) {
    let mut job = epaint::text::LayoutJob::simple_singleline(
        text.into(),
        face(if size > 20. { "display" } else { "medium" }, size),
        c,
    );
    job.wrap.max_width = r.width().max(1.);
    job.wrap.max_rows = 1;
    let gal = p.layout_job(job);
    p.galley(r.left_center() - vec2(0., gal.size().y / 2.), gal, c);
}

fn tool_text(ch: char, name: &str, selected: bool) -> epaint::text::LayoutJob {
    let mut job = epaint::text::LayoutJob::default();
    let color = if selected { BG } else { INK };
    job.append(
        &ch.to_string(),
        0.,
        TextFormat::simple(face("icons", 18.), color),
    );
    job.append(name, 6., TextFormat::simple(face("medium", 14.), color));
    job
}
