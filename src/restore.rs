//! The install preview holds only a selection. The worker validates the plan
//! against the active library again before it writes any files.
use super::*;
pub(crate) mod config;
use cinema::{Page, face};
use collection::{Kind, Snapshot};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) struct Wizard {
    index: usize,
    remote: String,
    identity: String,
    config: config::Panel,
    destination: PathBuf,
    free: Result<u64>,
    choices: Vec<install::Choice>,
    selected: BTreeSet<String>,
    requested: Option<String>,
    trusted: bool,

    refreshing: bool,
    error: String,
}
fn size(n: u64) -> String {
    if n >= 1_000_000_000 {
        format!("{:.2} GB", n as f64 / 1e9)
    } else if n >= 1_000_000 {
        format!("{:.1} MB", n as f64 / 1e6)
    } else if n >= 1000 {
        format!("{:.1} KB", n as f64 / 1000.)
    } else {
        format!("{n} B")
    }
}
fn executable(s: &Snapshot) -> bool {
    let k = &s.kind;
    s.contains_app() || matches!(k, Kind::Engine(_) | Kind::Runtime(_) | Kind::Launcher)
}
fn name(s: &Snapshot) -> String {
    match &s.kind {
        Kind::Launcher if s.mac_bundle() => "Mac application".into(),
        Kind::Data if engines::disc(Path::new(&s.entry)) => format!("Disc image · {}", s.entry),
        Kind::Data if s.contains_app() => "Game folder with Mac app".into(),
        Kind::Data => "Original game data".into(),
        Kind::Art => "Banner".into(),
        Kind::Cover => "Cover".into(),
        Kind::Runtime(_) => s.title.clone(),
        _ => collection_ui::label(&s.kind),
    }
}
fn icon(k: &Kind) -> char {
    match k {
        Kind::Engine(_) | Kind::Runtime(_) => '\u{e610}',
        Kind::Art | Kind::Cover => '\u{e2ca}',
        Kind::Mods | Kind::Mod(_) => '\u{e32e}',
        _ => '\u{e256}',
    }
}
fn steam_id(g: &Game) -> Option<u32> {
    g.info.steam_id.parse::<u32>().ok().filter(|n| *n != 0)
}
pub(crate) fn open_steam(id: u32, install: bool) -> Result<()> {
    ensure!(id != 0, "Missing Steam app ID");
    let url = if install {
        format!("steam://install/{id}")
    } else {
        format!("steam://nav/games/details/{id}")
    };
    #[cfg(target_os = "macos")]
    let mut cmd = Command::new("/usr/bin/open");
    #[cfg(target_os = "windows")]
    let mut cmd = Command::new("explorer.exe");
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let mut cmd = Command::new("xdg-open");
    ensure!(
        cmd.arg(url).status()?.success(),
        "Open Steam manually to continue"
    );
    Ok(())
}
impl Wizard {
    fn populate(&mut self, g: &Game, home: &Path, snaps: &[Snapshot]) {
        self.trusted = false;
        self.config = Default::default();
        self.choices = install::choices_for(g, home, snaps, &self.remote);
        self.choices.sort_by_key(|c| match c.snapshot.kind {
            Kind::Data => 0,
            Kind::Launcher => 1,
            Kind::Runtime(_) | Kind::Engine(_) => 2,
            Kind::Mods | Kind::Mod(_) => 3,
            Kind::Cover => 4,
            _ => 5,
        });
        self.selected.clear();
        for c in &self.choices {
            if !c.compatible {
                continue;
            }
            let id = &c.snapshot.listed_id;
            let explicit = self.requested.as_ref().is_some_and(|wanted| {
                self.choices
                    .iter()
                    .any(|alt| alt.key == c.key && alt.snapshot.listed_id == *wanted)
            });
            let ambiguous = c.required
                && self.choices.iter().any(|other| {
                    other.key == c.key && other.compatible && other.snapshot.listed_id != *id
                });
            let prior = if c.snapshot.kind == Kind::Data {
                &g.data
            } else {
                &g.launch
            };
            if ambiguous && !explicit && recovery::managed_id(home, prior) != Some(id.as_str()) {
                continue;
            }
            if (explicit && self.requested.as_ref() == Some(id))
                || (!explicit
                    && (c.required || c.recommended)
                    && !self.choices.iter().any(|other| {
                        other.key == c.key && self.selected.contains(&other.snapshot.listed_id)
                    }))
            {
                self.selected.insert(id.clone());
            }
        }
        if self
            .requested
            .as_ref()
            .is_some_and(|id| !self.selected.contains(id))
            && !self.choices.is_empty()
        {
            self.error="This version cannot be installed here. Check the current cloud version and platform.".into();
            self.selected.clear();
        }
    }
    fn trusted_selection(&self) -> bool {
        self.trusted || !self.picked().any(executable)
    }
    fn picked(&self) -> impl Iterator<Item = &Snapshot> {
        self.choices
            .iter()
            .filter(|c| self.selected.contains(&c.snapshot.listed_id))
            .map(|c| &c.snapshot)
    }
    fn location(&mut self, ui: &mut Ui, home: &Path) {
        cinema::section().inner_margin(16.).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("Install location").font(face("display", 18.)));
            ui.horizontal(|ui| {
                let path = self.destination.join("Games");
                let display = if self.destination == home {
                    "LudoKeep  /  Games".into()
                } else {
                    format!(
                        "{}  /  Games",
                        self.destination
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                    )
                };
                ui.add_sized(
                    vec2(ui.available_width() - 112., 32.),
                    Label::new(display).halign(Align::LEFT).truncate(),
                )
                .on_hover_text(path.display().to_string());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("Change…").clicked()
                        && let Some(dir) = rfd::FileDialog::new()
                            .set_directory(&self.destination)
                            .pick_folder()
                    {
                        self.free = install::free_space(&dir);
                        self.destination = dir;
                    }
                });
            });
            ui.separator();
            let total = self
                .picked()
                .map(Snapshot::size)
                .fold(self.config.save_size(), u64::saturating_add);
            let available = self.free.as_ref().ok().copied();
            for (title, value) in [
                ("Download up to", size(total)),
                (
                    "Available",
                    available.map(size).unwrap_or_else(|| "Unknown".into()),
                ),
            ] {
                ui.horizontal(|ui| {
                    ui.label(title);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.strong(value);
                    });
                });
            }
            ui.separator();
            ui.colored_label(
                MUTED,
                "Creates a separate installation. Existing files stay in place.",
            );
            if self.picked().any(|s| s.kind.is_mod()) {
                ui.colored_label(
                    MUTED,
                    "Mods stay in this game’s folder. Review new packages in Mods.",
                );
            }
            if available.is_none_or(|n| n < total) {
                ui.colored_label(
                    Color32::GOLD,
                    "The full download may exceed free space. Reusable files will be checked.",
                );
            }
        });
    }
    fn rows(&mut self, ui: &mut Ui) {
        let mut groups = BTreeMap::new();
        for c in &self.choices {
            *groups.entry(&c.key).or_insert(0) += 1;
        }
        ui.label(RichText::new("What to restore").font(face("display", 18.)));
        ui.spacing_mut().item_spacing.y = 3.;
        for c in &self.choices {
            let s = &c.snapshot;
            let id = &s.listed_id;
            let mut on = self.selected.contains(id);
            let locked = c.required && on;
            let mut verdict = if !c.compatible {
                "Incompatible"
            } else if c.required {
                "Required"
            } else {
                "Optional"
            }
            .to_string();
            if groups[&c.key] > 1 {
                verdict = format!("{} · {}", id.chars().take(8).collect::<String>(), verdict);
            }
            ui.push_id(id, |ui| {
                ui.horizontal(|ui| {
                    let enabled = c.compatible && !locked;
                    let (r, button) = ui.allocate_exact_size(
                        vec2(22., 30.),
                        if enabled {
                            Sense::click()
                        } else {
                            Sense::hover()
                        },
                    );
                    let box_rect = Rect::from_center_size(r.center(), vec2(18., 18.));
                    if on {
                        ui.painter().rect_filled(box_rect, 4., LIME);
                        ui.painter().line_segment(
                            [r.center() + vec2(-5., 0.), r.center() + vec2(-1., 4.)],
                            Stroke::new(2_f32, BG),
                        );
                        ui.painter().line_segment(
                            [r.center() + vec2(-1., 4.), r.center() + vec2(5., -4.)],
                            Stroke::new(2_f32, BG),
                        );
                    } else {
                        ui.painter().rect_stroke(
                            box_rect,
                            4.,
                            Stroke::new(1_f32, if button.hovered() { LIME } else { MUTED }),
                            StrokeKind::Inside,
                        );
                    }
                    let click = button
                        .on_hover_cursor(if enabled {
                            CursorIcon::PointingHand
                        } else {
                            CursorIcon::Default
                        })
                        .clicked();
                    if click {
                        on = !on;
                    }
                    ui.label(
                        RichText::new(icon(&s.kind).to_string())
                            .font(face("icons", 20.))
                            .color(MUTED),
                    );
                    let w = ui.available_width();
                    let row = ui
                        .allocate_ui_with_layout(
                            vec2((w - 214.).max(74.), 30.),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                ui.add(
                                    Label::new(RichText::new(name(s)).font(face("medium", 14.)))
                                        .truncate()
                                        .sense(Sense::click()),
                                )
                            },
                        )
                        .inner
                        .on_hover_text(format!(
                            "{}\n{}\n{}",
                            name(s),
                            id,
                            arch::label(&s.platform)
                        ));
                    if enabled && (click || row.clicked()) {
                        if !click {
                            on = !on;
                        }
                        if on {
                            for alt in self.choices.iter().filter(|a| a.key == c.key) {
                                self.selected.remove(&alt.snapshot.listed_id);
                            }
                            self.selected.insert(id.clone());
                        } else {
                            self.selected.remove(id);
                        }
                        self.trusted = false;
                        self.error.clear();
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(size(s.size())).font(face("medium", 13.)));
                        ui.label(RichText::new(verdict).size(12.).color(MUTED));
                    });
                });
            });
            ui.separator();
        }
        if self.refreshing {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Checking cloud versions…");
            });
        } else if self.choices.is_empty() {
            ui.colored_label(MUTED,"No matching backup is available yet. Refresh the cloud inventory or locate the game on this device.");
        }
        ui.add_space(9.);
        ui.colored_label(MUTED, "Cloud saves sync separately on launch when enabled.");

        if self.picked().any(executable) {
            let mac = self.picked().any(|s| s.mac_bundle() || s.contains_app());
            let alternatives = self
                .picked()
                .any(|s| matches!(s.kind, Kind::Engine(_) | Kind::Runtime(_)));
            ui.checkbox(
                &mut self.trusted,
                if mac && !alternatives {
                    "I trust this Mac application"
                } else {
                    "I trust the selected applications and engines"
                },
            );
        }
    }
}
impl App {
    pub(crate) fn open_restore(&mut self, i: usize) {
        self.preview_install(i, None)
    }
    pub(crate) fn open_version(&mut self, i: usize, s: &Snapshot) {
        self.preview_install(i, Some(s.listed_id.clone()))
    }
    fn preview_install(&mut self, i: usize, requested: Option<String>) {
        if self.restore_queued(i) {
            self.transfer_open();
            return;
        }
        if self.pending.is_some() || self.cloud.engaged() || !self.visible_in_library(i) {
            self.notice = "Close the game and connect its library first.".into();
            return;
        }
        let home = self.path.parent().unwrap();
        let g = &self.db.games[i];
        let mut wizard = Wizard {
            index: i,
            remote: self.db.remote.clone(),
            identity: g.sync_id.clone(),
            config: Default::default(),
            destination: home.into(),
            free: install::free_space(home),
            choices: vec![],
            selected: BTreeSet::new(),
            requested,
            trusted: false,

            refreshing: false,
            error: String::new(),
        };
        wizard.populate(g, home, &self.snapshots);
        if wizard.choices.is_empty() {
            wizard.refreshing = true;
            self.refresh_install_inventory();
        }
        self.restore = Some(wizard);
        self.tab = 0;
        self.view.details = None;
        self.open_game(i, Page::Files);
    }
    pub(crate) fn poll_restore(&mut self, ctx: &Context) {
        self.poll_store_removal(ctx);
        let Some(w) = &mut self.restore else { return };
        if self.view.game != Some((w.index, Page::Files))
            || w.remote != self.db.remote
            || !self
                .db
                .games
                .get(w.index)
                .is_some_and(|g| g.sync_id == w.identity)
        {
            self.restore = None;
        }
    }
    pub(crate) fn restore_page(&mut self, ui: &mut Ui, i: usize, page: Page) -> bool {
        if page != Page::Files || !self.restore.as_ref().is_some_and(|w| w.index == i) {
            return false;
        }
        let mut w = self.restore.take().unwrap();
        let g = &self.db.games[i];
        if w.refreshing && !self.install_inventory_pending() {
            w.refreshing = false;
            w.populate(g, self.path.parent().unwrap(), &self.snapshots);
        }
        let mut cancel = false;
        let mut start = false;
        let mut refresh = false;
        let mut locate = false;
        let mut store = false;
        let steam = steam_id(g);
        let launcher = g.data.as_os_str().is_empty() && !g.launch.as_os_str().is_empty();
        let can_locate = if launcher {
            !g.launch.exists()
        } else {
            !g.data.exists()
        };
        let pad = if ui.available_width() < 800. { 20 } else { 28 };
        let contents = |ui: &mut Ui| {
            ui.set_width(ui.available_width() - 6.);
            ui.horizontal(|ui| {
                ui.heading("Restore game");
                {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        refresh = ui
                            .button("Refresh")
                            .on_hover_text("Check for new cloud versions")
                            .clicked();
                    });
                }
            });
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("\u{e1aa}")
                        .font(face("icons", 19.))
                        .color(LIME),
                );
                ui.add(Label::new(RichText::new(&w.remote).color(LIME)).truncate())
                    .on_hover_text(&w.remote);
            });
            ui.colored_label(MUTED, "Each download is verified before installation.");
            ui.add_space(10.);
            let mut components = |ui: &mut Ui, w: &mut Wizard| {
                w.rows(ui);
                if !w.refreshing && !w.choices.is_empty() {
                    let binding = config::Binding::for_game(g, w.picked());
                    w.config.show(ui, self, g, binding, &w.selected);
                }
                if can_locate {
                    ui.add_space(8.);
                    ui.horizontal_wrapped(|ui|{
                            locate=ui.button("Locate existing…").clicked();
                            if steam.is_some(){
                                store=ui.button("Install via Steam…").clicked();
                            } else if ui.button("Store install…").clicked(){
                                w.error="Install through Steam or GOG Galaxy, then use Locate existing to link the game folder.".into();
                            }
                        });
                }
            };
            let mut summary = |ui: &mut Ui, w: &mut Wizard| {
                w.location(ui, self.path.parent().unwrap());
                let complete = w.choices.iter().filter(|c| c.required).all(|c| {
                    w.choices
                        .iter()
                        .any(|alt| alt.key == c.key && w.selected.contains(&alt.snapshot.listed_id))
                });
                let needed = if launcher { "launcher" } else { "data" };
                let missing_required =
                    can_locate && !w.choices.iter().any(|c| c.key == needed && c.compatible);
                if missing_required && !w.refreshing && !w.choices.is_empty() {
                    ui.colored_label(Color32::GOLD, "The required game backup is unavailable.");
                }
                let enabled = !missing_required
                    && !w.config.pending()
                    && complete
                    && !w.selected.is_empty()
                    && w.free.is_ok()
                    && !self.cloud.engaged()
                    && self.pending.is_none()
                    && !self.restore_queued(i)
                    && w.trusted_selection();
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        start = ui
                            .add_enabled(
                                enabled,
                                cinema::primary("Restore game").min_size(vec2(150., 42.)),
                            )
                            .clicked();
                        cancel = ui.button("Cancel").clicked();
                    })
                });
            };
            // Size against the pane itself. The sidebar and scrollbar are
            // outside this region, and either can change independently.
            let width = ui.available_width();
            if width < 840. {
                ui.scope(|ui| components(ui, &mut w));
                ui.add_space(10.);
                summary(ui, &mut w);
            } else {
                let gap = 24.;
                let right = (width * 0.41).min(520.);
                let left = width - gap - right;
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    for (width, is_summary) in [(left, false), (right, true)] {
                        ui.allocate_ui_with_layout(
                            vec2(width, 0.),
                            Layout::top_down(Align::Min),
                            |ui| {
                                ui.set_width(width);
                                ui.spacing_mut().item_spacing.x = 10.;
                                if is_summary {
                                    summary(ui, &mut w);
                                } else {
                                    components(ui, &mut w);
                                }
                            },
                        );
                    }
                });
            }
            if !w.error.is_empty() {
                ui.colored_label(Color32::GOLD, &w.error);
            }
        };
        ScrollArea::vertical()
            .id_salt(("restore", i))
            .show(ui, |ui| {
                Frame::NONE
                    .inner_margin(Margin::symmetric(pad, 20))
                    .show(ui, contents);
            });
        if refresh {
            w.refreshing = true;
            w.error.clear();
            w.config = Default::default();
            w.choices.clear();
            w.selected.clear();
            w.trusted = false;
            self.refresh_install_inventory();
        }
        if store && let Some(id) = steam {
            w.error = match open_steam(id, true) {
                Ok(()) => "Finish installing in Steam, then choose Locate existing.".into(),
                Err(e) => e.to_string(),
            };
        }
        if locate {
            let picker = rfd::FileDialog::new().set_title("Locate the existing installation");
            if let Some(path) = if engines::disc(&self.db.games[i].data) {
                engines::pick_disc()
            } else if launcher {
                picker.pick_file()
            } else {
                picker.pick_folder()
            } {
                match self.locate_install(i, path) {
                    Ok(msg) => {
                        self.notice = msg;
                        cancel = true
                    }
                    Err(e) => w.error = e.to_string(),
                }
            }
        }
        if start {
            match install::Plan::new(
                self,
                i,
                w.destination.clone(),
                w.picked().cloned().collect(),
            ) {
                Ok(plan) => {
                    let plan = plan.with_config(w.config.selection());
                    match self.queue_restore(plan) {
                        Ok(()) => {
                            cancel = true;
                            ui.ctx().request_repaint();
                        }
                        Err(e) => w.error = e.to_string(),
                    }
                }
                Err(e) => w.error = e.to_string(),
            }
        }
        if !cancel {
            self.restore = Some(w);
        }
        true
    }
}

#[cfg(test)]
#[test]
fn preview_is_local_selects_one_version_and_can_be_cancelled() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path();
    let ctx = Context::default();
    let mut app = App::new(&ctx, home.join("library.json"), Library::default());
    app.db.remote = "fixture".into();
    for byte in ["a", "b"] {
        let mut s: Snapshot = serde_json::from_value(serde_json::json!({
            "schema":1,"title":"Example","kind":"Data","entry":"folder","platform":"",
            "files":[{"path":"folder","size":0,"dir":true,"executable":false},
            {"path":"folder/file","size":1,"dir":false,"executable":false}],
            "blocks":[byte.repeat(64)],"block_size":1024
        }))?;
        s.listed_id = s.id()?;
        app.snapshots.push(s);
    }
    app.db.games = vec![Game {
        title: "Example".into(),
        data: app.snapshots[1].path(home)?,
        ..Default::default()
    }];
    let before = serde_json::to_vec(&app.db)?;
    app.open_restore(0);
    assert_eq!(
        app.restore.as_ref().unwrap().selected,
        BTreeSet::from([app.snapshots[1].listed_id.clone()])
    );
    let first = app.snapshots[0].clone();
    app.open_version(0, &first);
    assert_eq!(
        app.restore.as_ref().unwrap().selected,
        BTreeSet::from([first.listed_id])
    );
    // Exercise the available pane widths independently of window chrome.
    for width in [650., 980.] {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 920.))),
            ..Default::default()
        };
        let output = ctx.run(input, |ctx| {
            CentralPanel::default().frame(Frame::NONE).show(ctx, |ui| {
                assert!(app.restore_page(ui, 0, Page::Files));
            });
        });
        let bounds = |label: &str| {
            let rect = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    Shape::Text(t) if t.galley.text() == label => {
                        Some(Rect::from_min_size(t.pos, t.galley.size()))
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("Missing {label} at {width}"));
            assert!(
                rect.left() >= -1. && rect.right() <= width + 1.,
                "{label} outside {width}"
            );
            rect
        };
        let choices = bounds("What to restore");
        let location = bounds("Install location");
        if width == 650. {
            assert!(location.top() > choices.bottom());
        } else {
            assert!(location.left() > choices.right());
        }
        for label in [
            "Change…",
            "Refresh",
            "Cancel",
            "Download up to",
            "Find settings in recovery points…",
        ] {
            bounds(label);
        }
    }
    for width in [860., 1220.] {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 620.))),
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            CentralPanel::default().show(ctx, |ui| app.library(ui));
        });
    }
    app.open_game(0, Page::Overview);
    app.poll_restore(&ctx);
    assert!(app.restore.is_none() && app.pending.is_none());
    assert_eq!(before, serde_json::to_vec(&app.db)?);
    assert!(!home.join("Installed").exists());
    Ok(())
}

#[cfg(test)]
#[test]
fn fresh_install_suggests_only_a_single_linked_native_engine_and_requires_trust() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut app = App::new(
        &Context::default(),
        tmp.path().join("library.json"),
        Library::default(),
    );
    app.db.remote = "fixture".into();
    let mut game = Game {
        title: "Example".into(),
        ..Default::default()
    };
    for (kind, platform, linked) in [
        (Kind::Data, String::new(), true),
        (Kind::Engine("First".into()), arch::host(), true),
        (Kind::Engine("Foreign".into()), "other".into(), true),
        (Kind::Engine("Second".into()), arch::host(), false),
    ] {
        let mut snap: Snapshot = serde_json::from_value(serde_json::json!({
            "schema":1,"title":"Example","kind":kind,"entry":"folder","platform":platform,
            "files":[{"path":"folder","size":0,"dir":true,"executable":false},
            {"path":"folder/file","size":1,"dir":false,"executable":false}],
            "blocks":["a".repeat(64)],"block_size":1024
        }))?;
        snap.listed_id = snap.id()?;
        if snap.kind == Kind::Data {
            game.sync_data = snap.listed_id.clone();
            game.data = snap.path(tmp.path())?;
        } else if linked {
            game.sync_assets.insert(
                sync_stage::asset_key(&snap.kind).unwrap(),
                snap.listed_id.clone(),
            );
        }
        app.snapshots.push(snap);
    }
    app.db.games.push(game);
    app.open_restore(0);
    let w = app.restore.as_mut().unwrap();
    let game = &mut app.db.games[0];
    assert_eq!(
        w.selected,
        BTreeSet::from([game.sync_data.clone(), app.snapshots[1].listed_id.clone()])
    );
    assert!(!w.trusted_selection());
    w.trusted = true;
    assert!(w.trusted_selection());
    w.populate(game, tmp.path(), &app.snapshots);
    assert!(!w.trusted_selection());
    game.skip_auto_engine = true;
    w.populate(game, tmp.path(), &app.snapshots);
    assert_eq!(w.selected, BTreeSet::from([game.sync_data.clone()]));
    assert!(w.trusted_selection());
    game.skip_auto_engine = false;
    let second = &app.snapshots[3];
    game.sync_assets.insert(
        sync_stage::asset_key(&second.kind).unwrap(),
        second.listed_id.clone(),
    );
    w.populate(game, tmp.path(), &app.snapshots);
    assert_eq!(w.selected, BTreeSet::from([game.sync_data.clone()]));
    Ok(())
}

#[cfg(all(test, target_os = "macos"))]
pub(crate) fn check_mac_preview(app: &mut App, i: usize) {
    app.open_restore(i);
    let w = app.restore.take().unwrap();
    assert_eq!(w.selected.len(), 1);
    assert!(w.picked().all(|s| s.mac_bundle() || s.contains_app()));
    assert!(!w.trusted_selection());
}
