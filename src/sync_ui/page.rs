use super::*;
use chrono::{DateTime, Local};
use cinema::{BORDER, face};

enum Action {
    Inspect,
    Sync,
    Toggle,
    Settings,
    Setup,
    Files(String),
    Confirm(Op),
    Storage,
    RevealCopy,
    ShowRecovery(PathBuf),
}
fn title(s: &str, n: f32) -> RichText {
    RichText::new(s).font(face("medium", n)).color(INK)
}
fn day_label(day: chrono::NaiveDate, today: chrono::NaiveDate) -> String {
    match (today - day).num_days() {
        0 => "Today".into(),
        1 => "Yesterday".into(),
        _ => day.format("%b %-d, %Y").to_string(),
    }
}
fn line(ui: &mut Ui) {
    ui.add_space(8.);
    ui.separator();
    ui.add_space(8.);
}
impl App {
    pub fn show_save_page(&mut self, i: usize) {
        self.cloud.page = Some(i);
        let p = self.db.games[i].profile();
        if !self.cloud.engaged()
            && !self.server_saves(i)
            && p.enabled
            && !self.db.remote.is_empty()
            && p.approved_remote == self.db.remote
        {
            self.queue_sync(i, Op::Inspect);
        }
    }
    pub fn save_page(&mut self, ui: &mut Ui) {
        let i = self.selected;
        let game = &self.db.games[i];
        let cfg = game.profile();
        let art = self
            .covers
            .entry(i)
            .or_insert_with(|| load_art(ui.ctx(), game).unwrap_or_else(|| self.default.clone()))
            .clone();
        let pad = if ui.available_width() < 900. {
            20.
        } else {
            34.
        };
        let server = self.server_saves(i);
        let connected = !self.db.remote.is_empty();
        let mismatch = cfg.enabled && self.db.remote != cfg.approved_remote;
        let usable = connected && !mismatch && cfg.enabled && !server;
        let saved_copy = !server && self.recovery_save_copy(cfg);
        let rec = self
            .cloud
            .records
            .get(&i)
            .filter(|r| usable && r.profile == *cfg);
        let view = rec.and_then(|r| r.view.as_ref());
        let busy = self.cloud.engaged();
        let checking = self.cloud.job.as_ref().is_some_and(|j| j.index == i);
        let error = rec.map_or("", |r| &r.error);
        let pick = connected
            && !server
            && (saved_copy || cfg.folders[PLATFORM].is_empty())
            && (cfg.custom || !game.selected_engine().is_some_and(managed::supports));
        let mut action = None;
        let mut status = self.sync_status(i);
        if !connected && !server {
            status = ("Connect storage", MUTED);
        } else if saved_copy {
            status = ("Save copy restored", LIME);
        } else if status.0 == "Synced" {
            status.0 = if view.is_some_and(|v| v.versions.is_empty()) {
                "No cloud saves yet"
            } else {
                "All saves synced"
            };
        } else if status.0 == "Auto saves" {
            status.0 = "Sync enabled";
        }
        let detail = if server {
            "Progress is managed by the server.".into()
        } else if !connected {
            "Choose encrypted storage to get started.".into()
        } else if mismatch {
            "Review the save folder and storage on this device.".into()
        } else if checking {
            "Checking encrypted saves…".into()
        } else if saved_copy {
            "Review the save folder on this device.".into()
        } else if !cfg.enabled {
            "Automatic sync is disabled.".into()
        } else if !error.is_empty() {
            "Check your connection and retry.".into()
        } else if view.is_some_and(|v| v.conflict) {
            "Choose which saves to keep.".into()
        } else if view.is_some_and(|v| v.waiting) {
            "Changes need to sync.".into()
        } else if let Some(t) = rec.and_then(|r| r.checked) {
            match t.elapsed().as_secs() / 60 {
                0 => "Checked just now".into(),
                n => format!("Checked {n} min ago"),
            }
        } else {
            "Waiting for a check".into()
        };
        let card = |ui: &mut Ui, act: &mut Option<Action>| {
            cinema::section().show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    if checking {
                        ui.spinner();
                    } else {
                        ui.label(
                            RichText::new("\u{e1aa}")
                                .font(face("icons", 33.))
                                .color(status.1),
                        );
                    }
                    ui.add_space(3.);
                    ui.vertical(|ui| {
                        ui.label(title(status.0, 17.));
                        ui.label(RichText::new(&detail).size(13.).color(MUTED));
                    });
                });
                if server {
                    return;
                }
                line(ui);
                if !connected {
                    if ui.button("Connect storage").clicked() {
                        *act = Some(Action::Storage);
                    }
                    return;
                }
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("\u{e2fa}")
                            .font(face("icons", 18.))
                            .color(MUTED),
                    );
                    ui.label(
                        RichText::new(format!("{}  ·  Encrypted", self.db.remote))
                            .color(MUTED)
                            .size(13.),
                    );
                });
                line(ui);
                ui.add_enabled_ui(!busy, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(title("Automatic sync", 14.));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let (r, res) = ui.allocate_exact_size(vec2(41., 23.), Sense::click());
                            let on = cfg.enabled;
                            let p = ui.painter();
                            p.rect_filled(r, 12., if on { LIME } else { BORDER });
                            p.circle_filled(
                                r.center() + vec2(if on { 9. } else { -9. }, 0.),
                                8.5,
                                if on { BG } else { INK },
                            );
                            if res
                                .on_hover_cursor(CursorIcon::PointingHand)
                                .on_hover_text("Change automatic sync")
                                .clicked()
                            {
                                *act = Some(if pick && !cfg.enabled {
                                    Action::Setup
                                } else {
                                    Action::Toggle
                                });
                            }
                        });
                    });
                    ui.add_space(11.);
                    if ui
                        .add_sized(
                            [ui.available_width(), 39.],
                            Button::new(title(
                                if usable {
                                    "Sync now"
                                } else if pick {
                                    "Choose save folder…"
                                } else if !cfg.enabled && !cfg.approved_remote.is_empty() {
                                    "Enable sync"
                                } else {
                                    "Set up sync"
                                },
                                14.,
                            ))
                            .corner_radius(9.)
                            .stroke(Stroke::new(1_f32, MUTED))
                            .fill(PANEL),
                        )
                        .clicked()
                    {
                        *act = Some(if usable {
                            Action::Sync
                        } else if !pick && !cfg.enabled && !cfg.approved_remote.is_empty() {
                            Action::Toggle
                        } else {
                            Action::Setup
                        });
                    }
                    line(ui);
                    if ui
                        .add_sized(
                            [ui.available_width(), 27.],
                            Button::new(RichText::new("Advanced settings    ›").color(MUTED))
                                .frame(false),
                        )
                        .clicked()
                    {
                        *act = Some(Action::Settings);
                    }
                });
            });
        };
        let history = |ui: &mut Ui, act: &mut Option<Action>| {
            if saved_copy {
                ui.label(RichText::new("Recovered saves").font(face("display", 22.)));
                ui.label("This copy is stored separately in LudoKeep. Sync is off. Check the game’s actual save folder before copying any files.");
                let folder = cfg.folder();
                ui.add(
                    Label::new(RichText::new(folder.display().to_string()).color(MUTED)).truncate(),
                )
                .on_hover_text(folder.display().to_string());
                if ui
                    .button(if cfg!(target_os = "macos") {
                        "Show in Finder"
                    } else {
                        "Open location"
                    })
                    .clicked()
                {
                    *act = Some(Action::RevealCopy);
                }
                line(ui);
            }
            if !usable && !server && !saved_copy {
                ui.label(title(
                    if pick {
                        "Choose where the game saves"
                    } else {
                        "Cloud saves are paused"
                    },
                    21.,
                ));
                ui.add_space(8.);
                ui.label("New progress stays on this device until sync is enabled.");
                if pick {
                    ui.label("Choose a dedicated save folder to enable automatic sync. Matching files in subfolders can also be uploaded or replaced. Review file rules in Advanced settings.");
                }
                if !cfg.enabled && cfg.folders[PLATFORM].is_empty() || pick {
                    return;
                }
            }
            if !server && !saved_copy && (usable || !cfg.folder().as_os_str().is_empty()) {
                let folder = cfg.folder();
                let owned = managed::managed(self.path.parent().unwrap(), cfg);
                ui.horizontal(|ui| {
                    ui.label(title(
                        if owned {
                            "Managed by LudoKeep"
                        } else {
                            "Save folder"
                        },
                        14.,
                    ));
                    if folder.is_dir()
                        && ui
                            .small_button(if cfg!(target_os = "macos") {
                                "Show in Finder"
                            } else {
                                "Open folder"
                            })
                            .clicked()
                    {
                        *act = Some(Action::RevealCopy);
                    }
                });
                if owned {
                    ui.label(RichText::new("Kept when you uninstall the game.").color(MUTED));
                }
                ui.add(
                    Label::new(RichText::new(folder.display().to_string()).color(MUTED)).truncate(),
                )
                .on_hover_text(folder.display().to_string());
                if !cfg.include.is_empty() {
                    ui.add(Label::new(format!("Includes  {}", cfg.include.join(", "))).truncate());
                }
                if let Some(v) = view
                    && !v.recovery_folders.is_empty()
                {
                    ui.collapsing("Recent local recovery copies",|ui|{
                        ui.colored_label(MUTED,"Files moved aside during a restore. Each folder contains only the files that changed.");
                        for (path,time) in &v.recovery_folders{
                            if let Some(date)=DateTime::from_timestamp_millis(*time){
                                ui.horizontal_wrapped(|ui|{
                                    ui.label(date.with_timezone(&Local).format("%d %b %Y · %H:%M:%S").to_string());
                                    if ui.small_button(if cfg!(target_os="macos"){"Show in Finder"}else{"Open location"}).on_hover_text(path.display().to_string()).clicked(){
                                        *act=Some(Action::ShowRecovery(path.clone()));
                                    }
                                });
                            }
                        }
                    });
                }
                line(ui);
            }
            if !usable && !server {
                return;
            }
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Save history")
                        .font(face("display", 24.))
                        .color(INK),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if usable
                        && ui
                            .add_enabled(!busy, Button::new("Refresh").frame(false))
                            .clicked()
                    {
                        *act = Some(Action::Inspect);
                    }
                });
            });
            ui.add_space(12.);
            if !error.is_empty() {
                ui.colored_label(Color32::LIGHT_RED, error);
            }
            if view.is_none_or(|v| v.versions.is_empty()) {
                ui.add_space(12.);
                ui.label(title(
                    if server {
                        "Server saves"
                    } else if checking {
                        "Looking for saves…"
                    } else if !error.is_empty() {
                        "History unavailable"
                    } else {
                        "No versions yet"
                    },
                    17.,
                ));
                ui.label(
                    RichText::new(if server {
                        "This game manages progress online."
                    } else if checking {
                        "Reading your encrypted library."
                    } else if !error.is_empty() {
                        "Refresh to try again."
                    } else if !usable {
                        "Enable sync to see your cloud saves."
                    } else if view.is_some_and(|v| v.local > 0) {
                        "Choose Sync now to back up your local saves."
                    } else {
                        "Your first backup will appear here after you save in game."
                    })
                    .color(MUTED),
                );
            } else if let Some(v) = view {
                ui.add_enabled_ui(!busy && error.is_empty(), |ui| timeline(ui, v, &art, act));
            }
        };
        ScrollArea::vertical()
            .id_salt(("saved-page", i))
            .show(ui, |ui| {
                Frame::NONE
                    .inner_margin(Margin::symmetric(pad as i8, 25))
                    .show(ui, |ui| {
                        let width = ui.available_width();
                        if width < 572. {
                            card(ui, &mut action);
                            ui.add_space(22.);
                            history(ui, &mut action);
                        } else {
                            let side = (width * 0.345).clamp(275., 350.);
                            ui.horizontal_top(|ui| {
                                ui.spacing_mut().item_spacing.x = 28.;
                                ui.allocate_ui_with_layout(
                                    vec2(width - side - 28., 0.),
                                    Layout::top_down(Align::Min),
                                    |ui| {
                                        ui.spacing_mut().item_spacing.x = 8.;
                                        history(ui, &mut action);
                                    },
                                );
                                ui.allocate_ui_with_layout(
                                    vec2(side, 0.),
                                    Layout::top_down(Align::Min),
                                    |ui| {
                                        ui.spacing_mut().item_spacing.x = 8.;
                                        card(ui, &mut action);
                                    },
                                );
                            });
                        }
                    });
            });
        ui.ctx().request_repaint_after(Duration::from_secs(30));
        match action {
            Some(Action::RevealCopy) => self.reveal_path(&cfg.folder()),
            Some(Action::ShowRecovery(path)) => {
                if path.parent() == Some(cfg.folder().as_path())
                    && path.symlink_metadata().is_ok_and(|m| m.is_dir())
                {
                    self.reveal_path(&path);
                } else {
                    self.notice = "Recovery folder unavailable. Refresh save history.".into();
                }
            }
            Some(Action::Setup) if pick => {
                if let Some(folder) = rfd::FileDialog::new()
                    .set_title("Choose a dedicated save folder to sync")
                    .pick_folder()
                {
                    self.open_saves(i);
                    let d = self.cloud.dialog.as_mut().unwrap();
                    d.advanced = true;
                    d.managed_folder = false;
                    d.draft.enabled = true;
                    d.draft.folders[PLATFORM] = folder.display().to_string();
                }
            }
            Some(Action::Inspect) => self.queue_sync(i, Op::Inspect),
            Some(Action::Sync) => self.queue_sync(i, Op::Sync),
            Some(Action::Storage) => {
                self.cloud.page = None;
                self.storage_page = cinema::StoragePage::Connection;
                self.tab = 4;
                self.scanned = false;
            }
            Some(Action::Toggle)
                if cfg.enabled
                    || (!cfg.approved_remote.is_empty()
                        && cfg.approved_remote == self.db.remote
                        && {
                            let mut p = cfg.clone();
                            p.enabled = true;
                            self.validate_sync(i, cfg, &p).is_ok()
                        }) =>
            {
                let enabled = !cfg.enabled;
                self.db.games[i].profile_mut().enabled = enabled;
                self.cloud.records.remove(&i);
                self.save();
                if enabled {
                    self.queue_sync(i, Op::Sync);
                }
            }
            Some(other) => {
                self.open_saves(i);
                let d = self.cloud.dialog.as_mut().unwrap();
                if saved_copy && matches!(other, Action::Setup | Action::Toggle) {
                    d.draft.folders[PLATFORM].clear();
                }
                match other {
                    Action::Files(id) => d.version = Some(id),
                    Action::Confirm(op) => {
                        d.confirm = Some(op);
                        d.from_page = true;
                    }
                    _ => {
                        d.advanced = true;
                        if !matches!(other, Action::Settings) {
                            d.draft.enabled = true;
                        }
                    }
                }
            }
            None => {}
        }
    }
}
fn timeline(ui: &mut Ui, v: &View, art: &TextureHandle, action: &mut Option<Action>) {
    if v.conflict {
        ui.colored_label(
            Color32::from_rgb(255, 186, 96),
            "Progress differs. Choose this device or restore a cloud version.",
        );
        if v.local > 0 && ui.button("Keep this device").clicked() {
            *action = Some(Action::Confirm(Op::Choose(v.stamp.clone(), None)));
        }
    }
    let today = Local::now().date_naive();
    let mut prev = None;
    for (id, text, head) in &v.versions {
        let Some(date) = DateTime::from_timestamp_millis(*v.timestamps.get(id).unwrap_or(&0))
            .map(|dt| dt.with_timezone(&Local))
        else {
            continue;
        };
        let day = date.date_naive();
        if prev != Some(day) {
            ui.add_space(if prev.is_some() { 17. } else { 6. });
            ui.label(title(&day_label(day, today), 16.));
            ui.add_space(5.);
            prev = Some(day);
        }
        let files = &v.entries[id];
        let matches =
            !v.conflict && files.len() == v.local && files.iter().all(|(_, changed)| !*changed);
        let current = matches && *head;
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 90.), Sense::hover());
        let p = ui.painter_at(row);
        let x = row.left() + 7.;
        p.vline(x, row.y_range(), Stroke::new(1_f32, BORDER));
        p.circle_filled(
            pos2(x, row.center().y),
            5.,
            if current { LIME } else { MUTED },
        );
        let thumb = Rect::from_min_size(
            row.min + vec2(27., 12.),
            vec2((row.width() * 0.23).min(120.), 66.),
        );
        let mut start = thumb.left();
        if row.width() > 445. {
            Image::from_texture(art)
                .corner_radius(8.)
                .paint_at(ui, thumb);
            start = thumb.right() + 15.;
        }
        let button = Rect::from_center_size(row.right_center() - vec2(44., 0.), vec2(88., 34.));
        let region = Rect::from_min_max(
            pos2(start, row.top()),
            pos2(button.left() - 6., row.bottom()),
        );
        let res = ui
            .interact(region, ui.id().with(("version", id)), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text(format!("{text}\nView files"));
        if res.clicked() {
            *action = Some(Action::Files(id.clone()));
        }
        let label = p.with_clip_rect(region);
        label.text(
            region.min + vec2(0., 10.),
            Align2::LEFT_TOP,
            date.format("%-I:%M %p").to_string(),
            face("medium", 17.),
            INK,
        );
        label.text(
            region.min + vec2(0., 36.),
            Align2::LEFT_TOP,
            text.split('·')
                .skip(1)
                .map(str::trim)
                .collect::<Vec<_>>()
                .join("  ·  "),
            face("body", 13.),
            MUTED,
        );
        label.text(
            region.min + vec2(0., 57.),
            Align2::LEFT_TOP,
            "View files  ›",
            face("medium", 12.),
            if res.hovered() { LIME } else { MUTED },
        );
        if matches {
            p.rect_filled(button, 17., if current { LIME } else { PANEL });
            p.text(
                button.center(),
                Align2::CENTER_CENTER,
                if current { "Current" } else { "Matches" },
                face("medium", 13.),
                if current { BG } else { MUTED },
            );
        } else {
            let restore = ui
                .interact(button, ui.id().with(("restore", id)), Sense::click())
                .on_hover_cursor(CursorIcon::PointingHand);
            if restore.hovered() {
                p.rect_filled(button, 8., PANEL);
            }
            p.rect_stroke(
                button,
                8.,
                Stroke::new(1_f32, if restore.hovered() { INK } else { MUTED }),
                StrokeKind::Inside,
            );
            p.text(
                button.center(),
                Align2::CENTER_CENTER,
                "Restore",
                face("medium", 13.),
                INK,
            );
            if restore.clicked() {
                *action = Some(Action::Confirm(Op::Choose(
                    v.stamp.clone(),
                    Some(id.clone()),
                )));
            }
        }
        p.hline(
            row.x_range().shrink(18.),
            row.bottom(),
            Stroke::new(1_f32, BORDER),
        );
    }
}

#[cfg(test)]
#[test]
fn groups_follow_calendar_days() {
    let today = chrono::NaiveDate::from_ymd_opt(2027, 1, 1).unwrap();
    assert_eq!(day_label(today, today), "Today");
    assert_eq!(day_label(today.pred_opt().unwrap(), today), "Yesterday");
    assert_eq!(
        day_label(today - chrono::Days::new(2), today),
        "Dec 30, 2026"
    );
}

#[cfg(test)]
#[test]
fn local_recovery_copy_is_visible_and_never_reused_for_sync() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path().canonicalize()?;
    let ctx = Context::default();
    let mut app = App::new(&ctx, home.join("library.json"), Library::default());
    app.db.remote = "fixture".into();
    let folder = home.join("Installed").join("a".repeat(64)).join("Saves");
    fs::create_dir_all(folder.join("sub"))?;
    fs::write(folder.join("slot1.sav"), b"backup")?;
    let mut g = Game {
        title: "Test save restore".into(),
        ..Default::default()
    };
    g.saves.key = "backup".into();
    g.saves.folders[PLATFORM] = folder.display().to_string();
    app.db.games.push(g);
    app.show_save_page(0);
    for w in [650., 980.] {
        let screen = ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(w, 620.))),
                ..Default::default()
            },
            |ctx| {
                CentralPanel::default().show(ctx, |ui| app.save_page(ui));
            },
        );
        assert!(screen.shapes.iter().any(
            |shape| matches!(&shape.shape,Shape::Text(t) if t.galley.text()=="Recovered saves")
        ));
    }
    let old = &app.db.games[0].saves;
    let mut new = old.clone();
    new.enabled = true;
    assert!(app.validate_sync(0, old, &new).is_err());
    new.folders[PLATFORM] = folder.join("sub").display().to_string();
    assert!(app.validate_sync(0, old, &new).is_err());
    assert!(!old.enabled && app.cloud.job.is_none());
    assert_eq!(fs::read(folder.join("slot1.sav"))?, b"backup");
    Ok(())
}
