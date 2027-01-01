//! Build a full Home update before touching the library. The caller saves
//! the result before acknowledging any of the returned local baselines.
use super::*;
#[cfg(test)]
use crate::collection::Kind;
use crate::collection::Snapshot;
use std::collections::{BTreeMap, BTreeSet};

type Baseline = (String, String, bool, String);

#[derive(Default)]
pub(super) struct Heads {
    pub(super) previous: BTreeMap<String, (String, String)>,
    title: Option<String>,
    favorite: Option<bool>,
    data: Option<String>,
    pub(super) assets: BTreeMap<String, String>,
    launch: BTreeMap<String, ludokeep::journal::LaunchSettings>,
}

pub(super) fn current(path: &Path, id: &str, remote: &str) -> Result<BTreeMap<String, Heads>> {
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.execute_batch("PRAGMA trusted_schema=OFF")?;
    let matches: bool = db.query_row(
        "SELECT vault=? AND remote=? FROM legacy WHERE id=1",
        params![id, remote],
        |r| r.get(0),
    )?;
    ensure!(matches, "Wrong library source for Home");
    let mut stmt = db.prepare("SELECT game,value FROM events WHERE vault=? AND current=1")?;
    let mut rows = stmt.query([id])?;
    let mut out = BTreeMap::<String, Heads>::new();
    while let Some(row) = rows.next()? {
        let game: String = row.get(0)?;
        ensure!(
            game.len() == 32
                && game
                    .bytes()
                    .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f')),
            "Invalid game identity"
        );
        let head = out.entry(game).or_default();
        let unique = match serde_json::from_slice(&row.get::<_, Vec<u8>>(1)?)? {
            Update::Title(title) => {
                ensure!(
                    !title.trim().is_empty()
                        && title.len() <= 512
                        && !title.chars().any(char::is_control),
                    "Invalid cloud title"
                );
                head.title.replace(title).is_none()
            }
            Update::Favorite(star) => head.favorite.replace(star).is_none(),
            Update::GameData(digest) => head.data.replace(digest).is_none(),
            Update::Launch { slot, settings } => {
                slot.validate()?;
                settings.validate()?;
                head.launch.insert(slot.key(), settings).is_none()
            }
            Update::RetiredRuntime {
                build,
                digest,
                replacement,
            } => head.previous.insert(build, (digest, replacement)).is_none(),
            Update::Asset { slot, digest } => {
                slot.validate()?;
                head.assets.insert(slot.key(), digest).is_none()
            }
        };
        ensure!(unique, "Conflicting cloud edits require review");
    }
    for h in out.values() {
        for build in h.previous.keys() {
            super::versions::successor(h, build)?;
        }
    }
    Ok(out)
}

fn title_key(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

pub(super) fn project(
    path: &Path,
    id: &str,
    db: &mut Library,
    home: &Path,
    snaps: &[Snapshot],
) -> Result<Vec<Baseline>> {
    ensure!(
        home.is_absolute() && !db.remote.is_empty(),
        "Missing library location or remote"
    );
    let heads = current(path, id, &db.remote)?;
    let previous = super::reconcile::bindings(path)?
        .into_iter()
        .map(|(key, digest, _, _)| (key, digest))
        .collect::<BTreeMap<_, _>>();
    let assets = super::asset_refs::inventory(snaps)?;
    let mut managed = BTreeMap::new();
    let mut applications = BTreeSet::new();
    for s in snaps.iter().filter(|s| s.primary()) {
        s.validate()?;
        let digest = s.id()?;
        if s.mac_bundle() {
            applications.insert(digest.clone());
        }
        managed.insert(digest, s.path(home)?);
    }

    // Titles can change. Only explicit identities, exact managed paths and
    // vault-scoped backup receipts may bind an existing installation.
    let mut receipts = BTreeMap::new();
    for r in db.receipts.iter().filter(|r| {
        r.source.remote == db.remote
            && r.source.primary()
            && r.source.path == r.source.entry
            && r.source.path.is_absolute()
    }) {
        let old = receipts.insert(r.source.entry.as_path(), &r.id);
        ensure!(
            old.is_none_or(|seen| seen == &r.id),
            "Ambiguous local backup receipts"
        );
    }
    let mut by_id = BTreeMap::new();
    let mut by_digest = BTreeMap::new();
    let mut local_digests = BTreeMap::new();
    for (i, g) in db.games.iter().enumerate() {
        if !g.sync_vault.is_empty() && g.sync_vault != id {
            continue;
        }
        if !g.sync_id.is_empty() {
            ensure!(
                g.sync_vault == id && by_id.insert(&g.sync_id, i).is_none(),
                "Ambiguous local game identity"
            );
        }
        let primary = g.primary_path();
        let digest = if recovery::managed_id(home, primary).is_some() {
            recovery::managed_id(home, primary).filter(|key| {
                managed.get(*key).is_some_and(|p| {
                    p == primary
                        || p.strip_prefix(home).is_ok_and(|tail| {
                            owned::cloud_base(home, primary).join(tail) == primary
                        })
                })
            })
        } else {
            receipts.get(primary).map(|s| s.as_str())
        };
        if let Some(digest) = digest {
            ensure!(
                by_digest.insert(digest, i).is_none(),
                "Multiple local games use this backup"
            );
            local_digests.insert(i, digest.to_owned());
        }
    }

    let mut games = db.games.clone();
    let mut seen = BTreeSet::new();
    let mut data_ids = BTreeSet::new();
    let mut renames = BTreeMap::new();
    let mut accepted = Vec::new();
    for (key, head) in heads {
        let title = head.title.context("Incomplete cloud game title")?;
        let digest = head.data.context("Incomplete cloud data reference")?;
        let target = managed
            .get(&digest)
            .context("Missing game data in the active vault")?;
        ensure!(
            data_ids.insert(digest.clone()),
            "Two cloud games claim the same data"
        );
        let prior = previous.get(&key);
        let mut candidates = BTreeSet::new();
        candidates.extend(by_id.get(&key).copied());
        candidates.extend(by_digest.get(digest.as_str()).copied());
        if let Some(old) = prior {
            candidates.extend(by_digest.get(old.as_str()).copied());
        }
        ensure!(candidates.len() <= 1, "Cloud and local identities disagree");
        let (idx, mut local) = if let Some(i) = candidates.pop_first() {
            let g = &games[i];
            ensure!(
                g.sync_id.is_empty() || g.sync_id == key,
                "Installation already belongs to another game"
            );
            let local = local_digests
                .get(&i)
                .or(prior)
                .context("Cannot confirm local data binding")?;
            ensure!(
                *local == digest || prior == Some(local),
                "Local data changed during sync"
            );
            (i, local.clone())
        } else {
            let i = games.len();
            let mut game = Game::default();
            if applications.contains(&digest) {
                game.launch = target.clone();
            } else {
                game.data = target.clone();
            }
            games.push(game);
            (i, digest.clone())
        };
        ensure!(seen.insert(idx), "Game binding collision");
        let g = &mut games[idx];
        if idx < db.games.len() {
            // External and installed paths stay on this device. An old
            // receipt must never certify a different cloud snapshot.
            ensure!(
                applications.contains(&digest) == g.standalone_app(),
                "Application and data bindings differ. Review this game."
            );
            if g.standalone_app()
                && local != digest
                && recovery::managed_id(home, &g.launch) == Some(local.as_str())
                && !g.launch.try_exists()?
            {
                g.launch = target.clone();
                local = digest.clone();
            }
            if local != digest
                && recovery::managed_id(home, &g.data) == Some(local.as_str())
                && !g.data.try_exists()?
            {
                // A missing managed folder is an install target only. Do
                // not redirect paths embedded in an older installation.
                ensure!(
                    ![&g.launch, &g.cover, &g.art]
                        .iter()
                        .any(|p| p.starts_with(&g.data))
                        && !g.engines.iter().any(|e| e.exe.starts_with(&g.data)),
                    "Review files linked to the previous game version"
                );
                g.data = target.clone();
                local = digest.clone();
            }
            if g.primary_path().is_absolute() {
                renames.insert(g.primary_path().to_owned(), (local.clone(), title.clone()));
            }
        }
        for (slot, digest) in &head.assets {
            ensure!(
                assets.get(digest) == Some(slot),
                "Missing or mismatched cloud asset for {title} · {slot}"
            );
        }
        // A missing engine can be installed later. Keep settings under its exact slot.
        for engine in &mut g.engines {
            let key = engine.launch_slot().key();
            if let Some(settings) = head.launch.get(&key)
                && let Some(local) = engine.portable()
                && (g.sync_launch.get(&key) == Some(&local)
                    || (!g.sync_launch.contains_key(&key)
                        && local.arguments.is_empty()
                        && local.environment.is_empty()
                        && !local.beside_engine
                        && engine.saves == saves::Profile::default()
                        && (engine.rule.is_empty()
                            || settings
                                .config
                                .as_ref()
                                .is_some_and(|c| c.rule == engine.rule))))
            {
                engine.apply_portable(settings);
            }
        }
        g.sync_launch = head.launch;
        g.previous_engines = head
            .previous
            .into_iter()
            .map(|(k, (v, _))| (k, v))
            .collect();
        g.sync_assets = head.assets;
        g.sync_data = local.clone();
        g.sync_id = key.clone();
        g.sync_vault = id.to_owned();
        g.title = title.clone();
        if let Some(star) = head.favorite {
            g.favorite = star;
        }
        accepted.push((key, title, g.favorite, local));
    }
    // Legacy code still addresses some operations by title. Refuse a
    // collision even when the underlying game IDs are distinct.
    let mut titles = BTreeSet::new();
    for (_, g) in games.iter().enumerate().filter(|(i, _)| !seen.contains(i)) {
        if g.sync_vault.is_empty() || g.sync_vault == id {
            titles.insert(title_key(&g.title));
        }
    }
    for i in seen {
        ensure!(
            titles.insert(title_key(&games[i].title)),
            "Duplicate game title requires review"
        );
    }
    for receipt in &mut db.receipts {
        let src = &mut receipt.source;
        if src.primary()
            && src.remote == db.remote
            && src.path == src.entry
            && let Some((digest, title)) = renames.get(&src.entry)
            && receipt.id == *digest
        {
            src.title = title.clone();
        }
    }
    db.games = games;
    Ok(accepted)
}

#[cfg(test)]
mod tests {
    use super::*;

    const VAULT: &str = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";
    const GAME: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    fn setup(home: &Path) -> Result<(PathBuf, Journal, Library, Snapshot)> {
        let path = home.join("db");
        let mut j = Journal::open(&path, VAULT)?;
        let sql = Connection::open(&path)?;
        sql.execute_batch(
            "CREATE TABLE legacy(id INTEGER PRIMARY KEY,vault TEXT,remote TEXT,original BLOB);
            CREATE TABLE bindings(local_idx INTEGER,game TEXT);",
        )?;
        sql.execute(
            "INSERT INTO legacy VALUES(1,?,'fixture',?)",
            params![VAULT, b"{}".as_slice()],
        )?;
        let s: Snapshot = serde_json::from_value(serde_json::json!({
            "schema":1,"title":"Original","kind":"Data","entry":"folder","platform":"",
            "files":[{"path":"folder","size":0,"dir":true,"executable":false},
            {"path":"folder/f","size":1,"dir":false,"executable":false}],
            "blocks":["a".repeat(64)],"block_size":1024
        }))?;
        j.enqueue(GAME, Update::Title("Renamed".into()))?;
        j.enqueue(GAME, Update::GameData(s.id()?))?;
        j.enqueue(GAME, Update::Favorite(true))?;
        let db = Library {
            remote: "fixture".into(),
            ..Default::default()
        };
        Ok((path, j, db, s))
    }

    #[test]
    fn fresh_managed_and_existing_installations() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let home = dir.path();
        let (path, _j, mut db, s) = setup(home)?;
        let snaps = std::slice::from_ref(&s);
        let first = project(&path, VAULT, &mut db, home, snaps)?;
        assert_eq!(first, [(GAME.into(), "Renamed".into(), true, s.id()?)]);
        assert_eq!(db.games[0].missing_components(home), vec![s.path(home)?]);
        assert_eq!(project(&path, VAULT, &mut db, home, snaps)?, first);
        assert_eq!(db.games.len(), 1);
        db.games[0].sync_id.clear();
        db.games[0].sync_vault.clear();
        db.games[0].title = "Original".into();
        project(&path, VAULT, &mut db, home, snaps)?;
        assert_eq!(db.games[0].sync_id, GAME);

        let data = home.join("external");
        let launch = home.join("Original.app");
        db.games = vec![Game {
            data: data.clone(),
            launch: launch.clone(),
            title: s.title.clone(),
            ..Default::default()
        }];
        db.receipts.push(imports::Receipt {
            game_id: String::new(),
            id: s.id()?,
            source: collection_ui::Source {
                title: s.title.clone(),
                kind: Kind::Data,
                path: data.clone(),
                entry: data.clone(),
                remote: db.remote.clone(),
            },
        });
        project(&path, VAULT, &mut db, home, snaps)?;
        assert_eq!(db.games.len(), 1);
        let game = &db.games[0];
        assert_eq!(game.launch, launch);
        assert_eq!(game.data, data);
        assert!(game.favorite);
        assert_eq!(game.title, "Renamed");
        assert_eq!(db.receipts[0].source.title, game.title);
        Ok(())
    }

    #[test]
    fn newer_data_updates_only_uninstalled_target() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let home = dir.path();
        let (path, mut j, mut db, old) = setup(home)?;
        project(&path, VAULT, &mut db, home, std::slice::from_ref(&old))?;
        super::super::reconcile::accepted(
            &path,
            &[(GAME.into(), "Renamed".into(), true, old.id()?)],
        )?;
        let mut next = old.clone();
        next.blocks[0] = "b".repeat(64);
        j.enqueue(GAME, Update::GameData(next.id()?))?;
        let old_target = old.path(home)?;
        let new_target = next.path(home)?;
        let snapshots = [old, next];
        fs::create_dir_all(&old_target)?;
        let keep = project(&path, VAULT, &mut db, home, &snapshots)?;
        assert_eq!(db.games[0].data, old_target);
        assert_eq!(keep[0].3, snapshots[0].id()?);
        fs::remove_dir(&old_target)?;
        let advance = project(&path, VAULT, &mut db, home, &snapshots)?;
        assert_eq!(db.games[0].data, new_target);
        assert_eq!(advance[0].3, snapshots[1].id()?);
        Ok(())
    }

    #[test]
    fn receipt_scoped_assets_survive_renames_without_linking_local_paths() -> Result<()> {
        use super::super::reconcile::{accepted, reconcile};
        use ludokeep::journal::Asset;
        let dir = tempfile::tempdir()?;
        let home = dir.path();
        let (path, mut j, mut db, data) = setup(home)?;
        let mut snaps = vec![data];
        accepted(&path, &project(&path, VAULT, &mut db, home, &snaps)?)?;
        let g = &mut db.games[0];
        g.art = home.join("banner");
        g.cover = home.join("poster");
        g.mods = home.join("mods");
        g.mods_remote = db.remote.clone();
        fs::create_dir(&g.mods)?;
        fs::write(g.mods.join("mod"), "x")?;
        for path in [&g.cover, &g.art] {
            fs::write(path, "x")?;
        }
        for (name, id) in [("Native", ""), ("Shared", "runtime-1")] {
            let exe = home.join(name);
            fs::write(&exe, "x")?;
            g.engines.push(Engine {
                exe,
                name: name.into(),
                shared_id: id.into(),
                arguments: "--save-dir\n{saves}".into(),
                ..Default::default()
            });
        }
        let mut expected = BTreeMap::new();
        for source in collection_ui::sources(g, &db.remote) {
            let name = source.entry.file_name().unwrap().to_str().unwrap();
            let mut snap = snaps[0].clone();
            if source.kind != Kind::Mods {
                snap = serde_json::from_value(serde_json::json!({
                    "schema":1, "title":"Original", "kind":"Art", "entry":name, "platform":"",
                    "files":[{"path":name,"size":1,"dir":false,"executable":false}],
                    "blocks":["a".repeat(64)],"block_size":1024
                }))?;
            }
            snap.kind = source.kind.clone();
            let id = snap.id()?;
            expected.insert(asset_key(&snap.kind).unwrap(), id.clone());
            snaps.push(snap);
            db.receipts.push(imports::Receipt {
                game_id: String::new(),
                source,
                id,
            });
        }
        assert_eq!(expected.len(), 5);
        db.receipts[0].source.remote = "elsewhere".into();
        // Four package receipts and two independently observed launch settings.
        assert_eq!(reconcile(&path, VAULT, &db, home, &snaps)?, 6);
        db.receipts[0].source.remote = db.remote.clone();
        assert_eq!(reconcile(&path, VAULT, &db, home, &snaps)?, 1);
        assert_eq!(reconcile(&path, VAULT, &db, home, &snaps)?, 0);
        j.enqueue(GAME, Update::Title("Again".into()))?;
        accepted(&path, &project(&path, VAULT, &mut db, home, &snaps)?)?;
        assert_eq!(db.games[0].sync_assets, expected);
        assert_eq!(db.games[0].engines.len(), 2);
        assert_eq!(reconcile(&path, VAULT, &db, home, &snaps)?, 0);
        let mut fresh = Library {
            remote: db.remote.clone(),
            ..Default::default()
        };
        project(&path, VAULT, &mut fresh, home, &snaps)?;
        let new = &fresh.games[0];
        assert_eq!(new.sync_assets, expected);
        for key in ["engine:Native", "runtime:runtime-1"] {
            assert_eq!(new.sync_launch[key].arguments, "--save-dir\n{saves}");
        }
        assert!(
            new.engines.is_empty()
                && new.mods.as_os_str().is_empty()
                && new.art.as_os_str().is_empty()
        );
        let before = serde_json::to_vec(&db)?;
        assert!(project(&path, VAULT, &mut db, home, &snaps[..1]).is_err());
        j.enqueue(
            GAME,
            Update::Asset {
                slot: Asset::Cover,
                digest: expected["mods"].clone(),
            },
        )?;
        assert!(project(&path, VAULT, &mut db, home, &snaps).is_err());
        assert_eq!(serde_json::to_vec(&db)?, before);
        Ok(())
    }

    #[test]
    fn failures_preserve_home() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let home = dir.path();
        let (path, mut j, mut db, s) = setup(home)?;
        let snaps = std::slice::from_ref(&s);
        db.games.push(Game {
            title: " renamed ".into(),
            ..Default::default()
        });
        let before = serde_json::to_vec(&db)?;
        assert!(project(&path, VAULT, &mut db, home, snaps).is_err());
        assert!(project(&path, VAULT, &mut db, home, &[]).is_err());
        assert!(project(&path, GAME, &mut db, home, snaps).is_err());
        assert_eq!(serde_json::to_vec(&db)?, before);
        db.games.clear();
        let mut peer = Journal::open(Path::new(":memory:"), VAULT)?;
        peer.enqueue(GAME, Update::Title("Concurrent".into()))?;
        peer.flush(|key, bytes| {
            j.pull([key], |_| Ok(bytes.to_vec()))?;
            Ok(bytes.to_vec())
        })?;
        assert!(project(&path, VAULT, &mut db, home, snaps).is_err());
        assert!(db.games.is_empty());
        Ok(())
    }
}
