//! A single worker owns reconciliation and network I/O. Only the foreground
//! may commit a result to library.json, after checking for concurrent edits.
use super::*;
use std::{collections::BTreeSet, time::Instant};

use profiles::FILE;
type Accepted = (String, String, bool, String);
pub(super) struct SyncLock(fs::File);

impl Drop for SyncLock {
    fn drop(&mut self) {
        // Release explicitly even if a concurrently spawning process still
        // holds a duplicate file descriptor between fork and exec.
        let _ = self.0.unlock();
    }
}
struct Projection {
    _guard: SyncLock,
    before: Vec<u8>,
    disk: Vec<u8>,
    db: Library,
    accepted: Vec<Accepted>,
    sent: usize,
    received: usize,
    report: Option<assets::Report>,
    inventory: Vec<collection::Snapshot>,
}
pub(super) fn active(path: &Path, remote: &str) -> Result<Option<String>> {
    let Some(state) = inspect(path)? else {
        return Ok(None);
    };
    if state.remote != remote {
        return Ok(None);
    }
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let enabled: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='activated' AND type='table')",
        [],
        |r| r.get(0),
    )?;
    if !enabled {
        return Ok(None);
    }
    let id: String = db.query_row("SELECT vault FROM activated WHERE id=1", [], |r| r.get(0))?;
    ensure!(state.vault == id, "Incorrect activation identity");
    Ok(Some(id))
}

pub(super) fn lock(path: &Path) -> Result<SyncLock> {
    let guard = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        // All profiles share library.json and must serialize projections.
        .open(path.with_file_name(FILE).with_extension("sync-lock"))?;
    guard
        .try_lock()
        .context("Another library sync is running")?;
    Ok(SyncLock(guard))
}

pub(super) fn catch_up(v: &Vault, id: &str, path: &Path) -> Result<usize> {
    let mut count = 0;
    for _ in 0..128 {
        let report = transport::pull(v, id, path)?;
        count += report.applied;
        if !report.more {
            ensure!(
                report.blocked.is_empty(),
                "Library history is incomplete or conflicting. Saved progress and will retry."
            );
            return Ok(count);
        }
    }
    anyhow::bail!("Library catch-up in progress. More ranges remain.")
}

// Confirm referential availability. Payload integrity is still checked by
// the existing restore and uninstall paths, never inferred from this listing.
fn check_components(
    v: &Vault,
    path: &Path,
    id: &str,
    snaps: &[collection::Snapshot],
) -> Result<()> {
    let sql = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut stmt = sql.prepare("SELECT value FROM events WHERE vault=? AND current=1")?;
    let mut needed = BTreeSet::new();
    for row in stmt.query_map([id], |r| r.get::<_, Vec<u8>>(0))? {
        let pair = match serde_json::from_slice(&row?)? {
            Update::GameData(digest) => (digest, None),
            Update::Asset { slot, digest } => (digest, Some(slot.key())),
            _ => continue,
        };
        needed.insert(pair);
    }
    let mut blocks = BTreeSet::new();
    for s in snaps {
        if (s.primary() || asset_key(&s.kind).is_some())
            && needed.remove(&(s.id()?, asset_key(&s.kind)))
        {
            blocks.extend(s.blocks.iter().map(String::as_str));
        }
    }
    ensure!(
        needed.is_empty(),
        "Missing component descriptor. Publication paused."
    );
    if !blocks.is_empty() {
        let root = v.root()?;
        let names = v.run(&["lsf", "--files-only", &format!("{root}/collection/blocks")])?;
        for name in names.lines() {
            blocks.remove(name);
        }
        ensure!(
            blocks.is_empty(),
            "Missing component blocks. Publication paused."
        );
    }
    Ok(())
}

pub(super) fn activate(source: &Path, raw: &[u8]) -> Result<()> {
    let _guard = lock(source)?;
    let home = source.parent().context("Missing profile")?;
    let mut db: Library = serde_json::from_slice(raw)?;
    let path = profiles::path(source, &db.remote)?;
    let v = db.vault();
    ensure!(
        db.imports.is_empty(),
        "Finish the import queue before activation"
    );
    let identity = verify_profile(source, &v)?;
    let snaps = collection::list(&v)?;
    let state = match inspect(&path)? {
        Some(s) => s,
        None => {
            // A new device joins an established vault. Let the remote log
            // supply stable IDs first, without seeding a competing history.
            let id = identity
                .clone()
                .context("Stage the first device before activation")?;
            let mut ids = snaps
                .iter()
                .map(collection::Snapshot::id)
                .collect::<Result<Vec<_>>>()?;
            ids.sort();
            let s = Stage {
                vault: id,
                remote: v.name.clone(),
                source: vault::digest(raw)?,
                inventory: vault::digest(ids.concat().as_bytes())?,
            };
            stage(source, &path, &s, raw, &migration::Plan::default(), &snaps)?;
            s
        }
    };
    let id = &state.vault;
    ensure!(state.remote == v.name, "Stage belongs to another source");
    if let Some(marker) = identity {
        ensure!(marker == *id, "Different vault identity");
        catch_up(&v, id, &path)?;
    } else {
        ensure!(
            active(&path, &db.remote)?.is_none(),
            "Missing identity on an activated vault"
        );
        let mut ids = snaps
            .iter()
            .map(collection::Snapshot::id)
            .collect::<Result<Vec<_>>>()?;
        ids.sort();
        ensure!(
            state.inventory == vault::digest(ids.concat().as_bytes())?,
            "Remote inventory changed. Review the original stage before bootstrap."
        );
        let issues: Vec<u8> =
            Connection::open(&path)?.query_row("SELECT issues FROM legacy", [], |r| r.get(0))?;
        ensure!(
            serde_json::from_slice::<Vec<String>>(&issues)?.is_empty(),
            "Resolve staging issues before starting sync"
        );
    }
    reconcile::reconcile(&path, id, &db, home, &snaps)?;
    let preview = projection::project(&path, id, &mut db, home, &snaps)?;
    check_components(&v, &path, id, &snaps)?;
    ensure!(
        fs::read(source)? == raw,
        "Local library changed. Retry activation."
    );
    transport::bootstrap(&v, id)?;
    transport::audit(&v, id, &path)?;
    let mut journal = Journal::open(&path, id)?;
    let sent = transport::flush(&v, id, &mut journal)?;
    transport::audit(&v, id, &path)?;
    ensure!(journal.pending_count()? == 0, "Pending changes remain");
    let mut sql = Connection::open(&path)?;
    let tx = sql.transaction()?;
    tx.execute_batch("CREATE TABLE IF NOT EXISTS activated(id INTEGER PRIMARY KEY CHECK(id=1),vault TEXT NOT NULL)")?;
    tx.execute("INSERT OR REPLACE INTO activated VALUES(1,?)", [id])?;
    tx.commit()?;
    println!(
        "Library sync active. {} games projected, {sent} records sent and verified.",
        preview.len()
    );
    Ok(())
}

fn cycle(source: &Path, before: Vec<u8>, disk: Vec<u8>, check_assets: bool) -> Result<Projection> {
    let _guard = lock(source)?;
    let home = source.parent().context("Missing profile")?;
    let mut db: Library = serde_json::from_slice(&before)?;
    let path = profiles::path(source, &db.remote)?;
    let id = active(&path, &db.remote)?.context("Library sync is inactive for this source")?;
    let v = db.vault();
    // Capture known, offline edits before receiving remote updates.
    reconcile::reconcile(&path, &id, &db, home, &[])?;
    let received = catch_up(&v, &id, &path)?;
    let snaps = collection::cache::inventory(&v, &home.join("inventory-v1.sqlite3"))?;
    let mut report =
        (check_assets && !db.pause_assets).then(|| assets::scan(&mut db, &id, home, &snaps));
    reconcile::reconcile(&path, &id, &db, home, &snaps)?;
    let accepted = projection::project(&path, &id, &mut db, home, &snaps)?;
    let mut journal = Journal::open(&path, &id)?;
    // New store receipts can advance the local binding during projection.
    // Block unattended updates from stale installations on a different device.
    if let Some(report) = &mut report {
        assets::scan_data(&mut db, &id, home, &snaps, report, |g| {
            Ok(journal
                .heads(&g.sync_id)?
                .iter()
                .any(|(_, field)| matches!(field,Update::GameData(id) if id==&g.sync_data)))
        });
    }
    let sent = if journal.pending_count()? > 0 {
        check_components(&v, &path, &id, &snaps)?;
        transport::flush(&v, &id, &mut journal)?
    } else {
        0
    };
    // A failed checkpoint is retryable on a later idle cycle. It is
    // independent of the accepted edits and their immutable history.
    let _ = transport::checkpoint(&v, &id, &mut journal);
    // Limit background downloads per cycle. Missing artwork must not block
    // unrelated game updates or replace explicit edits.
    let mut remaining = 6;
    for g in db.games.iter_mut().filter(|g| g.sync_vault == id) {
        for (slot, kind, path) in [
            ("cover", collection::Kind::Cover, &mut g.cover),
            ("art", collection::Kind::Art, &mut g.art),
        ] {
            if remaining == 0
                || g.info.cleared.contains(slot)
                || !matches!(path.try_exists(), Ok(false))
            {
                continue;
            }
            let Some(hash) = g.sync_assets.get(slot) else {
                continue;
            };
            let Some(s) = snaps
                .iter()
                .find(|s| s.listed_id == *hash && s.kind == kind)
            else {
                continue;
            };
            remaining -= 1;
            if let Ok(p) = s.cache_art(home, &v, hash) {
                *path = p;
            }
        }
    }
    Ok(Projection {
        _guard,
        before,
        disk,
        db,
        accepted,
        sent,
        received,
        report,
        inventory: snaps,
    })
}

struct Conflict {
    game: String,
    options: Vec<(String, Update)>,
}

fn conflicts(path: &Path, id: &str) -> Result<Vec<Conflict>> {
    let sql = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut fields=sql.prepare("SELECT game,field FROM events WHERE vault=? AND current=1 GROUP BY game,field HAVING count(*)>1")?;
    let mut values=sql.prepare("SELECT digest,value FROM events WHERE vault=? AND game=? AND field=? AND current=1 ORDER BY digest")?;
    let mut rows = fields.query([id])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        let game: String = row.get(0)?;
        let field: String = row.get(1)?;
        let mut choices = values.query(params![id, game, field])?;
        let mut options = Vec::new();
        while let Some(c) = choices.next()? {
            options.push((c.get(0)?, serde_json::from_slice(&c.get::<_, Vec<u8>>(1)?)?));
        }
        out.push(Conflict { game, options });
    }
    Ok(out)
}

#[derive(Default)]
pub struct Live {
    remote: String,
    pub(crate) vault: Option<String>,
    worker: Option<mpsc::Receiver<Result<Projection>>>,
    joining: Option<mpsc::Receiver<Result<()>>>,
    due: Option<Instant>,
    status: String,
    error: bool,
    conflicts: Vec<Conflict>,
    last_check: Option<Instant>,
    pub(crate) report: Option<assets::Report>,
}

impl Live {
    pub(crate) fn running(&self) -> bool {
        self.worker.is_some() || self.joining.is_some()
    }
}
impl Live {
    // Storage selection changes the library remote before the next frame
    // replaces Live. A previous frame's vault cannot approve save setup.
    pub(crate) fn owns_game(&self, remote: &str, g: &Game) -> bool {
        g.sync_vault.is_empty()
            || (self.remote == remote && self.vault.as_ref() == Some(&g.sync_vault))
    }
    pub(crate) fn requires_attention(&self) -> bool {
        self.error || !self.conflicts.is_empty()
    }
    pub(crate) fn has_conflict(&self, id: &str) -> bool {
        self.conflicts.iter().any(|c| c.game == id)
    }
    pub(crate) fn request_asset_check(&mut self) {
        self.last_check = None;
        self.changed();
    }

    pub(crate) fn new(path: &Path, remote: &str) -> Self {
        let mut s = Self {
            remote: remote.into(),
            ..Default::default()
        };
        match profiles::path(path, remote).and_then(|p| active(&p, remote)) {
            Ok(Some(id)) => {
                s.vault = Some(id);
                s.due = Some(Instant::now());
                s.status = "Checking library…".into();
            }
            Ok(None) => {}
            Err(e) => {
                s.status = e.to_string();
                s.error = true;
            }
        }
        s
    }
    pub(crate) fn tooltip(&self, remote: &str) -> String {
        let first = format!("Storage and settings · {remote}");
        if self.worker.is_some() {
            format!("{first}\nSyncing library metadata…")
        } else if self.status.is_empty() {
            first
        } else {
            format!("{first}\n{}", self.status)
        }
    }
    pub(crate) fn changed(&mut self) {
        if self.vault.is_some() {
            self.due = Some(Instant::now() + Duration::from_secs(2));
            if !self.error {
                self.status = "Checking for library changes…".into();
            }
        }
    }
}

impl App {
    pub(crate) fn visible_in_library(&self, index: usize) -> bool {
        let g = &self.db.games[index];
        self.live.owns_game(&self.db.remote, g)
            || (self.live.vault.is_none()
                && g.missing_components(self.path.parent().unwrap()).is_empty())
    }
    fn accept_projection(&mut self, p: Projection) -> Result<()> {
        ensure!(
            fs::read(&self.path)? == p.disk && serde_json::to_vec(&self.db)? == p.before,
            "Library changed during sync. Retrying."
        );
        let path = profiles::path(&self.path, &self.db.remote)?;
        ensure!(
            self.live.remote == self.db.remote
                && self.live.vault.is_some()
                && active(&path, &self.db.remote)? == self.live.vault,
            "Library source changed"
        );
        if serde_json::to_vec(&p.db)? != p.before {
            p.db.save(&self.path)?;
            self.db = p.db;
            self.tiles.clear();
            self.covers.clear();
        }
        reconcile::accepted(&path, &p.accepted)?;
        self.snapshots = p.inventory;
        self.file_projection_changed();
        if let Some(report) = p.report {
            self.live.last_check = Some(Instant::now());
            self.live.report = Some(report);
        }
        self.live.status = format!("Library synced · {} received · {} sent", p.received, p.sent);
        Ok(())
    }
    pub(crate) fn sync_library(&mut self, ctx: &Context) {
        if self.db.remote != self.live.remote {
            self.live = Live::new(&self.path, &self.db.remote);
            self.view.game = None;
        }
        if let Some(rx) = &self.live.joining {
            match rx.try_recv() {
                Err(mpsc::TryRecvError::Empty) => return,
                Ok(Ok(())) => self.live = Live::new(&self.path, &self.db.remote),
                outcome => {
                    self.live.joining = None;
                    self.live.error = true;
                    self.live.status = match outcome {
                        Ok(Err(e)) => e.to_string(),
                        _ => "Library connection interrupted".into(),
                    };
                }
            }
        }
        if self.live.vault.is_none() {
            return;
        }
        ctx.request_repaint_after(Duration::from_secs(3));
        if self.pending.is_some()
            || self.cloud.engaged()
            || self.importing()
            || self.db.runnable_imports()
            || self.edit.is_some()
            || self.manager.is_some()
            || self.engines_ui.folder.is_some()
        {
            return;
        }
        if let Some(rx) = &self.live.worker {
            let outcome = match rx.try_recv() {
                Err(mpsc::TryRecvError::Empty) => return,
                Err(_) => Err(anyhow::anyhow!("Sync worker stopped")),
                Ok(r) => r,
            };
            self.live.worker = None;
            let result = outcome.and_then(|p| self.accept_projection(p));
            self.live.error = result.is_err();
            if let Err(e) = result {
                self.live.status = format!("Library sync paused · {e}");
                self.live.conflicts = profiles::path(&self.path, &self.db.remote)
                    .and_then(|p| conflicts(&p, self.live.vault.as_ref().unwrap()))
                    .unwrap_or_else(|err| {
                        self.live
                            .status
                            .push_str(&format!(" · Cannot load conflicts ({err})"));
                        Vec::new()
                    });
            } else {
                self.live.conflicts.clear();
            }
            self.live.due.get_or_insert_with(|| {
                Instant::now() + Duration::from_secs(if self.live.error { 60 } else { 300 })
            });
        }
        if self.live.due.is_some_and(|at| at <= Instant::now()) {
            let snapshot = serde_json::to_vec(&self.db)
                .map_err(anyhow::Error::from)
                .and_then(|before| Ok((before, fs::read(&self.path)?)));
            let Ok((before, disk)) = snapshot else {
                self.live.error = true;
                self.live.status = "Cannot read local library".into();
                self.live.due = Some(Instant::now() + Duration::from_secs(60));
                return;
            };
            let (tx, rx) = mpsc::channel();
            self.live.worker = Some(rx);
            self.live.due = None;
            let src = self.path.clone();
            let check_assets = self
                .live
                .last_check
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(295));
            let wake = ctx.clone();
            std::thread::spawn(move || {
                let _ = tx.send(cycle(&src, before, disk, check_assets));
                wake.request_repaint();
            });
        }
    }
    pub(crate) fn library_sync_status(&mut self, ui: &mut Ui) {
        if self.live.vault.is_none() {
            if self.live.joining.is_some() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Joining encrypted library…");
                });
            } else {
                if self.live.error {
                    ui.label(&self.live.status);
                }
                let idle =
                    self.pending.is_none() && !self.cloud.engaged() && self.db.imports.is_empty();
                if ui.add_enabled(idle,Button::new("Join existing library sync")).on_hover_text("Sync titles, favorites, game data, artwork, engine and mod references with this encrypted source.").clicked(){
                    let src=self.path.clone();
                    let v=self.db.vault();
                    let wake=ui.ctx().clone();
                    let (tx,rx)=mpsc::channel();
                    self.live.joining=Some(rx);
                    std::thread::spawn(move||{
                        let result=(||->Result<()> {
                            let raw=fs::read(&src)?;
                            let db:Library=serde_json::from_slice(&raw)?;
                            ensure!(db.remote==v.name && db.vault().bin==v.bin,"Storage source changed");
                            ensure!(transport::identity(&v)?.is_some(),"No live library on this source");
                            activate(&src,&raw)
                        })();
                        let _=tx.send(result);
                        wake.request_repaint();
                    });
                }
            }
            ui.add_space(8.);
            return;
        }
        ui.horizontal_wrapped(|ui| {
            if self.live.worker.is_some() {
                ui.spinner();
                ui.label("Syncing library metadata…");
            } else {
                ui.label(&self.live.status);
                if self.live.vault.is_some() && ui.button("Sync now").clicked() {
                    self.live.due = Some(Instant::now());
                    self.live.last_check = None;
                }
            }
        });
        if self.live.vault.is_some() {
            ui.label("Portable engine settings sync automatically.");
        }
        let mut enabled = !self.db.pause_assets;
        if ui.checkbox(&mut enabled,"Automatically back up approved game data, artwork, engines and mods").on_hover_text("Choose game data folders in Files & backups. New files require review. Import transfers and daily plans run separately.").changed(){
            self.db.pause_assets = !enabled;
            self.live.last_check=None;
            self.save();
        }
        if enabled && let Some(report) = &self.live.report {
            report.show(ui);
        }
        if self.live.worker.is_none() && !self.live.conflicts.is_empty() {
            let mut choice = None;
            for (n, conflict) in self.live.conflicts.iter().enumerate() {
                let title = self
                    .db
                    .games
                    .iter()
                    .find(|g| {
                        g.sync_id == conflict.game
                            && Some(&g.sync_vault) == self.live.vault.as_ref()
                    })
                    .map_or(conflict.game.as_str(), |g| g.title.as_str());
                ui.push_id(n, |ui| {
                    ui.strong(format!("{title} · Choose the version to keep"));
                    ui.horizontal_wrapped(|ui| {
                        for (i, (_, value)) in conflict.options.iter().enumerate() {
                            let label = match value {
                                Update::Launch { slot, settings } => format!(
                                    "{} · {} · {} · {}\n{}",
                                    slot.key(),
                                    engines::mode_label(settings.mode()),
                                    settings.arguments.replace('\n', " "),
                                    settings.environment.replace('\n', " "),
                                    settings.config.as_ref().map_or_else(|| "Legacy launch settings".to_owned(), |c| {
                                        let p=&c.saves;
                                        let cadence=if p.enabled {format!("Every {} min",p.minutes)} else {"Off".to_owned()};
                                        format!("Saves {cadence} · ID {} · Group {} · Rule {} · Slots {} · Include {} · Exclude {}",
                                            p.key,p.group,c.rule,p.slots,p.include.join(", "),p.exclude.join(", "))
                                    })
                                ),
                                Update::Title(t) => format!("Title · {t}"),
                                Update::Favorite(true) => "Favorite".into(),
                                Update::Favorite(false) => "Not a favorite".into(),
                                Update::RetiredRuntime{build,..}=>format!("Retire engine {}",build.chars().take(10).collect::<String>()), Update::Asset { slot, digest } => format!(
                                    "{} · {}",
                                    slot.key(),
                                    digest.chars().take(12).collect::<String>()
                                ),
                                Update::GameData(d) => {
                                    format!("Backup · {}", d.chars().take(12).collect::<String>())
                                }
                            };
                            if ui.button(label).clicked() {
                                choice = Some((n, i));
                            }
                        }
                    });
                });
            }
            if let Some((n, i)) = choice {
                let c = &self.live.conflicts[n];
                let reviewed = c.options.iter().map(|(d, _)| d.clone()).collect::<Vec<_>>();
                let result = (|| -> Result<()> {
                    let _guard = lock(&self.path)?;
                    let path = profiles::path(&self.path, &self.db.remote)?;
                    ensure!(
                        self.live.remote == self.db.remote
                            && active(&path, &self.db.remote)? == self.live.vault,
                        "Storage changed. Refresh conflicts."
                    );
                    let mut j = Journal::open(&path, self.live.vault.as_ref().unwrap())?;
                    j.resolve(&c.game, c.options[i].1.clone(), &reviewed)
                })();
                if let Err(e) = result {
                    self.live.status = e.to_string();
                } else {
                    self.live.conflicts.remove(n);
                    self.live.due = Some(Instant::now());
                }
            }
        }
        ui.add_space(8.);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collection::{BLOCK, Kind, Snapshot};
    #[test]
    fn exclusive_sync_until_projection_is_released() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join(FILE);
        let guard = lock(&path)?;
        assert!(lock(&path).is_err());
        drop(guard);
        drop(lock(&path)?);
        Ok(())
    }
    #[test]
    #[ignore = "requires isolated versionfixture crypt remote"]
    #[cfg(target_os = "macos")]
    fn engine_version_lifecycle() -> Result<()> {
        ensure!(
            std::env::var("LK_DISPOSABLE").as_deref() == Ok("yes"),
            "Use isolated test vaults"
        );
        let tmp = tempfile::tempdir()?;
        let home = tmp.path();
        let path = home.join("library.json");
        let source = home.join("Game");
        fs::create_dir(&source)?;
        fs::write(source.join("file"), "fixture")?;
        let mut db = Library {
            remote: "versionfixture".into(),
            bin: "rclone".into(),
            per_engine: true,
            ..Default::default()
        };
        let v = db.vault();
        let snap = Snapshot::pack(
            &source,
            "Example".into(),
            Kind::Data,
            &source,
            &v,
            BLOCK,
            |_, _, _| Ok(()),
        )?;
        db.games.push(Game {
            title: snap.title.clone(),
            data: source.clone(),
            ..Default::default()
        });
        db.receipts.push(imports::Receipt {
            game_id: String::new(),
            id: snap.id()?,
            source: collection_ui::Source {
                title: snap.title.clone(),
                kind: Kind::Data,
                path: source.clone(),
                entry: source.clone(),
                remote: v.name.clone(),
            },
        });
        db.save(&path)?;
        run(&path, Action::Stage)?;
        let old = fs::read(&path)?;
        activate(&path, &old)?;
        assert_eq!(fs::read(&path)?, old);
        let ctx = Context::default();
        let mut app = App::new(&ctx, path.clone(), db);
        let refresh = |a: &mut App| -> Result<()> {
            let projected = cycle(
                &a.path,
                serde_json::to_vec(&a.db)?,
                fs::read(&a.path)?,
                false,
            )?;
            a.accept_projection(projected)
        };
        refresh(&mut app)?;

        let mut builds = vec![];
        for n in 1..=2 {
            let dir = home.join(n.to_string());
            let bundle = arch::fixture_app(&dir)?;
            fs::write(bundle.join("version"), n.to_string())?;
            let exe = bundle.join("Contents/MacOS/Night");
            let build = collection::fingerprint(&bundle, &exe)?;
            let engine = Engine {
                exe: exe.clone(),
                package_root: bundle.clone(),
                name: "Night".into(),
                shared_id: build.clone(),
                ..Default::default()
            };
            let s = Snapshot::pack(
                &bundle,
                "Night".into(),
                Kind::Runtime(build.clone()),
                &exe,
                &v,
                BLOCK,
                |_, _, _| Ok(()),
            )?;
            s.verify_remote(&v)?;
            // Simulate an older client with both references already linked.
            app.db.games[0].engines.push(engine);
            app.save();
            refresh(&mut app)?;
            assert!(app.db.games[0].previous_engines.is_empty());
            let source = collection_ui::sources(&app.db.games[0], &v.name)
                .into_iter()
                .find(|x| x.kind == s.kind)
                .unwrap();
            app.db.receipts.push(imports::Receipt {
                game_id: app.db.games[0].install_id.clone(),
                source,
                id: s.id()?,
            });
            builds.push((build, s.id()?));
            app.save();
            refresh(&mut app)?;
        }
        assert_eq!(app.db.games[0].sync_assets.len(), 2);
        assert!(app.db.games[0].previous_engines.is_empty());
        let old_engine = app.db.games[0].engines.remove(0);
        app.save();
        refresh(&mut app)?;
        let (old, digest) = &builds[0];
        let (new, hash) = &builds[1];
        let g = &app.db.games[0];
        assert_eq!(g.previous_engines.get(old), Some(digest));
        assert_eq!(g.sync_assets.get(&format!("runtime:{new}")), Some(hash));
        assert!(!g.sync_assets.contains_key(&format!("runtime:{old}")));
        let game = g.sync_id.clone();
        let mut fresh = g.clone();
        fresh.engines.clear();
        let options = install::choices_for(&fresh, home, &app.snapshots, &v.name);
        assert!(options.iter().any(|c| c.snapshot.listed_id == *hash));
        assert!(!options.iter().any(|c| c.snapshot.listed_id == *digest));
        let mut protected = g.clone();
        protected
            .sync_assets
            .insert(format!("runtime:{old}"), digest.clone());
        app.db.games[0].engines.push(old_engine);
        app.save();
        refresh(&mut app)?;
        assert_eq!(app.db.games[0].previous_engines.get(old), Some(digest));
        assert!(versions::remove(&path, &game, old, digest, &v).is_err());
        app.db.games[0].engines.pop();
        app.save();
        let point = recovery::capture(&v, home, vec![protected])?;
        let remove = || versions::remove(&path, &game, old, digest, &v);
        let err = remove().unwrap_err();
        assert!(err.to_string().contains("recovery point"), "{err:?}");
        v.run(&["deletefile", &format!("{}/recovery/{point}", v.root()?)])?;
        remove()?;
        refresh(&mut app)?;
        assert!(recovery::snapshot(&v, &v.root()?, digest).is_err());
        let latest = recovery::snapshot(&v, &v.root()?, hash)?;
        latest.verify_remote(&v)?;
        let target = home.join("restore");
        fs::create_dir(&target)?;
        latest.install(&target, &v)?;
        assert_eq!(
            fs::read_to_string(latest.package_root(&target)?.join("version"))?,
            "2"
        );
        assert_eq!(
            app.db.games[0].sync_assets.get(&format!("runtime:{new}")),
            Some(hash)
        );
        Ok(())
    }
    #[test]
    #[ignore = "requires isolated livefixture crypt remote"]
    fn live_home_roundtrip() -> Result<()> {
        ensure!(
            std::env::var("LK_DISPOSABLE").as_deref() == Ok("yes"),
            "Use isolated test vaults"
        );
        let tmp = tempfile::tempdir()?;
        let home = tmp.path();
        let path = home.join("library.json");
        let source = home.join("Game");
        fs::create_dir(&source)?;
        fs::write(source.join("file"), "fixture")?;
        let mut db = Library {
            remote: "livefixture".into(),
            bin: "rclone".into(),
            per_engine: true,
            ..Default::default()
        };
        let v = db.vault();
        let snap = Snapshot::pack(
            &source,
            "Example".into(),
            Kind::Data,
            &source,
            &v,
            BLOCK,
            |_, _, _| Ok(()),
        )?;
        db.games.push(Game {
            title: snap.title.clone(),
            data: source.clone(),
            ..Default::default()
        });
        db.receipts.push(imports::Receipt {
            game_id: String::new(),
            id: snap.id()?,
            source: collection_ui::Source {
                title: snap.title.clone(),
                kind: Kind::Data,
                path: source.clone(),
                entry: source.clone(),
                remote: v.name.clone(),
            },
        });
        db.save(&path)?;
        run(&path, Action::Stage)?;
        let old = fs::read(&path)?;
        activate(&path, &old)?;
        assert_eq!(fs::read(&path)?, old);
        let ctx = Context::default();
        let mut app = App::new(&ctx, path.clone(), db);
        let refresh = |a: &mut App| -> Result<()> {
            let projected = cycle(
                &a.path,
                serde_json::to_vec(&a.db)?,
                fs::read(&a.path)?,
                true,
            )?;
            a.accept_projection(projected)
        };
        refresh(&mut app)?;
        // An existing v1 cover is adopted only after checking its exact
        // local contents. A cloud-only device caches the image without installing game data.
        let cover = home.join("poster.png");
        image::RgbImage::new(8, 12).save(&cover)?;
        let poster = Snapshot::pack(
            &cover,
            "Example".into(),
            Kind::Cover,
            &cover,
            &v,
            BLOCK,
            |_, _, _| Ok(()),
        )?;
        app.db.games[0].cover = cover.clone();
        app.save();
        let observed = cycle(&path, serde_json::to_vec(&app.db)?, fs::read(&path)?, true)?;
        app.accept_projection(observed)?;
        assert_eq!(
            app.db.games[0].sync_assets.get("cover"),
            Some(&poster.id()?)
        );
        let peer = home.join("second").join("library.json");
        let local = Library {
            remote: v.name,
            bin: "rclone".into(),
            per_engine: true,
            ..Default::default()
        };
        local.save(&peer)?;
        // Join an encrypted vault on a second device whose original source
        // still has unsent changes. No second writer may reuse that DB.
        let prior = peer.with_file_name(FILE);
        let old_profile = Stage {
            remote: "other".into(),
            vault: random_id()?,
            source: String::new(),
            inventory: String::new(),
        };
        stage(
            &peer,
            &prior,
            &old_profile,
            &fs::read(&peer)?,
            &migration::Plan::default(),
            &[],
        )?;
        Journal::open(&prior, &old_profile.vault)?
            .enqueue(&random_id()?, Update::Favorite(true))?;
        let preserved = fs::read(&prior)?;
        assert_eq!(verify_profile(&peer, &local.vault())?, app.live.vault);
        run(&peer, Action::Activate)?;
        assert_ne!(profiles::path(&peer, &local.remote)?, prior);
        let mut other = App::new(&ctx, peer.clone(), local);
        refresh(&mut other)?;
        assert_eq!(other.db.games.len(), 1);
        assert_eq!(other.db.games[0].sync_id, app.db.games[0].sync_id);
        assert_eq!(other.db.games[0].sync_assets, app.db.games[0].sync_assets);
        assert_eq!(fs::read(&other.db.games[0].cover)?, fs::read(&cover)?);
        assert!(!poster.path(peer.parent().unwrap())?.exists());
        assert!(!other.db.games[0].data.exists());
        assert!(
            !other.db.games[0]
                .missing_components(peer.parent().unwrap())
                .is_empty()
        );
        other.db.games[0].favorite = true;
        other.save();
        refresh(&mut other)?;
        let result = cycle(&path, serde_json::to_vec(&app.db)?, fs::read(&path)?, true)?;
        app.db.games[0].title = "Renamed".into();
        app.save();
        assert!(app.accept_projection(result).is_err());
        refresh(&mut app)?;
        assert!(app.db.games[0].favorite);
        assert_eq!(app.db.games[0].data, source);
        assert_eq!(app.db.games[0].cover, cover);
        assert_eq!(
            app.db.games[0].sync_assets.get("cover"),
            Some(&poster.id()?)
        );
        refresh(&mut other)?;
        assert_eq!(other.db.games[0].title, "Renamed");
        assert_eq!(Library::load(&peer)?.games[0].title, "Renamed");
        assert!(other.visible_in_library(0));
        other.live.vault = None;
        assert!(!other.visible_in_library(0));
        let v = app.db.vault();
        let key = recovery::capture(&v, peer.parent().unwrap(), other.db.games.clone())?;
        let restored = recovery::restore(&v, &key, &home.join("third"), true)?;
        assert_eq!(restored[0].title, "Renamed");
        assert_eq!(restored[0].sync_data, snap.id()?);
        assert_eq!(fs::read(&prior)?, preserved);
        assert_eq!(
            Journal::open(&prior, &old_profile.vault)?.pending_count()?,
            1
        );
        // Publish from a configured device. The second device has no engine packages.
        other.live.vault = app.live.vault.clone();
        for (i, mode) in [
            engines::Mode::Data,
            engines::Mode::Executable,
            engines::Mode::Modern,
            engines::Mode::External,
        ]
        .into_iter()
        .enumerate()
        {
            app.db.games[0].engines.push(Engine {
                name: format!("Player {i}"),
                mode,
                arguments: "--fullscreen".into(),
                environment: "SDL_RENDER_VSYNC=1".into(),
                saves: saves::Profile {
                    enabled: i != 3,
                    key: format!("game-{i}"),
                    minutes: 5,
                    approved_remote: "only-here".into(),
                    folders: std::array::from_fn(|_| "/private/device".into()),
                    ..Default::default()
                },
                ..Default::default()
            });
        }
        app.save();
        refresh(&mut app)?;
        refresh(&mut other)?;
        assert_eq!(other.db.games[0].sync_launch.len(), 4);
        for e in &app.db.games[0].engines {
            let mut restored = Engine {
                name: e.name.clone(),
                ..Default::default()
            };
            restored.apply_portable(&other.db.games[0].sync_launch[&e.launch_slot().key()]);
            assert_eq!(restored.portable(), e.portable());
            assert!(restored.saves.folder().as_os_str().is_empty());
            other.db.games[0].engines.push(restored);
        }
        other.save();
        refresh(&mut other)?;
        other.db.games[0].engines[2].saves.minutes = 15;
        other.save();
        refresh(&mut other)?;
        refresh(&mut app)?;
        let p = &app.db.games[0].engines[2].saves;
        assert_eq!(p.minutes, 15);
        assert_eq!(p.approved_remote, "only-here");
        assert_eq!(p.folder(), Path::new("/private/device"));
        app.live.vault = Some(old_profile.vault);
        assert!(!app.visible_in_library(0));
        Ok(())
    }
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "isolated vault"]
    fn native_mac_game_two_devices() -> Result<()> {
        ensure!(
            std::env::var("LK_DISPOSABLE").as_deref() == Ok("yes"),
            "Fixtures only"
        );
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let ctx = Context::default();
        let library = || Library {
            remote: "nativefixture".into(),
            bin: "rclone".into(),
            per_engine: true,
            ..Default::default()
        };
        let path = root.join("first/library.json");
        let mut db = library();
        let v = db.vault();
        let folder = root.join("Store");
        let bundle = arch::fixture_app(&folder)?;
        let standalone = arch::fixture_app(&root)?;
        fs::write(folder.join("levels"), b"game files")?;
        for (title, data) in [
            ("Store", folder.clone()),
            ("Standalone", standalone.clone()),
        ] {
            let mut game = Game {
                title: title.into(),
                data,
                ..Default::default()
            };
            game.detect_app();
            assert!(game.ready() && game.simple_mac_game());
            let mut sources = collection_ui::sources(&game, &v.name);
            assert_eq!(sources.len(), 1);
            let source = sources.remove(0);
            assert!(source.primary());
            let snap = Snapshot::backup(
                &source.path,
                title.into(),
                source.kind.clone(),
                &source.entry,
                &v,
            )?;
            assert!(snap.mac_bundle() || snap.contains_app());
            db.receipts.push(imports::Receipt {
                game_id: String::new(),
                source,
                id: snap.id()?,
            });
            db.games.push(game);
        }
        assert_eq!(db.games[0].launch, bundle);
        db.save(&path)?;
        run(&path, Action::Stage)?;
        activate(&path, &fs::read(&path)?)?;
        let peer = root.join("second/library.json");
        let local = library();
        local.save(&peer)?;
        run(&peer, Action::Activate)?;
        let mut app = App::new(&ctx, peer.clone(), local);
        let refresh = |app: &mut App| -> Result<()> {
            let p = cycle(&peer, serde_json::to_vec(&app.db)?, fs::read(&peer)?, true)?;
            app.accept_projection(p)
        };
        refresh(&mut app)?;
        assert_eq!(app.db.games.len(), 2);
        for i in 0..2 {
            assert!(app.needs_install(i));
            crate::restore::check_mac_preview(&mut app, i);
            let home = peer.parent().unwrap();
            let choices = install::choices(&app.db.games[i], home, &app.snapshots);
            assert_eq!(choices.len(), 1);
            assert!(choices[0].required && choices[0].recommended && choices[0].compatible);
            let plan =
                install::Plan::new(&app, i, home.to_owned(), vec![choices[0].snapshot.clone()])?;
            app.finish_install(plan.run(app.db.vault())?)?;
            let game = &app.db.games[i];
            assert!(game.ready() && game.simple_mac_game());
            assert!(game.launch.starts_with(home));
            assert!(!app.needs_install(i));
            if game.title == "Store" {
                assert_eq!(fs::read(game.data.join("levels"))?, b"game files");
            }
            assert_eq!(app.backup_summary(i).0, "Cloud copy");
        }
        refresh(&mut app)?;
        assert_eq!(app.db.games.len(), 2);
        assert!(app.db.games.iter().all(Game::ready));
        fs::rename(&standalone, folder.join("Second.app"))?;
        assert!(arch::folder_app(&folder).is_none());
        Ok(())
    }
}
