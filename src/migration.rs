//! Read-only proposal for seeding v2 from a single verified v1 inventory.
//! Names group possible collisions. They never establish a local binding.
use crate::{
    Library,
    collection::{Kind, Snapshot},
    recovery,
};
use anyhow::{Result, ensure};
use ludokeep::journal::Update;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Plan {
    pub edits: Vec<(String, Update)>,
    /// Index in the exact input library copy, never a durable identity.
    pub bindings: Vec<(usize, String)>,
    pub issues: Vec<String>,
}

fn title_key(title: &str) -> String {
    title
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn seed_id(vault: &str, digest: &str) -> String {
    let mut h = Sha256::new();
    h.update(b"LudoKeep/v2/seed/v1/data\0");
    h.update(vault);
    h.update(digest);
    hex::encode(&h.finalize()[..16])
}

#[derive(Default)]
struct Candidates<'a> {
    data: BTreeMap<String, &'a Snapshot>,
    local: Vec<usize>,
}

pub(crate) fn plan(db: &Library, home: &Path, snaps: &[Snapshot], vault: &str) -> Result<Plan> {
    ensure!(
        vault.len() == 32
            && vault
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f')),
        "Invalid migration vault ID"
    );
    ensure!(home.is_absolute(), "Missing original library directory");
    let mut groups = BTreeMap::<String, Candidates>::new();
    let folders = snaps
        .iter()
        .filter(|s| s.kind == Kind::Data)
        .map(|s| title_key(&s.title))
        .collect::<BTreeSet<_>>();
    // A separate launcher alongside a data backup is a companion, never a second game.
    for s in snaps.iter().filter(|s| {
        s.kind == Kind::Data || s.mac_bundle() && !folders.contains(&title_key(&s.title))
    }) {
        s.validate()?;
        ensure!(
            !s.title.chars().any(char::is_control),
            "Invalid v1 data title"
        );
        groups
            .entry(title_key(&s.title))
            .or_default()
            .data
            .insert(s.id()?, s);
    }

    // Index only receipts belonging to this remote. An old receipt for an
    // external store path is not a claim on a later managed installation.
    let mut receipts = BTreeMap::<&Path, Vec<_>>::new();
    for r in &db.receipts {
        if r.source.remote == db.remote && !db.remote.is_empty() && r.source.primary() {
            receipts.entry(&r.source.entry).or_default().push(r);
        }
    }
    let mut owners = BTreeMap::<&str, BTreeSet<usize>>::new();
    for (i, g) in db.games.iter().enumerate() {
        // A previous profile owns these titles, paths and favorites. Keep
        // source indexes stable for the original library copy.
        if !g.sync_vault.is_empty() && g.sync_vault != vault {
            continue;
        }
        let bound = db
            .primary_link(g)
            .filter(|r| !r.game_id.is_empty() && r.game_id == g.install_id);
        let group_key = bound
            .and_then(|r| {
                groups
                    .iter()
                    .find(|(_, group)| group.data.contains_key(&r.id))
                    .map(|(k, _)| k.clone())
            })
            .unwrap_or_else(|| title_key(&g.title));
        groups.entry(group_key).or_default().local.push(i);
        if let Some(id) = recovery::managed_id(home, g.primary_path()) {
            owners.entry(id).or_default().insert(i);
        }
        if let Some(rows) = receipts.get(g.primary_path()) {
            for r in rows {
                owners.entry(&r.id).or_default().insert(i);
            }
        }
    }

    let mut out = Plan::default();
    for group in groups.into_values() {
        let label = group
            .local
            .first()
            .map(|&i| db.games[i].title.as_str())
            .or_else(|| group.data.values().next().map(|s| s.title.as_str()))
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("Untitled game");
        if group.local.len() > 1 {
            out.issues.push(format!(
                "{label} — duplicate local titles, choose the correct edition"
            ));
            continue;
        }
        if group.data.len() > 1 {
            out.issues.push(format!(
                "{label} — multiple data versions, select one to migrate"
            ));
            continue;
        }
        let Some((digest, snap)) = group.data.into_iter().next() else {
            out.issues.push(format!(
                "{label} — local entry has no matching data snapshot in this vault"
            ));
            continue;
        };
        let local = group.local.first().copied();
        if owners
            .get(digest.as_str())
            .is_some_and(|indices| indices.iter().any(|&i| Some(i) != local))
        {
            out.issues.push(format!(
                "{label} — data snapshot claimed by another local title"
            ));
            continue;
        }
        if let Some(i) = local {
            let g = &db.games[i];
            let rows = receipts
                .get(g.primary_path())
                .map(Vec::as_slice)
                .unwrap_or_default();
            let managed = recovery::managed_id(home, g.primary_path()).is_some();
            let identified = db.primary_link(g).is_some_and(|r| {
                !r.game_id.is_empty() && r.game_id == g.install_id && r.id == digest
            });
            let matches = rows.iter().all(|r| {
                r.id == digest
                    && (identified || r.source.title == g.title)
                    && r.source.path == g.primary_path()
                    && r.source.kind == snap.kind
            });
            let bound = if managed {
                g.primary_path() == snap.path(crate::owned::cloud_base(home, g.primary_path()))?
            } else {
                !rows.is_empty()
            };
            if (!identified && g.title != snap.title)
                || g.standalone_app() != snap.mac_bundle()
                || !g.primary_path().is_absolute()
                || !matches
                || !bound
            {
                out.issues.push(format!(
                    "{label} — missing or inconsistent receipt or managed path"
                ));
                continue;
            }
        }
        // This deterministic ID seeds the first version only. Subsequent
        // backups and title edits refer to the same persisted game ID.
        let id = seed_id(vault, &digest);
        out.edits
            .push((id.clone(), Update::Title(label.to_owned())));
        out.edits.push((id.clone(), Update::GameData(digest)));
        if let Some(i) = local {
            out.bindings.push((i, id.clone()));
            out.edits.push((id, Update::Favorite(db.games[i].favorite)));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Game, collection_ui::Source, imports::Receipt};
    const VAULT: &str = "11111111111111111111111111111111";
    fn snapshot(title: &str) -> Snapshot {
        serde_json::from_value(serde_json::json!({
            "schema":1,"title":title,"kind":"Data","platform":"","entry":"folder",
            "files":[
                {"path":"folder","size":0,"dir":true,"executable":false},
                {"path":"folder/file","size":1,"dir":false,"executable":false}
            ],"blocks":["0".repeat(64)],"block_size":1024
        }))
        .unwrap()
    }
    fn linked(home: &Path, s: &Snapshot) -> Result<Library> {
        let g = Game {
            data: home.join("Store/folder"),
            title: s.title.clone(),
            favorite: true,
            ..Default::default()
        };
        let receipt = Receipt {
            game_id: String::new(),
            id: s.id()?,
            source: Source {
                title: g.title.clone(),
                entry: g.data.clone(),
                path: g.data.clone(),
                kind: Kind::Data,
                remote: "source".into(),
            },
        };
        Ok(Library {
            games: vec![g],
            remote: "source".into(),
            receipts: vec![receipt],
            ..Default::default()
        })
    }

    #[test]
    fn foreign_installation_does_not_seed_private_preferences() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let snap = snapshot("Example");
        let mut db = linked(tmp.path(), &snap)?;
        db.games[0].sync_vault = "a".repeat(32);
        let report = plan(&db, tmp.path(), &[snap], VAULT)?;
        assert!(report.bindings.is_empty() && report.issues.is_empty());
        assert_eq!(report.edits.len(), 2);
        assert!(
            !report
                .edits
                .iter()
                .any(|(_, u)| matches!(u, Update::Favorite(_)))
        );
        Ok(())
    }

    #[test]
    fn reproducible_without_touching_library() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let home = tmp.path();
        let a = snapshot("A");
        let b = snapshot("B");
        let db = linked(home, &a)?;
        let before = serde_json::to_vec(&db)?;
        let report = plan(&db, home, &[a.clone(), b.clone()], VAULT)?;
        assert_eq!(
            report,
            plan(&db, home, &[b.clone(), a.clone(), a.clone()], VAULT)?
        );
        assert!(report.issues.is_empty());
        assert_eq!(report.bindings, vec![(0, report.edits[0].0.clone())]);
        assert_eq!(report.edits.len(), 5);
        assert_eq!(report.edits[2].1, Update::Favorite(true));
        let cloud = plan(&Library::default(), home, std::slice::from_ref(&a), VAULT)?;
        assert_eq!(cloud.edits, report.edits[..2]);
        assert!(cloud.bindings.is_empty() && cloud.issues.is_empty());
        assert_ne!(
            report.edits[0].0,
            plan(&db, home, &[a, b], "22222222222222222222222222222222")?.edits[0].0
        );
        assert_eq!(before, serde_json::to_vec(&db)?);
        assert_eq!(std::fs::read_dir(home)?.count(), 0);
        Ok(())
    }

    #[test]
    fn renamed_install_matches_by_id_only_in_its_library() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let snap = snapshot("Grand Theft Auto Liberty City Stories");
        let mut db = linked(tmp.path(), &snap)?;
        db.games[0].install_id = "b".repeat(32);
        db.games[0].title = "GTA Liberty City Stories".into();
        db.receipts[0].game_id = db.games[0].install_id.clone();
        let report = plan(&db, tmp.path(), std::slice::from_ref(&snap), VAULT)?;
        assert_eq!(report.bindings.len(), 1);
        assert_eq!(report.edits[0].1, Update::Title(db.games[0].title.clone()));
        db.receipts[0].game_id = "c".repeat(32);
        assert!(db.primary_link(&db.games[0]).is_none());
        assert!(plan(&db, tmp.path(), &[snap], VAULT)?.bindings.is_empty());
        Ok(())
    }
    #[test]
    fn never_guess_on_duplicate_or_inconsistent_data() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let home = tmp.path();
        let a = snapshot("Game");
        let mut db = linked(home, &a)?;
        let rejected = |db: &Library, snaps: &[Snapshot]| -> Result<()> {
            let p = plan(db, home, snaps, VAULT)?;
            assert!(!p.issues.is_empty() && p.edits.is_empty() && p.bindings.is_empty());
            Ok(())
        };
        let one = std::slice::from_ref(&a);
        rejected(&db, &[])?;
        rejected(&db, &[a.clone(), snapshot(" game ")])?;
        db.games.push(db.games[0].clone());
        rejected(&db, one)?;
        db.games.pop();
        db.games[0].title = "Renamed".into();
        rejected(&db, one)?;
        db.games[0].title = a.title.clone();
        db.remote = "other".into();
        rejected(&db, one)?;
        db.remote = "source".into();
        db.receipts[0].id = "f".repeat(64);
        rejected(&db, one)?;
        db.games[0].data = a.path(home)?.join("unexpected");
        rejected(&db, one)?;
        db.games[0].data = a.path(home)?;
        assert_eq!(plan(&db, home, one, VAULT)?.bindings.len(), 1);
        Ok(())
    }
}
