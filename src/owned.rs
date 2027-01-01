// Device-only ownership. A content ID can be shared, a writable path cannot.
use super::*;
use collection::Kind;
use collection_ui::Source;

pub(crate) fn new_id() -> Result<String> {
    use ring::rand::{SecureRandom, SystemRandom};
    let mut bytes = [0; 16];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| anyhow::anyhow!("Cannot allocate game ID"))?;
    Ok(hex::encode(bytes))
}
fn valid(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit())
}
pub(crate) fn root(base: &Path, id: &str) -> Result<PathBuf> {
    ensure!(valid(id), "Invalid installation ID");
    asset_scan::check_root(base)?;
    let mut p = base.to_owned();
    for segment in ["Games", id] {
        p.push(segment);
        if !p.try_exists()? {
            fs::create_dir(&p)?;
        }
        ensure!(
            p.symlink_metadata()?.is_dir(),
            "Linked installation directory"
        );
    }
    Ok(p)
}
pub(crate) fn owner(p: &Path) -> Option<&str> {
    p.ancestors().find_map(|a| {
        let id = a.file_name()?.to_str()?;
        (valid(id) && a.parent()?.ends_with("Games")).then_some(id)
    })
}
pub(crate) fn belongs(g: &Game, p: &Path) -> bool {
    owner(p) == Some(g.install_id.as_str())
}
pub(crate) fn target(home: &Path, g: &Game) -> PathBuf {
    if valid(&g.install_id) {
        home.join("Games").join(&g.install_id).join("Cloud")
    } else {
        home.to_owned()
    }
}
pub(crate) fn cloud_base<'a>(home: &'a Path, p: &'a Path) -> &'a Path {
    p.ancestors()
        .find(|a| {
            a.ends_with("Cloud")
                && a.parent().is_some_and(|q| {
                    q.parent() == Some(home.join("Games").as_path())
                        && q.file_name().and_then(|x| x.to_str()).is_some_and(valid)
                })
        })
        .unwrap_or(home)
}
impl Library {
    pub(crate) fn primary_link(&self, g: &Game) -> Option<&imports::Receipt> {
        let p = g.primary_path();
        let kind = if g.data.as_os_str().is_empty() {
            Kind::Launcher
        } else {
            Kind::Data
        };
        let mut rows = self.receipts.iter().filter(|r| {
            r.source.kind == kind
                && r.source.remote == self.remote
                && r.source.entry == p
                && r.source.path == p
                && collection::hash(&r.id)
        });
        let row = rows.next()?;
        if !row.game_id.is_empty() && row.game_id != g.install_id {
            return None;
        }
        if owner(p).is_some_and(|id| id != g.install_id) {
            return None;
        }
        if !g.sync_data.is_empty() && g.sync_data != row.id && !g.sync_vault.is_empty() {
            return None;
        }
        if rows.any(|r| r.id != row.id || (!r.game_id.is_empty() && r.game_id != g.install_id)) {
            return None;
        }
        Some(row)
    }
}
fn rebase(p: &mut PathBuf, from: &Path, to: &Path) {
    if p == from {
        *p = to.into();
    } else if let Ok(rel) = p.strip_prefix(from) {
        *p = to.join(rel);
    }
}
fn relocate(g: &mut Game, from: &Path, to: &Path) {
    for p in [
        &mut g.data,
        &mut g.launch,
        &mut g.cover,
        &mut g.art,
        &mut g.mods,
    ] {
        rebase(p, from, to);
    }
    for e in &mut g.engines {
        rebase(&mut e.exe, from, to);
        rebase(&mut e.package_root, from, to);
    }
    for m in &mut g.mod_library.packages {
        rebase(&mut m.folder, from, to);
    }
}
fn slot(kind: &Kind) -> &'static str {
    match kind {
        Kind::Data => "Data",
        Kind::Launcher => "Launcher",
        Kind::Art | Kind::Cover => "Artwork",
        Kind::Engine(_) | Kind::Runtime(_) => "Engines",
        Kind::Mod(_) | Kind::Mods => "Mods",
        Kind::Profile(_) => unreachable!(),
    }
}
fn verify(src: &Path, dst: &Path, files: &[collection::FileInfo]) -> Result<()> {
    use std::io::Read;
    ensure!(
        collection::inventory(dst)? == files,
        "Installation layout changed"
    );
    let mut a = vec![0; 1024 * 1024];
    let mut b = a.clone();
    for f in files.iter().filter(|f| !f.dir && f.link.is_none()) {
        let mut left = fs::File::open(src.parent().unwrap().join(&f.path))?;
        let mut right = fs::File::open(dst.parent().unwrap().join(&f.path))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let x = left.metadata()?;
            let y = right.metadata()?;
            ensure!(
                (x.dev(), x.ino()) != (y.dev(), y.ino()) && y.nlink() == 1,
                "Linked destination file"
            );
        }
        let mut remaining = f.size;
        while remaining > 0 {
            let n = remaining.min(a.len() as u64) as usize;
            left.read_exact(&mut a[..n])?;
            right.read_exact(&mut b[..n])?;
            ensure!(a[..n] == b[..n], "Installation copy differs");
            remaining -= n as u64;
        }
    }
    Ok(())
}

fn copy(s: &Source, base: &Path) -> Result<PathBuf> {
    let src = &s.path;
    let files = collection::inventory(src)?;
    let before = collection::integrity::stamps(src)?;
    let group = base.join(slot(&s.kind));
    if !group.try_exists()? {
        fs::create_dir(&group)?;
    }
    ensure!(group.symlink_metadata()?.is_dir(), "Linked component group");
    let key = vault::digest(src.as_os_str().as_encoded_bytes())?;
    let dir = group.join(key);
    let name = src.file_name().context("Missing component name")?;
    let dest = dir.join(name);
    if dir.try_exists()? {
        ensure!(
            dir.symlink_metadata()?.is_dir() && fs::read_dir(&dir)?.count() == 1,
            "Unexpected component folder"
        );
        verify(src, &dest, &files)?;
    } else {
        let stage = tempfile::tempdir_in(&group)?;
        let tmp = stage.path().join(name);
        #[cfg(target_os = "macos")]
        {
            use std::ffi::{CString, c_char};
            use std::os::unix::ffi::OsStrExt;
            unsafe extern "C" {
                fn clonefile(src: *const c_char, dst: *const c_char, flags: u32) -> i32;
            }
            let a = CString::new(src.as_os_str().as_bytes())?;
            let b = CString::new(tmp.as_os_str().as_bytes())?;
            // SAFETY: both paths are live, NUL-terminated C strings.
            if unsafe { clonefile(a.as_ptr(), b.as_ptr(), 0) } != 0 {
                let err = std::io::Error::last_os_error();
                ensure!(
                    !tmp.try_exists()?
                        && install::free_space(base)?
                            > files.iter().map(|f| f.size).sum::<u64>() + 6_442_450_944,
                    "Unable to clone safely: {err}"
                );
                ensure!(
                    Command::new("/bin/cp")
                        .arg("-pR")
                        .arg(src)
                        .arg(&tmp)
                        .status()?
                        .success(),
                    "Cannot copy component"
                );
            }
        }
        #[cfg(not(target_os = "macos"))]
        for f in &files {
            let path = stage.path().join(&f.path);
            ensure!(f.link.is_none(), "Linked component requires manual review");
            if f.dir {
                fs::create_dir(path)?;
            } else {
                fs::copy(src.parent().unwrap().join(&f.path), path)?;
            }
        }
        verify(src, &tmp, &files)?;
        ensure!(
            before == collection::integrity::stamps(src)? && files == collection::inventory(src)?,
            "Source changed during migration"
        );
        fs::rename(stage.path(), &dir)?;
    }
    Ok(dest)
}

fn pending(g: &Game, remote: &str) -> Vec<Source> {
    if !g.primary_path().exists() {
        return vec![];
    }
    let all = imports::components(g, remote);
    all.iter()
        .filter(|s| {
            let path = &s.path;
            !belongs(g, path)
                && !(matches!(s.kind, Kind::Data | Kind::Launcher)
                    && (imports::storefront(path).is_some() || path.join(".git").exists()))
                && !all
                    .iter()
                    .any(|other| other.path != *path && path.starts_with(&other.path))
                && !g.profiles().any(|p| {
                    p.folder().is_absolute()
                        && (path.starts_with(p.folder()) || p.folder().starts_with(path))
                })
        })
        .cloned()
        .collect()
}
type Moves = Vec<(PathBuf, PathBuf)>;
fn prepare(home: &Path, id: &str, sources: &[Source]) -> Result<Moves> {
    let base = root(home, id)?;
    let mut moves = Moves::new();
    for s in sources {
        if moves.iter().any(|(p, _)| p == &s.path) {
            continue;
        }
        s.check(home)?;
        asset_scan::check_root(&s.path)?;
        ensure!(
            !base.starts_with(&s.path) && !s.path.starts_with(&base),
            "Overlapping installation"
        );
        let dest =
            copy(s, &base).with_context(|| format!("Cannot migrate {}", s.path.display()))?;
        moves.push((s.path.clone(), dest));
    }
    Ok(moves)
}
fn apply(db: &mut Library, i: usize, moves: &Moves) {
    let g = &mut db.games[i];
    let auto = g.auto_data_enabled(&db.remote);
    for (from, to) in moves {
        relocate(g, from, to);
        for p in &mut db.plans {
            if p.source.title == g.title && p.source.remote == db.remote {
                rebase(&mut p.source.path, from, to);
                rebase(&mut p.source.entry, from, to);
            }
        }
        let mut copies = vec![];
        for r in &db.receipts {
            if r.source.path.starts_with(from) && r.source.remote == db.remote {
                let mut source = r.source.clone();
                rebase(&mut source.path, from, to);
                rebase(&mut source.entry, from, to);
                if !matches!(source.kind, Kind::Runtime(_)) {
                    source.title = g.title.clone();
                }
                copies.push(imports::Receipt {
                    game_id: g.install_id.clone(),
                    source,
                    id: r.id.clone(),
                });
            }
        }
        db.receipts.extend(copies);
    }
    if auto {
        g.auto_data_scope = g.data_scope(&db.remote).unwrap_or_default();
    }
    g.data_checked.clear();
}
fn assign(db: &mut Library) -> Result<bool> {
    let mut seen = std::collections::HashSet::new();
    let mut changed = false;
    for g in &mut db.games {
        if g.install_id.is_empty() {
            g.install_id = new_id()?;
            changed = true;
        }
        ensure!(
            valid(&g.install_id) && seen.insert(g.install_id.clone()),
            "Invalid or duplicate local installation ID"
        );
    }
    for r in &mut db.receipts {
        if !r.game_id.is_empty() || r.source.remote != db.remote || !r.source.primary() {
            continue;
        }
        let mut matches = db
            .games
            .iter()
            .filter(|g| g.primary_path() == r.source.entry && r.source.path == r.source.entry);
        if let Some(game) = matches.next()
            && matches.next().is_none()
        {
            r.game_id = game.install_id.clone();
            changed = true;
        }
    }
    Ok(changed)
}
pub(crate) fn migrate(path: &Path) -> Result<()> {
    let home = path.parent().context("Missing library")?;
    ensure!(path.is_file(), "No library");
    let before = fs::read(path)?;
    let mut db = Library::load(path)?;
    ensure!(
        db.imports.is_empty() && db.restores.is_empty(),
        "Wait for transfers"
    );
    assign(&mut db)?;
    for i in 0..db.games.len() {
        let g = &db.games[i];
        let sources = pending(g, &db.remote);
        if sources.is_empty() {
            continue;
        }
        let moves = prepare(home, &g.install_id, &sources)?;
        println!("Game {}: {} verified components", i + 1, moves.len());
        apply(&mut db, i, &moves);
    }
    ensure!(
        before == fs::read(path)?,
        "Library changed during migration"
    );
    if serde_json::from_slice::<serde_json::Value>(&before)? == serde_json::to_value(&db)? {
        return Ok(());
    }
    db.save(path)
}
#[derive(Default)]
pub(crate) struct Organizer {
    last: Option<std::time::Instant>,
    worker: Option<mpsc::Receiver<Result<Moves>>>,
    original: Option<(usize, Vec<u8>, String)>,
    failed: std::collections::HashSet<String>,
}
impl Organizer {
    pub(crate) fn running(&self) -> bool {
        self.worker.is_some()
    }
}
impl App {
    pub(crate) fn organize(&mut self, ctx: &Context) {
        let idle = self.pending.is_none()
            && !self.importing()
            && !self.cloud.engaged()
            && self.edit.is_none()
            && self.manager.is_none()
            && !self.review_open()
            && self.restore.is_none()
            && self.db.restores.is_empty()
            && self.db.imports.is_empty();
        if let Some(rx) = &self.organizer.worker {
            ctx.request_repaint_after(Duration::from_millis(500));
            if !idle {
                return;
            }
            let result = match rx.try_recv() {
                Ok(x) => x,
                Err(mpsc::TryRecvError::Empty) => return,
                Err(_) => Err(anyhow::anyhow!("Copy interrupted")),
            };
            self.organizer.worker = None;
            let (i, original, remote) = self.organizer.original.take().unwrap();
            let Some(g) = self.db.games.get(i) else {
                return;
            };
            if remote != self.db.remote || serde_json::to_vec(g).ok() != Some(original) {
                return;
            }
            match result {
                Ok(moves) => {
                    apply(&mut self.db, i, &moves);
                    self.save();
                    self.file_projection_changed();
                }
                Err(e) => {
                    self.organizer.failed.insert(g.install_id.clone());
                    self.notice = format!("Kept the original files for {}. {e:#}", g.title);
                }
            }
            return;
        }
        if !idle
            || self
                .organizer
                .last
                .is_some_and(|t| t.elapsed() < Duration::from_secs(8))
        {
            return;
        }
        self.organizer.last = Some(std::time::Instant::now());
        ctx.request_repaint_after(Duration::from_secs(9));
        match assign(&mut self.db) {
            Ok(true) => self.save(),
            Ok(false) => {}
            Err(_) => return,
        }
        for (i, g) in self.db.games.iter().enumerate() {
            if self.organizer.failed.contains(&g.install_id) {
                continue;
            }
            let sources = pending(g, &self.db.remote);
            if sources.is_empty() {
                continue;
            }
            let home = self.path.parent().unwrap().to_owned();
            let id = g.install_id.clone();
            let (tx, rx) = mpsc::channel();
            self.organizer.original = Some((
                i,
                serde_json::to_vec(g).unwrap_or_default(),
                self.db.remote.clone(),
            ));
            self.organizer.worker = Some(rx);
            std::thread::spawn(move || {
                let _ = tx.send(prepare(&home, &id, &sources));
            });
            break;
        }
    }
}
pub(crate) fn trash(path: &Path, _library: &Path) -> Result<()> {
    asset_scan::check_root(path)?;
    #[cfg(test)]
    fs::rename(
        path,
        _library
            .parent()
            .unwrap()
            .join(format!("trash-{}", new_id()?)),
    )?;
    #[cfg(not(test))]
    trash::delete(path)?;
    Ok(())
}

pub(crate) fn preview_path(home: &Path, id: &str) -> Option<PathBuf> {
    valid(id).then(|| home.join("Previews").join(format!("{id}.jpg")))
}
// Legacy thumbnails still work, but new removals retain the full-resolution originals.
pub(crate) fn retain_artwork(
    db: &mut Library,
    i: usize,
    library: &Path,
    roots: &[PathBuf],
) -> Result<()> {
    let g = &db.games[i];
    let mut moves = Vec::new();
    let home = library.parent().context("Missing library folder")?;
    let mut id = g.install_id.clone();
    for (kind, path) in [(Kind::Cover, &g.cover), (Kind::Art, &g.art)] {
        if !path.is_absolute() || !path.try_exists()? {
            continue;
        }
        let real = path.canonicalize()?;
        if !roots.iter().any(|root| {
            path.starts_with(root) || root.canonicalize().is_ok_and(|r| real.starts_with(r))
        }) {
            continue;
        }
        asset_scan::check_root(path)?;
        ensure!(
            path.symlink_metadata()?.is_file(),
            "Review artwork before removal"
        );
        if id.is_empty() {
            id = new_id()?;
        }
        let base = root(home, &id)?;
        let source = Source {
            kind,
            title: g.title.clone(),
            path: path.clone(),
            entry: path.clone(),
            remote: db.remote.clone(),
        };
        let dest = copy(&source, &base)?;
        ensure!(
            !roots.iter().any(|r| dest.starts_with(r)),
            "Artwork overlaps the installation"
        );
        moves.push((source.kind, path.clone(), dest));
    }
    if moves.is_empty() {
        return Ok(());
    }
    let mut next: Library = serde_json::from_slice(&serde_json::to_vec(db)?)?;
    let g = &mut next.games[i];
    g.install_id = id;
    for (kind, from, to) in moves {
        if kind == Kind::Cover {
            g.cover = to.clone()
        } else {
            g.art = to.clone()
        }
        for r in &mut next.receipts {
            if r.source.kind == kind
                && r.source.path == from
                && r.source.remote == next.remote
                && (r.game_id == g.install_id
                    || (r.game_id.is_empty() && r.source.title == g.title))
            {
                r.game_id = g.install_id.clone();
                r.source.path = to.clone();
                r.source.entry = to.clone();
            }
        }
        for plan in &mut next.plans {
            if plan.source.kind == kind
                && plan.source.path == from
                && plan.source.remote == next.remote
                && plan.source.title == g.title
            {
                plan.source.path = to.clone();
                plan.source.entry = to.clone();
            }
        }
    }
    next.save(library)?;
    db.games[i] = next.games.remove(i);
    db.receipts = next.receipts;
    db.plans = next.plans;
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn artwork_survives_embedded_removal() -> Result<()> {
        let t = tempfile::tempdir()?;
        let home = t.path().canonicalize()?;
        let path = home.join("library.json");
        let data = home.join("Game");
        fs::create_dir(&data)?;
        let mut db = Library::default();
        db.games.push(Game {
            data: data.clone(),
            cover: data.join("cover.jpg"),
            art: data.join("banner.png"),
            ..Default::default()
        });
        fs::write(&db.games[0].cover, b"original cover")?;
        fs::write(&db.games[0].art, b"original banner")?;
        retain_artwork(&mut db, 0, &path, std::slice::from_ref(&data))?;
        fs::rename(data, home.join("Trash"))?;
        let db = Library::load(&path)?;
        assert_eq!(fs::read(&db.games[0].cover)?, b"original cover");
        assert_eq!(fs::read(&db.games[0].art)?, b"original banner");
        Ok(())
    }
    #[test]
    fn independent_games_keep_receipts_and_originals() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let base = tmp.path().canonicalize()?;
        let home = base.join("Profile");
        let path = home.join("library.json");
        let mut db = Library {
            per_engine: true,
            remote: "fixture".into(),
            ..Default::default()
        };
        let engine = base.join("player");
        fs::copy(std::env::current_exe()?, &engine)?;
        let mods = base.join("mods");
        fs::create_dir(&mods)?;
        fs::write(mods.join("mod"), b"shared")?;
        for name in ["one", "two"] {
            let iso = base.join(format!("{name}.iso"));
            fs::write(&iso, b"disc")?;
            let mut g = Game::from_disc(iso);
            g.link_disc_engine(engine.clone());
            g.mods = mods.clone();
            g.mods_remote = db.remote.clone();
            g.cover = base.join("cover.jpg");
            fs::write(&g.cover, b"image")?;
            let s = components_for_test(&g, &db.remote);
            db.receipts.push(imports::Receipt {
                game_id: String::new(),
                source: s,
                id: "a".repeat(64),
            });
            g.title = format!("Renamed {name}");
            db.games.push(g);
        }
        db.save(&path)?;
        migrate(&path)?;
        let mut after = Library::load(&path)?;
        let [one, two] = after.games.as_slice() else {
            unreachable!()
        };
        assert_ne!(one.install_id, two.install_id);
        assert!(after.primary_link(one).is_some());
        assert!(
            belongs(one, &one.data)
                && belongs(one, &one.cover)
                && belongs(one, &one.engines[0].exe)
        );
        fs::write(one.mods.join("mod"), b"changed")?;
        assert_eq!(fs::read(two.mods.join("mod"))?, b"shared");
        assert_eq!(fs::read(mods.join("mod"))?, b"shared");
        assert_ne!(one.engines[0].exe, two.engines[0].exe);
        fs::remove_file(&one.engines[0].exe)?;
        assert!(engine.exists() && two.engines[0].exe.exists());
        let first = fs::read(&path)?;
        migrate(&path)?;
        assert_eq!(first, fs::read(&path)?);
        after.receipts.push(imports::Receipt {
            game_id: String::new(),
            source: components_for_test(one, &after.remote),
            id: "b".repeat(64),
        });
        assert!(after.primary_link(one).is_none());
        Ok(())
    }
    fn components_for_test(g: &Game, remote: &str) -> Source {
        imports::components(g, remote)
            .into_iter()
            .find(|s| s.kind == Kind::Data)
            .unwrap()
    }
    #[test]
    fn interrupted_copy_never_overwrites_a_conflict() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let base = tmp.path().canonicalize()?;
        let iso = base.join("a.iso");
        fs::write(&iso, b"first")?;
        let s = components_for_test(&Game::from_disc(iso.clone()), "fixture");
        let dir = root(&base, &new_id()?)?;
        let dest = copy(&s, &dir)?;
        assert_eq!(dest, copy(&s, &dir)?);
        fs::write(&iso, b"other")?;
        assert!(copy(&s, &dir).is_err());
        assert_eq!(fs::read(dest)?, b"first");
        Ok(())
    }
}
