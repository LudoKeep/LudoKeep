use super::*;
use collection::{Kind, Snapshot};

#[derive(Serialize, Deserialize, Clone, PartialEq)]
pub struct Source {
    pub(crate) title: String,
    pub(crate) kind: Kind,
    pub(crate) path: PathBuf,
    pub(crate) entry: PathBuf,
    pub(crate) remote: String,
}
#[derive(Serialize, Deserialize)]
pub struct Plan {
    pub(crate) source: Source,
    next: u64,
    verified: u64,
    #[serde(default)]
    paused: bool,
}
fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
pub(crate) fn label(kind: &Kind) -> String {
    match kind {
        Kind::Launcher => "Original launcher".into(),
        Kind::Profile(_) => "Save files".into(),
        Kind::Data => "Game data".into(),
        Kind::Mods => "Mods".into(),
        Kind::Mod(n) => format!("Mod · {n}"),
        Kind::Art => "Banner".into(),
        Kind::Cover => "Cover".into(),
        Kind::Runtime(_) => "Shared engine".into(),
        Kind::Engine(n) => format!("Engine · {n}"),
    }
}
pub(crate) fn sources(game: &Game, remote: &str) -> Vec<Source> {
    let make = |kind, path: &Path, entry: &Path| Source {
        title: game.title.clone(),
        kind,
        path: path.into(),
        entry: entry.into(),
        remote: remote.into(),
    };
    let mut items = vec![];
    if game.standalone_app() && installed(&game.launch) {
        items.push(make(Kind::Launcher, &game.launch, &game.launch));
    }
    if crate::engines::available(&game.data) {
        items.push(make(Kind::Data, &game.data, &game.data))
    }
    if !remote.is_empty() && game.mods_remote == remote && game.mods.is_dir() {
        items.push(make(Kind::Mods, &game.mods, &game.mods))
    }
    for (name, folder) in game.mod_library.sources(remote) {
        items.push(make(Kind::Mod(name.to_string()), folder, folder));
    }
    if game.cover.is_file() {
        items.push(make(Kind::Cover, &game.cover, &game.cover))
    }
    if game.art.is_file() {
        items.push(make(Kind::Art, &game.art, &game.art))
    }
    for e in &game.engines {
        if !installed(&e.exe) {
            continue;
        }
        let root = if e.package_root.is_dir() && e.exe.starts_with(&e.package_root) {
            &e.package_root
        } else {
            e.exe
                .ancestors()
                .find(|p| p.extension().is_some_and(|ext| ext == "app"))
                .unwrap_or(&e.exe)
        };
        if !e.shared_id.is_empty() {
            if let Ok(entry) = arch::executable(&e.exe) {
                let mut s = make(Kind::Runtime(e.shared_id.clone()), root, &entry);
                s.title = e.name.clone();
                items.push(s);
            }
        } else {
            items.push(make(Kind::Engine(e.name.clone()), root, &e.exe));
        }
    }
    items
}
impl Source {
    pub(crate) fn description(&self) -> String {
        if self.kind == Kind::Data && engines::disc(&self.path) {
            "Disc image".into()
        } else if self.kind == Kind::Launcher && arch::app_path(&self.entry) {
            "Mac application".into()
        } else {
            label(&self.kind)
        }
    }
    pub(crate) fn primary(&self) -> bool {
        self.kind == Kind::Data
            || (self.kind == Kind::Launcher
                && arch::app_path(&self.path)
                && self.path == self.entry)
    }
    pub(crate) fn check(&self, home: &Path) -> Result<()> {
        if self.kind == Kind::Data {
            ensure!(
                self.entry == self.path && engines::available(&self.path),
                "Choose a game folder or nonempty ISO"
            );
        }
        let p = self.path.canonicalize()?;
        ensure!(
            !home.canonicalize()?.starts_with(&p) && p.parent().is_some(),
            "Choose a dedicated game folder"
        );
        for folder in [
            dirs::document_dir(),
            dirs::home_dir(),
            dirs::download_dir(),
            dirs::desktop_dir(),
            dirs::data_dir(),
        ]
        .into_iter()
        .flatten()
        {
            ensure!(
                !folder.canonicalize().is_ok_and(|f| f.starts_with(&p)),
                "Choose a dedicated game folder"
            );
        }
        Ok(())
    }
}
impl App {
    fn send_component(&mut self, source: Source) {
        let home = self.path.parent().unwrap().to_owned();
        if let Some(plan) = self.db.plans.iter_mut().find(|p| p.source == source) {
            plan.next = now() + 3600;
            self.save()
        }
        self.start("Backing up and verifying component", move |mut v| {
            v.name = source.remote.clone();
            source.check(&home)?;
            let before = if !matches!(source.kind, Kind::Profile(_)) {
                collection::integrity::stamps(&source.path).ok()
            } else {
                None
            };
            let snapshot = Snapshot::backup(
                &source.path,
                source.title.clone(),
                source.kind.clone(),
                &source.entry,
                &v,
            )?;
            collection::integrity::record_readback(&home, &v, &snapshot, &source.path, before);
            Ok(Task::Component(Box::new((source, snapshot))))
        });
    }
    pub fn received(&mut self, source: Source, snapshot: Snapshot) {
        self.record_import(&source, &snapshot);
        if let Some(p) = self.db.plans.iter_mut().find(|p| p.source == source) {
            p.verified = now();
            p.next = p.verified + 86400;
            self.save();
        }
        if self.db.remote == source.remote {
            self.snapshots.retain(|s| s.id().ok() != snapshot.id().ok());
            self.backup_arrived(&source, &snapshot.listed_id);
            self.snapshots.insert(0, snapshot);
        }
    }
    pub fn scheduled(&mut self, ctx: &Context) {
        if self.db.plans.is_empty() {
            return;
        }
        ctx.request_repaint_after(Duration::from_secs(60));
        if self.importing()
            || self.pending.is_some()
            || self.cloud.engaged()
            || self.edit.is_some()
            || self.manager.is_some()
            || self.cloud.dialog.is_some()
        {
            return;
        }
        let due = self.db.plans.iter().find(|p| {
            !p.paused
                && p.next <= now()
                && self
                    .db
                    .games
                    .iter()
                    .any(|g| sources(g, &p.source.remote).contains(&p.source))
        });
        if let Some(plan) = due {
            self.send_component(plan.source.clone());
            ctx.request_repaint()
        }
    }
    pub fn collection_panel(&mut self, ui: &mut Ui, ready: bool) {
        ui.label("Daily backups run while LudoKeep is open and idle.");
        let mut check = !self.db.pause_integrity;
        if ui.checkbox(&mut check,"Check game backups while idle").on_hover_text("Read and verify one block at a time, up to 32 MiB every two minutes. Each completed check renews the verification receipt.").changed(){
            self.db.pause_integrity = !check;
            self.save();
        }
        if let Some(issue) = &self.integrity.issue {
            ui.colored_label(Color32::LIGHT_RED, issue);
        }
        let mut changed = false;
        let mut remove = None;
        for (i, p) in self.db.plans.iter_mut().enumerate() {
            ui.separator();
            let active = self.db.games.iter().any(|g| {
                g.title == p.source.title && sources(g, &p.source.remote).contains(&p.source)
            });
            let status = if !active {
                "Source unavailable"
            } else if p.paused {
                "Paused"
            } else if p.verified == 0 {
                "Awaiting verification"
            } else {
                "Verified"
            };
            ui.horizontal_wrapped(|ui| {
                ui.strong(&p.source.title);
                ui.label(p.source.description());
                ui.colored_label(
                    if active && !p.paused && p.verified > 0 {
                        LIME
                    } else {
                        MUTED
                    },
                    status,
                );
                if ui
                    .button(if p.paused { "Resume" } else { "Pause" })
                    .clicked()
                {
                    p.paused = !p.paused;
                    changed = true;
                }
                if ui
                    .button("Stop")
                    .on_hover_text("Remove schedule and keep cloud copies")
                    .clicked()
                {
                    remove = Some(i);
                }
            });
            let date = |n: u64| {
                chrono::DateTime::from_timestamp(n as i64, 0)
                    .map(|t| {
                        t.with_timezone(&chrono::Local)
                            .format("%d %b %Y, %H:%M")
                            .to_string()
                    })
                    .unwrap_or_default()
            };
            let next = if p.paused || !active {
                "No run planned".into()
            } else if p.next <= now() {
                "Next time idle".into()
            } else {
                format!("Next check {}", date(p.next))
            };
            let last = if p.verified > 0 {
                format!("   ·   Last verified {}", date(p.verified))
            } else {
                String::new()
            };
            ui.add(
                Label::new(
                    RichText::new(format!("{}   ·   {next}{last}", p.source.remote)).color(MUTED),
                )
                .wrap(),
            )
            .on_hover_text(p.source.path.display().to_string());
        }
        if let Some(i) = remove {
            self.db.plans.remove(i);
            changed = true;
        }
        if changed {
            self.save();
        }
        if self.db.plans.is_empty() {
            ui.colored_label(
                MUTED,
                "No daily schedules. Automatic change checks run separately.",
            );
        }
        ui.separator();
        ui.heading("Add a schedule");
        ui.colored_label(MUTED, "Review the source before enabling daily backups.");
        let mut send = None;
        let mut change = None;
        for (i, g) in self.db.games.iter().enumerate() {
            if !self.visible_in_library(i) {
                continue;
            }
            let items: Vec<_> = sources(g, &self.db.remote)
                .into_iter()
                .filter(|s| {
                    !matches!(s.kind, Kind::Runtime(_) | Kind::Mods | Kind::Mod(_))
                        && (self.db.show_foreign
                            || !matches!(s.kind, Kind::Engine(_))
                            || arch::native(&arch::target(&s.entry)))
                })
                .collect();
            if items.is_empty() {
                continue;
            }
            let header = format!("{}    ·    {} local components", g.title, items.len());
            ui.push_id(("components", i), |ui| {
                ui.collapsing(header, |ui| {
                    ui.label("Folders include hidden files. Check the full path before sending.");
                    ui.label("Daily backups run while LudoKeep is open and idle.");
                    for source in items {
                        ui.separator();
                        ui.label(RichText::new(source.description()).strong());
                        ui.label(
                            RichText::new(source.path.display().to_string())
                                .color(MUTED)
                                .small(),
                        );
                        if matches!(source.kind, Kind::Engine(_)) && source.path.is_file() {
                            ui.label(
                                "Executable only. Companion files require a separate archive.",
                            );
                        }
                        ui.add_enabled_ui(ready, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                if ui.button("Back up now").clicked() {
                                    send = Some(source.clone())
                                }
                                let mut enabled = self.db.plans.iter().any(|p| p.source == source);
                                let text = format!("Daily to {}", source.remote);
                                if ui.checkbox(&mut enabled, text).changed() {
                                    change = Some((enabled, source.clone()))
                                }
                            });
                        });
                    }
                });
            });
        }
        if let Some((enabled, source)) = change {
            self.db.plans.retain(|p| p.source != source);
            if enabled {
                self.db.plans.push(Plan {
                    source,
                    next: 0,
                    verified: 0,
                    paused: false,
                })
            }
            self.save();
        }
        if let Some(source) = send {
            self.save();
            self.send_component(source)
        }
        ui.separator();
        if ui.button("Automatic backup settings").clicked() {
            self.tab = 7;
        }
        if ui.button("Configuration recovery points").clicked() {
            self.storage_page = cinema::StoragePage::Recovery;
        }
    }
    pub(crate) fn cloud_versions(&mut self, ui: &mut Ui, key: cinema::VersionKey) {
        if ui.button("←  Library").clicked() {
            self.storage_library();
            return;
        }
        let Some(rows) = self.version_rows(&key) else {
            self.storage_library();
            return;
        };
        ui.add_space(14.);
        ui.horizontal(|ui| {
            if let Some((i, _)) = key.1 {
                let tex = self.artwork(ui.ctx(), i, true);
                let (r, _) = ui.allocate_exact_size(vec2(58., 80.), Sense::hover());
                paint_image(ui.painter(), r, &tex);
            }
            ui.vertical(|ui| {
                ui.set_width((ui.available_width() - 165.).max(180.));
                ui.add(Label::new(RichText::new(&key.2).font(cinema::face("display", 23.))).wrap());
                let source = key.1.map_or("Cloud only", |(i, _)| {
                    if self.needs_install(i) && !crate::engines::available(&self.db.games[i].data) {
                        "Cloud only"
                    } else {
                        self.installation_source(&self.db.games[i])
                    }
                });
                ui.colored_label(MUTED, source);
            });
            if let Some((i, _)) = key.1
                && ui.button("Files & backups").clicked()
            {
                self.tab = 0;
                self.open_game(i, cinema::Page::Files);
            }
        });
        ui.add_space(15.);
        if rows.is_empty() {
            ui.label("No versions in the current inventory.");
            return;
        }
        let component = |s: &Snapshot| {
            if s.mac_bundle() {
                "Mac application".into()
            } else {
                label(&s.kind)
            }
        };
        let mut kinds = Vec::new();
        for &(n, _) in &rows {
            let name = component(&self.snapshots[n]);
            if !kinds.contains(&name) {
                kinds.push(name);
            }
        }
        let selected = &mut self.storage_view.component;
        if !kinds.contains(selected) {
            *selected = kinds[0].clone();
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Cloud versions").font(cinema::face("display", 21.)));
            ComboBox::from_id_salt("component")
                .width(235.)
                .selected_text(&*selected)
                .show_ui(ui, |ui| {
                    for name in kinds {
                        ui.selectable_value(selected, name.clone(), name);
                    }
                });
        });
        let selected = selected.clone();
        let ready = self.chosen()
            && self.pending.is_none()
            && !self.cloud.engaged()
            && !self.importing()
            && self.inventory_ready();
        if !ready {
            ui.colored_label(
                MUTED,
                "Cloud actions are available after storage connects and active tasks finish.",
            );
        }
        ui.add_space(10.);
        let mut export = None;
        let home = self.path.parent().unwrap().to_owned();
        let mut install = None;
        let mut link = None;
        let mut evict = None;
        let mut verify = None;
        for (index, linked) in rows {
            let s = &self.snapshots[index];
            if component(s) != selected {
                continue;
            }
            let Ok(path) = s.path(&home) else { continue };
            let id = &s.listed_id;
            let shared = matches!(s.kind, Kind::Runtime(_));
            let compatible = !matches!(s.kind, Kind::Engine(_) | Kind::Launcher | Kind::Runtime(_))
                || arch::native(&s.platform);
            let status = if linked {
                "Linked copy"
            } else if shared {
                "Shared build"
            } else {
                "Title match"
            };
            ui.push_id(id,|ui|{
                cinema::section().show(ui,|ui|{
                    ui.set_width(ui.available_width());
                    version_summary(ui,s,status,linked,|ui|{
                        if ui.add_enabled(ready,Button::new("Verify")).on_hover_text("Read and verify all cloud blocks").clicked(){
                            verify=Some(s.clone());
                        }
                    });
                    ui.separator();
                    ui.add_enabled_ui(ready,|ui|{
                        ui.horizontal(|ui|{
                            ui.vertical(|ui|{
                                ui.set_width(ui.available_width()-180.);
                                ui.strong("Restore a separate copy");
                                ui.colored_label(MUTED,"Keeps your current installation unchanged.");
                            });
                            ui.with_layout(Layout::right_to_left(Align::Center),|ui|{
                                if ui.add(cinema::primary("Choose folder…")).on_hover_text("Restore under Installed in the chosen folder. Existing files are protected.").clicked(){
                                    export=Some(s.clone());
                                }
                            });
                        });
                        if compatible&&!shared{
                            ui.collapsing("LudoKeep managed copy",|ui|{
                                if path.exists(){
                                    ui.horizontal_wrapped(|ui|{
                                        ui.colored_label(LIME,"On this device").on_hover_text(path.display().to_string());
                                        if ui.button("Copy path").clicked(){ui.ctx().copy_text(path.display().to_string());}
                                        if !s.kind.is_mod()&&s.title==key.2&&ui.button("Use in library").on_hover_text("Link this installed component. Only use trusted engines.").clicked(){link=Some(index);}
                                        if ui.button("Free up space…").clicked(){
                                            let prompt=format!("Remove this managed local copy after verifying the encrypted backup on {}? Close any programs using these files first.\n\n{}",self.db.remote,path.display());
                                            let answer=rfd::MessageDialog::new().set_title("Free up space?").set_description(prompt).set_buttons(rfd::MessageButtons::YesNo).show();
                                            if answer==rfd::MessageDialogResult::Yes{evict=Some(s.clone());}
                                        }
                                    });
                                }else{
                                    let partial=home.join("Installed").join(format!(".partial-{id}")).exists();
                                    if ui.button(if partial{"Resume"}else{"Restore managed copy"}).clicked(){install=Some(s.clone());}
                                }
                            });
                        }
                    });
                });
            });
            ui.add_space(7.);
        }
        if let Some(s) = export
            && let Some(dest) = rfd::FileDialog::new()
                .set_title("Choose a folder for a separate copy")
                .pick_folder()
            && let Err(e) = self.restore_separate(s, dest)
        {
            self.notice = e.to_string();
        }
        if let Some(snapshot) = verify {
            let home = home.clone();
            self.start("Checking every cloud block", move |v| {
                collection::integrity::verify(&home, &v, &snapshot)?;
                Ok(Task::Verified)
            })
        }
        if let Some(snapshot) = evict {
            let home = home.clone();
            let protected = self
                .db
                .games
                .iter()
                .flat_map(|g| g.profiles().map(|p| p.folder()))
                .collect::<Vec<_>>();
            self.start("Checking both copies before removal", move |v| {
                snapshot.evict(&home, &v, &protected)?;
                Ok(Task::Evicted)
            })
        }
        if let Some(snapshot) = install {
            if snapshot.kind.is_mod() {
                self.restore_mod_copy(None, snapshot);
            } else {
                let home = home.clone();
                self.start("Installing verified blocks", move |v| {
                    Ok(Task::Installed(snapshot.install_tracked(
                        &home,
                        &v,
                        Some(&home),
                    )?))
                })
            }
        }
        if let Some(index) = link {
            let result = self.attach(index, &home);
            self.notice = match result {
                Ok(()) => "Linked. Review launch settings in your library.".into(),
                Err(e) => e.to_string(),
            };
        }
    }
    pub(crate) fn restore_separate(&mut self, s: Snapshot, dest: PathBuf) -> Result<()> {
        ensure!(
            self.pending.is_none() && !self.cloud.engaged() && !self.importing(),
            "Finish active tasks first"
        );
        ensure!(
            Some(dest.as_path()) != self.path.parent(),
            "Choose a folder outside LudoKeep storage"
        );
        install::safe_destination(self, &dest)?;
        let vault = self.live.vault.clone();
        self.start("Restoring separate copy", move |v| {
            if let Some(id) = vault {
                sync_stage::require_identity(&v, &id)?;
            }
            ensure!(s.id()? == s.listed_id, "Version changed");
            s.install(&dest, &v)?;
            let path = s.path(&dest)?;
            #[cfg(target_os = "macos")]
            for f in s
                .files()
                .iter()
                .filter(|f| f.dir && arch::app_path(Path::new(&f.path)))
            {
                market::quarantine(&dest.join("Installed").join(&s.listed_id).join(&f.path))?;
            }
            Ok(Task::SeparateCopy(path))
        });
        Ok(())
    }
    fn attach(&mut self, index: usize, home: &Path) -> Result<()> {
        let s = &self.snapshots[index];
        let path = s.path(home)?;
        let mut matches = self
            .db
            .games
            .iter()
            .enumerate()
            .filter(|(_, g)| g.title == s.title);
        let i = matches.next().map(|x| x.0).unwrap_or(self.db.games.len());
        ensure!(
            matches.next().is_none(),
            "Multiple games have this name. Link manually."
        );
        let mut game = self.db.games.get(i).cloned().unwrap_or_else(|| Game {
            title: s.title.clone(),
            ..Default::default()
        });
        match &s.kind {
            Kind::Launcher => {
                ensure!(
                    !game.launch.exists()
                        && arch::native(&s.platform)
                        && arch::probe(&path)? == s.platform,
                    "Existing or incompatible launcher"
                );
                if s.mac_bundle() {
                    s.unchanged(path.parent().context("Missing package folder")?)?;
                    #[cfg(target_os = "macos")]
                    market::quarantine(&path)?;
                }
                game.launch = path;
            }
            Kind::Mods | Kind::Mod(_) => anyhow::bail!("Use the Mods tab to manage mod backups."),
            Kind::Profile(_) => {
                anyhow::bail!("Use disaster recovery for this component")
            }
            Kind::Data => {
                ensure!(
                    engines::available(&path) && !game.data.exists(),
                    "Existing data is protected. Select a different location in Edit."
                );
                game.data = path
            }
            Kind::Cover => {
                ensure!(
                    path.is_file() && !game.cover.exists(),
                    "Existing cover is protected."
                );
                game.cover = path
            }
            Kind::Art => {
                ensure!(
                    path.is_file() && !game.art.exists(),
                    "Existing artwork is protected."
                );
                game.art = path
            }
            Kind::Runtime(_) => anyhow::bail!("Install shared builds from Engines → Add engine"),
            Kind::Engine(name) => {
                ensure!(
                    s.platform == format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
                        && installed(&path),
                    "Engine platform mismatch or executable missing."
                );
                ensure!(
                    !game.engines.iter().any(|e| &e.name == name),
                    "This version already exists."
                );
                game.engines.push(Engine {
                    name: name.clone(),
                    package_root: s.package_root(home)?,
                    #[cfg(target_os = "macos")]
                    mode: if portable::browser(&path) {
                        engines::Mode::External
                    } else if path.ends_with("sa_modern.app/Contents/MacOS/gtasa-pc") {
                        engines::Mode::Modern
                    } else {
                        engines::Mode::Data
                    },
                    exe: path,
                    ..Default::default()
                });
                game.active = game.engines.len();
            }
        }
        if i == self.db.games.len() {
            self.db.games.push(game)
        } else {
            self.db.games[i] = game
        }
        self.selected = i;
        self.tiles.remove(&i);
        self.covers.remove(&i);
        self.cloud = Default::default();
        self.db.save(&self.path)
    }
}

// A version describes what is in the inventory. Its link is independent of
// verification and never authorizes an operation on the local installation.
pub(crate) fn version_summary(
    ui: &mut Ui,
    s: &Snapshot,
    status: &str,
    linked: bool,
    actions: impl FnOnce(&mut Ui),
) {
    use cinema::face;
    let id = &s.listed_id;
    let key = ui.make_persistent_id(("browse-version", id));
    let mut open = ui.data(|m| m.get_temp::<bool>(key).unwrap_or(false));
    let accent = if linked { LIME } else { MUTED };
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing = vec2(9., 5.);
        ui.spacing_mut().button_padding = vec2(8., 4.);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(if linked { '\u{e184}' } else { '\u{e1aa}' }.to_string())
                    .font(face("icons", 19.))
                    .color(accent),
            );
            ui.label(
                RichText::new(status)
                    .color(if linked { LIME } else { INK })
                    .font(face("medium", 15.)),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(
                    RichText::new(crate::imports::component_size(s.size()))
                        .font(face("medium", 15.))
                        .color(INK),
                );
            });
        });
        ui.horizontal_wrapped(|ui| {
            let count = s.files().len();
            ui.colored_label(
                MUTED,
                format!("{count} {}", if count == 1 { "entry" } else { "entries" }),
            );
            if !s.platform.is_empty() {
                ui.colored_label(MUTED, "·");
                ui.colored_label(MUTED, arch::label(&s.platform));
            }
            ui.colored_label(MUTED, "·");
            let short = id.chars().take(10).collect::<String>();
            if ui
                .add(
                    Button::new(
                        RichText::new(format!("ID {short}"))
                            .monospace()
                            .size(12.)
                            .color(MUTED),
                    )
                    .frame(false),
                )
                .on_hover_text(format!("Copy version ID\n{id}"))
                .clicked()
            {
                ui.ctx().copy_text(id.clone());
            }
        });
        ui.horizontal_wrapped(|ui| {
            let label = if open {
                "Hide files"
            } else {
                "Browse files…"
            };
            if ui
                .add(Button::new(RichText::new(label).color(INK)).frame(false))
                .clicked()
            {
                open = !open;
                ui.data_mut(|m| m.insert_temp(key, open));
            }
            actions(ui);
        });
        if open {
            ui.add_space(3.);
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                ui.strong(&s.title);
                if let Kind::Runtime(build) = &s.kind {
                    ui.colored_label(
                        MUTED,
                        format!("Build {}", build.chars().take(12).collect::<String>()),
                    )
                    .on_hover_text(build);
                }
            });
            version_files(ui, s);
        }
    });
}

#[derive(Default, Clone)]
struct FileFilter {
    text: String,
    matches: std::sync::Arc<Vec<usize>>,
}
impl FileFilter {
    fn update(&mut self, s: &Snapshot) {
        let term = self.text.trim().to_lowercase();
        self.matches = std::sync::Arc::new(if term.is_empty() {
            Vec::new()
        } else {
            s.files()
                .iter()
                .enumerate()
                .filter_map(|(i, f)| f.path.to_lowercase().contains(&term).then_some(i))
                .collect()
        });
    }
}
fn version_files(ui: &mut Ui, s: &Snapshot) {
    let key = ui.make_persistent_id(("file-filter", &s.listed_id));
    let mut filter = ui.data(|m| m.get_temp::<FileFilter>(key).unwrap_or_default());
    let mut changed = false;
    if s.files().len() > 5 {
        ui.horizontal(|ui| {
            let w = (ui.available_width() - 80.).max(100.);
            changed = ui
                .add(
                    TextEdit::singleline(&mut filter.text)
                        .id_salt(key)
                        .desired_width(w)
                        .hint_text("Filter by name or path")
                        .margin(6.),
                )
                .changed();
            if !filter.text.is_empty() && ui.small_button("Clear").clicked() {
                filter.text.clear();
                changed = true;
            }
        });
    }
    if changed {
        filter.update(s);
        ui.data_mut(|m| m.insert_temp(key, filter.clone()));
    }
    let filtered = !filter.text.trim().is_empty();
    let count = if filtered {
        filter.matches.len()
    } else {
        s.files().len()
    };
    if count == 0 {
        ui.colored_label(
            MUTED,
            if filtered {
                "No matching files or folders."
            } else {
                "This version is empty."
            },
        );
        return;
    }
    if filtered {
        ui.colored_label(MUTED, format!("{count} of {} entries", s.files().len()));
    }
    let mut area = ScrollArea::vertical()
        .id_salt(key.with("scroll"))
        .max_height(228.)
        .auto_shrink([false, true]);
    if changed {
        area = area.vertical_scroll_offset(0.);
    }
    ui.spacing_mut().item_spacing.y = 0.;
    area.show_rows(ui, 30., count, |ui, range| {
        for n in range {
            let f = &s.files()[if filtered { filter.matches[n] } else { n }];
            let (r, res) = ui.allocate_exact_size(vec2(ui.available_width(), 30.), Sense::hover());
            let p = ui.painter();
            if res.hovered() || n % 2 == 0 {
                p.rect_filled(
                    r,
                    4.,
                    Color32::from_white_alpha(if res.hovered() { 16 } else { 6 }),
                );
            }
            let size = if f.dir {
                "Folder".into()
            } else if f.link.is_some() {
                "Link".into()
            } else {
                crate::imports::component_size(f.size)
            };
            p.text(
                r.right_center() - vec2(10., 0.),
                Align2::RIGHT_CENTER,
                size,
                cinema::face("medium", 13.),
                MUTED,
            );
            let (base, name) = f.path.rsplit_once('/').unwrap_or(("", &f.path));
            let mut job = text::LayoutJob::default();
            job.append(
                name,
                0.,
                TextFormat::simple(cinema::face("medium", 13.), INK),
            );
            if !base.is_empty() {
                job.append(
                    base,
                    12.,
                    TextFormat::simple(cinema::face("medium", 12.), MUTED),
                );
            }
            job.wrap.max_width = (r.width() - 111.).max(1.);
            job.wrap.max_rows = 1;
            let gal = p.layout_job(job);
            p.galley(r.left_center() + vec2(10., -gal.size().y / 2.), gal, INK);
            res.on_hover_text(&f.path);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn version_browser_filter_and_compact_layout() -> Result<()> {
        let ctx = Context::default();
        cinema::skin(&ctx);
        let mut s: Snapshot = serde_json::from_value(serde_json::json!({
            "schema":1,"title":"Example","kind":"Data","platform":"macos-aarch64","entry":"Game",
            "files":(0..40).map(|n|serde_json::json!({"path":format!("Game/Very long folder name/asset-{n}.bin"),"size":20,"dir":false,"executable":false})).collect::<Vec<_>>(),
            "blocks":[],"block_size":1024
        }))?;
        s.listed_id = s.id()?;
        let mut filter = FileFilter::default();
        for (term, count) in [(" ASSET-10 ", 1), ("FOLDER", 40), ("missing", 0)] {
            filter.text = term.into();
            filter.update(&s);
            assert_eq!(filter.matches.len(), count);
        }
        for w in [350., 550., 980.] {
            let output = ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(w, 750.))),
                    ..Default::default()
                },
                |ctx| {
                    CentralPanel::default().show(ctx, |ui| {
                        let width = ui.available_width();
                        let key = ui.make_persistent_id(("browse-version", &s.listed_id));
                        ui.data_mut(|m| m.insert_temp(key, true));
                        version_summary(ui, &s, "Linked version", true, |ui| {
                            let _ = ui.button("Verify");
                        });
                        let mut second = s.clone();
                        second.listed_id = "d".repeat(64);
                        version_summary(ui, &second, "Title match", false, |_| {});
                        assert!(ui.min_rect().width() <= width + 1.);
                    });
                },
            );
            let labels = output
                .shapes
                .iter()
                .filter_map(|item| {
                    if let Shape::Text(t) = &item.shape {
                        Some(t.galley.text())
                    } else {
                        None
                    }
                })
                .collect::<Vec<_>>();
            assert!(labels.contains(&"Hide files") && labels.contains(&"Browse files…"));
            assert!(labels.iter().any(|t| t.contains("asset-0.bin")));
            assert!(!labels.iter().any(|t| t.contains("asset-39.bin")));
        }
        Ok(())
    }
    #[test]
    #[ignore = "isolated encrypted separate restore"]
    fn separate_copy_protects_live_game_and_existing_destination() -> Result<()> {
        ensure!(
            std::env::var("LK_DISPOSABLE").as_deref() == Ok("yes"),
            "Disposable vault required"
        );
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let home = root.join("Profile");
        let data = root.join("Original");
        let dest = root.join("Restored");
        for folder in [&home, &data, &dest] {
            fs::create_dir(folder)?;
        }
        fs::write(data.join("world"), "prior")?;
        let ctx = Context::default();
        let db = Library {
            remote: "separatefixture".into(),
            bin: "rclone".into(),
            games: vec![Game {
                title: "Example".into(),
                data: data.clone(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut app = App::new(&ctx, home.join("library.json"), db);
        let snap = Snapshot::backup(&data, "Example".into(), Kind::Data, &data, &app.db.vault())?;
        fs::write(data.join("world"), "live")?;
        let before = serde_json::to_vec(&app.db)?;
        assert!(app.restore_separate(snap.clone(), data.clone()).is_err());
        assert!(app.restore_separate(snap.clone(), home).is_err());
        let restored = snap.path(&dest)?.join("world");
        for attempt in 0..2 {
            app.restore_separate(snap.clone(), dest.clone())?;
            let outcome = app
                .pending
                .take()
                .unwrap()
                .recv_timeout(std::time::Duration::from_secs(20))?;
            if attempt == 0 {
                assert!(matches!(outcome?, Task::SeparateCopy(_)));
                assert_eq!(fs::read_to_string(&restored)?, "prior");
                fs::write(&restored, "edited")?;
            } else {
                assert!(outcome.is_err());
                assert_eq!(fs::read_to_string(&restored)?, "edited");
            }
            assert_eq!(fs::read_to_string(data.join("world"))?, "live");
            assert_eq!(before, serde_json::to_vec(&app.db)?);
        }
        Ok(())
    }
    #[test]
    #[ignore = "requires two disposable crypt remotes"]
    fn scheduled_multiple_destinations() -> Result<()> {
        ensure!(
            std::env::var("LK_DISPOSABLE").as_deref() == Ok("yes"),
            "Disposable fixtures required"
        );
        let tmp = tempfile::tempdir()?;
        let package = tmp.path().join("Engine");
        fs::create_dir(&package)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::write(package.join("engine"), b"#!/bin/sh\nset -eu\ntest \"$(cat scene)\" = 'scheduled fixture content'\ntest \"$(cat \"$(dirname \"$0\")/companion\")\" = 'package file'\n")?;
            fs::set_permissions(package.join("engine"), fs::Permissions::from_mode(0o755))?;
        }
        #[cfg(not(unix))]
        fs::write(package.join("engine"), b"engine fixture")?;
        fs::write(package.join("companion"), b"package file")?;
        let game = Game {
            engines: vec![Engine {
                name: "Fixture engine".into(),
                exe: package.join("engine"),
                package_root: package,
                ..Default::default()
            }],
            title: "Scheduled fixture".into(),
            data: tmp.path().join("Game"),
            art: tmp.path().join("poster.png"),
            ..Default::default()
        };
        fs::create_dir(&game.data)?;
        fs::write(game.data.join("scene"), b"scheduled fixture content")?;
        fs::write(&game.art, b"illustration")?;
        let plans = ["testcrypt", "secondcrypt"]
            .into_iter()
            .flat_map(|name| sources(&game, name))
            .map(|source| Plan {
                source,
                next: 0,
                verified: 0,
                paused: false,
            })
            .collect();
        let db = Library {
            games: vec![game],
            remote: "secondcrypt".into(),
            bin: "rclone".into(),
            plans,
            per_engine: true,
            ..Default::default()
        };
        let ctx = Context::default();
        let path = tmp.path().join("App/library.json");
        db.save(&path)?;
        let mut app = App::new(&ctx, path.clone(), Library::load(&path)?);
        for p in &mut app.db.plans {
            p.paused = true;
        }
        app.scheduled(&ctx);
        assert!(app.pending.is_none());
        for p in &mut app.db.plans {
            p.paused = false;
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(40);
        for completed in 1..=6 {
            app.scheduled(&ctx);
            ensure!(app.pending.is_some(), "Schedule skipped");
            while app.pending.is_some() {
                ensure!(std::time::Instant::now() < deadline, "Job timed out");
                app.poll(&ctx);
                std::thread::sleep(Duration::from_millis(15));
            }
            ensure!(app.notice.is_empty(), "{}", app.notice);
            assert_eq!(
                Library::load(&path)?
                    .plans
                    .iter()
                    .filter(|p| p.verified > 0 && p.next > now())
                    .count(),
                completed
            );
        }
        app.scheduled(&ctx);
        assert!(app.pending.is_none());
        assert!(
            Library::load(&path)?
                .plans
                .iter()
                .all(|p| p.verified > 0 && p.next > now())
        );
        assert_eq!(app.snapshots.len(), 3);
        for name in ["testcrypt", "secondcrypt"] {
            let v = Vault {
                bin: "rclone".into(),
                name: name.into(),
            };
            let items = collection::list(&v)?;
            assert_eq!(
                items
                    .iter()
                    .filter(|s| s.title == "Scheduled fixture")
                    .count(),
                3
            );
        }
        drop(app);
        for d in ["Engine", "Game", "App"] {
            fs::remove_dir_all(tmp.path().join(d))?;
        }
        fs::remove_file(tmp.path().join("poster.png"))?;
        let new_home = tmp.path().join("New");
        let dest = new_home.join("library.json");
        let mut fresh = App::new(
            &ctx,
            dest.clone(),
            Library {
                bin: "rclone".into(),
                remote: "secondcrypt".into(),
                per_engine: true,
                ..Default::default()
            },
        );
        fresh.snapshots = collection::list(&fresh.db.vault())?;
        for i in 0..fresh.snapshots.len() {
            fresh.snapshots[i].install(&new_home, &fresh.db.vault())?;
            fresh.attach(i, &new_home)?;
        }
        let restored = Library::load(&dest)?;
        assert_eq!(restored.games.len(), 1);
        #[cfg(unix)]
        {
            let (mut child, _) = restored.games[0].launch_child()?;
            assert!(child.wait()?.success());
        }
        assert_eq!(
            fs::read(restored.games[0].engines[0].exe.with_file_name("companion"))?,
            b"package file"
        );
        assert_eq!(
            fs::read(restored.games[0].data.join("scene"))?,
            b"scheduled fixture content"
        );
        assert_eq!(fs::read(&restored.games[0].art)?, b"illustration");
        Ok(())
    }
}
