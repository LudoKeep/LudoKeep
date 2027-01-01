//! Watch original installations independently of asset slots. An inventory
//! receipt identifies the baseline. Only local consent allows a new upload.
use super::*;
use sha2::{Digest, Sha256};

impl Game {
    fn primary_kind(&self) -> Kind {
        if self.standalone_app() {
            Kind::Launcher
        } else {
            Kind::Data
        }
    }
    pub(crate) fn data_scope(&self, remote: &str) -> Option<String> {
        if self.sync_id.is_empty()
            || self.sync_vault.is_empty()
            || remote.is_empty()
            || (!self.standalone_app() && self.data.as_os_str().is_empty())
            || !self.primary_path().is_absolute()
        {
            return None;
        }
        let fields = (&self.sync_id, &self.sync_vault, remote, self.primary_path());
        if self.standalone_app() {
            return vault::digest(serde_json::to_vec(&("mac-app", fields)).ok()?.as_slice()).ok();
        }
        vault::digest(serde_json::to_vec(&fields).ok()?.as_slice()).ok()
    }

    pub(crate) fn auto_data_enabled(&self, remote: &str) -> bool {
        !self.auto_data_scope.is_empty()
            && self.data_scope(remote).as_deref() == Some(&self.auto_data_scope)
    }
}

fn receipt<'a>(db: &'a Library, g: &Game) -> Result<&'a str> {
    let mut rows = db.receipts.iter().filter(|r| {
        r.source.kind == g.primary_kind()
            && r.source.remote == db.remote
            && r.source.path == g.primary_path()
            && r.source.entry == g.primary_path()
    });
    let id = &rows
        .next()
        .context("Back up the game data once to start checks")?
        .id;
    ensure!(
        rows.next().is_none() && g.sync_data == *id,
        "Review the linked game version"
    );
    Ok(id)
}

fn overlap(path: &Path, other: &Path) -> bool {
    if !other.is_absolute() {
        return false;
    }
    let real = other.canonicalize().unwrap_or_else(|_| other.to_owned());
    real.starts_with(path) || path.starts_with(real)
}

fn allowed(db: &Library, g: &Game, home: &Path) -> Result<()> {
    ensure!(
        g.auto_data_enabled(&db.remote),
        "Review game data changes before backing up"
    );
    if g.standalone_app() {
        ensure!(g.mac_game(), "Review the changed Mac application");
    }
    let path = g.primary_path().canonicalize()?;
    ensure!(
        !overlap(&path, home) || owned::belongs(g, &path),
        "Managed game data changed. Review the installation."
    );
    for other in &db.games {
        ensure!(
            std::ptr::eq(other, g) || !overlap(&path, other.primary_path()),
            "Overlapping game folders"
        );
        ensure!(
            other.profiles().all(|p| !overlap(&path, &p.folder()))
                && !overlap(&path, &other.mods)
                && other
                    .mod_library
                    .packages
                    .iter()
                    .all(|p| p.folder.as_os_str().is_empty() || !overlap(&path, &p.folder)),
            "A save or mod folder overlaps this game"
        );
    }
    stores::check_update(g)?;
    Ok(())
}

// Never use a metadata match as an upload fingerprint. It only avoids
// rereading large, unchanged game files between idle checks.
fn stamp(g: &Game, remote: &str, id: &str, files: &[collection::FileInfo]) -> Result<String> {
    let mut digest = Sha256::new();
    digest.update(serde_json::to_vec(&(g.data_scope(remote), id, files))?);
    let parent = g.primary_path().parent().context("Game data unavailable")?;
    for f in files {
        let m = parent.join(&f.path).symlink_metadata()?;
        digest.update(
            m.modified()?
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos()
                .to_le_bytes(),
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            digest.update(m.ino().to_le_bytes());
            digest.update(m.ctime().to_le_bytes());
            digest.update(m.ctime_nsec().to_le_bytes());
        }
    }
    Ok(hex::encode(digest.finalize()))
}

fn inspect(
    db: &mut Library,
    i: usize,
    home: &Path,
    snaps: &BTreeMap<&str, &Snapshot>,
    report: &mut Report,
) -> Result<()> {
    let g = &db.games[i];
    let managed = recovery::managed_id(home, g.primary_path());
    if (!g.standalone_app() && g.data.as_os_str().is_empty())
        || (managed.is_some() && !g.primary_path().try_exists()?)
    {
        return Ok(());
    }
    ensure!(
        crate::engines::available(g.primary_path()),
        "Local game data unavailable. Reconnect the drive or locate the game."
    );
    let id = if let Some(digest) = managed {
        digest
    } else {
        receipt(db, g)?
    };
    let previous = *snaps.get(id).context("Cloud version unavailable")?;
    ensure!(
        previous.kind == g.primary_kind() && previous.id()? == id,
        "Incorrect game backup receipt"
    );
    let s = Source {
        title: g.title.clone(),
        kind: g.primary_kind(),
        path: g.primary_path().to_owned(),
        entry: g.primary_path().to_owned(),
        remote: db.remote.clone(),
    };
    s.check(home)?;
    asset_scan::check_root(&s.path)?;
    let files = collection::inventory(&s.path)?;
    let tag = stamp(g, &db.remote, id, &files)?;
    if files == previous.files() {
        if tag == g.data_checked {
            report.unchanged += 1;
            return Ok(());
        }
        if asset_scan::matches(&s, previous)? {
            ensure!(
                tag == stamp(g, &db.remote, id, &files)?,
                "Game changed during check"
            );
            db.games[i].data_checked = tag;
            report.checked += 1;
            return Ok(());
        }
    }
    ensure!(
        managed.is_none(),
        "Managed game data changed. Review the installation."
    );
    ensure!(
        files.len() == previous.files().len()
            && files
                .iter()
                .zip(previous.files())
                .all(|(a, b)| a.path == b.path && a.dir == b.dir && a.link == b.link),
        "Files added, removed or renamed. Review before backing up."
    );
    allowed(db, g, home)?;
    let fingerprint = asset_scan::inspect(&s, home, Some(previous))?;
    ensure!(
        tag == stamp(g, &db.remote, id, &files)?,
        "Game changed during check"
    );
    stores::check_update(g)?;
    let vault = g.sync_vault.clone();
    ensure!(
        db.queue_asset(s, &vault, fingerprint),
        "Review the existing job in Transfers"
    );
    report.queued += 1;
    Ok(())
}

pub(crate) fn scan_data(
    db: &mut Library,
    vault: &str,
    home: &Path,
    snapshots: &[Snapshot],
    report: &mut Report,
    current: impl Fn(&Game) -> Result<bool>,
) {
    let snaps = snapshots
        .iter()
        .filter(|s| s.primary())
        .map(|s| (s.listed_id.as_str(), s))
        .collect::<BTreeMap<_, _>>();
    for i in 0..db.games.len() {
        let g = &db.games[i];
        if g.sync_id.is_empty() || g.sync_vault != vault {
            continue;
        }
        let status = current(g).and_then(|matches| {
            ensure!(
                matches,
                "A different game version is current in the cloud. Review before backing up."
            );
            inspect(db, i, home, &snaps, report)
        });
        if let Err(e) = status {
            db.games[i].data_checked.clear();
            report.flag(&db.games[i], format!("Game data · {e}"));
        }
    }
}

// A queued job can outlive a permission change, a disconnect or a restart.
pub(crate) fn check_job(db: &Library, s: &Source, vault: &str, home: &Path) -> Result<()> {
    ensure!(
        s.primary() && s.path == s.entry && s.remote == db.remote,
        "Game source changed"
    );
    let g = db
        .games
        .iter()
        .find(|g| {
            g.primary_kind() == s.kind
                && g.primary_path() == s.path
                && g.sync_vault == vault
                && g.title == s.title
        })
        .context("Game data no longer linked")?;
    receipt(db, g)?;
    allowed(db, g, home)
}

impl App {
    pub(crate) fn game_data_setting(&mut self, ui: &mut Ui, i: usize) {
        let g = &self.db.games[i];
        if (!g.standalone_app() && g.data.as_os_str().is_empty())
            || !crate::engines::available(g.primary_path())
            || recovery::managed_id(self.path.parent().unwrap(), g.primary_path()).is_some()
            || self.live.vault.as_ref() != Some(&g.sync_vault)
        {
            return;
        }
        let mut enabled = g.auto_data_enabled(&self.db.remote);
        let available = enabled || receipt(&self.db, g).is_ok();
        let help = if available {
            "Upload updates to existing game files while idle. New, removed, hidden or sensitive files require review. Saves sync separately."
        } else {
            "Back up this game data first and wait for library sync."
        };
        let response = ui
            .add_enabled(
                available && !self.importing() && !self.cloud.engaged(),
                Checkbox::new(&mut enabled, "Automatically back up game updates"),
            )
            .on_hover_text(help)
            .on_disabled_hover_text(help);
        if response.changed() {
            let scope = if enabled {
                g.data_scope(&self.db.remote).unwrap_or_default()
            } else {
                String::new()
            };
            self.db.games[i].auto_data_scope = scope;
            self.live.request_asset_check();
            self.save();
        }
        if enabled && self.db.pause_assets {
            ui.colored_label(MUTED, "Automatic backup is paused for this library.");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn update(file: &Path, bytes: &[u8]) -> Result<()> {
        fs::write(file, bytes)?;
        fs::File::options()
            .write(true)
            .open(file)?
            .set_modified(std::time::SystemTime::now() - Duration::from_secs(120))?;
        Ok(())
    }
    const GAME: &str = "22222222222222222222222222222222";
    const VAULT: &str = "11111111111111111111111111111111";
    fn fixture(root: &Path) -> Result<(Library, Snapshot, PathBuf)> {
        let data = root.join("steamapps/common/Fixture");
        let home = root.join("profile");
        fs::create_dir_all(&data)?;
        fs::create_dir(&home)?;
        update(&data.join("game.bin"), b"one")?;
        let mut g = Game {
            title: "Fixture".into(),
            sync_id: GAME.into(),
            sync_vault: VAULT.into(),
            data: data.clone(),
            ..Default::default()
        };
        g.info.steam_id = "7".into();
        let mut snap: Snapshot = serde_json::from_value(serde_json::json!({
            "schema":1,"title":"Fixture","kind":"Data","platform":"","entry":"Fixture",
            "files":collection::inventory(&data)?,
            "blocks":[vault::digest(b"one".as_slice())?],"block_size":collection::BLOCK
        }))?;
        snap.listed_id = snap.id()?;
        g.sync_data = snap.listed_id.clone();
        let remote = "datafixture";
        let source = sources(&g, remote).remove(0);
        let db = Library {
            games: vec![g],
            remote: remote.into(),
            per_engine: true,
            receipts: vec![imports::Receipt {
                game_id: String::new(),
                source,
                id: snap.listed_id.clone(),
            }],
            ..Default::default()
        };
        Ok((db, snap, home))
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn native_mac_game_updates_are_scoped() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let home = root.join("profile");
        fs::create_dir(&home)?;
        let app = arch::fixture_app(&root)?;
        let file = app.join("Contents/level");
        update(&file, b"old")?;
        let files = collection::inventory(&app)?;
        for f in files.iter().filter(|f| !f.dir) {
            fs::File::options()
                .write(true)
                .open(root.join(&f.path))?
                .set_modified(std::time::SystemTime::now() - Duration::from_secs(120))?;
        }
        let mut snap: Snapshot = serde_json::from_value(serde_json::json!({
            "schema":1,"title":"Night Sky","kind":"Launcher","platform":arch::probe(&app)?,"entry":"Night Sky.app",
            "files":files,"blocks":["a".repeat(64)],"block_size":collection::BLOCK
        }))?;
        snap.listed_id = snap.id()?;
        let game = Game {
            title: snap.title.clone(),
            launch: app.clone(),
            sync_id: GAME.into(),
            sync_data: snap.listed_id.clone(),
            sync_vault: VAULT.into(),
            ..Default::default()
        };
        let source = sources(&game, "fixture").remove(0);
        let mut db = Library {
            remote: "fixture".into(),
            games: vec![game],
            receipts: vec![imports::Receipt {
                game_id: String::new(),
                source: source.clone(),
                id: snap.listed_id.clone(),
            }],
            ..Default::default()
        };
        let watch = |db: &mut Library| {
            let mut report = Report::default();
            scan_data(
                db,
                VAULT,
                &home,
                std::slice::from_ref(&snap),
                &mut report,
                |_| Ok(true),
            );
            report
        };
        update(&file, b"new")?;
        assert_eq!(watch(&mut db).queued, 0);
        db.games[0].auto_data_scope = db.games[0].data_scope(&db.remote).unwrap();
        let report = watch(&mut db);
        assert_eq!(report.queued, 1, "{:?}", report.review);
        check_job(&db, &source, VAULT, &home)?;
        db.imports.clear();
        update(&app.join("slot.sav"), b"save")?;
        assert_eq!(watch(&mut db).queued, 0);
        db.games[0].auto_data_scope.clear();
        assert!(check_job(&db, &source, VAULT, &home).is_err());
        Ok(())
    }

    #[test]
    fn steam_data_requires_consent_and_a_completed_update() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let (mut db, snap, home) = fixture(&root)?;
        let watch = |db: &mut Library| {
            let mut report = Report::default();
            scan_data(
                db,
                VAULT,
                &home,
                std::slice::from_ref(&snap),
                &mut report,
                |_| Ok(true),
            );
            report
        };
        assert_eq!(watch(&mut db).checked, 1);
        assert_eq!(watch(&mut db).unchanged, 1);
        let data = db.games[0].data.clone();
        update(&data.join("game.bin"), b"two")?;
        assert!(
            watch(&mut db)
                .game_review(GAME)
                .unwrap()
                .contains("Review game data")
        );
        assert!(db.imports.is_empty());
        let permission = db.games[0].data_scope(&db.remote).unwrap();
        db.games[0].auto_data_scope = permission.clone();
        assert!(!db.games[0].auto_data_enabled("other"));
        assert!(
            watch(&mut db)
                .game_review(GAME)
                .unwrap()
                .contains("manifest")
        );
        let manifest = root.join("steamapps/appmanifest_7.acf");
        let set = |flags: u32| {
            fs::write(
                &manifest,
                format!("\"appid\" \"7\"\n\"installdir\" \"Fixture\"\n\"StateFlags\" \"{flags}\""),
            )
        };
        set(6)?;
        assert!(
            watch(&mut db)
                .game_review(GAME)
                .unwrap()
                .contains("finish updating")
        );
        set(4)?;
        let download = root.join("steamapps/downloading/7");
        fs::create_dir_all(&download)?;
        assert!(
            watch(&mut db)
                .game_review(GAME)
                .unwrap()
                .contains("finish updating")
        );
        fs::remove_dir(download)?;
        let added = data.join(".hidden");
        update(&added, b"private")?;
        assert!(
            watch(&mut db)
                .game_review(GAME)
                .unwrap()
                .contains("Files added")
        );
        fs::remove_file(added)?;
        db.games[0].saves.folders[saves::PLATFORM] = data.join("Saves").display().to_string();
        assert!(
            watch(&mut db)
                .game_review(GAME)
                .unwrap()
                .contains("overlaps")
        );
        db.games[0].saves = Default::default();
        assert!(db.imports.is_empty());
        let mut report = Report::default();
        scan_data(
            &mut db,
            VAULT,
            &home,
            std::slice::from_ref(&snap),
            &mut report,
            |_| Ok(false),
        );
        assert!(
            report
                .game_review(GAME)
                .unwrap()
                .contains("different game version")
        );
        assert!(db.imports.is_empty());
        assert_eq!(watch(&mut db).queued, 1);
        let path = home.join("library.json");
        db.save(&path)?;
        let mut db = Library::load(&path)?;
        assert_eq!(db.imports.len(), 1);
        let source = db.receipts[0].source.clone();
        check_job(&db, &source, VAULT, &home)?;
        db.games[0].auto_data_scope.clear();
        assert!(check_job(&db, &source, VAULT, &home).is_err());
        db.games[0].auto_data_scope = permission;
        db.games[0].sync_data = "a".repeat(64);
        assert!(check_job(&db, &source, VAULT, &home).is_err());
        fs::rename(&data, root.join("offline"))?;
        assert!(
            watch(&mut db)
                .game_review(GAME)
                .unwrap()
                .contains("unavailable")
        );
        assert_eq!(db.receipts[0].id, snap.listed_id);
        Ok(())
    }

    #[test]
    fn changed_managed_installs_are_never_rebound_by_the_scanner() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let (mut db, snap, home) = fixture(&root)?;
        db.games[0].data = snap.path(&home)?;
        let watch = |db: &mut Library| {
            let mut report = Report::default();
            scan_data(
                db,
                VAULT,
                &home,
                std::slice::from_ref(&snap),
                &mut report,
                |_| Ok(true),
            );
            report
        };
        assert!(watch(&mut db).game_review(GAME).is_none());
        fs::create_dir_all(&db.games[0].data)?;
        update(&db.games[0].data.join("game.bin"), b"two")?;
        db.games[0].auto_data_scope = db.games[0].data_scope(&db.remote).unwrap();
        assert!(
            watch(&mut db)
                .game_review(GAME)
                .unwrap()
                .contains("Managed game data changed")
        );
        assert!(db.imports.is_empty());
        Ok(())
    }

    #[test]
    #[ignore = "requires isolated datafixture crypt remote"]
    fn encrypted_store_update_restarts_pauses_and_keeps_original() -> Result<()> {
        ensure!(
            std::env::var("LK_DISPOSABLE").as_deref() == Ok("yes"),
            "Use isolated vaults"
        );
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let (mut db, _, home) = fixture(&root)?;
        db.bin = "rclone".into();
        let v = db.vault();
        sync_stage::bootstrap_fixture(&v, VAULT)?;
        let data = db.games[0].data.clone();
        let old = Snapshot::backup(&data, "Fixture".into(), Kind::Data, &data, &v)?;
        db.receipts[0].id = old.id()?;
        db.games[0].sync_data = old.id()?;
        db.games[0].auto_data_scope = db.games[0].data_scope(&db.remote).unwrap();
        fs::write(
            root.join("steamapps/appmanifest_7.acf"),
            "\"appid\" \"7\"\n\"installdir\" \"Fixture\"\n\"StateFlags\" \"4\"",
        )?;
        update(&data.join("game.bin"), b"patched")?;
        let mut report = Report::default();
        scan_data(
            &mut db,
            VAULT,
            &home,
            std::slice::from_ref(&old),
            &mut report,
            |_| Ok(true),
        );
        assert_eq!(report.queued, 1, "{:?}", report.review);
        let path = home.join("library.json");
        db.save(&path)?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, path.clone(), Library::load(&path)?);
        app.live.vault = Some(VAULT.into());
        app.db.pause_assets = true;
        app.import_poll(&ctx);
        assert!(!app.importing());
        app.db.pause_assets = false;
        let start = std::time::Instant::now();
        while !app.db.imports.is_empty() {
            ensure!(
                start.elapsed() < Duration::from_secs(45)
                    && (app.db.runnable_imports() || app.importing()),
                "Store update failed"
            );
            app.import_poll(&ctx);
            std::thread::sleep(Duration::from_millis(20));
        }
        let fresh = &app.snapshots[0];
        assert_ne!(old.id()?, fresh.id()?);
        assert_eq!(app.db.receipts[0].id, fresh.id()?);
        fresh.verify_source(&data)?;
        fresh.verify_remote(&v)?;
        old.verify_remote(&v)?;
        Ok(())
    }
}
