//! Selective restore from an immutable recovery point. Keep local paths,
//! launcher arguments and sync authority out of the portable settings.
use super::*;

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Binding {
    vault: String,
    game: String,
    title: String,
    data: Option<String>,
}

impl Binding {
    pub(super) fn for_game<'a>(g: &Game, picked: impl Iterator<Item = &'a Snapshot>) -> Self {
        Self {
            vault: g.sync_vault.clone(),
            game: g.sync_id.clone(),
            title: g.title.clone(),
            data: picked
                .filter(|s| matches!(s.kind, Kind::Data | Kind::Launcher))
                .min_by_key(|s| s.kind != Kind::Data)
                .map(|s| s.listed_id.clone()),
        }
    }

    fn matches(&self, g: &Game, refs: &[String]) -> bool {
        if !g.sync_vault.is_empty() || !g.sync_id.is_empty() {
            !self.game.is_empty()
                && !self.vault.is_empty()
                && g.sync_vault == self.vault
                && g.sync_id == self.game
        } else {
            // Legacy points have no game IDs. Never guess from just a title.
            g.title == self.title && self.data.as_ref().is_some_and(|id| refs.contains(id))
        }
    }

    fn read(&self, v: &Vault, key: &str) -> Result<(Game, Vec<String>)> {
        if !self.vault.is_empty() {
            sync_stage::require_identity(v, &self.vault)?;
        }
        let mut games = recovery::point_games(v, key)?.filter(|(g, refs)| self.matches(g, refs));
        let (g, refs) = games
            .next()
            .context("This recovery point has no matching game.")?;
        ensure!(
            games.next().is_none(),
            "Multiple matches in this recovery point."
        );
        ensure!(g.active <= g.engines.len(), "Invalid engine preference");
        Ok((g, refs))
    }
}

#[derive(Default, Clone, Serialize, Deserialize)]
struct Picks {
    details: bool,
    history: bool,
    engine: bool,
    save: bool,
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Selection {
    binding: Binding,
    key: String,
    picks: Picks,
    save_id: Option<String>,
}

pub(crate) struct Verified {
    source: Game,
    picks: Picks,
    pub(crate) save: Option<Snapshot>,
}

// Preference and profile indices belong to the source machine. Match engines
// by their verified component identity before resolving a destination index.
fn same_engine(source: &Engine, kind: &Kind) -> bool {
    match kind {
        Kind::Runtime(id) => !id.is_empty() && source.shared_id == *id,
        Kind::Engine(name) => source.shared_id.is_empty() && source.name == *name,
        _ => false,
    }
}

fn target(game: &Game, old: &Game) -> Option<usize> {
    if old.active == 0 {
        return Some(0);
    }
    let source = old.selected_engine()?;
    let mut found = game.engines.iter().enumerate().filter(|(_, e)| {
        if source.shared_id.is_empty() {
            e.shared_id.is_empty() && e.name == source.name
        } else {
            e.shared_id == source.shared_id
        }
    });
    let i = found.next()?.0;
    found.next().is_none().then_some(i + 1)
}

fn save_snapshot(v: &Vault, id: &str, g: &Game) -> Result<Snapshot> {
    let mut s = recovery::snapshot(v, &v.root()?, id)?;
    ensure!(
        s.kind == Kind::Profile(g.active) && s.title == g.title && !g.server(),
        "The save belongs to another game or engine"
    );
    ensure!(
        s.files()
            .iter()
            .all(|f| !f.executable && f.link.is_none() && saves::safe(&f.path))
            && s.path(Path::new(""))? == s.package_root(Path::new(""))?
            && s.files()
                .first()
                .is_some_and(|f| f.dir && f.path == "Saves"),
        "Invalid save copy"
    );
    s.listed_id = id.to_owned();
    Ok(s)
}

impl Selection {
    pub(crate) fn verify(self, v: &Vault, g: &Game, selected: &[Snapshot]) -> Result<Verified> {
        ensure!(
            self.binding == Binding::for_game(g, selected.iter()),
            "Review the changed game selection"
        );
        let (source, refs) = self.binding.read(v, &self.key)?;
        if self.picks.engine || (self.picks.save && source.active != 0) {
            let old = source
                .selected_engine()
                .context("Missing preferred engine")?;
            ensure!(
                selected
                    .iter()
                    .any(|s| same_engine(old, &s.kind) && refs.contains(&s.listed_id)),
                "Select the matching engine or clear its settings"
            );
        }
        let save = if self.picks.save {
            let id = self.save_id.context("Choose a save copy")?;
            ensure!(
                refs.contains(&id),
                "Save copy is outside this recovery point"
            );
            let s = save_snapshot(v, &id, &source)?;
            if let Some(index) = target(g, &source) {
                ensure!(
                    g.profiles()
                        .nth(index)
                        .is_some_and(saves::Profile::can_restore_copy),
                    "A local save profile already exists"
                );
            }
            Some(s)
        } else {
            None
        };
        Ok(Verified {
            source,
            picks: self.picks,
            save,
        })
    }
}

impl Verified {
    pub(crate) fn apply(self, g: &mut Game, home: &Path) -> Result<()> {
        let old = self.source;
        if self.picks.engine || self.picks.save {
            let index = target(g, &old).context("Could not resolve the selected engine")?;
            if self.picks.engine {
                ensure!(
                    index > 0 && g.engines[index - 1].visible(false),
                    "Preferred engine is unavailable"
                );
                g.active = index;
            }
            if let Some(s) = self.save {
                let dest = if index == 0 {
                    &mut g.saves
                } else {
                    &mut g.engines[index - 1].saves
                };
                ensure!(
                    dest.can_restore_copy(),
                    "A local save profile already exists"
                );
                let mut copy = old.profile().clone();
                copy.folders = Default::default();
                copy.folders[saves::PLATFORM] = s
                    .path(home)?
                    .to_str()
                    .context("Invalid save copy path")?
                    .to_owned();
                copy.approved_remote.clear();
                copy.enabled = false;
                copy.minutes = copy.minutes.clamp(1, 60);
                copy.validate()?;
                *dest = copy;
            }
        }
        if self.picks.details {
            let from = old.info;
            let to = &mut g.info;
            // No remote artwork paths, auto-lookup flags or cached image keys.
            for (field, value) in [
                (&mut to.developer, from.developer),
                (&mut to.publisher, from.publisher),
                (&mut to.genres, from.genres),
                (&mut to.release, from.release),
                (&mut to.description, from.description),
                (&mut to.collections, from.collections),
                (&mut to.tags, from.tags),
            ] {
                if field.is_empty() && value.len() <= 64 * 1024 {
                    *field = value;
                }
            }
            if to.steam_id.is_empty() && from.steam_id.parse::<u32>().is_ok_and(|n| n > 0) {
                to.steam_id = from.steam_id;
            }
        }
        if self.picks.history && empty_history(g) {
            g.history = old.history;
            g.history.recent.truncate(30);
        }
        Ok(())
    }
}
fn empty_history(g: &Game) -> bool {
    g.history.sessions == 0
        && g.history.millis == 0
        && g.history.last == 0
        && g.history.recent.is_empty()
}

struct Preview {
    key: String,
    game: Game,
    engine: Option<String>,
    save: Option<(String, u64)>,
    partial: bool,
    picks: Picks,
}
impl Preview {
    fn read(
        v: &Vault,
        binding: &Binding,
        key: String,
        known: BTreeMap<String, Kind>,
    ) -> Result<Self> {
        let (game, refs) = binding.read(v, &key)?;
        let engine = game.selected_engine().and_then(|e| {
            refs.iter()
                .find(|id| known.get(*id).is_some_and(|kind| same_engine(e, kind)))
                .cloned()
        });
        // The normal inventory excludes profiles, so only inspect descriptors
        // missing from that inventory, and only for this game.
        let mut save = None;
        let mut partial = false;
        if !game.profile().key.is_empty() && !game.server() {
            // Recovery capture appends profiles last. Bound the work even
            // when many legacy descriptors aren't in this device's catalog.
            let mut unknown = refs.iter().rev().filter(|id| {
                known
                    .get(*id)
                    .is_none_or(|kind| kind == &Kind::Profile(game.active))
            });
            for id in unknown.by_ref().take(64) {
                let snap = recovery::snapshot(v, &v.root()?, id)?;
                if snap.kind == Kind::Profile(game.active) {
                    ensure!(save.is_none(), "Multiple save copies for this profile");
                    save = Some((id.clone(), snap.size()));
                }
            }
            partial = unknown.next().is_some();
        }
        Ok(Self {
            key,
            game,
            engine,
            save,
            partial,
            picks: Default::default(),
        })
    }
}

enum Reply {
    Keys(Vec<String>),
    Preview(Box<Preview>),
}
#[derive(Default)]
pub(super) struct Panel {
    binding: Option<Binding>,
    pending: Option<mpsc::Receiver<Result<Reply>>>,
    keys: Option<Vec<String>>,
    preview: Option<Box<Preview>>,
    error: String,
}
fn date(key: &str) -> String {
    key.get(..13)
        .and_then(|s| s.parse().ok())
        .and_then(chrono::DateTime::from_timestamp_millis)
        .map(|time| {
            time.with_timezone(&chrono::Local)
                .format("%d %b %Y · %H:%M:%S")
                .to_string()
        })
        .unwrap_or_default()
}

impl Panel {
    pub(super) fn pending(&self) -> bool {
        self.pending.is_some()
    }
    pub(super) fn save_size(&self) -> u64 {
        self.preview
            .as_ref()
            .filter(|p| p.picks.save)
            .and_then(|p| p.save.as_ref())
            .map_or(0, |s| s.1)
    }

    pub(super) fn selection(&self) -> Option<Selection> {
        let p = self.preview.as_ref()?;
        (p.picks.details || p.picks.engine || p.picks.history || p.picks.save).then(|| Selection {
            binding: self.binding.clone().unwrap(),
            key: p.key.clone(),
            picks: p.picks.clone(),
            save_id: p.save.as_ref().map(|s| s.0.clone()),
        })
    }
    fn fetch(&mut self, ctx: &Context, f: impl FnOnce() -> Result<Reply> + Send + 'static) {
        let (tx, rx) = mpsc::channel();
        self.pending = Some(rx);
        self.preview = None;
        self.error.clear();
        let wake = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(f());
            wake.request_repaint();
        });
    }
    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        app: &App,
        g: &Game,
        binding: Binding,
        selected: &BTreeSet<String>,
    ) {
        if self.binding.as_ref() != Some(&binding) {
            *self = Self {
                binding: Some(binding.clone()),
                ..Default::default()
            };
        }
        if let Some(rx) = &self.pending {
            let reply = match rx.try_recv() {
                Err(mpsc::TryRecvError::Empty) => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Checking recovery points…");
                    });
                    return;
                }
                Err(_) => Err(anyhow::anyhow!("Recovery check interrupted.")),
                Ok(reply) => reply,
            };
            self.pending = None;
            match reply {
                Ok(Reply::Keys(keys)) => self.keys = Some(keys),
                Ok(Reply::Preview(p)) => self.preview = Some(p),
                Err(e) => self.error = e.to_string(),
            }
        }
        ui.add_space(6.);
        if self.keys.is_none() {
            if ui.button("Find settings in recovery points…").clicked() {
                let vault = app.db.vault();
                self.fetch(ui.ctx(), move || {
                    if !binding.vault.is_empty() {
                        sync_stage::require_identity(&vault, &binding.vault)?;
                    }
                    Ok(Reply::Keys(recovery::list(&vault)?))
                });
            }
        } else if let Some(keys) = &self.keys {
            if keys.is_empty() {
                ui.colored_label(MUTED, "No recovery points in this library.");
                return;
            }
            let mut choose = None;
            ui.strong("Game settings");
            ComboBox::from_id_salt("recovery-point")
                .width(230.)
                .selected_text(
                    self.preview
                        .as_ref()
                        .map(|p| date(&p.key))
                        .unwrap_or_else(|| "Choose a recovery point".into()),
                )
                .show_ui(ui, |ui| {
                    for key in keys {
                        if ui
                            .selectable_label(
                                self.preview.as_ref().is_some_and(|p| p.key == *key),
                                date(key),
                            )
                            .clicked()
                        {
                            choose = Some(key.clone());
                        }
                    }
                });
            if let Some(key) = choose {
                let known = app
                    .snapshots
                    .iter()
                    .map(|s| (s.listed_id.clone(), s.kind.clone()))
                    .collect();
                let vault = app.db.vault();
                self.fetch(ui.ctx(), move || {
                    Ok(Reply::Preview(Box::new(Preview::read(
                        &vault, &binding, key, known,
                    )?)))
                });
            }
        }
        if !self.error.is_empty() {
            ui.colored_label(Color32::GOLD, &self.error);
        }
        if let Some(p) = &mut self.preview {
            ui.checkbox(
                &mut p.picks.details,
                "Fill missing game details, tags and collections",
            );
            if p.game.history.sessions > 0 && empty_history(g) {
                ui.checkbox(
                    &mut p.picks.history,
                    format!(
                        "Play history · {}",
                        metadata::duration(p.game.history.millis)
                    ),
                );
            } else {
                p.picks.history = false;
            }
            let matched = p.engine.as_ref().is_some_and(|id| selected.contains(id));
            if matched && let Some(e) = p.game.selected_engine() {
                ui.checkbox(&mut p.picks.engine, format!("Prefer {}", e.name));
            } else {
                p.picks.engine = false;
                if p.engine.is_some() {
                    ui.colored_label(MUTED, "Choose the matching engine above for its settings.");
                }
            }
            if let Some((_, n)) = p.save.as_ref()
                && (matched || p.game.active == 0)
                && target(g, &p.game).is_none_or(|i| {
                    g.profiles()
                        .nth(i)
                        .is_some_and(saves::Profile::can_restore_copy)
                })
            {
                ui.checkbox(&mut p.picks.save, format!("Save copy · {}", size(*n)));
                if p.picks.save {
                    ui.colored_label(MUTED,"Stored separately in LudoKeep. Review the folder in Cloud saves before enabling sync.");
                }
            } else {
                p.picks.save = false;
                if p.save.is_some() {
                    ui.colored_label(
                        MUTED,
                        "Save copy needs the matching engine and an empty save profile.",
                    );
                } else if p.partial {
                    ui.colored_label(
                        MUTED,
                        "Only 64 components checked. Review all saves in Recovery points.",
                    );
                }
            }
            ui.colored_label(MUTED,"Local settings stay in place. Paths and launch arguments stay on the original device.");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_match_by_title_or_overwrite_local_choices() -> Result<()> {
        let mut g = Game {
            title: "Fixture".into(),
            sync_vault: "1".repeat(32),
            sync_id: "2".repeat(32),
            favorite: true,
            ..Default::default()
        };
        g.history.start(15, "local".into());
        g.info.tags = "local".into();
        let binding = Binding {
            vault: g.sync_vault.clone(),
            game: g.sync_id.clone(),
            title: g.title.clone(),
            data: Some("3".repeat(64)),
        };
        let mut old = Game {
            title: g.title.clone(),
            ..Default::default()
        };
        assert!(!binding.matches(&old, &[]));
        assert!(binding.matches(&old, &["3".repeat(64)]));
        old.sync_vault = "4".repeat(32);
        old.sync_id = g.sync_id.clone();
        assert!(!binding.matches(&old, &["3".repeat(64)]));
        old.sync_vault = g.sync_vault.clone();
        old.title = "Previous title".into();
        assert!(binding.matches(&old, &[]));
        old.info.developer = "Studio".into();
        old.info.tags = "other".into();
        old.info.steam_id = "1/../../oops".into();
        old.info.screenshots.push("not a local cache key".into());
        old.info.auto_art = true;
        old.launch = "/other/device".into();
        old.servers = Some(serde_json::json!({"secret":"private"}));
        old.history.start(16, "other".into());
        Verified {
            source: old,
            picks: Picks {
                details: true,
                history: true,
                ..Default::default()
            },
            save: None,
        }
        .apply(&mut g, Path::new(""))?;
        assert_eq!(g.info.developer, "Studio");
        assert_eq!(g.info.tags, "local");
        assert!(g.info.steam_id.is_empty() && g.info.screenshots.is_empty() && !g.info.auto_art);
        assert!(g.launch.as_os_str().is_empty() && g.servers.is_none() && g.favorite);
        assert_eq!(g.history.last, 15);
        assert_eq!(g.title, "Fixture");
        Ok(())
    }

    #[test]
    #[ignore = "requires isolated configfixture"]
    fn restore_selected_settings_to_a_fresh_device() -> Result<()> {
        ensure!(
            std::env::var("LK_DISPOSABLE").as_deref() == Ok("yes"),
            "Isolated vaults only"
        );
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let from = root.join("Machine A");
        let home = root.join("Machine B");
        let data = from.join("Game");
        let saves = from.join("Original saves");
        for dir in [&from, &home, &data, &saves] {
            fs::create_dir(dir)?;
        }
        fs::write(data.join("level"), "data")?;
        fs::write(saves.join("slot.sav"), "first save")?;
        let exe = from.join("Example engine");
        fs::copy(std::env::current_exe()?, &exe)?;
        let db = Library {
            remote: "configfixture".into(),
            bin: "rclone".into(),
            per_engine: true,
            ..Default::default()
        };
        let vault = db.vault();
        let identity = "1".repeat(32);
        sync_stage::bootstrap_fixture(&vault, &identity)?;
        let mut game = Game {
            title: "Example".into(),
            data,
            sync_vault: identity.clone(),
            sync_id: "2".repeat(32),
            active: 1,
            ..Default::default()
        };
        game.history.start(500, "Example engine".into());
        game.info.tags = "Adventure".into();
        let mut profile = saves::Profile {
            approved_remote: vault.name.clone(),
            key: "fixture".into(),
            enabled: true,
            minutes: 5,
            include: vec!["*.sav".into()],
            ..Default::default()
        };
        profile.folders[saves::PLATFORM] = saves.display().to_string();
        game.engines.push(Engine {
            exe,
            name: "Example engine".into(),
            saves: profile,
            arguments: "--from-device-a".into(),
            ..Default::default()
        });
        let key = recovery::capture(&vault, &from, vec![game.clone()])?;
        let mut app = App::new(&Context::default(), home.join("library.json"), db);
        app.live.vault = Some(identity.clone());
        app.snapshots = collection::list(&vault)?;
        let data = app.snapshots.iter().find(|s| s.kind == Kind::Data).unwrap();
        let dest = Game {
            title: "Renamed".into(),
            sync_id: game.sync_id.clone(),
            sync_vault: identity,
            sync_data: data.listed_id.clone(),
            data: data.path(&home)?,
            ..Default::default()
        };
        let binding = Binding::for_game(&dest, app.snapshots.iter());
        let known = app
            .snapshots
            .iter()
            .map(|s| (s.listed_id.clone(), s.kind.clone()))
            .collect();
        let mut preview = Preview::read(&vault, &binding, key.clone(), known)?;
        assert!(preview.engine.is_some() && preview.save.as_ref().is_some_and(|s| s.1 == 10));
        preview.picks = Picks {
            details: true,
            history: true,
            engine: true,
            save: true,
        };
        let panel = Panel {
            binding: Some(binding),
            preview: Some(Box::new(preview)),
            ..Default::default()
        };
        app.db.games.push(dest);
        let mut wrong = panel.selection().unwrap();
        wrong.save_id = Some(data.listed_id.clone());
        assert!(
            wrong
                .verify(&vault, &app.db.games[0], &app.snapshots)
                .is_err()
        );
        assert!(
            panel
                .selection()
                .unwrap()
                .verify(&vault, &app.db.games[0], std::slice::from_ref(data))
                .is_err()
        );
        assert!(!home.join("Installed").exists());
        let mut occupied = app.db.games[0].clone();
        occupied.engines.push(Engine {
            name: "Example engine".into(),
            saves: saves::Profile {
                key: "local".into(),
                ..Default::default()
            },
            ..Default::default()
        });
        assert!(
            panel
                .selection()
                .unwrap()
                .verify(&vault, &occupied, &app.snapshots)
                .is_err()
        );
        let plan = install::Plan::new(&app, 0, home.clone(), app.snapshots.clone())?
            .with_config(panel.selection());
        app.finish_install(plan.run(app.db.vault())?)?;
        let fresh = Library::load(&app.path)?;
        let g = &fresh.games[0];
        assert_eq!(g.title, "Renamed");
        assert_eq!(g.info.tags, "Adventure");
        assert_eq!(g.history.last, 500);
        assert!(g.ready() && g.active == 1);
        assert!(g.engines[0].arguments.is_empty() && g.engines[0].exe.starts_with(&home));
        let p = g.profile();
        assert!(!p.enabled && p.approved_remote.is_empty() && p.folder().starts_with(&home));
        assert_eq!(fs::read(p.folder().join("slot.sav"))?, b"first save");
        assert_eq!(fs::read(saves.join("slot.sav"))?, b"first save");
        assert!(fresh.imports.is_empty());
        Ok(())
    }
}
