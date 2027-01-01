//! Import backups use their own worker, outside the foreground task slot.
use super::*;
use crate::traffic::Meter;
use collection::{BLOCK, Kind, Snapshot};
use collection_ui::{Source, label, sources};
pub(crate) mod cleanup;
mod dashboard;
mod retry;
pub(crate) use dashboard::Completed;
mod files;
pub(crate) use files::bytes as component_size;

#[derive(Clone, Serialize, Deserialize, PartialEq)]
enum Item {
    Part(Source),
    Archive {
        title: String,
        path: PathBuf,
        remote: String,
    },
}
impl Item {
    fn fields(&self) -> (&str, &Path, &str, String) {
        match self {
            Self::Part(s) => (&s.title, &s.path, &s.remote, s.description()),
            Self::Archive {
                title,
                path,
                remote,
            } => (title, path, remote, "Archive".into()),
        }
    }
    fn run(
        &self,
        mut v: Vault,
        home: &Path,
        meter: Meter,
        automatic: Option<(String, String)>,
        reviewed: Option<String>,
    ) -> Result<Output> {
        v.name = self.fields().2.to_owned();
        let report = |phase, done, total| {
            let mut state = meter.lock().unwrap();
            ensure!(!state.stop, "Stopped. Retry to reuse verified blocks.");
            state.phase = phase;
            state.done = done;
            state.total = total;
            Ok(())
        };
        match self {
            Self::Part(s) => {
                s.check(home)?;
                let approval = if let Some((vault, fingerprint)) = &automatic {
                    sync_stage::require_identity(&v, vault)?;
                    Some(collection::Approval::Contents(fingerprint))
                } else {
                    reviewed.as_deref().map(collection::Approval::Listing)
                };
                let before = if !matches!(s.kind, Kind::Profile(_)) {
                    collection::integrity::stamps(&s.path).ok()
                } else {
                    None
                };
                let snap = if let Some(approval) = approval {
                    Snapshot::pack_checked(
                        &s.path,
                        s.title.clone(),
                        s.kind.clone(),
                        &s.entry,
                        &v,
                        BLOCK,
                        report,
                        approval,
                    )?
                } else {
                    Snapshot::pack(
                        &s.path,
                        s.title.clone(),
                        s.kind.clone(),
                        &s.entry,
                        &v,
                        BLOCK,
                        report,
                    )?
                };
                collection::integrity::record_readback(home, &v, &snap, &s.path, before);
                Ok(Output::Part(snap))
            }
            Self::Archive { title, path, .. } => Ok(Output::Archive(v.upload_progress(
                title,
                path,
                |stage| report(stage, 0, 0),
            )?)),
        }
    }
}
pub(crate) fn components(g: &Game, remote: &str) -> Vec<Source> {
    items(g, remote)
        .into_iter()
        .filter_map(|it| match it {
            Item::Part(s) => Some(s),
            _ => None,
        })
        .collect()
}
fn items(g: &Game, remote: &str) -> Vec<Item> {
    let mut out: Vec<_> = sources(g, remote).into_iter().map(Item::Part).collect();
    if !g.standalone_app()
        && installed(&g.launch)
        && (g.data.as_os_str().is_empty() || !g.launch.starts_with(&g.data))
    {
        let path = g
            .launch
            .ancestors()
            .find(|p| p.extension().is_some_and(|x| x == "app"))
            .unwrap_or(&g.launch);
        out.push(Item::Part(Source {
            title: g.title.clone(),
            path: path.into(),
            entry: g.launch.clone(),
            kind: Kind::Launcher,
            remote: remote.into(),
        }));
    }
    if g.archive.is_file() {
        out.push(Item::Archive {
            title: g.title.clone(),
            path: g.archive.clone(),
            remote: remote.into(),
        });
    }
    out
}
enum Output {
    Part(Snapshot),
    Archive(Backup),
}
#[derive(Serialize, Deserialize)]
pub struct Receipt {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub game_id: String,
    pub source: Source,
    pub id: String,
}
#[derive(Serialize, Deserialize)]
pub struct Job {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    attempt: Option<retry::Attempt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reviewed: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    automatic: Option<(String, String)>,
    item: Item,
    error: Option<String>,
}
impl Job {
    pub(crate) fn for_mod(&self, g: &Game, name: &str, remote: &str) -> bool {
        matches!(&self.item,Item::Part(s) if s.title==g.title && s.remote==remote && matches!(&s.kind,Kind::Mod(n) if n==name))
    }
}
struct Inventory {
    name: String,
    remotes: Vec<vault::Remote>,
    backups: Vec<Backup>,
    snapshots: Vec<Snapshot>,
}
struct Worker {
    started: std::time::Instant,
    item: Item,
    rx: mpsc::Receiver<Result<Output>>,
    meter: Meter,
}
#[derive(Default)]
pub struct Panel {
    health: files::health::Health,
    files: files::State,
    // Newly verified versions bridge the delay before the next library projection.
    fresh: Vec<(String, Source, String)>,
    review: Option<files::review::Review>,
    store_removal: Option<Removal>,
    worker: Option<Worker>,
    pub dash: dashboard::Dash,
    pub choice: String,
    inventory: Option<mpsc::Receiver<Result<Inventory>>>,
    checked: String,
    pub(crate) unavailable: bool,
    refresh: Option<std::time::Instant>,
}
impl App {
    pub(crate) fn transfer_review_pending(&self) -> bool {
        self.review_open()
            || self.transfers.store_removal.is_some()
            || self.transfers.inventory.is_some()
            || self.transfers.files.running()
            || self.transfers.health.running()
    }
}
impl App {
    pub(crate) fn review_mod(&mut self, i: usize, name: &str) {
        if let Some(s) = sources(&self.db.games[i], &self.db.remote)
            .into_iter()
            .find(|s| matches!(&s.kind,Kind::Mod(n) if n==name))
        {
            self.confirm_backup(i, vec![Item::Part(s)]);
        }
    }
    pub(crate) fn mods_pending(&self, i: usize) -> bool {
        let g = &self.db.games[i];
        self.db.imports.iter().any(|j|matches!(&j.item,Item::Part(s) if s.kind==Kind::Mods && s.path==g.mods && s.remote==g.mods_remote))
    }
    pub(crate) fn enqueue_mods(&mut self, i: usize) {
        let g = &self.db.games[i];
        if g.mods_remote != self.db.remote || self.db.remote.is_empty() || self.mods_pending(i) {
            return;
        }
        if let Some(s) = sources(g, &self.db.remote)
            .into_iter()
            .find(|s| s.kind == Kind::Mods)
        {
            self.db.imports.push(Job {
                attempt: None,
                item: Item::Part(s),
                error: None,
                reviewed: None,
                automatic: None,
            });
            self.save();
        }
    }
    pub fn enqueue_import(&mut self, g: &Game) {
        if self.db.remote.is_empty() {
            self.notice = "Added locally. Choose a vault in Storage to back up.".into();
            return;
        }
        for item in items(g, &self.db.remote) {
            if matches!(&item,Item::Part(s) if matches!(s.kind,Kind::Runtime(_))) {
                continue;
            }
            if !self.db.imports.iter().any(|j| j.item == item) {
                self.db.imports.push(Job {
                    attempt: None,
                    item,
                    error: None,
                    reviewed: None,
                    automatic: None,
                });
            }
        }
    }
    pub fn enqueue_art(&mut self, g: &Game) {
        if self.db.remote.is_empty() {
            return;
        }
        for s in sources(g, &self.db.remote)
            .into_iter()
            .filter(|s| matches!(s.kind, Kind::Art | Kind::Cover))
        {
            let item = Item::Part(s);
            if !self.db.imports.iter().any(|j| j.item == item) {
                self.db.imports.push(Job {
                    attempt: None,
                    item,
                    error: None,
                    reviewed: None,
                    automatic: None,
                });
            }
        }
    }
    pub fn engine_backup(&self, e: &Engine) -> &'static str {
        let kind = Kind::Runtime(e.shared_id.clone());
        let matches = |s: &Source| s.remote == self.db.remote && s.kind == kind;
        if let Some(job) = self
            .db
            .imports
            .iter()
            .find(|j| matches!(&j.item,Item::Part(s) if matches(s)))
        {
            if job.error.is_some() {
                return "Check Transfers";
            }
            if self
                .transfers
                .worker
                .as_ref()
                .is_some_and(|w| w.item == job.item)
            {
                return "Backing up";
            }
            return "Backup queued";
        }
        if self.snapshots.iter().any(|s| s.kind == kind) {
            return "Backed up";
        }
        if self.db.receipts.iter().any(|r| matches(&r.source)) {
            return "Previously verified";
        }
        "Local"
    }
    pub fn enqueue_shared(&mut self, e: &Engine) {
        if self.db.remote.is_empty() {
            return;
        }
        let g = Game {
            engines: vec![e.clone()],
            ..Default::default()
        };
        for s in sources(&g, &self.db.remote) {
            if self
                .db
                .receipts
                .iter()
                .any(|r| r.source.remote == s.remote && r.source.kind == s.kind)
            {
                continue;
            }
            let item = Item::Part(s);
            if !self.db.imports.iter().any(|j| j.item == item) {
                self.db.imports.push(Job {
                    attempt: None,
                    item,
                    error: None,
                    reviewed: None,
                    automatic: None,
                });
            }
        }
    }
    pub fn enqueue_engine(&mut self, i: usize) {
        if self.db.remote.is_empty() {
            return;
        }
        let g = &self.db.games[i];
        if let Some(engine) = g.engines.get(g.active.wrapping_sub(1)) {
            if !engine.shared_id.is_empty() {
                let e = engine.clone();
                self.enqueue_shared(&e);
                self.save();
                return;
            }
            for s in sources(g, &self.db.remote)
                .into_iter()
                .filter(|s| s.kind == Kind::Engine(engine.name.clone()))
            {
                let item = Item::Part(s);
                if !self.db.imports.iter().any(|j| j.item == item) {
                    self.db.imports.push(Job {
                        attempt: None,
                        item,
                        error: None,
                        reviewed: None,
                        automatic: None,
                    });
                }
            }
        }
        self.save();
    }
    pub fn record_import(&mut self, s: &Source, snapshot: &Snapshot) {
        if matches!(s.kind, Kind::Profile(_)) {
            return;
        }
        if let Ok(id) = snapshot.id() {
            self.db.receipts.retain(|r| !assets::same(&r.source, s));
            let game_id = owned::owner(&s.path)
                .map(str::to_owned)
                .or_else(|| {
                    let mut games = self.db.games.iter().filter(|g| g.primary_path() == s.entry);
                    let game = games.next()?;
                    games.next().is_none().then(|| game.install_id.clone())
                })
                .unwrap_or_default();
            self.db.receipts.push(Receipt {
                game_id,
                source: s.clone(),
                id,
            });
            self.save();
        }
    }
    pub fn importing(&self) -> bool {
        self.transfers.worker.is_some() || self.download.is_some()
    }
    pub fn import_poll(&mut self, ctx: &Context) {
        if self.download.is_some() {
            return;
        }
        if let Some(worker) = &self.transfers.worker {
            let result = match worker.rx.try_recv() {
                Ok(r) => r,
                Err(mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(180));
                    return;
                }
                Err(_) => Err(anyhow::anyhow!("Worker interrupted")),
            };
            let w = self.transfers.worker.take().unwrap();
            let size = w.meter.lock().unwrap().total;
            let item = w.item;
            let remote = item.fields().2;
            if let Some(i) = self.db.imports.iter().position(|j| j.item == item) {
                match result {
                    Ok(output) => {
                        self.db.imports.remove(i);
                        let bytes = match &output {
                            Output::Part(s) => s.size(),
                            Output::Archive(_) => size,
                        };
                        self.record_completed(&item, bytes);
                        if let (Item::Part(s), Output::Part(snapshot)) = (&item, &output) {
                            self.received(s.clone(), snapshot.clone());
                        }
                        if let Output::Archive(b) = output
                            && self.db.remote == remote
                            && !self.backups.contains(&b)
                        {
                            self.backups.push(b);
                        }
                        self.transfers.refresh = None;
                    }
                    Err(e) => {
                        if !self.db.imports[i].stopped() {
                            self.db.imports[i].failed(format!("{e:#}"), recovery::now());
                        }
                    }
                }
                self.save();
            }
        }
        if self.pending.is_some() || self.cloud.engaged() {
            return;
        }
        let now = recovery::now();
        if let Some(at) = self
            .db
            .imports
            .iter()
            .filter_map(Job::waiting)
            .filter(|&at| at > now)
            .min()
        {
            ctx.request_repaint_after(Duration::from_secs(at - now));
        }
        if let Some(idx) = self
            .db
            .imports
            .iter()
            .position(|j| j.ready(&self.db.remote, self.db.pause_assets, now))
        {
            let job = &self.db.imports[idx];
            let automatic = job.automatic.clone();
            let reviewed = job.reviewed.clone();
            if let Item::Part(s) = &job.item {
                let check = (|| -> Result<()> {
                    if let Some((id, _)) = &automatic {
                        ensure!(
                            self.db.remote == s.remote && self.live.vault.as_ref() == Some(id),
                            "Automatic backup paused. Reconnect the original library."
                        );
                        if s.primary() {
                            assets::check_job(&self.db, s, id, self.path.parent().unwrap())?;
                        }
                    }
                    if s.kind.is_mod() {
                        ensure!(
                            self.db
                                .games
                                .iter()
                                .any(|g| g.title == s.title && mods::linked(g, s)),
                            "Mods folder no longer linked"
                        );
                        mods::approved(&self.db, &s.path, self.path.parent().unwrap())?;
                    }
                    Ok(())
                })();
                if let Err(e) = check {
                    self.db.imports[idx].failed(e.to_string(), now);
                    self.save();
                    return;
                }
            }
            let job = &mut self.db.imports[idx];
            let item = job.item.clone();
            let (title, _, remote, _) = item.fields();
            if !self.db.games.iter().any(|g| {
                (g.title == title
                    || matches!(&item,Item::Part(s) if matches!(s.kind,Kind::Runtime(_))))
                    && items(g, remote).contains(&item)
            }) && !matches!(&item,Item::Part(s) if matches!(s.kind,Kind::Runtime(_)) && sources(&Game{engines:self.db.pool.clone(),..Default::default()},remote).contains(s))
            {
                job.failed(
                    "Source removed or changed. Review the game and retry.".into(),
                    now,
                );
                self.save();
                ctx.request_repaint();
                return;
            }
            if !self.persist_dispatch(idx) {
                return;
            }
            let meter = Meter::default();
            meter.lock().unwrap().phase = "Scanning files";
            let (tx, rx) = mpsc::channel();
            self.transfers.worker = Some(Worker {
                started: std::time::Instant::now(),
                item: item.clone(),
                rx,
                meter: meter.clone(),
            });
            let v = self.db.vault();
            let home = self.path.parent().unwrap().to_owned();
            let wake = ctx.clone();
            std::thread::spawn(move || {
                traffic::enter(Some(meter.clone()));
                let _ = tx.send(item.run(v, &home, meter, automatic, reviewed));
                wake.request_repaint();
            });
            ctx.request_repaint();
        }
    }
    pub fn retry_failed(&mut self) {
        self.retry_matching(None);
    }
    pub(crate) fn transfer_started(&self) -> Option<std::time::Instant> {
        self.download
            .as_ref()
            .map(|w| w.started)
            .or_else(|| self.transfers.worker.as_ref().map(|w| w.started))
    }
    pub(crate) fn background_activity(&self) -> Option<(String, traffic::Stats)> {
        if let Some(w) = &self.download {
            return Some((
                format!("Restoring {}", w.title),
                w.meter.lock().unwrap().clone(),
            ));
        }
        self.transfers.worker.as_ref().map(|w| {
            (
                format!("Backing up {}", w.item.fields().0),
                w.meter.lock().unwrap().clone(),
            )
        })
    }
    pub fn transfer_open(&mut self) {
        self.transfers.dash.reset_filter();
        self.tab = 5;
    }
}

fn restored_root(path: &Path, id: &str) -> bool {
    collection::hash(id)
        && path.parent().is_some_and(|dir| {
            dir.ends_with(id) && dir.parent().is_some_and(|p| p.ends_with("Installed"))
        })
}
fn crossover_bottle(path: &Path) -> Option<&str> {
    path.ancestors()
        .find(|dir| {
            dir.parent()
                .is_some_and(|parent| parent.ends_with("CrossOver/Bottles"))
        })?
        .file_name()?
        .to_str()
}
fn steam_link(g: &Game) -> Option<u32> {
    if engines::disc(&g.data)
        || crossover_bottle(&g.data).is_some()
        || g.data.components().any(|c| c.as_os_str() == "drive_c")
    {
        return None;
    }
    g.info.steam_id.parse::<u32>().ok().filter(|id| *id != 0)
}
pub(crate) fn storefront(path: &Path) -> Option<&'static str> {
    if engines::disc(path) {
        None
    } else if path.ancestors().any(|p| p.ends_with("steamapps/common")) {
        Some("Steam")
    } else if fs::read_dir(path).is_ok_and(|es| {
        es.flatten()
            .any(|e| e.file_name().to_string_lossy().starts_with("goggame-"))
    }) {
        Some("GOG")
    } else {
        None
    }
}
pub struct Removal {
    extras: Vec<cleanup::Extra>,
    vault: Option<String>,
    store: Option<&'static str>,
    remote: String,
    i: usize,
    old: PathBuf,
    target: PathBuf,
    trash: bool,
    launcher: bool,
}
impl App {
    pub(crate) fn install_inventory_pending(&self) -> bool {
        self.transfers.inventory.is_some() || self.transfers.refresh.is_none()
    }
    pub(crate) fn refresh_install_inventory(&mut self) {
        self.transfers.refresh = None;
    }
    pub(crate) fn poll_store_removal(&mut self, ctx: &Context) {
        let Some(r) = self.transfers.store_removal.as_ref() else {
            return;
        };
        if self.pending.is_some() || self.cloud.engaged() || self.importing() {
            return;
        }
        ctx.request_repaint_after(Duration::from_secs(3));
        if self.db.remote != r.remote || !self.db.games.get(r.i).is_some_and(|g| g.data == r.old) {
            self.transfers.store_removal = None;
            return;
        }
        if r.old.parent().is_some_and(|p| p.is_dir()) && matches!(r.old.try_exists(), Ok(false)) {
            let mut removed = self.transfers.store_removal.take().unwrap();
            removed.store = None;
            self.notice = match self.finish_removal(removed) {
                Ok(_) if self.pending.is_some() => String::new(),
                Ok(_) => {
                    "Store installation removed. Your verified cloud backup is ready to restore."
                        .into()
                }
                Err(e) => e.to_string(),
            }
        }
    }
    pub fn finish_removal(&mut self, r: Removal) -> Result<String> {
        ensure!(
            self.db.remote == r.remote,
            "Storage changed during verification"
        );
        if let Some(store) = r.store {
            let game = self.db.games.get(r.i).context("Game removed")?;
            ensure!(game.data == r.old, "Installation changed");
            let instruction = if store == "Steam" {
                if let Some(bottle) = crossover_bottle(&r.old) {
                    format!(
                        "Open Steam in the “{bottle}” CrossOver bottle and uninstall the game there."
                    )
                } else {
                    let opened =
                        steam_link(game).is_some_and(|id| restore::open_steam(id, false).is_ok());
                    if opened {
                        "In Steam, choose Manage → Uninstall.".to_owned()
                    } else {
                        "Open the Steam library that installed the game and choose Manage → Uninstall.".to_owned()
                    }
                }
            } else {
                "Uninstall the game in GOG Galaxy.".to_owned()
            };
            self.transfers.store_removal = Some(r);
            return Ok(format!(
                "Backup verified. {instruction} Keep LudoKeep open to detect removal."
            ));
        }

        let g = self.db.games.get_mut(r.i).context("Game was removed")?;
        ensure!(
            if r.launcher { &g.launch } else { &g.data } == &r.old,
            "Game changed during verification"
        );
        ensure!(
            r.trash || !r.old.try_exists()?,
            "The original installation is still present."
        );
        let before = g.clone();
        if r.launcher {
            g.launch = r.target.clone();
        } else {
            g.data = r.target.clone();
            for p in [&mut g.launch, &mut g.art, &mut g.cover] {
                if let Ok(tail) = p.strip_prefix(&r.old) {
                    *p = r.target.join(tail);
                }
            }
        }
        if let Err(e) = self.db.save(&self.path) {
            self.db.games[r.i] = before;
            return Err(e);
        }
        self.covers.clear();
        self.tiles.clear();
        if r.trash
            && let Err(e) = owned::trash(&r.old, &self.path)
        {
            self.db.games[r.i] = before;
            self.db.save(&self.path)?;
            anyhow::bail!("Could not move the game data to Trash. {e}");
        }
        if !r.extras.is_empty() {
            return self.cleanup(r.i, r.extras, r.vault);
        }
        if r.trash || r.old == r.target || owned::owner(&r.old).is_some() {
            Ok("Moved local game to Trash. Your cloud copy is ready to reinstall.".into())
        } else {
            Ok("Store installation removed. Your cloud copy is ready to reinstall.".into())
        }
    }
    #[cfg(test)]
    pub fn uninstall(&mut self, i: usize, trash: bool) -> Result<()> {
        self.uninstall_reviewed(i, trash, vec![])
    }
    fn uninstall_reviewed(
        &mut self,
        i: usize,
        trash: bool,
        extras: Vec<cleanup::Extra>,
    ) -> Result<()> {
        ensure!(
            !self.cloud.engaged() && self.pending.is_none() && !self.importing(),
            "Wait for transfers and close the game."
        );
        let g = &self.db.games[i];
        let launcher = g.data.as_os_str().is_empty();
        let path = if launcher { &g.launch } else { &g.data };
        let home = self.path.parent().unwrap().to_owned();
        let managed = recovery::managed_id(&home, path).map(str::to_owned);
        let kind = if launcher { Kind::Launcher } else { Kind::Data };
        let owned_path = owned::belongs(g, path);
        let cloud = owned::target(&home, g);
        let receipt = self.db.primary_link(g);
        let id = managed
            .clone()
            .or_else(|| receipt.map(|r| r.id.clone()))
            .context("Back up this game to the current library before uninstalling.")?;
        let old = path.clone();
        let mut protected = vec![];
        for (j, other) in self.db.games.iter().enumerate() {
            protected.push(other.mods.clone());
            protected.extend(other.mod_library.packages.iter().map(|m| m.folder.clone()));
            protected.extend(other.profiles().map(|p| p.folder()));
            protected.extend(other.engines.iter().map(|e| e.exe.clone()));
            if j != i {
                protected.extend([
                    other.data.clone(),
                    other.launch.clone(),
                    other.archive.clone(),
                    other.cover.clone(),
                    other.art.clone(),
                ]);
            }
        }
        let source = receipt.map(|r| r.source.clone());
        let remote = self.db.remote.clone();
        let store = if !owned_path && managed.is_none() && !launcher && !restored_root(&old, &id) {
            storefront(&old)
        } else {
            None
        };
        ensure!(
            trash == (managed.is_none() && store.is_none()) && (!trash || !launcher || owned_path),
            "Installation changed. Review the uninstall again."
        );
        let saves = g
            .profiles()
            .filter(|p| p.enabled && !p.unbound())
            .cloned()
            .collect::<Vec<_>>();
        let vault = self.live.vault.clone();
        let current = cleanup::options(self, i);
        ensure!(
            extras.iter().all(|e| current.contains(e)),
            "Game components changed. Review again."
        );
        ensure!(
            g.sync_vault.is_empty() || vault.as_ref() == Some(&g.sync_vault),
            "Reconnect the original library before uninstalling"
        );
        // Persist independent images before either Steam or our worker can remove files.
        let mut roots = vec![old.clone()];
        roots.extend(extras.iter().map(|e| e.source.path.clone()));
        owned::retain_artwork(&mut self.db, i, &self.path, &roots)?;
        protected.extend([self.db.games[i].art.clone(), self.db.games[i].cover.clone()]);
        let component = if launcher {
            "Mac application"
        } else if engines::disc(&old) {
            "Original game data   ·   Disc image"
        } else {
            "Original game data   ·   Folder"
        };
        self.start_scoped(
            "Checking uninstall safety",
            Some((i, component)),
            move |v| {
                if let Some(id) = &vault {
                    sync_stage::require_identity(&v, id)?;
                }
                for profile in &saves {
                    traffic::progress("Checking cloud saves", 0, 0);
                    let view = saves::sync(profile, &v, &home, saves::Op::Inspect)
                        .context("Check Cloud saves before uninstalling")?;
                    ensure!(
                        !view.conflict && !view.waiting,
                        "Sync or resolve changes in Cloud saves before uninstalling."
                    );
                }
                let snap = recovery::snapshot(&v, &v.root()?, &id)?;
                ensure!(snap.kind == kind, "Wrong component");
                let target = snap.path(if owned_path { &cloud } else { &home })?;
                if managed.is_some() || (owned_path && restored_root(&old, &id)) {
                    let root = if managed.is_some() {
                        home.as_path()
                    } else {
                        old.ancestors().nth(3).context("Missing game root")?
                    };
                    asset_scan::check_root(root)?;
                    ensure!(snap.path(root)? == old, "Incorrect install path");
                    snap.remove_install(
                        root,
                        &v,
                        &protected,
                        collection::RemovalMode::Trash {
                            profile: &home,
                            vault: vault.as_deref(),
                        },
                    )?;
                    return Ok(Task::Uninstalled(Removal {
                        extras,
                        vault,
                        store: None,
                        remote,
                        i,
                        old,
                        target,
                        trash: false,
                        launcher,
                    }));
                }
                let s = source.context("Missing import receipt")?;
                s.check(&home)?;
                ensure!(
                    !target.try_exists()?,
                    "An installation already exists. Review Storage first."
                );
                if store.is_some() {
                    ensure!(!trash, "Uninstall this game in its store");
                }
                if trash {
                    ensure!(
                        s.path == old && (owned_path || (!launcher && !old.starts_with(&home))),
                        "Only standalone game folders or images can move to Trash"
                    );
                    let real = old.canonicalize()?;
                    for p in protected.iter().filter(|p| p.is_absolute()) {
                        let p = p.canonicalize().unwrap_or_else(|_| p.clone());
                        ensure!(
                            !p.starts_with(&real) && !real.starts_with(&p),
                            "A save, engine or another game uses this folder. Keep the original."
                        );
                    }
                }
                collection::integrity::check(&home, &v, &snap, vault.as_deref(), &old)?;
                Ok(Task::Uninstalled(Removal {
                    extras,
                    vault,
                    store,
                    remote,
                    i,
                    old,
                    target,
                    trash,
                    launcher,
                }))
            },
        );
        Ok(())
    }
    pub fn removal_ui(&mut self, ui: &mut Ui, i: usize, g: &Game) -> bool {
        let home = self.path.parent().unwrap();
        let p = if g.data.as_os_str().is_empty() {
            &g.launch
        } else {
            &g.data
        };
        if p.as_os_str().is_empty() || !g.missing_components(home).is_empty() {
            return false;
        }
        let managed = recovery::managed_id(home, p).is_some();
        let has = managed || self.db.primary_link(g).is_some();
        let owned_path = owned::belongs(g, p);
        let idle = !self.cloud.engaged() && self.pending.is_none() && !self.importing();
        if !has {
            ui.add_enabled(false, Button::new("Uninstall…"))
                .on_disabled_hover_text(
                    "A matching backup in the current library is required before uninstalling.",
                );
            if ui.add_enabled(idle, Button::new("Back up game")).clicked() {
                self.confirm_backup(i, items(g, &self.db.remote));
                return true;
            }
            return false;
        }
        if self
            .transfers
            .store_removal
            .as_ref()
            .is_some_and(|r| r.i == i)
        {
            if ui.button("Stop checking").on_hover_text("Stop watching for removal by the store. This does not cancel the store operation.").clicked(){self.transfers.store_removal=None;}
            return false;
        }
        let provider = if managed
            || owned_path
            || g.data.as_os_str().is_empty()
            || self.db.receipts.iter().any(|r| {
                r.source.remote == self.db.remote && r.source.entry == *p && restored_root(p, &r.id)
            }) {
            None
        } else {
            storefront(p)
        };
        let store = provider.is_some();
        if !managed
            && !owned_path
            && !store
            && (!crate::engines::available(&g.data) || g.data.starts_with(home))
        {
            return false;
        }
        let caption = provider.map_or_else(
            || "Uninstall…".to_string(),
            |name| format!("Uninstall via {name}…"),
        );
        if !ui
            .add_enabled(
                idle && (!store || self.transfers.store_removal.is_none()),
                Button::new(RichText::new(caption).color(Color32::from_rgb(255, 148, 113))),
            )
            .clicked()
        {
            return false;
        }
        self.review_removal(i, managed, provider);
        true
    }
}
#[cfg(test)]
#[test]
#[ignore = "uses isolated crypt vaults"]
fn import_restart_uninstall_reinstall() -> Result<()> {
    use std::time::Instant;
    ensure!(
        std::env::var("LK_DISPOSABLE").as_deref() == Ok("yes"),
        "Use the fixture script"
    );
    let tmp = tempfile::tempdir()?;
    let home = tmp.path().join("Profile");
    let path = home.join("library.json");
    let ctx = Context::default();
    let db = Library {
        remote: "testcrypt".into(),
        bin: "rclone".into(),
        per_engine: true,
        ..Default::default()
    };
    let mut app = App::new(&ctx, path.clone(), db);
    let data = tmp.path().join("steamapps/common/Original");
    fs::create_dir_all(&data)?;
    fs::write(data.join("base"), b"base game")?;
    let mut g = Game {
        title: "Queued fixture".into(),
        data: data.clone(),
        ..Default::default()
    };
    app.enqueue_import(&g);
    app.enqueue_import(&g);
    assert_eq!(app.db.imports.len(), 1);
    let engine = tmp.path().join("standalone");
    fs::write(&engine, b"engine")?;
    g.engines.push(Engine {
        name: "test".into(),
        exe: engine.clone(),
        ..Default::default()
    });
    g.active = 1;
    app.db.games.push(g);
    app.enqueue_engine(0);
    assert_eq!(app.db.imports.len(), 2);
    app.db.remote = "secondcrypt".into();
    app.db.save(&path)?;
    let mut app = App::new(&ctx, path.clone(), Library::load(&path)?);
    assert_eq!(app.db.remote, "secondcrypt");
    app.import_poll(&ctx);
    assert!(app.pending.is_none() && app.importing());
    let deadline = Instant::now() + Duration::from_secs(70);
    let wait = |app: &mut App| -> Result<()> {
        while !app.db.imports.is_empty() || app.pending.is_some() {
            ensure!(Instant::now() < deadline, "timeout");
            app.poll(&ctx);
            app.import_poll(&ctx);
            if let Some(e) = app.db.imports.iter().find_map(|j| j.error.as_ref()) {
                anyhow::bail!("{e}");
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        Ok(())
    };
    wait(&mut app)?;
    assert_eq!(app.db.transfer_history.len(), 2);
    assert!(app.snapshots.is_empty());
    assert!(app.uninstall(0, false).is_err());
    app.db.remote = "testcrypt".into();
    let v = app.db.vault();
    let parts = collection::list(&v)?
        .into_iter()
        .filter(|s| s.title == "Queued fixture")
        .collect::<Vec<_>>();
    assert_eq!(parts.len(), 2);
    assert!(parts.iter().any(|s| matches!(s.kind, Kind::Engine(_))));
    let snapshot = parts.iter().find(|s| s.kind == Kind::Data).unwrap();
    snapshot.verify_source(&data)?;
    let mut fresh = App::new(
        &ctx,
        tmp.path().join("fresh/library.json"),
        Library::default(),
    );
    fresh.populate_library(&parts);
    assert_eq!(fresh.db.games.len(), 1);
    assert_eq!(
        fresh.db.games[0]
            .missing_components(tmp.path().join("fresh").as_path())
            .len(),
        1
    );
    assert!(fresh.db.games[0].engines.is_empty());
    let meter = Meter::default();
    let source = app.db.receipts[0].source.clone();
    let item = Item::Part(source.clone());
    let result = item.run(v.clone(), &home, meter.clone(), None, None)?;
    assert!(matches!(result, Output::Part(_)));
    assert_eq!(meter.lock().unwrap().done, 9);
    meter.lock().unwrap().stop = true;
    assert!(item.run(v.clone(), &home, meter, None, None).is_err());
    let mut plain = source;
    plain.remote = "plain".into();
    assert!(
        Item::Part(plain)
            .run(v.clone(), &home, Meter::default(), None, None)
            .is_err()
    );
    let reviewed = collection::listing_id(&collection::inventory(&data)?)?;
    fs::write(data.join(".private"), b"not approved")?;
    let error = item
        .run(v.clone(), &home, Meter::default(), None, Some(reviewed))
        .err()
        .context("New file should block upload")?;
    assert!(
        error.to_string().contains("changed since review"),
        "{error}"
    );
    fs::remove_file(data.join(".private"))?;
    fs::write(data.join("base"), b"new bytes")?;
    assert!(snapshot.verify_source(&data).is_err());
    fs::write(data.join("base"), b"base game")?;
    app.uninstall(0, false)?;
    wait(&mut app)?;
    let game = &app.db.games[0];
    assert_eq!(game.data, data);
    assert!(app.transfers.store_removal.is_some(), "{}", app.notice);
    fs::rename(&data, tmp.path().join("removed-by-store"))?;
    app.poll_store_removal(&ctx);
    let game = &app.db.games[0];
    assert!(!game.data.exists());
    assert_eq!(game.engines[0].exe, engine);
    let needed = game.missing_components(&home);
    assert_eq!(needed.len(), 1);
    recovery::install_missing(&v, &home, &needed)?;
    assert_eq!(fs::read(game.data.join("base"))?, b"base game");
    app.uninstall(0, false)?;
    wait(&mut app)?;
    assert!(!app.db.games[0].data.exists(), "{}", app.notice);
    snapshot.verify_remote(&v)?;
    recovery::install_missing(&v, &home, &needed)?;
    assert_eq!(fs::read(needed[0].join("base"))?, b"base game");
    // Simulate GOG leaving user files behind before the installation disappears.
    let gog = tmp.path().join("GOG Games/Example");
    fs::create_dir_all(&gog)?;
    fs::write(gog.join("goggame-123.info"), "{}")?;
    fs::write(gog.join("payload"), "gog fixture")?;
    let extra = Game {
        title: "GOG fixture".into(),
        data: gog.clone(),
        ..Default::default()
    };
    assert_eq!(storefront(&gog), Some("GOG"));
    app.enqueue_import(&extra);
    app.db.games.push(extra);
    wait(&mut app)?;
    app.uninstall(1, false)?;
    wait(&mut app)?;
    assert_eq!(
        app.transfers.store_removal.as_ref().and_then(|r| r.store),
        Some("GOG")
    );
    fs::remove_file(gog.join("goggame-123.info"))?;
    fs::write(gog.join("personal.sav"), "preserve")?;
    app.poll_store_removal(&ctx);
    assert_eq!(app.db.games[1].data, gog);
    assert_eq!(fs::read(gog.join("personal.sav"))?, b"preserve");
    fs::rename(&gog, tmp.path().join("removed-by-gog"))?;
    app.poll_store_removal(&ctx);
    let needed = app.db.games[1].missing_components(&home);
    assert_eq!(needed.len(), 1);
    recovery::install_missing(&v, &home, &needed)?;
    assert_eq!(fs::read(needed[0].join("payload"))?, b"gog fixture");
    assert!(!needed[0].join("personal.sav").exists());

    Ok(())
}

impl App {
    pub fn populate_library(&mut self, items: &[Snapshot]) {
        let home = self.path.parent().unwrap();
        let mut choices = std::collections::BTreeMap::<&str, Vec<&Snapshot>>::new();
        for s in items.iter().filter(|s| s.kind == Kind::Data) {
            choices.entry(&s.title).or_default().push(s);
        }
        for (title, versions) in choices {
            if versions.len() != 1 || self.db.games.iter().any(|g| g.title == title) {
                continue;
            }
            if let Ok(data) = versions[0].path(home) {
                self.db.games.push(Game {
                    title: title.into(),
                    data,
                    ..Default::default()
                });
            }
        }
    }
    // Catalog reads stay independent from action buttons, even on a slow provider.
    pub fn library_poll(&mut self, ctx: &Context) {
        if let Some(rx) = &self.transfers.inventory {
            let result = match rx.try_recv() {
                Ok(r) => r,
                Err(mpsc::TryRecvError::Empty) => return,
                Err(_) => Err(anyhow::anyhow!("Library check interrupted")),
            };
            self.transfers.inventory = None;
            if self.transfers.checked == self.db.remote
                && !self.importing()
                && self.transfers.refresh.is_some()
            {
                match result {
                    Ok(inventory) if inventory.name == self.db.remote => {
                        self.remotes = inventory.remotes;
                        self.backups = inventory.backups;
                        self.snapshots = inventory.snapshots;
                        self.listed = true;
                        self.scanned = true;
                        self.transfers.unavailable = false;
                    }
                    Err(_) => {
                        self.transfers.unavailable = true;
                        self.scanned = false;
                    }
                    _ => {}
                }
            }
        }
        let awaiting_restore = (!self.listed || self.transfers.unavailable)
            && self
                .db
                .restores
                .iter()
                .any(|t| t.remote == self.db.remote && t.error.is_none());
        let due = self.transfers.refresh.is_none_or(|t| {
            t.elapsed() >= Duration::from_secs(if self.transfers.unavailable { 60 } else { 600 })
        });
        if self.db.remote != self.transfers.checked
            || (due
                && (self.tab == 4
                    || self.market.open
                    || self.restore.is_some()
                    || awaiting_restore))
        {
            if self.pending.is_some() || self.importing() {
                return;
            }
            let v = self.db.vault();
            self.transfers.checked = v.name.clone();
            self.transfers.refresh = Some(std::time::Instant::now());
            let (tx, rx) = mpsc::channel();
            self.transfers.inventory = Some(rx);
            let cache_path = self.path.with_file_name("inventory-v1.sqlite3");
            let wake = ctx.clone();
            std::thread::spawn(move || {
                let _ = tx.send((|| -> Result<Inventory> {
                    Ok(Inventory {
                        name: v.name.clone(),
                        remotes: v.discover()?,
                        backups: v.list()?,
                        snapshots: collection::cache::inventory(&v, &cache_path)?,
                    })
                })());
                wake.request_repaint();
            });
        }
        if self.tab == 4 || awaiting_restore {
            ctx.request_repaint_after(Duration::from_secs(20));
        }
    }
    pub(crate) fn inventory_ready(&self) -> bool {
        self.listed
            && !self.transfers.unavailable
            && self.transfers.checked == self.db.remote
            && !self.install_inventory_pending()
    }
    pub(crate) fn storage_connection(&self) -> (&'static str, Color32) {
        if self.db.remote.is_empty() {
            ("Configure storage", MUTED)
        } else if self.transfers.unavailable {
            ("Offline", Color32::LIGHT_RED)
        } else if self.transfers.inventory.is_some() {
            ("Checking…", MUTED)
        } else if self.listed && self.transfers.checked == self.db.remote {
            ("●  Connected", LIME)
        } else {
            ("Not checked", MUTED)
        }
    }
}

impl Library {
    pub(crate) fn queue_asset(&mut self, s: Source, vault: &str, fingerprint: String) -> bool {
        if self
            .imports
            .iter()
            .any(|j| matches!(&j.item,Item::Part(old) if assets::same(old,&s)))
        {
            return false;
        }
        self.imports.push(Job {
            attempt: None,
            item: Item::Part(s),
            error: None,
            reviewed: None,
            automatic: Some((vault.into(), fingerprint)),
        });
        true
    }
    pub(crate) fn runnable_imports(&self) -> bool {
        self.imports
            .iter()
            .any(|j| j.ready(&self.remote, self.pause_assets, recovery::now()))
    }
}

#[cfg(test)]
#[test]
fn store_handoff_waits_for_real_removal() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let original = root.join("steamapps/common/Example");
    fs::create_dir_all(&original)?;
    assert_eq!(storefront(&original), Some("Steam"));
    let id = "4".repeat(64);
    let target = root.join("Installed").join(&id).join("Example");
    assert!(restored_root(&target, &id));
    assert!(!restored_root(&original, &id));
    let ctx = Context::default();
    let mut app = App::new(&ctx, root.join("library.json"), Library::default());
    app.db.remote = "fixture".into();
    app.db.games = vec![Game {
        title: "Example".into(),
        data: original.clone(),
        ..Default::default()
    }];
    app.finish_removal(Removal {
        extras: vec![],
        vault: None,
        i: 0,
        old: original.clone(),
        target: target.clone(),
        trash: false,
        launcher: false,
        store: Some("Steam"),
        remote: "fixture".into(),
    })?;
    app.poll_store_removal(&ctx);
    assert_eq!(app.db.games[0].data, original);
    fs::rename(root.join("steamapps"), root.join("offline"))?;
    app.poll_store_removal(&ctx);
    assert_eq!(app.db.games[0].data, original);
    fs::rename(root.join("offline"), root.join("steamapps"))?;
    fs::remove_dir(&original)?;
    app.poll_store_removal(&ctx);
    assert_eq!(app.db.games[0].data, target);
    assert_eq!(Library::load(&app.path)?.games[0].data, target);
    Ok(())
}

#[cfg(test)]
#[test]
fn steam_handoff_respects_crossover_bottle() {
    let mut g = Game {
        data: "/CrossOver/Bottles/GOG Galaxy/drive_c/Steam/steamapps/common/Game".into(),
        ..Default::default()
    };
    g.info.steam_id = "12110".into();
    assert_eq!(storefront(&g.data), Some("Steam"));
    assert_eq!(crossover_bottle(&g.data), Some("GOG Galaxy"));
    assert_eq!(steam_link(&g), None);
    g.data = "/Steam/steamapps/common/Game".into();
    assert_eq!(steam_link(&g), Some(12110));
    g.info.steam_id = "0".into();
    assert_eq!(steam_link(&g), None);
}
