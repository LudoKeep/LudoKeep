//! Map verified device-local receipts to cloud component slots. No device
//! paths, engine arguments, active selections or launch permissions travel.
use super::*;
use collection::{Kind, Snapshot};
use ludokeep::journal::Asset;
use std::collections::BTreeMap;

fn slot(kind: &Kind) -> Option<Asset> {
    Some(match kind {
        Kind::Cover => Asset::Cover,
        Kind::Art => Asset::Art,
        Kind::Mods => Asset::Mods,
        Kind::Mod(name) => Asset::Mod(name.clone()),
        Kind::Engine(name) => Asset::Engine(name.clone()),
        Kind::Runtime(id) => Asset::Runtime(id.clone()),
        Kind::Launcher | Kind::Profile(_) | Kind::Data => return None,
    })
}

pub(crate) fn asset_key(kind: &Kind) -> Option<String> {
    slot(kind).map(|s| s.key())
}

pub(super) fn inventory(snaps: &[Snapshot]) -> Result<BTreeMap<String, String>> {
    let mut index = BTreeMap::new();
    for s in snaps {
        if let Some(key) = asset_key(&s.kind) {
            s.validate()?;
            index.insert(s.id()?, key);
        }
    }
    Ok(index)
}

pub(super) fn observe(
    journal: &mut Journal,
    db: &Library,
    bindings: &[(usize, String)],
    snaps: &[Snapshot],
) -> Result<usize> {
    if bindings.is_empty() || snaps.is_empty() {
        return Ok(0);
    }
    let available = inventory(snaps)?;
    let mut receipts = BTreeMap::<&Path, Vec<_>>::new();
    for r in &db.receipts {
        if r.source.remote == db.remote
            && r.source.entry.is_absolute()
            && r.source.path.is_absolute()
            && available.contains_key(&r.id)
        {
            receipts.entry(&r.source.entry).or_default().push(r);
        }
    }
    let mut proven = BTreeMap::new();
    for (idx, game) in bindings {
        let g = &db.games[*idx];
        for s in collection_ui::sources(g, &db.remote) {
            let Some(asset) = slot(&s.kind) else { continue };
            let Some(candidates) = receipts.get(s.entry.as_path()) else {
                continue;
            };
            for receipt in candidates {
                if receipt.source.path != s.path || receipt.source.kind != s.kind {
                    continue;
                }
                let key = asset.key();
                ensure!(
                    available.get(&receipt.id) == Some(&key),
                    "Backup receipt has the wrong component type"
                );
                let update = Update::Asset {
                    slot: asset.clone(),
                    digest: receipt.id.clone(),
                };
                let old = proven.insert((game.clone(), key), update.clone());
                ensure!(
                    old.is_none_or(|u| u == update),
                    "Ambiguous asset backups for {}",
                    g.title
                );
            }
        }
    }
    let edits = proven
        .into_iter()
        .map(|((game, _), u)| (game, u))
        .collect::<Vec<_>>();
    versions::observe(journal, db, bindings, snaps, edits)
}
