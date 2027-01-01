use super::*;
use cinema::{BORDER, face};

#[derive(PartialEq)]
pub(super) enum Action {
    None,
    Apply,
    Cancel,
    Storage,
}

fn caption(text: &str) -> RichText {
    RichText::new(text).font(face("medium", 13.)).color(MUTED)
}
fn heading(ui: &mut Ui, glyph: char, name: &str) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(glyph.to_string())
                .font(face("icons", 20.))
                .color(LIME),
        );
        ui.label(RichText::new(name).font(face("medium", 16.)));
    });
}
fn card(ui: &mut Ui, contents: impl FnOnce(&mut Ui)) {
    Frame::new()
        .fill(BG)
        .corner_radius(12.)
        .stroke(Stroke::new(1_f32, BORDER))
        .inner_margin(Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            contents(ui);
        });
}
fn patterns(ui: &mut Ui, label: &str, values: &mut Vec<String>) {
    ui.horizontal(|ui| {
        ui.label(caption(label));
        if ui.small_button("+ Add pattern").clicked() {
            values.push(String::new());
        }
    });
    let mut remove = None;
    for (idx, value) in values.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            ui.add(
                TextEdit::singleline(value)
                    .hint_text("*.sav")
                    .char_limit(256),
            );
            if ui.small_button("Remove").clicked() {
                remove = Some(idx);
            }
        });
    }
    if let Some(idx) = remove {
        values.remove(idx);
    }
}
pub(super) fn folder(ui: &mut Ui, d: &mut Dialog, supports: bool, home: &Path) {
    ui.horizontal(|ui| {
        heading(ui, '\u{e256}', "Save folder");
    });
    if supports {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut d.managed_folder, true, "Managed by LudoKeep");
            ui.selectable_value(&mut d.managed_folder, false, "Custom folder");
        });
        if d.managed_folder {
            ui.label("Kept when you uninstall the game. Launches use this folder.");
            if managed::managed(home, &d.draft) {
                ui.add(Label::new(caption(&d.draft.folder().display().to_string())).wrap());
            } else if let Ok(path) = managed::location(home, &d.draft) {
                ui.add(Label::new(caption(&path.display().to_string())).wrap());
                if !d.draft.folder().as_os_str().is_empty() {
                    ui.label("Switching folders leaves the original files in place. Sync current progress before switching.");
                }
            }
            return;
        }
    }
    ui.horizontal(|ui| {
        let w = ui.available_width() - 115.;
        let path = &mut d.draft.folders[PLATFORM];
        ui.add(
            TextEdit::singleline(path)
                .id_salt(("folder", PLATFORM))
                .desired_width(w)
                .margin(8.)
                .hint_text("Dedicated saves folder"),
        )
        .on_hover_text(path.as_str());
        if ui.button("Browse…").clicked()
            && let Some(p) = rfd::FileDialog::new().pick_folder()
        {
            *path = p.display().to_string();
        }
    });
    ui.label(RichText::new("Choose a saves-only folder. Sync can upload or replace matching files in subfolders too.").size(13.).color(MUTED));
}
fn rules(ui: &mut Ui, p: &mut Profile) {
    ui.horizontal(|ui| {
        ui.label(caption("Save ID"));
        ui.add(
            TextEdit::singleline(&mut p.key)
                .desired_width(206.)
                .char_limit(64)
                .margin(7.),
        );
        ui.add_space(6.);
        ui.label(caption("Group"));
        let group = if p.group.is_empty() {
            "Legacy"
        } else {
            &p.group
        };
        ui.add(Label::new(group).truncate()).on_hover_text(group);
    });
    ui.label(
        RichText::new("Use the same ID and a compatible save format on every device.")
            .size(13.)
            .color(MUTED),
    );
    ui.separator();
    ui.label(caption(
        "With no include patterns, all non-hidden files are included.",
    ));
    patterns(ui, "Include", &mut p.include);
    patterns(ui, "Exclude", &mut p.exclude);
    if p.slots || p.group == "gtasa-pc-v1" {
        ui.checkbox(&mut p.slots, "Only San Andreas save slots (GTASAsf*.b)");
    }
}
impl App {
    pub(super) fn advanced_settings(&self, ui: &mut Ui, d: &mut Dialog) -> Action {
        let i = d.index;
        let g = &self.db.games[i];
        let busy = self.cloud.engaged();
        let (status, color) = self.sync_status(i);
        let mut action = Action::None;
        ui.set_width(620.);
        ui.horizontal(|ui| {
            ui.heading("Cloud save settings");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(
                    RichText::new(if g.profile().enabled {
                        status
                    } else {
                        "Sync off"
                    })
                    .font(face("medium", 14.))
                    .color(color),
                );
            });
        });
        let engine = g
            .engines
            .get(g.active.wrapping_sub(1))
            .map_or("Original launcher", |e| e.name.as_str());
        let subtitle = format!("{}   ·   {}", g.title, engine);
        ui.add(Label::new(caption(&subtitle)).truncate())
            .on_hover_text(subtitle);
        ui.separator();
        let record = self
            .cloud
            .records
            .get(&i)
            .filter(|r| r.profile == *g.profile());
        let problem = if !d.problem.is_empty() {
            d.problem.as_str()
        } else if self.db.remote.is_empty() {
            "Choose encrypted storage before enabling sync."
        } else if g.profile().enabled && g.profile().approved_remote.is_empty() {
            "Review the synced rules and choose the save folder on this device."
        } else if g.profile().enabled && g.profile().approved_remote != self.db.remote {
            "Storage changed. Apply settings to approve this destination."
        } else if busy {
            "Wait for the game or save operation to finish."
        } else if let Some(r) = record {
            if r.view.as_ref().is_some_and(|v| v.conflict) {
                "Resolve the conflict in Save history."
            } else {
                &r.error
            }
        } else {
            ""
        };
        let problem = problem.to_owned();
        let height = ui.ctx().screen_rect().height() - if problem.is_empty() { 216. } else { 250. };
        ScrollArea::vertical()
            .id_salt(("advanced", i))
            .max_height(height)
            .show(ui, |ui| {
                ui.set_width(606.);
                ui.spacing_mut().item_spacing.y = 6.;
                ui.add_enabled_ui(!busy, |ui| {
                    card(ui, |ui| {
                        ui.horizontal(|ui| {
                            heading(ui, '\u{e1aa}', "Automatic sync");
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let (r, mut res) =
                                    ui.allocate_exact_size(vec2(42., 24.), Sense::click());
                                if res.clicked() {
                                    d.draft.enabled = !d.draft.enabled;
                                    res.mark_changed();
                                }
                                let on = d.draft.enabled;
                                res.widget_info(|| {
                                    WidgetInfo::selected(
                                        WidgetType::Checkbox,
                                        ui.is_enabled(),
                                        on,
                                        "Automatic sync",
                                    )
                                });
                                res.on_hover_cursor(CursorIcon::PointingHand)
                                    .on_hover_text("Toggle automatic sync");
                                ui.painter()
                                    .rect_filled(r, 12., if on { LIME } else { BORDER });
                                ui.painter().circle_filled(
                                    r.center() + vec2(if on { 9. } else { -9. }, 0.),
                                    8.5,
                                    if on { BG } else { INK },
                                );
                            });
                        });
                        ui.horizontal(|ui| {
                            ui.label("Before launch, after exit and every");
                            ui.add(
                                DragValue::new(&mut d.draft.minutes)
                                    .range(1..=60)
                                    .suffix(" min"),
                            );
                            ui.label("while playing");
                        });
                        ui.separator();
                        ui.horizontal(|ui| {
                            ui.label(caption("Encrypted storage"));
                            let dest = if self.db.remote.is_empty() {
                                "Not connected".into()
                            } else {
                                format!("{}:LudoKeep/v1", self.db.remote)
                            };
                            let w = ui.available_width() - 108.;
                            ui.allocate_ui(vec2(w, 20.), |ui| {
                                ui.set_width(w);
                                ui.add(Label::new(&dest).truncate()).on_hover_text(&dest);
                            });
                            if ui.button("Storage…").clicked() {
                                action = Action::Storage;
                            }
                        });
                    });
                    card(ui, |ui| {
                        folder(
                            ui,
                            d,
                            g.selected_engine().is_some_and(managed::supports),
                            self.path.parent().unwrap(),
                        )
                    });
                    card(ui, |ui| {
                        CollapsingHeader::new(
                            RichText::new("Save profile and file rules").font(face("medium", 16.)),
                        )
                        .id_salt(("save-profile", i))
                        .show(ui, |ui| rules(ui, &mut d.draft));
                    });
                });
            });
        if !problem.is_empty() {
            ui.add(Label::new(RichText::new(&problem).color(Color32::LIGHT_RED)).truncate())
                .on_hover_text(problem);
        }
        ui.separator();
        ui.horizontal(|ui| {
            if ui.button("Cancel").clicked() {
                action = Action::Cancel;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_enabled(
                        !busy,
                        cinema::primary(if d.review {
                            "Apply and play"
                        } else {
                            "Apply settings"
                        }),
                    )
                    .clicked()
                {
                    action = Action::Apply;
                }
            });
        });
        action
    }
}

#[cfg(test)]
#[test]
fn advanced_draft_stays_local_until_apply() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let ctx = Context::default();
    let path = tmp.path().join("library.json");
    let mut app = App::new(&ctx, path.clone(), Library::default());
    app.db.games.push(Game {
        title: "Fixture".into(),
        ..Default::default()
    });
    app.open_saves(0);
    let d = app.cloud.dialog.as_mut().unwrap();
    d.advanced = true;
    d.draft.minutes = 18;
    d.draft.folders[PLATFORM] = "a".repeat(220);
    for size in [vec2(860., 620.), vec2(1220., 800.)] {
        for _ in 0..3 {
            let _ = ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                    ..Default::default()
                },
                |ctx| app.sync_dialog(ctx),
            );
        }
        assert_eq!(app.cloud.dialog.as_ref().unwrap().draft.minutes, 18);
        assert_ne!(app.db.games[0].profile().minutes, 18);
    }
    assert!(!path.exists());
    Ok(())
}
