//! A recovery point is committed last, after every referenced component verifies.
use super::*;
use collection::{Kind, Snapshot, get, hash, put};
use collection_ui::{Source, sources};
use std::{
    collections::BTreeSet,
    io::Write,
    time::{SystemTime, UNIX_EPOCH},
};
use vault::digest;
const LIMIT: usize = 16 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Point {
    schema: u8,
    created: u64,
    games: Vec<Game>,
    refs: Vec<Vec<String>>,
}
pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn valid(name: &str) -> bool {
    name.strip_suffix(".json")
        .and_then(|n| n.split_once('-'))
        .is_some_and(|(time, id)| {
            time.len() == 13 && time.bytes().all(|c| c.is_ascii_digit()) && hash(id)
        })
}
pub fn list(v: &Vault) -> Result<Vec<String>> {
    let mut keys: Vec<_> = v
        .run(&["lsf", "--files-only", &format!("{}/recovery", v.root()?)])?
        .lines()
        .filter(|k| valid(k))
        .map(str::to_owned)
        .collect();
    keys.sort_unstable();
    keys.dedup();
    keys.reverse();
    Ok(keys)
}
fn read(v: &Vault, key: &str) -> Result<(Point, Vec<u8>)> {
    ensure!(valid(key), "Invalid recovery point");
    let raw = get(v, &format!("{}/recovery/{key}", v.root()?), LIMIT)?;
    let point: Point = serde_json::from_slice(&raw)?;
    ensure!(
        point.schema == 1
            && !point.games.is_empty()
            && point.games.len() == point.refs.len()
            && point.refs.iter().flatten().all(|s| hash(s))
            && format!("{}-{}.json", point.created, digest(&raw[..])?) == key,
        "Invalid or damaged library backup"
    );
    Ok((point, raw))
}
/// Keep the digest check and the per-game reference list together for selective recovery.
pub(crate) fn point_games(
    v: &Vault,
    key: &str,
) -> Result<impl Iterator<Item = (Game, Vec<String>)> + use<>> {
    let (point, _) = read(v, key)?;
    Ok(point.games.into_iter().zip(point.refs))
}

pub(crate) fn snapshot(v: &Vault, root: &str, id: &str) -> Result<Snapshot> {
    ensure!(hash(id), "Invalid component ID");
    let bytes = get(v, &format!("{root}/collection/index/{id}.json"), LIMIT)?;
    let s: Snapshot = serde_json::from_slice(&bytes)?;
    s.validate()?;
    ensure!(
        digest(&bytes[..])? == id && s.id()? == id,
        "Damaged component index"
    );
    Ok(s)
}
fn commit(v: &Vault, key: &str, raw: &[u8]) -> Result<()> {
    ensure!(
        valid(key) && raw.len() <= LIMIT,
        "Invalid recovery point size"
    );
    let dest = format!("{}/recovery/{key}", v.root()?);
    put(v, &dest, raw)?;
    ensure!(get(v, &dest, LIMIT)? == raw, "Library verification failed");
    Ok(())
}
fn capture_saves(v: &Vault, title: &str, i: usize, p: &saves::Profile) -> Result<Option<String>> {
    let files = saves::scan(p)?;
    if files.is_empty() {
        return Ok(None);
    }
    let tmp = tempfile::tempdir()?;
    let copy = tmp.path().join("Saves");
    for (name, id) in &files {
        let dest = copy.join(name);
        fs::create_dir_all(dest.parent().unwrap())?;
        fs::copy(p.folder().join(name), &dest)?;
        ensure!(
            digest(fs::File::open(dest)?)? == *id,
            "Save changed during backup"
        );
    }
    ensure!(
        saves::scan(p)? == files,
        "Save folder changed during backup"
    );
    let s = Snapshot::backup(&copy, title.to_owned(), Kind::Profile(i), &copy, v)?;
    Ok(Some(s.id()?))
}
pub fn capture(v: &Vault, home: &Path, mut games: Vec<Game>) -> Result<String> {
    let root = v.root()?;
    ensure!(!games.is_empty(), "Add a game first");
    let mut shared = std::collections::HashMap::<(String, PathBuf), String>::new();
    let mut refs = vec![];
    for g in games.iter().filter(|g| !g.mods.as_os_str().is_empty()) {
        ensure!(
            g.mods_remote == v.name || (g.mods_remote.is_empty() && owned::belongs(g, &g.mods)),
            "The mod folder belongs to another library. Review it before backup."
        );
        mods::check_scope(&games, &g.mods, home)?;
    }
    for g in &games {
        for m in g
            .mod_library
            .packages
            .iter()
            .filter(|m| !m.folder.as_os_str().is_empty())
        {
            ensure!(
                m.remote == v.name || (m.remote.is_empty() && owned::belongs(g, &m.folder)),
                "Review mods from another storage source before recovery"
            );
            mods::check_scope(&games, &m.folder, home)?;
        }
    }
    for g in &mut games {
        g.auto_data_scope.clear();
        g.data_checked.clear();
        ensure!(g.active <= g.engines.len(), "Invalid selected engine");
        let mut names = BTreeSet::new();
        ensure!(
            g.engines.iter().all(|e| names.insert(e.name.clone())),
            "Engine names must be unique"
        );
        let mut ids = vec![];
        let mut parts = sources(g, &v.name);
        if !g.standalone_app() && installed(&g.launch) {
            let path = g
                .launch
                .ancestors()
                .find(|p| p.extension().is_some_and(|x| x == "app"))
                .unwrap_or(&g.launch);
            parts.push(Source {
                title: g.title.clone(),
                path: path.into(),
                entry: g.launch.clone(),
                kind: Kind::Launcher,
                remote: v.name.clone(),
            });
        }
        for source in parts {
            source.check(home)?;
            if let Kind::Runtime(id) = &source.kind
                && let Some(key) = shared.get(&(id.clone(), source.path.clone()))
            {
                ids.push(key.clone());
                continue;
            }
            let s = Snapshot::backup(&source.path, source.title, source.kind, &source.entry, v)?;
            if let Kind::Runtime(id) = &s.kind {
                shared.insert((id.clone(), source.path.clone()), s.id()?);
            }
            ids.push(s.id()?);
        }
        // Restoring a mod grants no upload permission. Reuse a verified version only.
        let local_mods = std::iter::once((&g.mods, &g.mods_remote, Kind::Mods)).chain(
            g.mod_library
                .packages
                .iter()
                .map(|m| (&m.folder, &m.remote, Kind::Mod(m.name.clone()))),
        );
        for (folder, permission, kind) in local_mods {
            if folder.as_os_str().is_empty() || !permission.is_empty() {
                continue;
            }
            let parent = folder.parent().context("Missing mod installation")?;
            let id = parent
                .file_name()
                .and_then(|p| p.to_str())
                .filter(|s| collection::hash(s))
                .context("Review the restored mod")?;
            let snap = snapshot(v, &root, id)?;
            ensure!(
                snap.kind == kind && owned::belongs(g, folder),
                "Wrong mod version"
            );
            snap.unchanged(parent)?;
            snap.verify_remote(v)?;
            ids.push(id.to_owned());
        }
        for (key, id) in &g.removed_mods {
            if key.starts_with(&format!("{}:", v.name)) && !ids.contains(id) {
                let snap = snapshot(v, &root, id)?;
                ensure!(
                    snap.kind.is_mod()
                        && sync_stage::asset_key(&snap.kind)
                            .is_some_and(|k| *key == format!("{}:{k}", v.name)),
                    "Wrong mod version"
                );
                snap.verify_remote(v)?;
                ids.push(id.clone());
            }
        }
        // Retain exact references to previously evicted managed installs.
        let paths = std::iter::once(&g.data)
            .chain([&g.art, &g.cover, &g.launch])
            .chain(g.engines.iter().map(|e| &e.exe));
        for path in paths.filter(|p| !p.as_os_str().is_empty() && !p.exists()) {
            let id = managed_id(home, path).context(
                "Missing linked files. Reconnect storage or update the library before backup.",
            )?;
            let s = snapshot(v, &root, id)?;
            ensure!(
                s.path(owned::cloud_base(home, path))? == *path
                    && (s.title == g.title
                        || (s.primary() && *path == g.primary_path() && g.sync_data == id)
                        || matches!(&s.kind,Kind::Runtime(id) if g.engines.iter().any(|e|e.shared_id==*id))),
                "Missing installed component"
            );
            s.verify_remote(v)?;
            ids.push(id.to_owned());
        }
        for (i, p) in g.profiles().enumerate() {
            if p.unbound() {
                continue;
            }
            if p.enabled || p.folder().starts_with(home.join("Installed")) {
                ensure!(
                    !p.enabled || p.approved_remote == v.name,
                    "A save profile uses a different remote. Review it before backup."
                );
                if let Some(id) = capture_saves(v, &g.title, i, p)? {
                    ids.push(id)
                }
            }
        }
        // Never make the restoring machine trust a path or a sync schedule from another device.
        g.install_id.clear();
        g.removed_mods.clear();
        g.launch.clear();
        g.data.clear();
        g.art.clear();
        g.cover.clear();
        g.mods.clear();
        g.mods_remote.clear();
        g.mod_library.strip_local();
        g.archive.clear();
        for e in &mut g.engines {
            e.runner = Default::default();
            e.receipt.auto = false;
            e.receipt.pre_upgrade.clear();
            e.exe.clear();
            e.package_root.clear();
            e.archive.clear()
        }
        for p in std::iter::once(&mut g.saves).chain(g.engines.iter_mut().map(|e| &mut e.saves)) {
            p.enabled = false;
            p.approved_remote.clear();
            p.folders = Default::default();
        }
        refs.push(ids);
    }
    let created = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis() as u64;
    let raw = serde_json::to_vec(&Point {
        schema: 1,
        created,
        games,
        refs,
    })?;
    let key = format!("{created}-{}.json", digest(&raw[..])?);
    commit(v, &key, &raw)?;
    Ok(key)
}
pub fn verify(v: &Vault, key: &str) -> Result<()> {
    let (point, _) = read(v, key)?;
    let root = v.root()?;
    for id in point.refs.iter().flatten().collect::<BTreeSet<_>>() {
        snapshot(v, &root, id)?.verify_remote(v)?
    }
    Ok(())
}
pub fn replicate(v: &Vault, other: &Vault, key: &str) -> Result<()> {
    ensure!(v.name != other.name, "Choose another encrypted remote");
    let a = v.root()?;
    let b = other.root()?;
    let (point, raw) = read(v, key)?;
    let mut paths = BTreeSet::new();
    let mut items = vec![];
    for id in point.refs.iter().flatten().collect::<BTreeSet<_>>() {
        let s = snapshot(v, &a, id)?;
        paths.insert(format!("index/{id}.json"));
        for block in &s.blocks {
            paths.insert(format!("blocks/{block}"));
        }
        items.push(s);
    }
    if !paths.is_empty() {
        let mut tmp = tempfile::NamedTempFile::new()?;
        for path in paths {
            writeln!(tmp, "{path}")?;
        }
        v.run(&[
            "copy",
            "--ignore-existing",
            "--no-traverse",
            "--files-from-raw",
            tmp.path().to_str().context("Invalid temporary folder")?,
            &format!("{a}/collection"),
            &format!("{b}/collection"),
        ])?;
    }
    for s in items {
        s.verify_remote(other)?;
    }
    commit(other, key, &raw)
}
pub fn trim(v: &Vault, keys: &[String], keep: usize) -> Result<usize> {
    ensure!(
        keep > 0 && keys.len() > keep && keys == list(v)?,
        "Refresh points and keep at least one"
    );
    verify(v, &keys[0])?;
    let root = v.root()?;
    for k in &keys[keep..] {
        ensure!(valid(k), "Invalid point");
        v.run(&["deletefile", &format!("{root}/recovery/{k}")])?;
    }
    Ok(keys.len() - keep)
}
impl Game {
    pub fn missing_components(&self, home: &Path) -> Vec<PathBuf> {
        let selected = self
            .engines
            .get(self.active.wrapping_sub(1))
            .map_or(&self.launch, |e| &e.exe);
        [&self.data, selected]
            .into_iter()
            .filter(|p| !p.exists() && managed_id(home, p).is_some())
            .cloned()
            .collect()
    }
}
pub(crate) fn managed_id<'a>(home: &Path, path: &'a Path) -> Option<&'a str> {
    path.strip_prefix(owned::cloud_base(home, path).join("Installed"))
        .ok()?
        .iter()
        .next()?
        .to_str()
        .filter(|id| hash(id))
}
#[cfg(test)]
pub fn install_missing(v: &Vault, home: &Path, paths: &[PathBuf]) -> Result<()> {
    let root = v.root()?;
    for path in paths {
        let id = managed_id(home, path).context("Missing component ID")?;
        let s = snapshot(v, &root, id)?;
        ensure!(
            s.path(owned::cloud_base(home, path))? == *path,
            "Cloud entry mismatch"
        );
        ensure!(
            s.kind == Kind::Data
                || matches!(s.kind, Kind::Launcher | Kind::Engine(_) | Kind::Runtime(_))
                    && arch::native(&s.platform),
            "Incompatible component"
        );
        s.install(home, v)?;
    }
    Ok(())
}
pub fn restore(v: &Vault, key: &str, home: &Path, light: bool) -> Result<Vec<Game>> {
    let root = v.root()?;
    let (point, _) = read(v, key)?;
    let mut restored = vec![];
    for (old, ids) in point.games.into_iter().zip(point.refs) {
        ensure!(old.active <= old.engines.len(), "Invalid engine selection");
        let mut game = Game {
            mod_library: old.mod_library.restored(),
            servers: old.servers,
            sync_data: old.sync_data,
            title: old.title,
            info: old.info,
            history: old.history,
            favorite: old.favorite,
            active: old.active,
            ..Default::default()
        };
        for mut e in old.engines {
            if let Some(pkg) = &e.receipt.release {
                pkg.validate()?
            }
            e.receipt.auto = false;
            e.receipt.pre_upgrade.clear();
            e.receipt.mac_verified = false;
            e.receipt.scanned = false;
            game.engines.push(Engine {
                shared_id: e.shared_id,
                receipt: e.receipt,
                name: e.name,
                mode: e.mode,
                rule: e.rule,
                arguments: e.arguments,
                environment: e.environment,
                saves: e.saves,
                ..Default::default()
            })
        }
        game.saves = old.saves;
        for p in
            std::iter::once(&mut game.saves).chain(game.engines.iter_mut().map(|e| &mut e.saves))
        {
            p.enabled = false;
            p.approved_remote.clear();
            p.folders = Default::default();
        }
        game.install_id = owned::new_id()?;
        fs::create_dir_all(home)?;
        let private = owned::root(home, &game.install_id)?;
        for id in ids {
            let s = snapshot(v, &root, &id)?;
            ensure!(
                s.title == game.title
                    || (s.primary() && game.sync_data == id)
                    || matches!(&s.kind,Kind::Runtime(id) if game.engines.iter().any(|e|e.shared_id==*id)),
                "Component belongs to another game"
            );
            if matches!(s.kind, Kind::Launcher | Kind::Engine(_) | Kind::Runtime(_))
                && !arch::native(&s.platform)
            {
                continue;
            }
            let destination = if matches!(s.kind, Kind::Profile(_))
                || light && !matches!(s.kind, Kind::Cover | Kind::Art)
            {
                home
            } else {
                &private
            };
            let dir = destination.join("Installed").join(&id);
            if dir.try_exists()? {
                s.unchanged(&dir)?
            } else if !light || matches!(s.kind, Kind::Art | Kind::Cover | Kind::Profile(_)) {
                s.install(destination, v)?;
            }
            let path = s.path(destination)?;
            match s.kind {
                // Managed copies remain available from Mods. Restoring never
                // grants permission to upload a folder from this computer.
                Kind::Mods if !light => game.mods = path,
                Kind::Mod(ref name) if !light => {
                    game.mod_library.add(name.clone(), path, String::new())?
                }
                Kind::Mods | Kind::Mod(_) => {
                    if let Some(key) = sync_stage::asset_key(&s.kind) {
                        game.sync_assets.insert(key, id.clone());
                    }
                }
                Kind::Data => game.data = path,
                Kind::Art => game.art = path,
                Kind::Cover => game.cover = path,
                Kind::Launcher => {
                    #[cfg(target_os = "macos")]
                    if path.exists() && s.mac_bundle() {
                        market::quarantine(&path)?;
                    }
                    game.launch = path;
                }
                Kind::Runtime(ref name) | Kind::Engine(ref name) => {
                    let e = game
                        .engines
                        .iter_mut()
                        .find(|e| {
                            if matches!(s.kind, Kind::Runtime(_)) {
                                &e.shared_id == name
                            } else {
                                &e.name == name
                            }
                        })
                        .context("Engine missing from library")?;
                    #[cfg(target_os = "macos")]
                    if e.receipt.release.is_some() {
                        e.receipt.mac_verified = market::quarantine(&path)?;
                    }
                    e.exe = path;
                    e.package_root = s.package_root(destination)?;
                }
                Kind::Profile(i) => {
                    let p = if i == 0 {
                        &mut game.saves
                    } else {
                        &mut game
                            .engines
                            .get_mut(i - 1)
                            .context("Invalid profile")?
                            .saves
                    };
                    p.folders[saves::PLATFORM] = path.display().to_string();
                    p.validate()?;
                }
            }
        }
        restored.push(game);
    }
    Ok(restored)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires isolated primary and replica remotes"]
    fn fresh_restore_from_replica() -> Result<()> {
        ensure!(
            std::env::var("LK_DISPOSABLE").as_deref() == Ok("yes"),
            "Disposable fixtures required"
        );
        let temp = tempfile::tempdir()?;
        let primary = Vault {
            bin: "rclone".into(),
            name: "primaryfixture".into(),
        };
        let replica = Vault {
            bin: "rclone".into(),
            name: "replicafixture".into(),
        };
        let old = temp.path().join("old");
        let fresh = temp.path().join("fresh");
        let home = old.join("App");
        let data = old.join("Data");
        let engine = old.join("Engine");
        let progress = old.join("Player");
        for p in [&home, &data, &engine, &progress] {
            fs::create_dir_all(p)?;
        }
        let mods = old.join("Mod pack");
        fs::create_dir(&mods)?;
        let mods = mods.canonicalize()?;
        fs::write(mods.join("textures.dat"), b"textures")?;
        fs::write(data.join("game"), b"data")?;
        fs::write(old.join("art.png"), b"art")?;
        fs::write(old.join("box.jpg"), b"poster")?;
        let exe = engine.join("fixture");
        fs::write(&exe,b"#!/bin/sh\nset -eu\ntest \"$(cat game)\" = data\ntest \"$(cat \"$1/slot.sav\")\" = complete\ntest \"$2\" = launch-test\n")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&exe, fs::Permissions::from_mode(0o755))?;
        }
        fs::write(progress.join("slot.sav"), b"early")?;
        fs::write(progress.join("ignored.txt"), b"not a save")?;
        let mut profile = saves::Profile {
            enabled: true,
            group: "fixture-v1".into(),
            include: vec!["*.sav".into()],
            key: "player".into(),
            approved_remote: primary.name.clone(),
            minutes: 7,
            ..Default::default()
        };
        profile.folders[saves::PLATFORM] = progress.display().to_string();
        let g = Game {
            title: "Recovery fixture".into(),
            mods: mods.clone(),
            mods_remote: primary.name.clone(),
            info: metadata::Info {
                tags: "Retro".into(),
                collections: "Classic".into(),
                developer: "Studio".into(),
                ..Default::default()
            },
            history: metadata::History {
                sessions: 5,
                millis: 12345,
                last: 9000,
                ..Default::default()
            },
            cover: old.join("box.jpg"),
            data,
            art: old.join("art.png"),
            active: 1,
            favorite: true,
            engines: vec![Engine {
                exe,
                package_root: engine,
                name: "Engine v1".into(),
                arguments: "{saves}\nlaunch-test".into(),
                saves: profile,
                ..Default::default()
            }],
            ..Default::default()
        };
        let db = Library {
            games: vec![g],
            per_engine: true,
            remote: primary.name.clone(),
            ..Default::default()
        };
        let original = home.join("library.json");
        db.save(&original)?;
        let early = recovery_ui::exercise_schedule(&original)?;
        fs::write(mods.join("textures.dat"), b"updated")?;
        fs::write(progress.join("slot.sav"), b"complete")?;
        let key = capture(&primary, &home, Library::load(&original)?.games)?;
        let point = read(&primary, &key)?.0;
        assert!(
            point.games[0].mods.as_os_str().is_empty() && point.games[0].mods_remote.is_empty()
        );
        let versions: Vec<_> = collection::list(&primary)?
            .into_iter()
            .filter(|s| s.kind == Kind::Mods)
            .collect();
        assert_eq!(versions.len(), 2);
        let current = versions
            .iter()
            .find(|s| point.refs[0].contains(&s.listed_id))
            .unwrap();
        assert_eq!(list(&primary)?, [key.clone(), early.clone()]);
        verify(&primary, &key)?;
        assert!(trim(&primary, &[early], 1).is_err());
        replicate(&primary, &replica, &key)?;
        assert_eq!(trim(&primary, &list(&primary)?, 1)?, 1);
        assert_eq!(list(&primary)?, std::slice::from_ref(&key));
        fs::remove_dir_all(old)?;
        let destination = fresh.join("library.json");
        let ctx = Context::default();
        let mut app = App::new(
            &ctx,
            destination.clone(),
            Library {
                per_engine: true,
                bin: "rclone".into(),
                remote: replica.name.clone(),
                ..Default::default()
            },
        );
        verify(&replica, &key)?;
        let light = temp.path().join("light");
        let lightweight = restore(&replica, &key, &light, true)?;
        let entry = &lightweight[0];
        assert!(
            !entry.data.exists()
                && !entry.engines[0].exe.exists()
                && entry.art.is_file()
                && entry.profile().folder().join("slot.sav").exists()
        );
        let missing = entry.missing_components(&light);
        assert_eq!(missing.len(), 2);
        install_missing(&replica, &light, &missing)?;
        assert!(entry.ready());
        let games = restore(&replica, &key, &fresh, false)?;
        app.recovery_event(recovery_ui::Event::Restored(games))?;
        let library = Library::load(&destination)?;
        let restored = &library.games[0];
        assert!(restored.favorite && restored.ready() && !restored.profile().enabled);
        let private = fresh.join("Games").join(&restored.install_id);
        assert!(restored.mods.starts_with(&private) && restored.mods_remote.is_empty());
        assert!(
            restored.data.starts_with(&private) && restored.engines[0].exe.starts_with(&private)
        );
        assert!(library.primary_link(restored).is_some());
        let copy = current.path(&private)?.join("textures.dat");
        assert_eq!(fs::read(&copy)?, b"updated");
        fs::write(&copy, b"mine")?;
        assert!(current.install(&private, &replica).is_err());
        assert_eq!(fs::read(copy)?, b"mine");
        assert_eq!(restored.profile().minutes, 7);
        assert_eq!(restored.profile().group, "fixture-v1");
        assert_eq!(fs::read(&restored.art)?, b"art");
        assert_eq!(fs::read(&restored.cover)?, b"poster");
        assert_eq!(restored.history.millis, 12345);
        assert_eq!(restored.info.collections, "Classic");
        assert_eq!(restored.info.tags, "Retro");
        assert_eq!(restored.info.developer, "Studio");
        let saves = restored.profile().folder();
        assert_eq!(fs::read(saves.join("slot.sav"))?, b"complete");
        assert!(!saves.join("ignored.txt").exists());
        #[cfg(unix)]
        {
            let (mut child, _) = restored.launch_child()?;
            assert!(child.wait()?.success());
        }
        fs::write(saves.join("slot.sav"), b"newer")?;
        assert!(restore(&replica, &key, &fresh, false).is_err());
        assert_eq!(fs::read(saves.join("slot.sav"))?, b"newer");
        Ok(())
    }
}
