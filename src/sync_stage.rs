//! Local staging and explicit activation of encrypted library sync.
use super::*;
use ludokeep::journal::{Journal, Update};
use ring::rand::{SecureRandom, SystemRandom};
use rusqlite::{Connection, OpenFlags, params};

mod asset_refs;
mod live;
mod profiles;
pub(crate) mod versions;
pub(crate) use profiles::verify_profile;
mod projection;
mod reconcile;
#[cfg(test)]
mod tests;
mod transport;
pub(crate) use asset_refs::asset_key;
pub use live::Live;
pub(crate) use transport::{identity, require_identity};

pub enum Action {
    Preview,
    Stage,
    Pull,
    Activate,
}

pub fn action() -> Result<Option<Action>> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let Some(a) = args.iter().find_map(|s| match s.to_str()? {
        "--preview-library-migration" => Some(Action::Preview),
        "--stage-library-migration" => Some(Action::Stage),
        "--activate-library-sync" => Some(Action::Activate),
        "--pull-staged-library" => Some(Action::Pull),
        _ => None,
    }) else {
        return Ok(None);
    };
    ensure!(args.len() == 1, "Use one migration option by itself");
    Ok(Some(a))
}

fn random_id() -> Result<String> {
    let mut id = [0; 16];
    SystemRandom::new()
        .fill(&mut id)
        .map_err(|_| anyhow::anyhow!("Unable to generate vault ID"))?;
    Ok(hex::encode(id))
}

struct Stage {
    vault: String,
    remote: String,
    source: String,
    inventory: String,
}

fn inspect(path: &Path) -> Result<Option<Stage>> {
    if !path.try_exists()? {
        return Ok(None);
    }
    let meta = path.symlink_metadata()?;
    ensure!(meta.is_file(), "Unsafe staging path");
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        ensure!(
            meta.nlink() == 1 && meta.mode() & 0o077 == 0,
            "Insecure staging database"
        );
    }
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.execute_batch("PRAGMA trusted_schema=OFF")?;
    Ok(Some(db.query_row(
        "SELECT vault,remote,source,inventory FROM legacy WHERE id=1",
        [],
        |r| {
            Ok(Stage {
                vault: r.get(0)?,
                remote: r.get(1)?,
                source: r.get(2)?,
                inventory: r.get(3)?,
            })
        },
    )?))
}

pub fn run(path: &Path, action: Action) -> Result<()> {
    let raw = fs::read(path).context("Expected an existing LudoKeep library")?;
    // Do not normalize legacy data, infer paths, or persist changes to library.json.
    let db: Library = serde_json::from_slice(&raw)?;
    let vault = db.vault();
    let home = path.parent().context("Missing profile directory")?;
    if matches!(action, Action::Activate) {
        return live::activate(path, &raw);
    }
    let _guard = if matches!(action, Action::Preview) {
        None
    } else {
        Some(live::lock(path)?)
    };
    let target = profiles::path(path, &db.remote)?;
    let existing = inspect(&target)?;
    if let Some(old) = &existing {
        ensure!(
            old.remote == db.remote,
            "Staged migration belongs to a different remote"
        );
    }
    if matches!(action, Action::Pull) {
        let stage = existing.context("No staged library")?;
        let report = transport::pull(&vault, &stage.vault, &target)?;
        println!(
            "Applied {} changes. {} blocked writers. More work: {}",
            report.applied,
            report.blocked.len(),
            report.more
        );
        ensure!(
            report.blocked.is_empty(),
            "Some writers need another attempt"
        );
        return Ok(());
    }
    let identity = transport::identity(&vault)?;
    if matches!(action, Action::Stage) {
        ensure!(
            identity.is_none(),
            "A v2 library already exists. Do not create a second migration."
        );
    }
    let id = match (&existing, identity) {
        (Some(s), Some(remote)) => {
            ensure!(s.vault == remote, "Vault identity changed");
            remote
        }
        (Some(s), None) => s.vault.clone(),
        (_, Some(remote)) => remote,
        _ => random_id()?,
    };
    profiles::check_identity(&target, &id)?;
    let snaps = collection::list(&vault)?;
    let plan = migration::plan(&db, home, &snaps, &id)?;
    let games = plan
        .edits
        .iter()
        .filter(|(_, u)| matches!(u, Update::GameData(_)))
        .count();
    println!(
        "{} local games, {} remote components, {} mapped games, {} local bindings, {} queued legacy transfers, {} review items.",
        db.games.len(),
        snaps.len(),
        games,
        plan.bindings.len(),
        db.imports.len(),
        plan.issues.len()
    );
    for issue in &plan.issues {
        println!("Review {issue:?}");
    }

    let mut ids = snaps
        .iter()
        .map(collection::Snapshot::id)
        .collect::<Result<Vec<_>>>()?;
    ids.sort();
    let state = Stage {
        vault: id,
        remote: db.remote,
        source: vault::digest(&raw[..])?,
        inventory: vault::digest(ids.concat().as_bytes())?,
    };
    if matches!(action, Action::Preview) {
        if let Some(old) = existing {
            println!(
                "Local source matches stage: {}. Remote inventory matches stage: {}.",
                old.source == state.source,
                old.inventory == state.inventory
            );
        }
        println!("Read-only preview. No files or remote objects changed.");
        return Ok(());
    }
    ensure!(
        db.imports.is_empty(),
        "Wait for pending transfers before staging"
    );
    if let Some(old) = existing {
        ensure!(
            old.source == state.source && old.inventory == state.inventory,
            "Library changed since staging. Existing stage preserved. Review before restarting migration."
        );
        println!("Already staged. Kept the existing edits and writer identity.");
        return Ok(());
    }
    stage(path, &target, &state, &raw, &plan, &snaps)?;
    println!(
        "Staged {} changes locally. No cloud writes. The app still uses library.json.",
        plan.edits.len()
    );
    Ok(())
}

fn stage(
    path: &Path,
    target: &Path,
    state: &Stage,
    raw: &[u8],
    plan: &migration::Plan,
    snaps: &[collection::Snapshot],
) -> Result<()> {
    // Publish one completed file without replacing earlier pending work.
    let tmp = tempfile::NamedTempFile::new_in(target.parent().context("Missing stage directory")?)?;
    {
        let mut j = Journal::open(tmp.path(), &state.vault)?;
        ensure!(
            j.seed_batch(&plan.edits)? == plan.edits.len(),
            "Duplicate migration edits"
        );
        ensure!(
            j.pending_count()? == plan.edits.len(),
            "Incomplete migration queue"
        );
    }
    {
        let mut db = Connection::open(tmp.path())?;
        let tx = db.transaction()?;
        tx.execute_batch("CREATE TABLE legacy(id INTEGER PRIMARY KEY CHECK(id=1), vault TEXT, remote TEXT, source TEXT, inventory TEXT, original BLOB, issues BLOB);
            CREATE TABLE legacy_components(digest TEXT PRIMARY KEY, title TEXT NOT NULL, kind TEXT NOT NULL);
            CREATE TABLE bindings(local_idx INTEGER PRIMARY KEY, game TEXT UNIQUE NOT NULL);")?;
        tx.execute(
            "INSERT INTO legacy VALUES(1,?,?,?,?,?,?)",
            params![
                state.vault,
                state.remote,
                state.source,
                state.inventory,
                raw,
                serde_json::to_vec(&plan.issues)?
            ],
        )?;
        // Preserve references even when v2 has no typed edit for this kind yet.
        for snap in snaps {
            tx.execute(
                "INSERT INTO legacy_components VALUES(?,?,?)",
                params![snap.id()?, snap.title, serde_json::to_string(&snap.kind)?],
            )?;
        }
        for (idx, id) in &plan.bindings {
            tx.execute(
                "INSERT INTO bindings VALUES(?,?)",
                params![i64::try_from(*idx)?, id],
            )?;
        }
        tx.commit()?;
        ensure!(
            db.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0))? == "ok",
            "Staging integrity check failed"
        );
    }
    tmp.as_file().sync_all()?;
    ensure!(
        fs::read(path)? == raw,
        "Library changed during migration. Retry the preview."
    );
    tmp.persist_noclobber(target)?;
    Ok(())
}

#[cfg(test)]
pub(crate) use transport::bootstrap as bootstrap_fixture;
