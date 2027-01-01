use super::*;
use recovery::now;

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    scope: String,
    next: u64,
    check: String,
    due: u64,
}
#[derive(Default)]
pub struct Panel {
    vault: String,
    keys: Vec<String>,
    target: String,
    keep: usize,
    pass: String,
    repeat: String,
    unlock: bool,
}
pub enum Event {
    Keys(Vec<String>, String),
    Restored(Vec<Game>),
    Checked(String, bool),
    Created(String),
    Done(String),
    ModCopy,
}
fn confirm(title: &str, message: &str) -> bool {
    rfd::MessageDialog::new()
        .set_title(title)
        .set_description(message)
        .set_buttons(rfd::MessageButtons::YesNo)
        .show()
        == rfd::MessageDialogResult::Yes
}
fn date(key: &str) -> String {
    key.get(..13)
        .and_then(|v| v.parse().ok())
        .and_then(chrono::DateTime::from_timestamp_millis)
        .map(|v| v.format("%Y-%m-%d   %H:%M UTC").to_string())
        .unwrap_or_default()
}
impl App {
    fn recovery_games(&self) -> Vec<Game> {
        self.db
            .games
            .iter()
            .filter(|g| g.sync_vault.is_empty() || self.live.vault.as_ref() == Some(&g.sync_vault))
            .cloned()
            .collect()
    }
    fn recovery_scope(&self) -> String {
        let mut scope = self.recovery_games();
        for g in &mut scope {
            g.auto_data_scope.clear();
            g.data_checked.clear();
            g.history = Default::default();
            g.sync_assets.clear();
            g.previous_engines.clear();
            g.sync_launch.clear();
            g.servers = Default::default();
            g.favorite = false;
            g.info = Default::default();
        }
        serde_json::to_vec(&(&self.db.remote, &scope))
            .ok()
            .and_then(|b| vault::digest(&b[..]).ok())
            .unwrap_or_default()
    }
    pub fn recovery_event(&mut self, event: Event) -> Result<String> {
        match event {
            Event::Keys(keys, msg) => {
                self.recovery.keys = keys;
                Ok(msg)
            }
            Event::ModCopy => Ok("Mod copy restored. Use Copy path to locate the files.".into()),
            Event::Done(msg) => {
                self.db.index_engines();
                self.db.choose_native(&self.rules.book);
                self.db.save(&self.path)?;
                Ok(msg)
            }
            Event::Created(key) => {
                if !self.db.recovery.scope.is_empty()
                    && self.db.recovery.scope == self.recovery_scope()
                {
                    self.db.recovery.next = now() + 86400;
                    self.db.save(&self.path)?;
                }
                if self.recovery.vault != self.db.remote {
                    self.recovery.keys.clear();
                    self.recovery.target.clear();
                }
                self.recovery.vault = self.db.remote.clone();
                self.recovery.keys.insert(0, key);
                self.recovery.keys.sort_unstable();
                self.recovery.keys.dedup();
                self.recovery.keys.reverse();
                Ok("Recovery point created and verified.".into())
            }
            Event::Checked(key, scheduled) => {
                if self.db.recovery.check == self.db.remote && scheduled {
                    self.db.recovery.due = now() + 7 * 86400;
                    self.db.save(&self.path)?;
                }
                Ok(format!(
                    "Verified all components in the {} recovery point.",
                    date(&key)
                ))
            }
            Event::Restored(games) => {
                let old = self.db.games.len();
                let previous_receipts = self.db.receipts.len();
                for mut g in games {
                    let title = g.title.clone();
                    let mut n = 1;
                    while self.db.games.iter().any(|e| e.title == g.title) {
                        g.title = format!("{title} (restored {n})");
                        n += 1;
                    }
                    if !g.install_id.is_empty() {
                        let private = self
                            .path
                            .parent()
                            .unwrap()
                            .join("Games")
                            .join(&g.install_id);
                        let mut local = g.clone();
                        local.mods_remote = self.db.remote.clone();
                        for m in &mut local.mod_library.packages {
                            m.remote = self.db.remote.clone();
                        }
                        for source in imports::components(&local, &self.db.remote) {
                            if let Some(id) =
                                recovery::managed_id(&private, &source.path).map(str::to_owned)
                            {
                                self.db.receipts.push(imports::Receipt {
                                    game_id: g.install_id.clone(),
                                    source,
                                    id,
                                });
                            }
                        }
                    }
                    self.db.games.push(g);
                }
                self.db.index_engines();
                self.db.choose_native(&self.rules.book);
                if let Err(e) = self.db.save(&self.path) {
                    self.db.games.truncate(old);
                    self.db.receipts.truncate(previous_receipts);
                    return Err(e);
                }
                self.selected = old;
                self.tab = 0;
                Ok(format!(
                    "Restored {} games. Review engine arguments and save folders before enabling sync.",
                    self.db.games.len() - old
                ))
            }
        }
    }
    fn capture_point(&mut self) {
        let games = self.recovery_games();
        let home = self.path.parent().unwrap().to_owned();
        self.start(
            "Backing up the library and verifying components",
            move |v| {
                Ok(Task::Recovery(Event::Created(recovery::capture(
                    &v, &home, games,
                )?)))
            },
        );
    }
    pub fn recovery_poll(&mut self, ctx: &Context) {
        let settings = &self.db.recovery;
        if settings.scope.is_empty() && settings.check.is_empty() {
            return;
        }
        ctx.request_repaint_after(Duration::from_secs(60));
        if self.importing()
            || self.pending.is_some()
            || self.cloud.engaged()
            || self.manager.is_some()
            || self.edit.is_some()
            || self.cloud.dialog.is_some()
        {
            return;
        }
        if !settings.scope.is_empty()
            && settings.next <= now()
            && settings.scope == self.recovery_scope()
        {
            self.db.recovery.next = now() + 3600;
            self.save();
            self.capture_point();
            ctx.request_repaint();
        } else if !settings.check.is_empty()
            && settings.check == self.db.remote
            && settings.due <= now()
        {
            self.db.recovery.due = now() + 3600;
            self.save();
            self.start("Checking the latest recovery point", |v| {
                let key = recovery::list(&v)?
                    .into_iter()
                    .next()
                    .context("Create a recovery point first")?;
                recovery::verify(&v, &key)?;
                Ok(Task::Recovery(Event::Checked(key, true)))
            });
            ctx.request_repaint();
        }
    }
    pub fn recovery_ui(&mut self, ui: &mut Ui, ready: bool) {
        if self.recovery.vault != self.db.remote {
            self.recovery.vault = self.db.remote.clone();
            self.recovery.keys.clear();
            self.recovery.target.clear();
        }
        ui.scope(|ui| {
            ui.label("Save library settings, launch arguments, game folders, engines, artwork and enabled saves.");
            ui.label("Review hidden files and linked folders before uploading.");
            ui.add_enabled_ui(ready, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let create=cinema::primary("Create recovery point");
                    if ui.add_enabled(!self.db.games.is_empty(),create).clicked() && self.approve_capture() {
                        self.save();
                        self.capture_point();
                    }
                    if ui.button("Browse points").clicked() {
                        self.start("Reading recovery points", |v| {
                            let keys=recovery::list(&v)?;
                            let msg=format!("{} recovery points found",keys.len());
                            Ok(Task::Recovery(Event::Keys(keys,msg)))
                        });
                    }
                });
                self.schedule_controls(ui);
                if !self.recovery.keys.is_empty() {self.point_controls(ui)}
            });
            ui.separator();
            self.kit_ui(ui);
        });
    }
    fn schedule_controls(&mut self, ui: &mut Ui) {
        let scope = self.recovery_scope();
        let mut enabled = !self.db.recovery.scope.is_empty() && self.db.recovery.scope == scope;
        if !enabled && !self.db.recovery.scope.is_empty() {
            ui.label("Daily recovery paused after a library or vault change.");
            if ui.small_button("Forget previous schedule").clicked() {
                self.db.recovery.scope.clear();
                self.save()
            }
        }
        let daily = Checkbox::new(&mut enabled, "Create daily while idle");
        if ui.add_enabled(!self.db.games.is_empty(), daily).changed()
            && (!enabled || self.approve_capture())
        {
            self.db.recovery.scope = if enabled { scope } else { String::new() };
            self.db.recovery.next = 0;
            self.save();
        }
        let mut weekly = self.db.recovery.check == self.db.remote && !self.db.remote.is_empty();
        if ui
            .checkbox(&mut weekly, "Read back and verify the latest point weekly")
            .changed()
        {
            self.db.recovery.check = if weekly {
                self.db.remote.clone()
            } else {
                String::new()
            };
            self.db.recovery.due = 0;
            self.save();
        }
    }
    fn approve_capture(&self) -> bool {
        confirm(
            "Back up this library?",
            &format!(
                "Send all {} games, linked launchers and engine packages, all linked mod folders, hidden files in game and mod folders, launch arguments, artwork and enabled save files to {}? Standalone executables may require additional companion files. Attached archives use separate backups.",
                self.recovery_games().len(),
                self.db.remote
            ),
        )
    }
    fn point_controls(&mut self, ui: &mut Ui) {
        let keys = self.recovery.keys.clone();
        ui.horizontal_wrapped(|ui| {
            ui.label("Replica vault");
            ComboBox::from_id_salt("replica")
                .selected_text(if self.recovery.target.is_empty() {
                    "Choose another remote"
                } else {
                    &self.recovery.target
                })
                .show_ui(ui, |ui| {
                    for r in self
                        .remotes
                        .iter()
                        .filter(|r| r.allowed() && r.name != self.db.remote)
                    {
                        ui.selectable_value(&mut self.recovery.target, r.name.clone(), &r.name);
                    }
                });
        });
        ui.label(
            "Restore light downloads artwork and saves. Install games from the library as needed.",
        );
        ScrollArea::vertical()
            .id_salt("points")
            .max_height(215.)
            .show(ui, |ui| {
                for k in &keys {
                    ui.separator();
                    ui.label(RichText::new(format!("{}  ·  {}", date(k), &k[14..22])).color(LIME));
                    ui.horizontal_wrapped(|ui| self.point_actions(ui, k));
                }
            });
        if keys.len() > 1 {
            let mut keep = self.recovery.keep;
            if keep == 0 {
                keep = 10
            }
            ui.horizontal_wrapped(|ui| {
                ui.label("Keep latest");
                ui.add(DragValue::new(&mut keep).range(1..=10000));
                self.recovery.keep = keep;
                let trim = Button::new("Remove older points…");
                if ui.add_enabled(keys.len() > keep, trim).clicked() {
                    self.prune(keys, keep);
                }
            });
        }
    }
    fn prune(&mut self, keys: Vec<String>, keep: usize) {
        let prompt = format!(
            "Remove {} older records from {} after verifying the latest one? This cannot be undone. Shared components are retained.",
            keys.len() - keep,
            self.db.remote
        );
        if confirm("Delete older recovery records?", &prompt) {
            self.start("Checking latest point before cleanup", move |v| {
                let removed = recovery::trim(&v, &keys, keep)?;
                let msg = format!("Removed {removed} recovery records.");
                Ok(Task::Recovery(Event::Keys(recovery::list(&v)?, msg)))
            });
        }
    }
    fn point_actions(&mut self, ui: &mut Ui, k: &str) {
        if ui.button("Verify").clicked() {
            let key = k.to_owned();
            self.start("Verifying recovery point", move |v| {
                recovery::verify(&v, &key)?;
                Ok(Task::Recovery(Event::Checked(key, false)))
            });
        }
        for (button, light) in [("Restore light", true), ("Restore all", false)] {
            if ui.button(button).clicked() {
                self.restore_point(k.to_owned(), light);
            }
        }
        if ui
            .add_enabled(!self.recovery.target.is_empty(), Button::new("Replicate"))
            .clicked()
        {
            let key = k.to_owned();
            let name = self.recovery.target.clone();
            if confirm(
                "Create verified replica?",
                &format!("Copy this point and its files to {name}?"),
            ) {
                self.start("Copying and verifying recovery point", move |v| {
                    let other = Vault {
                        bin: v.bin.clone(),
                        name,
                    };
                    recovery::replicate(&v, &other, &key)?;
                    Ok(Task::Recovery(Event::Done("Replica verified.".into())))
                });
            }
        }
    }
    fn restore_point(&mut self, key: String, light: bool) {
        let message = "Only restore sources you trust. Review launch arguments before playing. Existing entries are kept and sync stays off.";
        if confirm("Restore a trusted library?", message) {
            let home = self.path.parent().unwrap().to_owned();
            self.start("Restoring library", move |v| {
                let games = recovery::restore(&v, &key, &home, light)?;
                Ok(Task::Recovery(Event::Restored(games)))
            });
        }
    }
    fn kit_ui(&mut self, ui: &mut Ui) {
        ui.collapsing("Offline rclone key kit",|ui|{
            let p=&mut self.recovery;
            ui.horizontal(|ui|{
                ui.selectable_value(&mut p.unlock,false,"Create kit");
                ui.selectable_value(&mut p.unlock,true,"Recover config");
            });
            ui.label("Includes the entire selected rclone config and its credentials.");
            ui.label("Keep the kit and passphrase separately. External keys and any config password are still required.");
            ui.add(TextEdit::singleline(&mut p.pass).password(true).hint_text("Unique passphrase · 14+ characters"));
            if !p.unlock {
                ui.add(TextEdit::singleline(&mut p.repeat).password(true).hint_text("Repeat passphrase"));
            }
            let export=!p.unlock;
            let ready=p.pass.chars().count()>=14 && (!export||p.pass==p.repeat);
            let text=if export{"Choose config to encrypt…"}else{"Decrypt kit to new file…"};
            if ui.add_enabled(ready,Button::new(text)).clicked(){self.process_kit(export)}
        });
    }
    fn process_kit(&mut self, export: bool) {
        let name = if export {
            "LudoKeep-rclone.age"
        } else {
            "rclone-recovered.conf"
        };
        if let Some(input) = rfd::FileDialog::new().pick_file()
            && let Some(output) = rfd::FileDialog::new().set_file_name(name).save_file()
        {
            let pass = std::mem::take(&mut self.recovery.pass);
            self.recovery.repeat.clear();
            self.start("Processing offline key kit", move |_| {
                key_kit::process(&input, &output, pass, export)?;
                let msg = if export {
                    "Encrypted kit created and checked."
                } else {
                    "Config recovered. Keep it private and review before using."
                };
                Ok(Task::Recovery(Event::Done(msg.into())))
            });
        }
    }
}

#[cfg(test)]
pub fn exercise_schedule(path: &Path) -> Result<String> {
    let ctx = Context::default();
    let mut app = App::new(&ctx, path.into(), Library::load(path)?);
    app.db.bin = "rclone".into();
    app.db.recovery.scope = app.recovery_scope();
    app.db.games[0].data_checked = "volatile".into();
    assert_eq!(app.db.recovery.scope, app.recovery_scope());
    app.db.games[0].data_checked.clear();
    app.db.games[0].history.last += 1;
    assert_eq!(app.db.recovery.scope, app.recovery_scope());
    app.db.games[0].history.last -= 1;
    let remote = app.db.remote.clone();
    app.db.remote = "different".into();
    app.recovery_poll(&ctx);
    assert!(app.pending.is_none());
    app.db.remote = remote.clone();
    app.db.games[0].title.push('!');
    app.recovery_poll(&ctx);
    assert!(app.pending.is_none());
    app.db.games[0].title.pop();
    app.db.recovery.check = remote;
    let deadline = std::time::Instant::now() + Duration::from_secs(45);
    for _ in 0..2 {
        app.recovery_poll(&ctx);
        ensure!(app.pending.is_some(), "Expected scheduled task");
        while app.pending.is_some() {
            ensure!(
                std::time::Instant::now() < deadline,
                "Scheduled task timed out"
            );
            std::thread::sleep(Duration::from_millis(25));
            app.poll(&ctx)
        }
    }
    let db = Library::load(path)?;
    ensure!(
        db.recovery.next > now() + 80000 && db.recovery.due > now() + 600000,
        "Schedule did not advance: {}",
        app.notice
    );
    app.recovery_poll(&ctx);
    ensure!(app.pending.is_none(), "Scheduled twice");
    app.recovery.keys.pop().context("No scheduled point")
}
