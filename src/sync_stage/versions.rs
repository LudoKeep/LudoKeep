//! Runtime identities are content hashes. Replacing a build retires its
//! per-game reference, without erasing the descriptor or shared blocks.
use super::*;
use collection::{Kind, Snapshot};
use ludokeep::journal::Asset;
use std::collections::{BTreeMap, BTreeSet};

fn family(a: &Snapshot, b: &Snapshot) -> bool {
    !a.entry.is_empty()
        && a.entry == b.entry
        && a.platform == b.platform
        && matches!((&a.kind,&b.kind),(Kind::Runtime(x),Kind::Runtime(y)) if x!=y && collection::hash(x) && collection::hash(y))
}

pub(super) fn observe(
    j: &mut Journal,
    db: &Library,
    bindings: &[(usize, String)],
    snaps: &[Snapshot],
    mut edits: Vec<(String, Update)>,
) -> Result<usize> {
    let mut retired = BTreeSet::new();
    for (_, game) in bindings {
        for (_, u) in j.heads(game)? {
            if let Update::RetiredRuntime { build, .. } = u {
                retired.insert((game.clone(), build));
            }
        }
    }
    edits.retain(|(g,u)| !matches!(u,Update::Asset{slot:Asset::Runtime(id),..} if retired.contains(&(g.clone(),id.clone()))));
    let observed = j.observe_assets(&edits)?;
    let mut changes = vec![];
    let mut index = BTreeMap::new();
    for s in snaps {
        if matches!(s.kind, Kind::Runtime(_)) {
            index.insert(s.id()?, s);
        }
    }
    for (i, game) in bindings {
        let g = &db.games[*i];
        if g.sync_id != *game {
            continue;
        }
        let heads = j.heads(game)?;
        let active = |build: &str, id: &str| {
            heads.iter().any(|(_,u)|matches!(u,Update::Asset{slot:Asset::Runtime(b),digest} if b==build && digest==id))
        };
        let installed = |build: &str| g.engines.iter().any(|e| e.shared_id == build);
        let old: Vec<_> = g
            .sync_assets
            .iter()
            .filter_map(|(k, d)| Some((k.strip_prefix("runtime:")?, d, *index.get(d)?)))
            .collect();
        for &(build, digest, s) in &old {
            if installed(build)
                || !active(build, digest)
                || old
                    .iter()
                    .any(|(other_id, _, other)| !installed(other_id) && family(s, other))
            {
                continue;
            }
            let candidates: Vec<_> = edits
                .iter()
                .filter_map(|(key, u)| {
                    let Update::Asset {
                        slot: Asset::Runtime(b),
                        digest: d,
                    } = u
                    else {
                        return None;
                    };
                    (key == game && installed(b) && active(b, d) && family(s, index.get(d)?))
                        .then_some(b)
                })
                .collect();
            if let [new] = candidates.as_slice() {
                changes.push((
                    game.clone(),
                    Update::RetiredRuntime {
                        build: build.into(),
                        digest: digest.clone(),
                        replacement: (*new).clone(),
                    },
                ));
            }
        }
    }
    if !changes.is_empty() {
        j.enqueue_batch(&changes)?;
    }
    Ok(observed + changes.len())
}

pub(super) fn successor<'a>(
    head: &'a projection::Heads,
    mut build: &'a str,
) -> Result<(&'a str, &'a str)> {
    let mut seen = BTreeSet::new();
    while let Some((_, next)) = head.previous.get(build) {
        ensure!(
            seen.insert(build) && !head.assets.contains_key(&format!("runtime:{build}")),
            "Conflicting engine versions"
        );
        build = next;
    }
    Ok((
        build,
        head.assets
            .get(&format!("runtime:{build}"))
            .context("Missing replacement engine")?,
    ))
}

fn checked_target<'a>(
    heads: &'a BTreeMap<String, projection::Heads>,
    game: &str,
    build: &'a str,
    digest: &str,
) -> Result<(&'a str, &'a str)> {
    let h = heads.get(game).context("Game is no longer synced")?;
    ensure!(
        h.previous.get(build).is_some_and(|p| p.0 == digest),
        "Engine history changed"
    );
    for (key, other) in heads {
        ensure!(
            !other.assets.contains_key(&format!("runtime:{build}"))
                && !other.assets.values().any(|d| d == digest)
                && (key == game || !other.previous.values().any(|p| p.0 == digest)),
            "Another game references this engine"
        );
    }
    successor(h, build)
}

fn unused(g: &Game, build: &str, digest: &str) -> bool {
    !g.engines.iter().any(|e| e.shared_id == build)
        && !g.sync_assets.contains_key(&format!("runtime:{build}"))
        && !g.sync_assets.values().any(|d| d == digest)
}

fn check_points(v: &Vault, root: &str, build: &str, digest: &str) -> Result<()> {
    let dirs = v.run(&["lsf", "--dirs-only", root])?;
    let n = dirs.lines().filter(|d| *d == "recovery/").count();
    ensure!(n <= 1, "Ambiguous recovery folder");
    if n == 1 {
        let files = v.run(&["lsf", "--files-only", &format!("{root}/recovery")])?;
        let mut seen = BTreeSet::new();
        for key in files.lines() {
            ensure!(seen.insert(key), "Ambiguous recovery point");
            for (g, refs) in recovery::point_games(v, key)? {
                ensure!(
                    unused(&g, build, digest) && !refs.iter().any(|d| d == digest),
                    "A library recovery point needs this engine"
                );
            }
        }
    }
    Ok(())
}

pub(crate) fn remove(
    source: &Path,
    game: &str,
    build: &str,
    digest: &str,
    v: &Vault,
) -> Result<()> {
    let _guard = live::lock(source)?;
    let raw = fs::read(source)?;
    let db: Library = serde_json::from_slice(&raw)?;
    let path = profiles::path(source, &db.remote)?;
    let id = live::active(&path, &db.remote)?.context("Enable library sync first")?;
    ensure!(
        db.remote == v.name
            && db.games.iter().any(|g| g.sync_vault == id
                && g.sync_id == game
                && g.previous_engines.get(build).is_some_and(|d| d == digest)),
        "Refresh the library first"
    );
    ensure!(
        db.imports.is_empty()
            && db.restores.is_empty()
            && !db.plans.iter().any(|plan| plan.source.remote == db.remote
                && plan.source.kind == Kind::Runtime(build.into()))
            && !db.pool.iter().any(|e| e.shared_id == build)
            && db.games.iter().all(|g| unused(g, build, digest)),
        "Engine is installed, scheduled for backup or transfers are pending"
    );
    require_identity(v, &id)?;
    ensure!(
        Journal::open(&path, &id)?.pending_count()? == 0,
        "Sync pending changes first"
    );
    let root = v.root()?;
    let heads = projection::current(&path, &id, &db.remote)?;
    let (new, hash) = checked_target(&heads, game, build, digest)?;
    let a = recovery::snapshot(v, &root, digest)?;
    let b = recovery::snapshot(v, &root, hash)?;
    ensure!(
        a.kind == Kind::Runtime(build.into())
            && b.kind == Kind::Runtime(new.into())
            && family(&a, &b),
        "Engine identity mismatch"
    );
    // Reuse only a vault-bound readback with unchanged remote block metadata.
    let owner = db
        .games
        .iter()
        .find(|g| g.sync_id == game && g.sync_vault == id)
        .context("Game changed")?;
    if let Some(local) = collection_ui::sources(owner, &db.remote)
        .into_iter()
        .find(|s| s.kind == b.kind)
    {
        collection::integrity::check(
            source.parent().context("Missing profile")?,
            v,
            &b,
            Some(&id),
            &local.path,
        )?;
    } else {
        b.verify_remote(v)?;
    }
    ensure!(
        live::catch_up(v, &id, &path)? == 0,
        "Cloud library changed. Refresh and retry."
    );
    transport::audit(v, &id, &path)?;
    check_points(v, &root, build, digest)?;
    require_identity(v, &id)?;
    let index = format!("{root}/collection/index");
    let old_name = format!("{digest}.json");
    let new_name = format!("{hash}.json");
    let count = || -> Result<usize> {
        let listing = v.run(&["lsf", "--files-only", &index])?;
        ensure!(
            listing.lines().filter(|f| *f == new_name).count() == 1,
            "Missing or ambiguous replacement"
        );
        Ok(listing.lines().filter(|f| *f == old_name).count())
    };
    ensure!(
        count()? == 1 && fs::read(source)? == raw,
        "Library or cloud index changed. Refresh and retry."
    );
    v.run(&["deletefile", &format!("{index}/{digest}.json")])?;
    ensure!(count()? == 0, "Cloud removal could not be confirmed");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn protects_other_games_and_follows_multiple_upgrades() -> Result<()> {
        let mut heads = BTreeMap::new();
        let mut h = projection::Heads::default();
        h.previous.insert("a".into(), ("one".into(), "b".into()));
        h.previous.insert("b".into(), ("two".into(), "c".into()));
        assert!(successor(&h, "a").is_err());
        h.previous.insert("c".into(), ("three".into(), "a".into()));
        assert!(successor(&h, "a").is_err());
        h.previous.remove("c");
        h.assets.insert("runtime:c".into(), "three".into());
        heads.insert("first".into(), h);
        assert_eq!(checked_target(&heads, "first", "a", "one")?, ("c", "three"));
        assert!(checked_target(&heads, "first", "a", "wrong").is_err());
        let mut second = projection::Heads::default();
        second.assets.insert("runtime:a".into(), "other".into());
        heads.insert("second".into(), second);
        assert!(checked_target(&heads, "first", "a", "one").is_err());
        Ok(())
    }
}
