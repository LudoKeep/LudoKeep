//! Cloud installation is a local operation. A restored version never authorizes
//! the next machine to change a path, remove a file or launch a program.
use super::*;
pub(crate) mod queue;
use collection::{Kind, Snapshot};
use collection_ui::Source;
use std::collections::BTreeSet;

#[derive(Clone)]
pub(crate) struct Choice {
    pub snapshot: Snapshot,
    pub key: String,
    pub required: bool,
    pub recommended: bool,
    pub compatible: bool,
}

fn key(kind: &Kind) -> Option<String> {
    match kind {
        Kind::Data => Some("data".into()),
        Kind::Launcher => Some("launcher".into()),
        other => sync_stage::asset_key(other),
    }
}

fn linked_engine(g: &Game, k: &Kind) -> Option<usize> {
    g.engines.iter().position(|e| match k {
        Kind::Engine(name) => e.shared_id.is_empty() && e.name == *name,
        Kind::Runtime(id) => e.shared_id == *id,
        _ => false,
    })
}

fn needs_data(g: &Game) -> bool {
    !g.standalone_app()
        && (!g.data.as_os_str().is_empty() || !g.sync_data.is_empty())
        && !g.data.exists()
}

fn needs_launcher(g: &Game) -> bool {
    g.data.as_os_str().is_empty()
        && (g.sync_data.is_empty() || g.standalone_app())
        && !g.launch.as_os_str().is_empty()
        && !g.launch.exists()
}

#[cfg(test)]
pub(crate) fn choices(g: &Game, home: &Path, snaps: &[Snapshot]) -> Vec<Choice> {
    choices_for(g, home, snaps, "")
}
pub(crate) fn choices_for(g: &Game, home: &Path, snaps: &[Snapshot], remote: &str) -> Vec<Choice> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    let data = needs_data(g);
    let launcher = needs_launcher(g);
    let mut titles = BTreeSet::from([g.title.as_str()]);
    for s in snaps {
        if s.primary() && !g.sync_data.is_empty() && s.listed_id == g.sync_data {
            titles.insert(s.title.as_str());
        }
    }
    for s in snaps {
        if matches!(&s.kind,Kind::Runtime(id) if g.previous_engines.contains_key(id)) {
            continue;
        }
        let Some(key) = key(&s.kind) else { continue };
        let engine = linked_engine(g, &s.kind);
        let (local, required) = match &s.kind {
            Kind::Data if data => (Some(&g.data), true),
            Kind::Launcher if !g.launch.exists() => (Some(&g.launch), launcher),
            Kind::Engine(_) | Kind::Runtime(_) => (engine.map(|i| &g.engines[i].exe), false),
            Kind::Cover => (Some(&g.cover), false),
            Kind::Art => (Some(&g.art), false),
            Kind::Mods => (Some(&g.mods), false),
            Kind::Mod(name) => (
                g.mod_library
                    .packages
                    .iter()
                    .find(|p| p.name == *name)
                    .map(|p| &p.folder),
                false,
            ),
            _ => continue,
        };
        if local.is_some_and(|p| p.exists()) {
            continue;
        }
        let explicit = if (s.kind == Kind::Data || launcher && s.kind == Kind::Launcher)
            && !g.sync_data.is_empty()
        {
            Some(&g.sync_data)
        } else {
            g.sync_assets
                .get(&key)
                .or_else(|| g.removed_mods.get(&format!("{remote}:{key}")))
        };
        let known = explicit
            .map(String::as_str)
            .or_else(|| local.and_then(|p| recovery::managed_id(home, p)));
        let exact = known == Some(&s.listed_id);
        // A different synced version could become an unintended outgoing
        // edit. Only install the referenced version when this slot is bound.
        if explicit.is_some() && !exact {
            continue;
        }
        let related = if matches!(s.kind, Kind::Runtime(_)) {
            engine.is_some()
        } else {
            titles.contains(s.title.as_str())
        };
        if !exact && !related {
            continue;
        }
        if !collection::hash(&s.listed_id) || !seen.insert(&s.listed_id) {
            continue;
        }
        if launcher && g.standalone_app() && s.kind == Kind::Launcher && !s.mac_bundle() {
            continue;
        }
        let executable = matches!(s.kind, Kind::Launcher | Kind::Engine(_) | Kind::Runtime(_));
        let compatible = !executable || arch::native(&s.platform);
        let recommended = compatible
            && (required
                || (exact
                    && (engine.is_some()
                        || s.kind.is_mod()
                        || matches!(s.kind, Kind::Art | Kind::Cover | Kind::Launcher))));
        out.push(Choice {
            snapshot: s.clone(),
            key,
            required,
            recommended,
            compatible,
        });
    }
    // A new device has no engine entries yet. Only an unambiguous exact
    // catalog link can suggest an executable. Trust is still a separate step.
    if data
        && !out.iter().any(|c| c.required && c.snapshot.contains_app())
        && !g.skip_auto_engine
        && g.active == 0
        && g.engines.is_empty()
        && g.launch.as_os_str().is_empty()
    {
        let mut candidates = out.iter_mut().filter(|c| {
            c.compatible
                && matches!(c.snapshot.kind, Kind::Engine(_) | Kind::Runtime(_))
                && g.sync_assets.get(&c.key) == Some(&c.snapshot.listed_id)
        });
        if let Some(engine) = candidates.next()
            && candidates.next().is_none()
        {
            engine.recommended = true;
        }
    }
    out.sort_by_key(|c| (!c.required, !c.recommended, c.key.clone()));
    out
}

#[cfg(unix)]
pub(crate) fn free_space(dir: &Path) -> Result<u64> {
    ensure!(
        dir.is_absolute() && dir.is_dir(),
        "Select an existing installation folder"
    );
    let df = if cfg!(target_os = "macos") {
        "/bin/df"
    } else {
        "/usr/bin/df"
    };
    let result = Command::new(df)
        .args(["-P", "-k"])
        .arg(dir)
        .env("LC_ALL", "C")
        .output()?;
    ensure!(result.status.success(), "Cannot read available disk space");
    // The mount name may itself contain spaces. Locate the capacity field.
    let text = String::from_utf8_lossy(&result.stdout);
    let mut previous = None;
    for col in text.lines().skip(1).flat_map(str::split_whitespace) {
        if col.ends_with('%')
            && let Some(bytes) = previous.and_then(|n: u64| n.checked_mul(1024))
        {
            return Ok(bytes);
        }
        previous = col.parse().ok();
    }
    anyhow::bail!("Cannot read available disk space")
}

#[cfg(windows)]
pub(crate) fn free_space(dir: &Path) -> Result<u64> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetDiskFreeSpaceExW(
            path: *const u16,
            available: *mut u64,
            total: *mut u64,
            free: *mut u64,
        ) -> i32;
    }
    ensure!(
        dir.is_absolute() && dir.is_dir(),
        "Select an existing installation folder"
    );
    let path = dir.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
    let mut available = 0;
    // SAFETY: path stays alive and is nul-terminated. The last two outputs
    // are optional and the available-byte output points to a valid u64.
    let result = unsafe {
        GetDiskFreeSpaceExW(
            path.as_ptr(),
            &mut available,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    ensure!(result != 0, "Cannot read available disk space");
    Ok(available)
}

pub(crate) fn safe_destination(app: &App, destination: &Path) -> Result<()> {
    let home = app.path.parent().context("Missing library folder")?;
    ensure!(
        destination.is_absolute() && destination.is_dir() && destination.parent().is_some(),
        "Choose an existing folder"
    );
    if destination == home {
        return Ok(());
    }
    let real = destination.canonicalize()?;
    ensure!(
        !real.ancestors().any(|dir| dir
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("app"))),
        "Install outside application bundles"
    );
    ensure!(
        !real.starts_with(home.canonicalize()?),
        "Choose an external folder or use the default location"
    );
    let base = real.join("Games");
    let separate = |p: &Path| {
        if !p.is_absolute() {
            return true;
        }
        let p = p.canonicalize().unwrap_or_else(|_| p.to_owned());
        !base.starts_with(&p)
    };
    for g in &app.db.games {
        ensure!(
            separate(&g.data)
                && separate(&g.mods)
                && g.engines.iter().all(|e| separate(&e.package_root))
                && g.profiles().all(|p| separate(&p.folder())),
            "Install outside games, engines, mods and save folders"
        );
    }
    Ok(())
}

// Include file bytes already allocated by an interrupted restore in the
// capacity estimate. The installer still rechecks every partial block.
fn bytes_to_allocate(s: &Snapshot, stage: &Path) -> Result<u64> {
    let mut left = s.size();
    if !stage.try_exists()? {
        return Ok(left);
    }
    ensure!(stage.symlink_metadata()?.is_dir(), "Invalid staging folder");
    for f in s.files() {
        if f.link.is_some() {
            continue;
        }
        let file = stage.join(&f.path);
        if !file.try_exists()? {
            continue;
        }
        let m = file.symlink_metadata()?;
        if f.dir {
            ensure!(m.is_dir(), "Invalid staging directory");
        } else {
            ensure!(m.is_file() && m.len() <= f.size, "Invalid staging file");
            left = left.checked_sub(m.len()).context("Invalid staged size")?;
        }
    }
    Ok(left)
}

pub(crate) struct Plan {
    index: usize,
    original: Game,
    selected: Vec<Snapshot>,
    home: PathBuf,
    destination: PathBuf,
    scanner: PathBuf,
    remote: String,
    vault: Option<String>,
    config: Option<restore::config::Selection>,
}

pub(crate) struct Completed {
    plan: Plan,
    game: Game,
    receipts: Vec<imports::Receipt>,
}

impl Plan {
    pub(crate) fn new(
        app: &App,
        index: usize,
        destination: PathBuf,
        selected: Vec<Snapshot>,
    ) -> Result<Self> {
        ensure!(
            !app.cloud.engaged() && app.pending.is_none(),
            "Close the game and wait for transfers"
        );
        let g = app.db.games.get(index).context("Select a game")?;
        let home = app.path.parent().context("Missing library folder")?;
        ensure!(
            !app.db.remote.is_empty()
                && (g.sync_vault.is_empty() || app.live.vault.as_ref() == Some(&g.sync_vault)),
            "Reconnect this game's library before installing"
        );
        ensure!(!selected.is_empty(), "Select components to install");
        safe_destination(app, &destination)?;
        let destination = if destination == home {
            destination
        } else {
            destination.canonicalize()?
        };
        let options = choices_for(g, home, &app.snapshots, &app.db.remote);
        let mut slots = BTreeSet::new();
        for snap in &selected {
            let choice = options
                .iter()
                .find(|c| c.snapshot.listed_id == snap.listed_id && c.snapshot.kind == snap.kind)
                .context("This version is no longer available for the game")?;
            ensure!(
                choice.compatible,
                "Select a version compatible with this computer"
            );
            ensure!(
                slots.insert(choice.key.as_str()),
                "Choose one version of each component"
            );
        }
        ensure!(
            !needs_data(g) || slots.contains("data"),
            "Game data is required"
        );
        ensure!(
            !needs_launcher(g) || slots.contains("launcher"),
            "The original launcher is required"
        );
        // Restore optional packages first. If any transfer fails, the
        // managed game-data target stays missing and Install remains visible.
        let mut selected = selected;
        selected.sort_by_key(|s| match s.kind {
            Kind::Data => 2,
            Kind::Launcher => 1,
            _ => 0,
        });
        Ok(Self {
            index,
            original: g.clone(),
            selected,
            home: home.into(),
            destination,
            scanner: app.db.scanner.clone(),
            remote: app.db.remote.clone(),
            vault: app.live.vault.clone(),
            config: None,
        })
    }
    pub(crate) fn with_config(mut self, config: Option<restore::config::Selection>) -> Self {
        self.config = config;
        self
    }
    pub(crate) fn run(mut self, v: Vault) -> Result<Completed> {
        ensure!(v.name == self.remote, "Storage source changed");
        if let Some(id) = &self.vault {
            sync_stage::require_identity(&v, id)?;
        }
        let mut config = self
            .config
            .take()
            .map(|selection| selection.verify(&v, &self.original, &self.selected))
            .transpose()?;
        if let Some(snapshot) = config.as_ref().and_then(|c| c.save.as_ref()) {
            self.selected.insert(0, snapshot.clone());
        }
        let owner = if self.original.install_id.is_empty() {
            vault::digest(
                serde_json::to_vec(&(
                    &self.original.sync_vault,
                    &self.original.sync_id,
                    self.original.primary_path(),
                    self.index,
                ))?
                .as_slice(),
            )?[..32]
                .to_owned()
        } else {
            self.original.install_id.clone()
        };
        let game_root = owned::root(&self.destination, &owner)?;
        let destination = |s: &Snapshot| {
            if matches!(s.kind, Kind::Profile(_)) {
                self.home.as_path()
            } else {
                game_root.as_path()
            }
        };
        let root = v.root()?;
        let mut bytes = 0u64;
        let mut local_bytes = 0u64;
        let mut installed_ids = BTreeSet::new();
        for (n, s) in self.selected.iter().enumerate() {
            traffic::progress(
                "Checking install plan",
                n as u64,
                self.selected.len() as u64,
            );
            s.validate()?;
            let id = s.id()?;
            ensure!(id == s.listed_id, "The selected version changed");
            recovery::snapshot(&v, &root, &id)?;
            let base = destination(s).join("Installed");
            if base.try_exists()? {
                ensure!(
                    base.symlink_metadata()?.is_dir(),
                    "Linked installation root"
                );
            }
            let folder = base.join(&id);
            if folder.try_exists()? {
                s.unchanged(&folder)?;
                installed_ids.insert(id);
            } else {
                let size = if matches!(s.kind, Kind::Profile(_)) {
                    &mut local_bytes
                } else {
                    &mut bytes
                };
                *size = size
                    .checked_add(bytes_to_allocate(s, &base.join(format!(".partial-{id}")))?)
                    .context("Installation size overflow")?;
            }
        }
        #[cfg(unix)]
        if local_bytes > 0 {
            use std::os::unix::fs::MetadataExt;
            if self.destination.metadata()?.dev() == self.home.metadata()?.dev() {
                bytes = bytes
                    .checked_add(local_bytes)
                    .context("Installation size overflow")?;
                local_bytes = 0;
            }
        }
        ensure!(
            free_space(&self.destination)? >= bytes,
            "Not enough space on the selected drive"
        );
        ensure!(
            local_bytes == 0 || free_space(&self.home)? >= local_bytes,
            "Not enough space in the library for mod or save copies"
        );
        let mut game = self.original.clone();
        game.install_id = owner;
        let mut receipts = vec![];

        for s in &self.selected {
            // Validate the recovered profile after its engine and save
            // copy exist, before committing the game installation.
            if matches!(s.kind, Kind::Data | Kind::Launcher)
                && let Some(settings) = config.take()
            {
                settings.apply(&mut game, &self.home)?;
            }
            let dest = destination(s);
            asset_scan::check_root(dest)?;
            ensure!(
                dest == self.home || dest.canonicalize()? == dest,
                "Install location changed. Reconnect the original drive."
            );
            if !installed_ids.contains(&s.listed_id) {
                s.install_tracked(dest, &v, Some(&self.home))?;
            }
            let entry = s.path(dest)?;
            let path = s.package_root(dest)?;
            let mut title = game.title.clone();
            match &s.kind {
                Kind::Data => {
                    ensure!(
                        entry == path && engines::available(&path),
                        "Invalid game data"
                    );
                    relocate(&mut game, entry.clone());
                    if s.contains_app()
                        && (game.launch.as_os_str().is_empty() || game.launch.starts_with(&entry))
                        && let Some(app) = arch::folder_app(&entry)
                    {
                        market::scan(&entry, &self.scanner)?;
                        #[cfg(target_os = "macos")]
                        market::quarantine(&app)?;
                        game.launch = app;
                    }
                }
                Kind::Art => {
                    ensure!(entry.is_file(), "Invalid banner");
                    game.art = entry.clone();
                }
                Kind::Cover => {
                    ensure!(entry.is_file(), "Invalid cover");
                    game.cover = entry.clone();
                }
                Kind::Profile(_) => continue,
                Kind::Mods | Kind::Mod(_) => {
                    ensure!(path.is_dir() && entry == path, "Invalid mod folder");
                    let k = format!("{}:{}", v.name, key(&s.kind).unwrap());
                    let prior = game.removed_mods.remove(&k).as_ref() == Some(&s.listed_id);
                    let permission = if prior { v.name.clone() } else { String::new() };
                    if let Kind::Mod(name) = &s.kind {
                        game.mod_library
                            .add(name.clone(), path.clone(), permission)?;
                    } else {
                        game.mods = path.clone();
                        game.mods_remote = permission;
                    }
                }
                Kind::Launcher | Kind::Engine(_) | Kind::Runtime(_) => {
                    ensure!(
                        arch::native(&s.platform) && arch::probe(&entry)? == s.platform,
                        "Incompatible launcher or engine"
                    );
                    market::scan(&path, &self.scanner)?;
                    #[cfg(target_os = "macos")]
                    if entry
                        .ancestors()
                        .any(|p| p.extension().is_some_and(|ext| ext == "app"))
                    {
                        market::quarantine(&entry)?;
                    }
                    if s.kind == Kind::Launcher {
                        game.launch = entry.clone();
                    } else {
                        let (shared, name) = match &s.kind {
                            Kind::Runtime(id) => {
                                title = s.title.clone();
                                (id.clone(), s.title.clone())
                            }
                            Kind::Engine(n) => (String::new(), n.clone()),
                            _ => unreachable!(),
                        };
                        let mut e = shared::describe(path.clone(), entry.clone(), shared);
                        e.name = name;
                        if let Some(settings) = game.sync_launch.get(&e.launch_slot().key()) {
                            e.apply_portable(settings);
                        }

                        if let Some(idx) = linked_engine(&game, &s.kind) {
                            game.engines[idx].exe = entry.clone();
                            game.engines[idx].package_root = path.clone();
                        } else {
                            game.engines.push(e);
                        }
                    }
                }
            }
            receipts.push(imports::Receipt {
                game_id: game.install_id.clone(),
                source: Source {
                    title,
                    path,
                    entry,
                    remote: v.name.clone(),
                    kind: s.kind.clone(),
                },
                id: s.listed_id.clone(),
            });
        }
        if !game.ready()
            && let Some(idx) = game.engines.iter().position(|e| e.visible(false))
        {
            game.active = idx + 1;
        }
        if !game.ready() && arch::native(&arch::target(&game.launch)) {
            game.active = 0;
        }
        if let Some(config) = config {
            config.apply(&mut game, &self.home)?;
        }
        Ok(Completed {
            plan: self,
            game,
            receipts,
        })
    }
}

fn relocate(g: &mut Game, new: PathBuf) {
    let old = std::mem::replace(&mut g.data, new);
    if old.is_absolute() {
        for p in [&mut g.launch, &mut g.art, &mut g.cover] {
            if let Ok(relative) = p.strip_prefix(&old) {
                *p = g.data.join(relative);
            }
        }
    }
}

impl App {
    pub(crate) fn finish_install(&mut self, completed: Completed) -> Result<String> {
        let Completed {
            plan,
            game,
            receipts,
        } = completed;
        ensure!(
            self.db.remote == plan.remote
                && self.live.vault == plan.vault
                && self.db.scanner == plan.scanner
                && !self.cloud.engaged(),
            "Library changed. Reopen installation to reuse verified files."
        );
        let original = self
            .db
            .games
            .get(plan.index)
            .context("Game removed during installation")?;
        ensure!(
            serde_json::to_vec(original)? == serde_json::to_vec(&plan.original)?,
            "Game changed. Reopen installation to reuse verified files."
        );
        for r in &receipts {
            ensure!(r.source.entry.try_exists()?, "Installation disappeared");
            ensure!(
                !self
                    .db
                    .receipts
                    .iter()
                    .any(|old| assets::same(&r.source, &old.source) && r.id != old.id),
                "An existing receipt points to a different version"
            );
        }
        let count = self.db.receipts.len();
        for r in receipts {
            if !self
                .db
                .receipts
                .iter()
                .any(|old| assets::same(&r.source, &old.source))
            {
                self.db.receipts.push(r);
            }
        }

        let ready = game.ready();
        self.db.games[plan.index] = game;
        if let Err(e) = self.managed_default(plan.index) {
            self.notice = format!("Review save folder · {e}");
        }
        if let Err(e) = self.db.save(&self.path) {
            self.db.games[plan.index] = plan.original;

            self.db.receipts.truncate(count);
            return Err(e);
        }
        self.covers.remove(&plan.index);
        self.tiles.remove(&plan.index);
        self.live.changed();
        Ok(if ready {
            "Installed and verified. Review launch settings before playing."
        } else {
            "Installed and verified. Choose a compatible engine to play."
        }
        .into())
    }

    pub(crate) fn locate_install(&mut self, i: usize, path: PathBuf) -> Result<String> {
        ensure!(
            self.pending.is_none() && !self.cloud.engaged() && !self.importing(),
            "Close the game and wait for transfers"
        );
        let g = self.db.games.get(i).context("Select a game")?;
        let home = self.path.parent().context("Missing library location")?;
        ensure!(
            path.is_absolute() && !path.symlink_metadata()?.is_symlink(),
            "Choose the original installation, not a link"
        );
        let path = path.canonicalize()?;
        ensure!(
            !path.starts_with(home.canonicalize()?),
            "Use Install to reconnect managed components"
        );
        let original = g.clone();
        let mut next = g.clone();
        if needs_data(g) {
            ensure!(
                engines::available(&path)
                    && (g.data.as_os_str().is_empty()
                        || engines::disc(&g.data) == engines::disc(&path))
                    && (engines::disc(&path) || fs::read_dir(&path)?.next().transpose()?.is_some()),
                "Choose the matching game folder or ISO"
            );
            Source {
                title: g.title.clone(),
                kind: Kind::Data,
                path: path.clone(),
                entry: path.clone(),
                remote: self.db.remote.clone(),
            }
            .check(home)?;
            ensure!(
                !self
                    .db
                    .games
                    .iter()
                    .enumerate()
                    .any(|(n, other)| i != n && other.data.canonicalize().is_ok_and(|p| p == path)),
                "Another game already uses this location"
            );
            relocate(&mut next, path);
            if next.launch.as_os_str().is_empty()
                && let Some(app) = arch::folder_app(&next.data)
            {
                next.launch = app;
            }
        } else if needs_launcher(g) {
            ensure!(installed(&path), "Choose a game executable or application");
            if g.standalone_app() {
                ensure!(
                    arch::app_path(&path) && arch::native(&arch::probe(&path)?),
                    "Select a compatible Mac app"
                );
            }
            next.launch = path;
        } else {
            anyhow::bail!("Installation already linked. Edit paths to change it.")
        }
        self.db.games[i] = next;
        if let Err(e) = self.db.save(&self.path) {
            self.db.games[i] = original;
            return Err(e);
        }
        self.tiles.remove(&i);
        self.covers.remove(&i);
        self.live.changed();
        Ok("Linked locally. Review the files and back up any changes before uninstalling.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locate_keeps_local_settings_and_never_certifies_unknown_data() -> Result<()> {
        let t = tempfile::tempdir()?;
        let root = t.path().canonicalize()?;
        let home = root.join("Profile");
        let folder = root.join("Steam");
        fs::create_dir(&home)?;
        fs::create_dir(&folder)?;
        let old = home.join("Installed").join("a".repeat(64)).join("Game");
        let mut app = App::new(
            &Context::default(),
            home.join("library.json"),
            Library::default(),
        );
        app.db.games.push(Game {
            title: "Game".into(),
            launch: old.join("play.exe"),
            data: old,
            favorite: true,
            ..Default::default()
        });
        assert!(app.locate_install(0, folder.clone()).is_err());
        fs::write(folder.join("level"), "level")?;
        app.locate_install(0, folder.clone())?;
        assert_eq!(app.db.games[0].data, folder);
        assert_eq!(app.db.games[0].launch, folder.join("play.exe"));
        assert!(app.db.games[0].favorite);
        assert!(app.db.receipts.is_empty());
        assert!(app.locate_install(0, folder.clone()).is_err());
        assert!(safe_destination(&app, &folder).is_err());
        assert!(free_space(&home)? > 0);
        assert!(free_space(&folder.join("absent")).is_err());
        Ok(())
    }

    #[test]
    #[ignore = "Requires isolated isofixture"]
    fn iso_import_restore_and_reconnect() -> Result<()> {
        ensure!(
            std::env::var("LK_DISPOSABLE").as_deref() == Ok("yes"),
            "Run isolated fixtures only"
        );
        let t = tempfile::tempdir()?;
        let root = t.path().canonicalize()?;
        let home = root.join("Profile");
        let dir = root.join("Discs");
        fs::create_dir(&home)?;
        fs::create_dir(&dir)?;
        let original = dir.join("Stories [NTSC].ISO");
        fs::write(&original, b"first image")?;
        fs::write(dir.join("second.iso"), b"other game")?;
        fs::write(dir.join("personal.txt"), b"do not upload")?;
        let mut g = Game::from_disc(original.clone());
        let exe = root.join("player");
        fs::copy(std::env::current_exe()?, &exe)?;
        g.link_disc_engine(exe);
        let db = Library {
            remote: "isofixture".into(),
            bin: "rclone".into(),
            per_engine: true,
            ..Default::default()
        };
        let v = db.vault();
        let id = "6".repeat(32);
        sync_stage::bootstrap_fixture(&v, &id)?;
        let mut app = App::new(&Context::default(), home.join("library.json"), db);
        app.live.vault = Some(id.clone());
        app.enqueue_import(&g);
        assert_eq!(app.db.imports.len(), 2);
        app.db.imports.clear();
        let mut snaps = vec![];
        for s in collection_ui::sources(&g, "isofixture") {
            s.check(&home)?;
            snaps.push(Snapshot::backup(&s.path, s.title, s.kind, &s.entry, &v)?);
        }
        let data = snaps[0].clone();
        assert!(data.primary());
        assert_eq!(data.files().len(), 1);
        assert_eq!(data.entry, "Stories [NTSC].ISO");
        data.verify_remote(&v)?;
        let cloud = Game {
            title: g.title,
            data: data.path(&home)?,
            sync_vault: id,
            sync_id: "7".repeat(32),
            sync_data: data.id()?,
            sync_assets: [(key(&snaps[1].kind).unwrap(), snaps[1].id()?)].into(),
            ..Default::default()
        };
        app.db.games.push(cloud);
        app.db.save(&app.path)?;
        app.snapshots = snaps.clone();
        assert!(app.needs_install(0));
        assert_eq!(choices(&app.db.games[0], &home, &snaps).len(), 2);
        assert!(app.locate_install(0, dir.clone()).is_err());
        let ctx = Context::default();
        let plan = Plan::new(&app, 0, home.clone(), snaps.clone())?;
        app.queue_restore(plan)?;
        assert!(
            app.queue_restore(Plan::new(&app, 0, home.clone(), snaps)?)
                .is_err()
        );
        app.db = Library::load(&app.path)?;
        assert!(app.restore_queued(0));
        app.listed = true;
        app.poll_downloads(&ctx);
        assert!(
            app.pending.is_none() && app.download.is_some(),
            "{}",
            app.notice
        );
        app.transfer_open();
        let start = std::time::Instant::now();
        while app.download.is_some() {
            ensure!(start.elapsed().as_secs() < 60, "Download timed out");
            std::thread::sleep(Duration::from_millis(20));
            app.poll_downloads(&ctx);
        }
        assert!(
            Library::load(&app.path)?.restores.is_empty(),
            "{}",
            app.notice
        );
        let restored = &app.db.games[0];
        let owned_home = home.join("Games").join(&restored.install_id);
        assert!(restored.data.starts_with(&owned_home));
        assert!(restored.ready() && !app.needs_install(0));
        assert_eq!(fs::read(&restored.data)?, b"first image");
        assert_eq!(fs::read_dir(restored.data.parent().unwrap())?.count(), 1);
        fs::write(&restored.data, b"changed")?;
        assert!(data.evict(&owned_home, &v, &[]).is_err());
        fs::write(&restored.data, b"first image")?;
        data.evict(&owned_home, &v, &[])?;
        assert!(app.needs_install(0));
        data.install(&owned_home, &v)?;
        imports::cleanup::test_remove_with_engine(&mut app, &ctx, 1)?;
        app.locate_install(0, original.clone())?;
        assert_eq!(app.db.games[0].data, original);
        assert_eq!(fs::read(dir.join("personal.txt"))?, b"do not upload");
        Ok(())
    }

    #[test]
    #[ignore = "Requires isolated installfixture"]
    fn custom_install_preflight_resume_and_reconnect() -> Result<()> {
        ensure!(
            std::env::var("LK_DISPOSABLE").as_deref() == Ok("yes"),
            "Run isolated fixtures only"
        );
        let t = tempfile::tempdir()?;
        let root = t.path().canonicalize()?;
        let home = root.join("Profile");
        let custom = root.join("External volume");
        let source = root.join("Game");
        let folder = root.join("Mods");
        for p in [&home, &custom, &source, &folder] {
            fs::create_dir(p)?;
        }
        let db = Library {
            remote: "installfixture".into(),
            bin: "rclone".into(),
            per_engine: true,
            ..Default::default()
        };
        let v = db.vault();
        let id = "4".repeat(32);
        sync_stage::bootstrap_fixture(&v, &id)?;
        let mut app = App::new(&Context::default(), home.join("library.json"), db);
        app.live.vault = Some(id.clone());
        fs::write(source.join("level"), "game data")?;
        fs::write(folder.join("skins"), "mod file")?;
        let art = root.join("image.png");
        fs::write(&art, include_bytes!("../mark.png"))?;
        let exe = root.join("engine.exe");
        fs::copy(std::env::current_exe()?, &exe)?;
        let data = Snapshot::backup(&source, "Game".into(), Kind::Data, &source, &v)?;
        let mods = Snapshot::backup(&folder, "Game".into(), Kind::Mods, &folder, &v)?;
        let cover = Snapshot::backup(&art, "Game".into(), Kind::Cover, &art, &v)?;
        let runtime = Snapshot::backup(
            &exe,
            "Engine".into(),
            Kind::Runtime("a".repeat(64)),
            &exe,
            &v,
        )?;
        let g = Game {
            title: "Renamed".into(),
            data: data.path(&home)?,
            sync_vault: id.clone(),
            sync_id: "5".repeat(32),
            sync_data: data.id()?,
            favorite: true,
            sync_launch: [(
                key(&runtime.kind).unwrap(),
                ludokeep::journal::LaunchSettings {
                    arguments: "--fullscreen\n--save-dir\n{saves}".into(),
                    environment: "GLUE5_GAME_DIR={data}".into(),
                    beside_engine: true,
                    config: Some(ludokeep::journal::EngineConfig {
                        mode: engines::Mode::Executable,
                        rule: "fixture".into(),
                        saves: ludokeep::journal::SaveSettings {
                            key: "fixture".into(),
                            enabled: true,
                            minutes: 5,
                            ..Default::default()
                        },
                    }),
                },
            )]
            .into(),
            sync_assets: [
                ("cover".into(), cover.id()?),
                ("mods".into(), mods.id()?),
                (key(&runtime.kind).unwrap(), runtime.id()?),
            ]
            .into(),
            ..Default::default()
        };
        app.db.games.push(g);
        app.db.save(&app.path)?;
        app.snapshots = vec![data.clone(), cover.clone(), runtime.clone(), mods.clone()];
        let plan = |a: &App| Plan::new(a, 0, custom.clone(), a.snapshots.clone());
        let opts = choices(&app.db.games[0], &home, &app.snapshots);
        assert_eq!(opts.len(), 4);
        assert!(opts[0].required);
        assert!(Plan::new(&app, 0, custom.clone(), vec![cover.clone()]).is_err());
        assert!(Plan::new(&app, 0, custom.clone(), vec![data.clone(), data.clone()]).is_err());
        let mut altered = plan(&app)?;
        altered.vault = Some("9".repeat(32));
        assert!(altered.run(app.db.vault()).is_err());
        assert!(!custom.join("Installed").exists());
        let installed = plan(&app)?.run(app.db.vault())?;
        app.db.games[0].favorite = false;
        assert!(app.finish_install(installed).is_err());
        assert!(app.db.receipts.is_empty());
        app.db.games[0].favorite = true;
        let resumed = plan(&app)?.run(app.db.vault())?;
        let custom_root = custom.join("Games").join(&resumed.game.install_id);
        fs::write(data.path(&custom_root)?.join("level"), "keep my changes")?;
        assert!(plan(&app)?.run(app.db.vault()).is_err());
        assert_eq!(
            fs::read(data.path(&custom_root)?.join("level"))?,
            b"keep my changes"
        );
        fs::write(data.path(&custom_root)?.join("level"), "game data")?;
        app.finish_install(resumed)?;
        let db = Library::load(&app.path)?;
        let game = &db.games[0];
        assert!(game.ready() && game.favorite);
        assert_eq!(game.data, data.path(&custom_root)?);
        assert_eq!(game.cover, cover.path(&custom_root)?);
        assert_eq!(game.engines[0].exe, runtime.path(&custom_root)?);
        assert_eq!(game.engines[0].mode, engines::Mode::Executable);
        assert_eq!(game.engines[0].rule, "fixture");
        assert_eq!(game.engines[0].saves.key, "fixture");
        let profile = &game.engines[0].saves;
        assert!(profile.enabled && profile.approved_remote == db.remote);
        let card = profile.folder();
        assert!(card.starts_with(home.join("Managed Saves")));
        fs::write(card.join("slot"), b"progress")?;
        fs::write(card.join(".order"), b"order")?;
        let status = saves::sync(profile, &db.vault(), &home, saves::Op::Finish)?;
        assert_eq!(status.local, 1);
        assert_eq!(
            game.engines[0].arguments,
            "--fullscreen\n--save-dir\n{saves}"
        );
        assert_eq!(game.engines[0].environment, "GLUE5_GAME_DIR={data}");
        assert_eq!(game.mods, mods.path(&custom_root)?);
        assert!(game.mods_remote.is_empty());
        assert_eq!(fs::read(game.mods.join("skins"))?, b"mod file");
        assert!(
            db.receipts
                .iter()
                .any(|r| r.source.path == game.data && r.id == game.sync_data)
        );
        assert!(db.imports.is_empty());
        assert!(plan(&app).is_err());
        imports::cleanup::test_remove_with_engine(&mut app, &Context::default(), 2)?;
        assert_eq!(fs::read(card.join("slot"))?, b"progress");
        assert_eq!(fs::read(card.join(".order"))?, b"order");
        assert!(game.cover.is_file());
        assert!(app.needs_install(0));
        let selected = choices_for(&app.db.games[0], &home, &app.snapshots, &app.db.remote);
        assert_eq!(selected.iter().filter(|s| s.recommended).count(), 3);
        assert!(!selected.iter().any(|c| c.snapshot.kind == Kind::Cover));
        let reinstall = Plan::new(
            &app,
            0,
            custom,
            selected.into_iter().map(|c| c.snapshot).collect(),
        )?;
        app.finish_install(reinstall.run(app.db.vault())?)?;
        let again = &app.db.games[0];
        assert_eq!(again.install_id, game.install_id);
        assert_eq!(again.profile().folder(), card);
        assert_eq!(fs::read(card.join("slot"))?, b"progress");
        assert!(
            again.ready()
                && again.cover.exists()
                && again.mods.exists()
                && again.mods_remote.is_empty()
        );
        Ok(())
    }
}
