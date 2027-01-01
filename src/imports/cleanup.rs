// Additional, independently restorable components reviewed with an uninstall.
// Never walk the parent of a linked executable looking for more things to delete.
use super::*;
#[derive(Clone, PartialEq)]
pub(super) struct Extra {
    pub source: Source,
    pub id: String,
    pub keep: Option<&'static str>,
    pub selected: bool,
}
fn overlaps(p: &Path, q: &Path) -> bool {
    if !q.is_absolute() {
        return false;
    }
    let q = q.canonicalize().unwrap_or_else(|_| q.to_owned());
    p.starts_with(&q) || q.starts_with(p)
}
fn referenced(g: &Game, p: &Path) -> bool {
    [
        g.primary_path(),
        &g.launch,
        &g.archive,
        &g.art,
        &g.cover,
        &g.mods,
    ]
    .iter()
    .any(|q| overlaps(p, q))
        || g.engines.iter().any(|e| {
            [&e.exe, &e.package_root, &e.archive]
                .iter()
                .any(|q| overlaps(p, q))
        })
        || g.mod_library
            .packages
            .iter()
            .any(|m| overlaps(p, &m.folder))
}
fn reason(app: &App, i: usize, s: &Source, id: &str, all: &[Source]) -> Option<&'static str> {
    if !app.db.games[i].install_id.is_empty() && !owned::belongs(&app.db.games[i], &s.path) {
        return Some("Original source outside this game");
    }
    if !collection::hash(id) {
        return Some("No linked backup");
    }
    let home = app.path.parent().unwrap();
    let g = &app.db.games[i];
    let Ok(p) = s.path.canonicalize() else {
        return Some("Unavailable");
    };
    if asset_scan::check_root(&s.path).is_err() || s.check(home).is_err() {
        return Some("Linked or protected path");
    }
    if app.db.games.iter().any(|game| {
        game.profiles()
            .any(|profile| overlaps(&p, &profile.folder()))
    }) {
        return Some("Contains save data");
    }
    // An engine ID identifies a build. Only overlapping installations share files.
    if app
        .db
        .games
        .iter()
        .enumerate()
        .any(|(n, other)| n != i && referenced(other, &p))
    {
        return Some("Shared with another game");
    }
    if all
        .iter()
        .any(|other| other != s && overlaps(&p, &other.path))
        || overlaps(&p, &g.archive)
        || app
            .db
            .plans
            .iter()
            .any(|plan| overlaps(&p, &plan.source.path))
    {
        return Some("Overlapping or scheduled files");
    }
    if sync_stage::asset_key(&s.kind)
        .and_then(|k| g.sync_assets.get(&k))
        .is_some_and(|k| k != id)
    {
        return Some("Cloud version differs");
    }
    if p.starts_with(home)
        && !owned::belongs(g, &p)
        && !["Installed", "Artwork", "Engines"]
            .iter()
            .any(|d| p.starts_with(home.join(d)))
    {
        return Some("Protected library data");
    }
    if p.starts_with("/System")
        || p.starts_with("/Library")
        || p.starts_with("/usr")
        || p.starts_with("/bin")
        || p.starts_with("/sbin")
        || (p.starts_with("/Applications") && !arch::app_path(&p))
        || std::env::current_exe().is_ok_and(|x| x.starts_with(&p))
    {
        return Some("Protected application");
    }
    if storefront(&p).is_some()
        || p.components()
            .any(|c| c.as_os_str() == "appcache" || c.as_os_str() == "steamapps")
    {
        return Some("Managed by store");
    }
    None
}
pub(super) fn options(app: &App, i: usize) -> Vec<Extra> {
    let g = &app.db.games[i];
    let home = app.path.parent().unwrap();
    let mut all: Vec<_> = items(g, &app.db.remote)
        .into_iter()
        .filter_map(|it| match it {
            Item::Part(s)
                if !s.path.starts_with(g.primary_path())
                    && matches!(
                        s.kind,
                        Kind::Engine(_)
                            | Kind::Runtime(_)
                            | Kind::Mods
                            | Kind::Mod(_)
                            | Kind::Launcher
                    ) =>
            {
                Some(s)
            }
            _ => None,
        })
        .collect();
    // Additional versions restored explicitly from the Mods page.
    if !g.install_id.is_empty() {
        let base = home.join("Games").join(&g.install_id);
        for snapshot in app.snapshots.iter().filter(|s| s.kind.is_mod()) {
            let path = base
                .join("Installed")
                .join(&snapshot.listed_id)
                .join(&snapshot.entry);
            if collection::hash(&snapshot.listed_id)
                && path.is_dir()
                && !all.iter().any(|x| x.path == path)
            {
                all.push(Source {
                    title: g.title.clone(),
                    kind: snapshot.kind.clone(),
                    path: path.clone(),
                    entry: path,
                    remote: app.db.remote.clone(),
                });
            }
        }
    }
    for r in &app.db.receipts {
        let s = &r.source;
        if s.remote == app.db.remote
            && s.kind.is_mod()
            && owned::belongs(g, &s.path)
            && s.path.is_dir()
            && (g.mods == s.path || g.mod_library.packages.iter().any(|p| p.folder == s.path))
            && !all.iter().any(|x| assets::same(x, s))
        {
            all.push(s.clone());
        }
    }
    all.iter()
        .map(|s| {
            let id = app
                .db
                .receipts
                .iter()
                .find(|r| {
                    assets::same(&r.source, s)
                        && (r.game_id.is_empty() || r.game_id == g.install_id)
                })
                .map(|r| r.id.clone())
                .or_else(|| recovery::managed_id(home, &s.path).map(str::to_owned))
                .or_else(|| {
                    recovery::managed_id(&home.join("Games").join(&g.install_id), &s.path)
                        .map(str::to_owned)
                })
                .unwrap_or_default();
            let keep = reason(app, i, s, &id, &all);
            Extra {
                source: s.clone(),
                id,
                selected: keep.is_none(),
                keep,
            }
        })
        .collect()
}
pub(crate) struct Outcome {
    i: usize,
    remote: String,
    moved: Vec<(Source, PathBuf, PathBuf, String)>,
    kept: Vec<String>,
}
fn remove(
    extra: &Extra,
    v: &Vault,
    home: &Path,
    cloud: &Path,
    vault: Option<&str>,
) -> Result<(PathBuf, PathBuf)> {
    let s = &extra.source;
    ensure!(
        !matches!(s.kind, Kind::Cover | Kind::Art),
        "Library artwork stays on this device"
    );
    ensure!(
        v.name == s.remote && extra.selected && extra.keep.is_none(),
        "Review selection changed"
    );
    s.check(home)?;
    asset_scan::check_root(&s.path)?;
    let snap = recovery::snapshot(v, &v.root()?, &extra.id)?;
    ensure!(snap.kind == s.kind, "Different cloud component");
    let dest = snap.package_root(cloud)?;
    let entry = snap.path(cloud)?;
    ensure!(
        s.entry.strip_prefix(&s.path)? == entry.strip_prefix(&dest)?,
        "Component entry changed"
    );
    let managed = restored_root(&s.path, &extra.id);
    let mut target = s.path.clone();
    let mut lock = None;
    if managed {
        let parent = s.path.parent().context("Invalid install")?;
        let file = fs::OpenOptions::new()
            .write(true)
            .open(parent.with_extension("lock"))?;
        file.try_lock().context("Installation in use")?;
        lock = Some(file);
        ensure!(
            fs::read_dir(parent)?.count() == 1,
            "Unexpected installed files"
        );
        target = parent.into();
    } else {
        ensure!(
            recovery::managed_id(home, &s.path).is_none() && !dest.try_exists()?,
            "Conflicting installation"
        );
    }
    collection::integrity::check(home, v, &snap, vault, &s.path)?;
    if managed {
        ensure!(
            fs::read_dir(&target)?.count() == 1,
            "Unexpected installed files"
        );
    }
    #[cfg(not(test))]
    trash::delete(&target)?;
    #[cfg(test)]
    fs::rename(&target, home.join(format!("fixture-trash-{}", extra.id)))?;
    drop(lock);
    Ok((dest, entry))
}
impl App {
    pub(super) fn cleanup(
        &mut self,
        i: usize,
        selection: Vec<Extra>,
        vault: Option<String>,
    ) -> Result<String> {
        ensure!(
            self.live.vault == vault
                && self.pending.is_none()
                && !self.importing()
                && !self.cloud.engaged(),
            "Game removed. Additional components kept because the library changed or is busy."
        );
        let current = options(self, i);
        let home = self.path.parent().unwrap().to_owned();
        let cloud = owned::target(&home, &self.db.games[i]);
        self.start("Checking additional components", move |v| {
            if let Some(key) = &vault {
                sync_stage::require_identity(&v, key)?
            }
            let mut result = Outcome {
                i,
                remote: v.name.clone(),
                moved: vec![],
                kept: vec![],
            };
            for extra in selection {
                let name = extra.source.description();
                if !current.contains(&extra) {
                    result.kept.push(format!("{name} · selection changed"));
                    continue;
                }
                match remove(&extra, &v, &home, &cloud, vault.as_deref()) {
                    Ok((dest, entry)) => result.moved.push((extra.source, dest, entry, extra.id)),
                    Err(e) => result.kept.push(format!("{name} · {e}")),
                }
            }
            Ok(Task::Cleaned(result))
        });
        Ok(String::new())
    }
    pub(crate) fn cleanup_done(&mut self, result: Outcome) -> Result<String> {
        ensure!(
            self.db.remote == result.remote,
            "Library changed during removal"
        );
        let g = self.db.games.get_mut(result.i).context("Game removed")?;
        for (s, root, entry, id) in &result.moved {
            if s.kind.is_mod()
                && mods::linked(g, s)
                && let Some(key) = sync_stage::asset_key(&s.kind)
            {
                g.removed_mods
                    .insert(format!("{}:{key}", result.remote), id.clone());
            }
            match &s.kind {
                Kind::Engine(_) | Kind::Runtime(_) => {
                    for e in &mut g.engines {
                        if e.exe.starts_with(&s.path) {
                            e.exe = entry.clone();
                            e.package_root = root.clone();
                        }
                    }
                    self.db.pool.retain(|e| !e.exe.starts_with(&s.path));
                }
                Kind::Launcher if g.launch == s.entry => g.launch = entry.clone(),
                Kind::Mods if g.mods == s.path => {
                    g.mods.clear();
                    g.mods_remote.clear();
                }
                Kind::Mod(name) => {
                    for m in &mut g.mod_library.packages {
                        if m.name == *name && m.folder == s.path {
                            m.folder.clear();
                            m.remote.clear();
                        }
                    }
                }
                _ => {}
            }
        }
        self.db.save(&self.path)?;
        self.live.changed();
        self.covers.remove(&result.i);
        self.tiles.remove(&result.i);
        if result.kept.is_empty() {
            Ok(format!(
                "Local copy removed. Additional components moved to Trash · {}",
                result.moved.len()
            ))
        } else {
            Ok(format!(
                "Game removed. Kept on disk\n{}",
                result.kept.join("\n")
            ))
        }
    }
}

#[cfg(test)]
#[test]
fn shared_and_unbacked_files_are_kept() -> Result<()> {
    let t = tempfile::tempdir()?;
    let root = t.path().canonicalize()?;
    let mut app = App::new(
        &Context::default(),
        root.join("profile/library.json"),
        Library {
            remote: "fixture".into(),
            ..Default::default()
        },
    );
    fs::create_dir(root.join("profile"))?;
    let source = root.join("engine");
    fs::copy(std::env::current_exe()?, &source)?;
    let mut game = Game::from_disc(root.join("disc.iso"));
    game.link_disc_engine(source.clone());
    game.engines[0].shared_id = "b".repeat(64);
    app.db.games.push(game.clone());
    app.db.games.push(game);
    let parts = options(&app, 0);
    let s = &parts
        .iter()
        .find(|x| x.source.entry == source)
        .context("No engine")?
        .source;
    assert_eq!(reason(&app, 0, s, "", &[]), Some("No linked backup"));
    assert_eq!(
        reason(&app, 0, s, &"a".repeat(64), &[]),
        Some("Shared with another game")
    );
    let independent = root.join("copy");
    fs::copy(&source, &independent)?;
    app.db.games[1].engines[0].exe = independent;
    assert_eq!(reason(&app, 0, s, &"a".repeat(64), &[]), None);
    Ok(())
}

#[cfg(test)]
pub(crate) fn test_remove_with_engine(app: &mut App, ctx: &Context, n: usize) -> Result<()> {
    let extras = options(app, 0);
    ensure!(
        extras.len() == n && extras.iter().all(|s| s.selected),
        "Expected removable components, exclusions {:?}",
        extras.iter().map(|x| x.keep).collect::<Vec<_>>()
    );
    let paths: Vec<_> = extras.iter().map(|s| s.source.path.clone()).collect();
    let data = app.db.games[0].data.clone();
    app.uninstall_reviewed(0, true, extras)?;
    let start = std::time::Instant::now();
    while app.pending.is_some() {
        ensure!(start.elapsed().as_secs() < 60, "Removal timed out");
        std::thread::sleep(Duration::from_millis(20));
        app.poll(ctx);
    }
    ensure!(
        !data.exists() && !paths.iter().any(|p| p.exists()),
        "{}",
        app.notice
    );
    Ok(())
}
