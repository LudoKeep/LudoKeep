//! Game metadata stays separate from the installation and backup controls.
use super::*;

fn field(ui: &mut Ui, name: &str, value: &str) {
    ui.horizontal_top(|ui| {
        ui.add_sized(
            [98., 18.],
            Label::new(RichText::new(name).color(MUTED)).halign(Align::LEFT),
        );
        ui.add(
            Label::new(if value.trim().is_empty() {
                "—"
            } else {
                value
            })
            .wrap(),
        );
    });
}

fn facts(ui: &mut Ui, g: &Game, source: &str) {
    section().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new("Game details").font(face("display", 20.)));
        field(ui, "Developer", &g.info.developer);
        ui.separator();
        field(ui, "Publisher", &g.info.publisher);
        ui.separator();
        field(ui, "Release", &g.info.release);
        ui.separator();
        field(ui, "Source", source);
        if !g.info.collections.is_empty() {
            ui.separator();
            field(ui, "Collections", &g.info.collections);
        }
        ui.add_space(5.);
        ui.separator();
        ui.add_space(4.);
        ui.label(RichText::new("Activity").font(face("display", 20.)));
        let h = &g.history;
        if h.sessions == 0 {
            ui.colored_label(MUTED, "No sessions yet");
        } else {
            let unit = if h.sessions == 1 {
                "session"
            } else {
                "sessions"
            };
            ui.label(format!(
                "{} played   ·   {} {unit}",
                metadata::duration(h.millis),
                h.sessions
            ));
            ui.colored_label(MUTED, format!("Last played {}", library_ui::date(h.last)));
        }
    });
}

// Resolve only the known content-addressed format, even for a restored library.
fn cached_thumbnail(cache: &Path, key: &str) -> Option<PathBuf> {
    let (digest, extension) = key.split_once('.')?;
    if !matches!(extension, "png" | "jpg") || !collection::hash(digest) {
        return None;
    }
    let path = cache.join(key);
    let meta = path.symlink_metadata().ok()?;
    (meta.is_file() && meta.len() <= 12 << 20).then_some(path)
}

fn gallery(ui: &mut Ui, g: &Game, cache: &Path) {
    // Keep only the current game's small previews resident between frames.
    type Gallery = (Vec<String>, Vec<TextureHandle>);
    let id = Id::new("overview_gallery");
    let keys = g
        .info
        .screenshots
        .iter()
        .take(2)
        .cloned()
        .collect::<Vec<_>>();
    if keys.is_empty() {
        return;
    }
    let saved = ui.ctx().data(|data| data.get_temp::<Gallery>(id));
    let shots = if let Some((_, textures)) = saved.filter(|(prev, _)| *prev == keys) {
        textures
    } else {
        let textures = keys
            .iter()
            .filter_map(|key| load_image(ui.ctx(), &cached_thumbnail(cache, key)?, 720, 405))
            .collect::<Vec<_>>();
        ui.ctx()
            .data_mut(|d| d.insert_temp(id, (keys, textures.clone())));
        textures
    };
    if shots.is_empty() {
        return;
    }
    ui.add_space(10.);
    ui.heading("Screenshots");
    let zoom = ui.make_persistent_id(("expanded_shot", &g.title));
    let selected = ui.data(|d| d.get_temp::<usize>(zoom));
    let width = ui.available_width();
    let w = (width - ui.spacing().item_spacing.x) / 2.;
    ui.horizontal(|ui| {
        for (idx, t) in shots.iter().enumerate() {
            let (r, res) = ui.allocate_exact_size(vec2(w, w * 0.52), Sense::click());
            picture(ui.painter(), r, t, 10);
            if res.hovered() || selected == Some(idx) {
                ui.painter()
                    .rect_stroke(r, 10., Stroke::new(1.5_f32, LIME), StrokeKind::Inside);
            }
            if res
                .on_hover_cursor(CursorIcon::PointingHand)
                .on_hover_text("Expand or collapse screenshot")
                .clicked()
            {
                ui.data_mut(|d| {
                    if selected == Some(idx) {
                        d.remove::<usize>(zoom)
                    } else {
                        d.insert_temp(zoom, idx)
                    }
                });
            }
        }
    });
    if let Some(t) = selected.and_then(|n| shots.get(n)) {
        ui.add(
            Image::new(t)
                .fit_to_exact_size(vec2(width, width / t.aspect_ratio()))
                .corner_radius(9.),
        );
    }
}

impl App {
    pub(super) fn overview(&mut self, ui: &mut Ui, i: usize, g: &Game) {
        let side = (ui.available_width() * 0.29).clamp(265., 356.);
        let left = ui.available_width() - side - 26.;
        let source = self.installation_source(g);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 26.;
            ui.vertical(|ui| {
                ui.set_width(left);
                ui.spacing_mut().item_spacing.x = 9.;
                ui.heading("About the game");
                let info = &g.info;
                if info.description.trim().is_empty() {
                    let status = if self.meta.recent == Some(i) && self.looking_up() {
                        "Loading game details…"
                    } else if self.metadata_queued(i) {
                        "Waiting for game details…"
                    } else {
                        "No description available."
                    };
                    ui.colored_label(MUTED, status);
                } else {
                    ui.add(Label::new(RichText::new(&info.description).size(16.)).wrap());
                }
                if info.wiki_page > 0 {
                    ui.horizontal_wrapped(|ui| {
                        ui.hyperlink_to(
                            "Wikipedia contributors · adapted summary",
                            format!("https://en.wikipedia.org/?curid={}", info.wiki_page),
                        );
                        ui.hyperlink_to(
                            "CC BY-SA 4.0",
                            "https://creativecommons.org/licenses/by-sa/4.0/",
                        );
                    });
                } else if !info.wikidata.is_empty() && g.console_match() {
                    ui.hyperlink_to(
                        "Console artwork · Libretro",
                        "https://github.com/libretro/libretro-thumbnails",
                    );
                }
                if !info.genres.is_empty() || !info.tags.is_empty() {
                    ui.horizontal_wrapped(|ui| {
                        for genre in
                            metadata::names(&info.genres).chain(metadata::names(&info.tags))
                        {
                            Frame::new()
                                .fill(CARD)
                                .stroke(Stroke::new(1_f32, BORDER))
                                .inner_margin(Margin::symmetric(12, 6))
                                .corner_radius(16.)
                                .show(ui, |ui| {
                                    ui.label(RichText::new(genre).font(face("medium", 13.)));
                                });
                        }
                    });
                }
                gallery(ui, g, &self.path.parent().unwrap().join("Artwork"));
                ui.add_space(8.);
                ui.horizontal_wrapped(|ui| {
                    if let Ok(id) = info.metadata_steam().parse::<u32>()
                        && id > 0
                    {
                        ui.hyperlink_to(
                            "View on Steam",
                            format!("https://store.steampowered.com/app/{id}/"),
                        );
                    }
                });
                if self.meta.recent == Some(i) && self.meta.show_message {
                    ui.colored_label(MUTED, &self.meta.message);
                }
            });
            ui.vertical(|ui| {
                ui.set_width(side);
                ui.spacing_mut().item_spacing.x = 8.;
                facts(ui, g, source);
            });
        });
    }
}

impl App {
    pub(super) fn configuration_page(&mut self, ui: &mut Ui, i: usize, g: &Game) {
        ui.heading("Configuration");
        ui.add_space(10.);
        let launch = g
            .selected_engine()
            .map_or("Original launcher", |e| e.name.as_str());
        let status = if self.server_saves(i) {
            "Managed by launcher"
        } else if g.profile().enabled && g.profile().approved_remote.is_empty() {
            "Review save folder"
        } else if g.profile().enabled {
            "Automatic sync enabled"
        } else {
            "Automatic sync off"
        };
        for (title, value, action, page) in [
            (
                "Game details",
                self.installation_source(g),
                "Edit game…",
                None,
            ),
            ("Launch with", launch, "Manage engines", Some(Page::Engines)),
            ("Cloud saves", status, "Save settings", Some(Page::Saves)),
            (
                "Files & backups",
                &self.backup_summary(i).0,
                "Manage files",
                Some(Page::Files),
            ),
        ] {
            if page == Some(Page::Engines) && self.simple_launch(i) {
                continue;
            }
            section().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(ui.available_width() - 170.);
                        ui.label(RichText::new(title).font(face("medium", 17.)));
                        ui.add(Label::new(RichText::new(value).color(MUTED)).truncate())
                            .on_hover_text(value);
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add_enabled(
                                page.is_some() || !self.cloud.engaged(),
                                Button::new(action),
                            )
                            .clicked()
                        {
                            if let Some(page) = page {
                                self.open_game(i, page)
                            } else {
                                self.edit = Some((i, g.clone()));
                            }
                        }
                    });
                });
            });
        }
        ui.add_space(10.);
        ui.label(RichText::new("Recovery points").font(face("medium", 17.)));
        ui.colored_label(
            MUTED,
            "Library recovery points include game settings. Manage them in Storage.",
        );
        if ui.button("Open recovery points").clicked() {
            self.storage_page = StoragePage::Recovery;
            self.tab = 4;
        }
    }
    pub(super) fn activity_page(&self, ui: &mut Ui, g: &Game) {
        ui.heading("Activity");
        ui.add_space(10.);
        let h = &g.history;
        section().show(ui, |ui| {
            ui.set_width(ui.available_width());
            if h.sessions == 0 {
                ui.colored_label(MUTED, "Play this game to start tracking sessions.");
                return;
            }
            ui.label(
                RichText::new(format!("{} played", metadata::duration(h.millis)))
                    .font(face("display", 24.)),
            );
            ui.colored_label(
                MUTED,
                format!(
                    "{} {}   ·   Last played {}",
                    h.sessions,
                    if h.sessions == 1 {
                        "session"
                    } else {
                        "sessions"
                    },
                    library_ui::date(h.last)
                ),
            );
        });
        if !h.recent.is_empty() {
            ui.add_space(14.);
            ui.label(RichText::new("Recent sessions").font(face("display", 20.)));
            for row in &h.recent {
                ui.separator();
                ui.horizontal(|ui| {
                    ui.add_sized(
                        [175., 30.],
                        Label::new(library_ui::date(row.time)).halign(Align::LEFT),
                    );
                    ui.add_sized(
                        [ui.available_width() - 130., 30.],
                        Label::new(RichText::new(&row.engine).color(MUTED))
                            .truncate()
                            .halign(Align::LEFT),
                    )
                    .on_hover_text(&row.engine);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(metadata::duration(row.millis))
                    });
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn screenshot_paths_are_cache_keys_only() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let key = format!("{}.jpg", "1".repeat(64));
        fs::write(dir.path().join(&key), b"fixture")?;
        assert!(cached_thumbnail(dir.path(), &key).is_some());
        assert!(cached_thumbnail(dir.path(), &format!("../{key}")).is_none());
        assert!(cached_thumbnail(dir.path(), "custom.png").is_none());
        Ok(())
    }
}
