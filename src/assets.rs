//! Local asset enrollment, idle checks and explicit installs. Cloud metadata
//! can identify a version but can never select a local upload path.
use super::*;
use collection::{Kind, Snapshot};
use collection_ui::{Source, sources};
use std::collections::BTreeMap;
mod data;
pub(crate) use data::{check_job, scan_data};

pub(crate) fn same(a: &Source, b: &Source) -> bool {
    a.kind == b.kind && a.remote == b.remote && a.path == b.path && a.entry == b.entry
}

#[derive(Default)]
pub(crate) struct Report {
    checked: usize,
    unchanged: usize,
    queued: usize,
    review: Vec<String>,
    by_game: BTreeMap<String, String>,
}

impl Report {
    pub(crate) fn game_review(&self, id: &str) -> Option<&str> {
        self.by_game.get(id).map(String::as_str)
    }
    fn flag(&mut self, g: &Game, issue: String) {
        let entry = self.by_game.entry(g.sync_id.clone()).or_default();
        if !entry.is_empty() {
            entry.push('\n');
        }
        entry.push_str(&issue);
        self.review.push(format!("{} · {issue}", g.title));
    }

    pub(crate) fn show(&self, ui: &mut Ui) {
        ui.label(format!(
            "Last backup check  ·  {} matched  ·  {} unchanged listings  ·  {} queued  ·  {} need review",
            self.checked,
            self.unchanged,
            self.queued,
            self.review.len()
        ));
        if !self.review.is_empty() {
            ui.collapsing("Review asset backups", |ui| {
                for issue in &self.review {
                    ui.label(issue);
                }
                ui.label(
                    "Check the files before backing up manually. Previous versions are retained.",
                );
            });
        }
    }
}

pub(crate) fn scan(db: &mut Library, vault: &str, home: &Path, snaps: &[Snapshot]) -> Report {
    let mut report = Report::default();
    let mut work = Vec::<(Source, Vec<usize>)>::new();
    for (idx, g) in db
        .games
        .iter()
        .enumerate()
        .filter(|(_, g)| g.sync_vault == vault && !g.sync_id.is_empty())
    {
        for s in sources(g, &db.remote) {
            if sync_stage::asset_key(&s.kind).is_some() {
                if let Some((_, games)) = work.iter_mut().find(|(prev, _)| same(prev, &s)) {
                    games.push(idx);
                } else {
                    work.push((s, vec![idx]));
                }
            }
        }
        for (label, p) in [("Cover", &g.cover), ("Banner", &g.art), ("Mods", &g.mods)] {
            if !p.as_os_str().is_empty() && !p.exists() && recovery::managed_id(home, p).is_none() {
                report.flag(g, format!("{label} · Local path unavailable"));
            }
        }
        for m in &g.mod_library.packages {
            if m.remote == db.remote && !m.folder.is_dir() {
                report.flag(g, format!("Mod · {} · Local folder unavailable", m.name));
            }
        }
        for e in &g.engines {
            if !installed(&e.exe) && recovery::managed_id(home, &e.exe).is_none() {
                report.flag(g, format!("{} · Engine unavailable", e.name));
            }
        }
    }
    let by_id = snaps
        .iter()
        .map(|s| (s.listed_id.as_str(), s))
        .collect::<BTreeMap<_, _>>();
    for (s, games) in work {
        let result = (|| -> Result<()> {
            s.check(home)?;
            if s.kind.is_mod() {
                mods::approved(db, &s.path, home)?;
            }
            let receipt = db.receipts.iter().find(|r| same(&r.source, &s));
            let Some(receipt) = receipt else {
                // A v1 title is just a candidate filter. Require exact package
                // structure, entry and block contents before adopting a receipt.
                let mut found = None;
                for snap in snaps
                    .iter()
                    .filter(|snap| snap.kind == s.kind && snap.title == s.title)
                {
                    if asset_scan::matches(&s, snap)? {
                        ensure!(found.is_none(), "Multiple matching versions");
                        found = Some(snap.id()?);
                    }
                }
                // The artwork cache is populated by image_file with content-addressed names.
                if found.is_none()
                    && matches!(s.kind, Kind::Cover | Kind::Art)
                    && s.path.parent() == Some(home.join("Artwork").as_path())
                {
                    let fingerprint = asset_scan::inspect(&s, home, None)?;
                    let digest = vault::digest(fs::File::open(&s.path)?)?;
                    ensure!(
                        s.path.file_stem().and_then(|n| n.to_str()) == Some(&digest),
                        "Review modified cache file"
                    );
                    if db.queue_asset(s.clone(), vault, fingerprint) {
                        report.queued += 1;
                    }
                    return Ok(());
                }
                let id = found.context("Back up once to enable automatic checks")?;
                db.receipts.push(imports::Receipt {
                    game_id: String::new(),
                    source: s.clone(),
                    id,
                });
                report.checked += 1;
                return Ok(());
            };
            let prev = *by_id
                .get(receipt.id.as_str())
                .context("Previous backup is missing from this library")?;
            ensure!(
                prev.kind == s.kind && prev.id()? == receipt.id,
                "Incorrect backup receipt"
            );
            if asset_scan::matches(&s, prev)? {
                report.checked += 1;
                return Ok(());
            }
            let fingerprint = asset_scan::inspect(&s, home, Some(prev))?;
            if db.queue_asset(s.clone(), vault, fingerprint) {
                report.queued += 1;
            } else {
                anyhow::bail!("Check the existing job in Transfers")
            }
            Ok(())
        })();
        if let Err(e) = result {
            for idx in games {
                report.flag(
                    &db.games[idx],
                    format!("{} · {e}", collection_ui::label(&s.kind)),
                );
            }
        }
    }
    report
}

pub(crate) struct Restored {
    vault: String,
    game: String,
    snapshot: Snapshot,
    path: PathBuf,
    engine: Option<Engine>,
}

fn restore(
    s: Snapshot,
    home: &Path,
    scanner: &Path,
    v: &Vault,
    vault: String,
    game: String,
) -> Result<Restored> {
    sync_stage::require_identity(v, &vault)?;
    let path = s.path(home)?;
    let root = s.package_root(home)?;
    let dir = root.parent().context("Missing package")?;
    if dir.try_exists()? {
        ensure!(
            dir.parent()
                .context("Missing install root")?
                .symlink_metadata()?
                .is_dir(),
            "Linked installation root"
        );
        s.unchanged(dir)?;
    } else {
        s.install(home, v)?;
    }
    let engine = match &s.kind {
        Kind::Art | Kind::Cover => {
            ensure!(path.symlink_metadata()?.is_file(), "Artwork file missing");
            None
        }
        Kind::Runtime(_) | Kind::Engine(_) => {
            ensure!(
                arch::native(&s.platform) && arch::probe(&path)? == s.platform,
                "Incompatible engine"
            );
            market::scan(&root, scanner)?;
            #[cfg(target_os = "macos")]
            if path
                .ancestors()
                .any(|p| p.extension().is_some_and(|e| e == "app"))
            {
                market::quarantine(&path)?;
            }
            let (id, name) = match &s.kind {
                Kind::Runtime(id) => (id.clone(), s.title.clone()),
                Kind::Engine(name) => (String::new(), name.clone()),
                _ => unreachable!(),
            };
            let mut e = shared::describe(root, path.clone(), id);
            e.name = name;
            Some(e)
        }
        _ => anyhow::bail!("Unexpected asset"),
    };
    Ok(Restored {
        vault,
        game,
        snapshot: s,
        path,
        engine,
    })
}

impl App {
    pub(crate) fn finish_asset(&mut self, item: Restored) -> Result<String> {
        let s = item.snapshot;
        let key = sync_stage::asset_key(&s.kind).context("Unknown asset")?;
        let id = s.id()?;
        ensure!(
            self.live.vault.as_ref() == Some(&item.vault),
            "Cloud library changed"
        );
        let (i, g) = self
            .db
            .games
            .iter_mut()
            .enumerate()
            .find(|(_, g)| {
                g.sync_id == item.game
                    && g.sync_vault == item.vault
                    && g.sync_assets.get(&key) == Some(&id)
            })
            .context("Game or asset version changed. Files remain in managed storage.")?;
        if let Some(e) = item.engine {
            let matches = |old: &Engine| {
                if e.shared_id.is_empty() {
                    old.shared_id.is_empty() && old.name == e.name
                } else {
                    old.shared_id == e.shared_id
                }
            };
            if let Some(old) = g.engines.iter_mut().find(|old| matches(old)) {
                ensure!(!old.exe.try_exists()?, "Existing engine protected.");
                old.exe = e.exe.clone();
                old.package_root = e.package_root.clone();
            } else {
                g.engines.push(e.clone());
            }
            if owned::owner(&e.exe).is_none()
                && !e.shared_id.is_empty()
                && !self
                    .db
                    .pool
                    .iter()
                    .any(|old| matches(old) && installed(&old.exe))
            {
                self.db.pool.retain(|old| !matches(old));
                self.db.pool.push(e);
            }
        } else {
            let target = if s.kind == Kind::Art {
                &mut g.art
            } else {
                &mut g.cover
            };
            ensure!(!target.try_exists()?, "Existing artwork protected");
            *target = item.path;
            self.tiles.remove(&i);
            self.covers.remove(&i);
        }
        if let Some(source) = sources(g, &self.db.remote)
            .into_iter()
            .find(|src| src.kind == s.kind)
        {
            self.record_import(&source, &s);
        }
        self.db.save(&self.path)?;
        Ok(format!("{} restored", collection_ui::label(&s.kind)))
    }

    pub(crate) fn asset_rows(&mut self, ui: &mut Ui, i: usize, engines: bool) {
        let g = &self.db.games[i];
        if self.live.vault.as_ref() != Some(&g.sync_vault) {
            return;
        }
        let mut selected = None;
        for (key, id) in &g.sync_assets {
            if key == "mods"
                || engines != (key.starts_with("runtime:") || key.starts_with("engine:"))
            {
                continue;
            }
            let Some(s) = self.snapshots.iter().find(|s| {
                s.listed_id == *id && sync_stage::asset_key(&s.kind).as_ref() == Some(key)
            }) else {
                ui.label(format!("{key} · Cloud version unavailable locally"));
                continue;
            };
            let (name, linked) = match &s.kind {
                Kind::Art => ("Banner", g.art.exists()),
                Kind::Cover => ("Cover", g.cover.exists()),
                Kind::Engine(n) => (
                    n.as_str(),
                    g.engines
                        .iter()
                        .any(|e| e.shared_id.is_empty() && e.name == *n && installed(&e.exe)),
                ),
                Kind::Runtime(r) => (
                    s.title.as_str(),
                    g.engines
                        .iter()
                        .any(|e| e.shared_id == *r && installed(&e.exe)),
                ),
                _ => continue,
            };
            if engines && linked {
                continue;
            }
            ui.horizontal_wrapped(|ui| {
                ui.strong(name);
                ui.colored_label(MUTED, "Cloud copy").on_hover_text(id);
                if linked {
                    ui.label("Linked locally");
                } else if engines && !arch::native(&s.platform) {
                    ui.label(arch::label(&s.platform));
                } else if ui
                    .add_enabled(
                        self.pending.is_none() && !self.cloud.engaged() && !self.importing(),
                        Button::new(if engines { "Install engine" } else { "Restore" }),
                    )
                    .clicked()
                {
                    selected = Some(s.clone());
                }
            });
        }
        if let Some(s) = selected {
            let (vault, game) = (g.sync_vault.clone(), g.sync_id.clone());
            let home = self.path.parent().unwrap().to_owned();
            let owner = g.install_id.clone();
            let scanner = self.db.scanner.clone();
            self.start("Restoring cloud asset", move |v| {
                let home = if owner.is_empty() {
                    home
                } else {
                    owned::root(&home, &owner)?
                };
                Ok(Task::Asset(Box::new(restore(
                    s, &home, &scanner, &v, vault, game,
                )?)))
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires isolated assetfixture crypt remote"]
    fn enrolled_assets_survive_restart_and_restore() -> Result<()> {
        ensure!(
            std::env::var("LK_DISPOSABLE").as_deref() == Ok("yes"),
            "Use isolated vaults"
        );
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let home = root.join("local");
        fs::create_dir(&home)?;
        let local = home.join("library.json");
        let art = root.join("cover.png");
        fs::write(&art, include_bytes!("../mark.png"))?;
        let id = "1".repeat(32);
        let game = "2".repeat(32);
        let mut db = Library {
            remote: "assetfixture".into(),
            bin: "rclone".into(),
            per_engine: true,
            ..Default::default()
        };
        let v = db.vault();
        sync_stage::bootstrap_fixture(&v, &id)?;
        assert!(sync_stage::require_identity(&v, &"3".repeat(32)).is_err());
        let old = Snapshot::backup(&art, "Game".into(), Kind::Cover, &art, &v)?;
        db.games.push(Game {
            title: "Game".into(),
            sync_id: game.clone(),
            sync_vault: id.clone(),
            cover: art.clone(),
            ..Default::default()
        });
        let inventory = vec![old.clone()];
        assert_eq!(scan(&mut db, &id, &home, &inventory).checked, 1);
        assert_eq!(db.receipts.len(), 1);
        assert!(db.imports.is_empty());
        fs::write(&art, include_bytes!("../keep.png"))?;
        fs::File::open(&art)?
            .set_modified(std::time::SystemTime::now() - Duration::from_secs(60))?;
        assert_eq!(scan(&mut db, &id, &home, &inventory).queued, 1);
        assert_eq!(scan(&mut db, &id, &home, &inventory).queued, 0);
        db.save(&local)?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, local.clone(), Library::load(&local)?);
        app.live.vault = Some(id.clone());
        app.db.pause_assets = true;
        app.import_poll(&ctx);
        assert!(!app.importing());
        app.db.pause_assets = false;
        let start = std::time::Instant::now();
        while !app.db.imports.is_empty() {
            ensure!(
                start.elapsed() < Duration::from_secs(45)
                    && (app.db.runnable_imports() || app.importing()),
                "Automatic upload failed"
            );
            app.import_poll(&ctx);
            std::thread::sleep(Duration::from_millis(20));
        }
        let snap = app.snapshots[0].clone();
        assert_ne!(snap.id()?, old.id()?);
        assert_eq!(app.db.receipts.len(), 1);
        assert_eq!(app.db.receipts[0].id, snap.id()?);
        old.verify_remote(&v)?;
        let other = root.join("other");
        let item = restore(
            snap.clone(),
            &other,
            Path::new(""),
            &v,
            id.clone(),
            game.clone(),
        )?;
        assert_eq!(fs::read(&item.path)?, fs::read(&art)?);
        app.db.games[0]
            .sync_assets
            .insert("cover".into(), snap.id()?);
        assert!(app.finish_asset(item).is_err());
        assert_eq!(app.db.games[0].cover, art);
        let item = restore(
            snap.clone(),
            &other,
            Path::new(""),
            &v,
            id.clone(),
            game.clone(),
        )?;
        app.db.games[0].cover.clear();
        app.finish_asset(item)?;
        assert_eq!(app.db.games[0].cover, snap.path(&other)?);
        fs::write(snap.path(&other)?, "keep this")?;
        assert!(restore(snap, &other, Path::new(""), &v, id.clone(), game.clone()).is_err());
        let exe = root.join("test-engine.exe");
        fs::copy(std::env::current_exe()?, &exe)?;
        let runtime = collection::fingerprint(&exe, &exe)?;
        let engine = Snapshot::backup(
            &exe,
            "Engine".into(),
            Kind::Runtime(runtime.clone()),
            &exe,
            &v,
        )?;
        app.db.games[0]
            .sync_assets
            .insert(format!("runtime:{runtime}"), engine.id()?);
        let item = restore(engine.clone(), &other, Path::new(""), &v, id, game)?;
        app.finish_asset(item)?;
        assert_eq!(app.db.games[0].active, 0);
        assert_eq!(app.db.games[0].engines[0].exe, engine.path(&other)?);
        assert_eq!(app.db.pool[0].shared_id, runtime);
        engine.verify_source(&app.db.pool[0].exe)?;
        Ok(())
    }
}
