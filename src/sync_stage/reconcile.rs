//! Three-way merge against the last state actually displayed on this device.
//! A missing local path never creates a deletion or clears an existing game.
use crate::{Library, collection::Snapshot, migration, recovery};
use anyhow::{Context, Result, ensure};
use ludokeep::journal::{Journal, Update};
use rusqlite::{Connection, OpenFlags, params};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

type Binding = (String, String, String, bool);

fn connect(path: &Path) -> Result<Connection> {
    let mut sql = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    sql.execute_batch("PRAGMA trusted_schema=OFF")?;
    if !sql.table_exists(None, c"local_baseline")? {
        let tx = sql.transaction()?;
        tx.execute_batch(
            "CREATE TABLE local_baseline(
           game TEXT PRIMARY KEY, digest TEXT NOT NULL UNIQUE,
           title TEXT NOT NULL, favorite INTEGER NOT NULL)",
        )?;
        let (vault, raw): (String, Vec<u8>) =
            tx.query_row("SELECT vault,original FROM legacy WHERE id=1", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?;
        let original: Library = serde_json::from_slice(&raw)?;
        {
            // Indexes are valid ONLY in the exact legacy copy. After this the
            // device binds by stable ID or verified backup reference.
            let mut stmt = tx.prepare("SELECT local_idx,game FROM bindings")?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                let idx = usize::try_from(row.get::<_, i64>(0)?)?;
                let g = original
                    .games
                    .get(idx)
                    .context("Invalid migration binding")?;
                let game: String = row.get(1)?;
                let value: Vec<u8> = tx.query_row(
                    "SELECT value FROM events WHERE vault=? AND game=? AND field='game_data'
                     ORDER BY rowid LIMIT 1",
                    params![vault, game],
                    |r| r.get(0),
                )?;
                let Update::GameData(digest) = serde_json::from_slice(&value)? else {
                    anyhow::bail!("Invalid migration data reference");
                };
                remember(&tx, &game, &g.title, g.favorite, &digest)?;
            }
        }
        tx.commit()?;
    }
    Ok(sql)
}

fn remember(sql: &Connection, game: &str, title: &str, favorite: bool, digest: &str) -> Result<()> {
    sql.execute(
        "INSERT INTO local_baseline(game,digest,title,favorite) VALUES(?,?,?,?)
        ON CONFLICT(game) DO UPDATE SET digest=excluded.digest,title=excluded.title,
        favorite=excluded.favorite
        WHERE digest<>excluded.digest OR title<>excluded.title OR favorite<>excluded.favorite",
        params![game, digest, title, favorite],
    )?;
    Ok(())
}

pub(super) fn accepted(path: &Path, rows: &[(String, String, bool, String)]) -> Result<()> {
    let mut sql = connect(path)?;
    let tx = sql.transaction()?;
    for (game, title, favorite, digest) in rows {
        remember(&tx, game, title, *favorite, digest)?;
    }
    tx.commit()?;
    Ok(())
}

pub(super) fn bindings(path: &Path) -> Result<Vec<Binding>> {
    let sql = connect(path)?;
    let mut stmt =
        sql.prepare("SELECT game,digest,title,favorite FROM local_baseline ORDER BY game")?;
    let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

fn key(title: &str) -> String {
    title
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

// Record a field only when locally changed. A newer remote edit may have
// reached SQLite without yet being applied to the local library.
fn compare(
    game: &str,
    heads: &[(String, Update)],
    was: Update,
    now: Update,
    edits: &mut Vec<(String, Update)>,
) -> Result<()> {
    if was == now {
        return Ok(());
    }
    let mut matching = heads
        .iter()
        .map(|(_, v)| v)
        .filter(|v| std::mem::discriminant(*v) == std::mem::discriminant(&now));
    let current = matching.next();
    ensure!(
        matching.next().is_none() && current.is_none_or(|value| value == &was || value == &now),
        "Library edit conflicts with another device. Review before syncing."
    );
    if current != Some(&now) {
        edits.push((game.to_owned(), now));
    }
    Ok(())
}

pub(super) fn reconcile(
    path: &Path,
    id: &str,
    db: &Library,
    home: &Path,
    snaps: &[Snapshot],
) -> Result<usize> {
    let mut sql = connect(path)?;
    let matches: bool = sql.query_row(
        "SELECT vault=? AND remote=? FROM legacy WHERE id=1",
        params![id, db.remote],
        |r| r.get(0),
    )?;
    ensure!(
        matches && !db.remote.is_empty(),
        "This library belongs to another vault"
    );
    let mut journal = Journal::open(path, id)?;
    let baseline = bindings(path)?
        .into_iter()
        .map(|(game, digest, title, favorite)| (game, (digest, title, favorite)))
        .collect::<BTreeMap<_, _>>();
    let mut receipts = BTreeMap::<&Path, BTreeSet<&str>>::new();
    for r in &db.receipts {
        if r.source.primary()
            && r.source.remote == db.remote
            && r.source.entry == r.source.path
            && r.source.entry.is_absolute()
        {
            receipts.entry(&r.source.entry).or_default().insert(&r.id);
        }
    }
    let mut known = BTreeMap::new();
    let mut titles = BTreeSet::new();
    {
        // Do not re-import a previous version after a remote data upgrade.
        let mut stmt = sql.prepare(
            "SELECT game,value FROM events WHERE vault=?
            AND (field='game_data' OR (field='title' AND current=1))",
        )?;
        let mut rows = stmt.query([id])?;
        while let Some(r) = rows.next()? {
            let game: String = r.get(0)?;
            match serde_json::from_slice(&r.get::<_, Vec<u8>>(1)?)? {
                Update::GameData(digest) => {
                    ensure!(
                        known
                            .insert(digest, game.clone())
                            .is_none_or(|old| old == game),
                        "Multiple games claim one backup"
                    );
                }
                Update::Title(title) => {
                    titles.insert(key(&title));
                }
                _ => {}
            }
        }
    }
    let mut available = BTreeMap::new();
    for snap in snaps.iter().filter(|s| s.primary()) {
        available.insert(snap.id()?, snap);
    }
    let mut assets = Vec::new();
    let mut changed = Vec::new();
    let mut edits = Vec::new();
    let mut seen = BTreeSet::new();
    let mut claimed = BTreeSet::new();
    let mut foreign = BTreeSet::new();
    for (idx, g) in db.games.iter().enumerate() {
        if !g.sync_vault.is_empty() && g.sync_vault != id {
            foreign.insert(key(&g.title));
            continue;
        }
        ensure!(
            g.sync_id.is_empty() || g.sync_vault == id,
            "Unscoped game identity"
        );
        let mut proofs = receipts.get(g.primary_path()).cloned().unwrap_or_default();
        if let Some(d) = recovery::managed_id(home, g.primary_path()) {
            if let Some(s) = available.get(d) {
                ensure!(
                    g.primary_path() == s.path(crate::owned::cloud_base(home, g.primary_path()))?,
                    "Unexpected managed installation path"
                );
            }
            proofs.insert(d);
        }
        ensure!(
            proofs.len() <= 1,
            "Multiple receipts for the same installation"
        );
        let proof = proofs.first().copied();
        let explicit = !g.sync_id.is_empty() && g.sync_vault == id;
        let owner = proof.and_then(|d| known.get(d));
        let game = if explicit {
            ensure!(
                owner.is_none_or(|k| k == &g.sync_id),
                "Game and data identities disagree"
            );
            &g.sync_id
        } else if let Some(k) = owner {
            k
        } else {
            continue;
        };
        ensure!(
            seen.insert(game),
            "Multiple installations claim the same game"
        );
        assets.push((idx, game.clone()));
        let Some((old, title, favorite)) = baseline.get(game) else {
            continue;
        };
        // Offline passes still queue metadata. Recheck a changed data
        // reference only after receiving the actual snapshot inventory.
        let digest = if snaps.is_empty() {
            old.as_str()
        } else {
            proof.unwrap_or(old)
        };
        let heads = journal.heads(game)?;
        ensure!(!heads.is_empty(), "Missing local journal history");
        compare(
            game,
            &heads,
            Update::Title(title.clone()),
            Update::Title(g.title.clone()),
            &mut edits,
        )?;
        compare(
            game,
            &heads,
            Update::Favorite(*favorite),
            Update::Favorite(g.favorite),
            &mut edits,
        )?;
        if old != digest {
            ensure!(
                explicit && available.contains_key(digest),
                "Unverified game data change"
            );
            compare(
                game,
                &heads,
                Update::GameData(old.clone()),
                Update::GameData(digest.into()),
                &mut edits,
            )?;
            ensure!(
                claimed.insert(digest.to_owned()),
                "Multiple games claim the same new snapshot"
            );
        }
        if old != digest || title != &g.title || *favorite != g.favorite {
            changed.push((game.clone(), digest.to_owned(), g.title.clone(), g.favorite));
        }
    }

    // The migration planner accepts only unambiguous v1 snapshots. Once a
    // game exists, no later snapshot may generate another ID for that game.
    let plan = migration::plan(db, home, snaps, id)?;
    let new_bindings = plan
        .bindings
        .into_iter()
        .map(|(i, g)| (g, i))
        .collect::<BTreeMap<_, _>>();
    let mut groups = BTreeMap::<String, Vec<Update>>::new();
    for (game, update) in plan.edits {
        groups.entry(game).or_default().push(update);
    }
    for (game, values) in groups {
        let [Update::Title(title), Update::GameData(digest), ..] = &values[..] else {
            continue;
        };
        if known.contains_key(digest)
            || claimed.contains(digest)
            || titles.contains(&key(title))
            || foreign.contains(&key(title))
            || !journal.heads(&game)?.is_empty()
        {
            continue;
        }
        if let Some(idx) = new_bindings.get(&game) {
            assets.push((*idx, game.clone()));
        }
        if let Some(Update::Favorite(favorite)) = values.get(2) {
            changed.push((game.clone(), digest.clone(), title.clone(), *favorite));
        }
        edits.extend(values.into_iter().map(|v| (game.clone(), v)));
    }
    let count = edits.len();
    journal.enqueue_batch(&edits)?;
    // A crash here is safe. On replay matching heads are already current.
    if !changed.is_empty() {
        let tx = sql.transaction()?;
        for (game, digest, title, favorite) in changed {
            remember(&tx, &game, &title, favorite, &digest)?;
        }
        tx.commit()?;
    }
    let mut count = count + super::asset_refs::observe(&mut journal, db, &assets, snaps)?;
    // Settings belong to the game and engine slot, even before a package backup.
    {
        let mut options = Vec::new();
        for (idx, game) in &assets {
            let g = &db.games[*idx];
            let mut seen = BTreeSet::new();
            for engine in &g.engines {
                // A separate recovery copy is paused on this device only.
                let folder = engine.saves.folder();
                if !engine.saves.enabled
                    && recovery::managed_id(home, &folder)
                        .is_some_and(|id| folder == home.join("Installed").join(id).join("Saves"))
                {
                    continue;
                }
                let slot = engine.launch_slot();
                let key = slot.key();
                if slot.validate().is_err() || !seen.insert(key) {
                    continue;
                }
                if let Some(settings) = engine.portable() {
                    options.push((game.clone(), Update::Launch { slot, settings }));
                }
            }
        }
        count += journal.observe_assets(&options)?;
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Game;
    const ID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const GAME: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    fn stage(path: &Path, db: &Library, digest: &str) -> Result<Journal> {
        let mut j = Journal::open(path, ID)?;
        j.seed_batch(&[
            (GAME.into(), Update::Title("Original".into())),
            (GAME.into(), Update::GameData(digest.into())),
            (GAME.into(), Update::Favorite(false)),
        ])?;
        let sql = Connection::open(path)?;
        sql.execute_batch(
            "CREATE TABLE legacy(id INTEGER, vault TEXT, remote TEXT, original BLOB);
            CREATE TABLE bindings(local_idx INTEGER,game TEXT)",
        )?;
        sql.execute(
            "INSERT INTO legacy VALUES(1,?,?,?)",
            params![ID, db.remote, serde_json::to_vec(db)?],
        )?;
        sql.execute("INSERT INTO bindings VALUES(0,?)", [GAME])?;
        Ok(j)
    }
    #[test]
    fn launch_settings_sync_without_opt_in_or_package_backup() -> Result<()> {
        let t = tempfile::tempdir()?;
        let home = t.path();
        let file = home.join("test.sqlite");
        let digest = "a".repeat(64);
        let mut db = Library {
            remote: "fixture".into(),
            games: vec![Game {
                title: "Original".into(),
                data: home.join("Installed").join(&digest).join("Game"),

                engines: vec![crate::Engine {
                    name: "Test".into(),
                    shared_id: "b".repeat(64),
                    arguments: "--save-dir\n{saves}".into(),
                    environment: "GLUE5_GAME_DIR={data}".into(),
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        };
        let j = stage(&file, &db, &digest)?;
        assert!(db.games[0].sync_assets.is_empty());
        assert_eq!(reconcile(&file, ID, &db, home, &[])?, 1);
        assert_eq!(reconcile(&file, ID, &db, home, &[])?, 0);
        db.games[0].engines[0].arguments = "--token\nprivate".into();
        assert_eq!(reconcile(&file, ID, &db, home, &[])?, 0);
        db.games[0].engines[0].arguments.clear();
        assert_eq!(reconcile(&file, ID, &db, home, &[])?, 1);
        assert_eq!(j.pending_count()?, 5);
        Ok(())
    }
    #[test]
    fn reordered_offline_edits_and_remote_changes() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let home = tmp.path();
        let file = home.join("stage.sqlite");
        let digest = "1".repeat(64);
        let game = Game {
            data: home.join("Installed").join(&digest).join("Game"),
            title: "Original".into(),
            ..Default::default()
        };
        let mut db = Library {
            remote: "fixture".into(),
            games: vec![game],
            ..Default::default()
        };
        let mut j = stage(&file, &db, &digest)?;
        db.games.insert(0, Game::default());
        db.games[1].favorite = true;
        db.games[1].title = "New title".into();
        assert_eq!(reconcile(&file, ID, &db, home, &[])?, 2);
        assert_eq!(reconcile(&file, ID, &db, home, &[])?, 0);
        assert_eq!(j.pending_count()?, 5);
        j.enqueue(GAME, Update::Title("Other device".into()))?;
        assert_eq!(reconcile(&file, ID, &db, home, &[])?, 0);
        db.games[1].title = "Concurrent edit".into();
        assert!(reconcile(&file, ID, &db, home, &[]).is_err());
        assert_eq!(j.pending_count()?, 6);
        db.games[1].title = "Other device".into();
        accepted(
            &file,
            &[(GAME.into(), "Other device".into(), true, digest.clone())],
        )?;
        assert_eq!(reconcile(&file, ID, &db, home, &[])?, 0);
        db.games[1].sync_id = GAME.into();
        db.games[1].sync_vault = "2".repeat(32);
        db.games[1].favorite = false;
        assert_eq!(reconcile(&file, ID, &db, home, &[])?, 0);
        db.remote = "other".into();
        assert!(reconcile(&file, ID, &db, home, &[]).is_err());
        Ok(())
    }

    #[test]
    fn seed_new_cloud_game_once() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let home = tmp.path();
        let file = home.join("stage.sqlite");
        let db = Library {
            remote: "fixture".into(),
            games: vec![Game {
                title: "Original".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let j = stage(&file, &db, &"1".repeat(64))?;
        let snap: Snapshot = serde_json::from_value(serde_json::json!({
            "schema":1,"title":"New","kind":"Data","platform":"","entry":"folder",
            "files":[{"path":"folder","size":0,"dir":true,"executable":false},
                {"path":"folder/file","size":1,"dir":false,"executable":false}],
            "blocks":["0".repeat(64)],"block_size":1024
        }))?;
        let snaps = [snap];
        assert_eq!(reconcile(&file, ID, &db, home, &snaps)?, 2);
        assert_eq!(reconcile(&file, ID, &db, home, &snaps)?, 0);
        assert_eq!(j.pending_count()?, 5);
        Ok(())
    }
}
