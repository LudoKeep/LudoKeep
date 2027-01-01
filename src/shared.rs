//! One installed package per build. Games retain their own launch and save settings.
use super::*;
use collection::Kind;
use engines::Mode;

impl Engine {
    fn same_install(&self, other: &Self) -> bool {
        self.exe == other.exe || (!self.shared_id.is_empty() && self.shared_id == other.shared_id)
    }
    pub fn visible(&self, foreign: bool) -> bool {
        let t = arch::target(&self.exe);
        !t.is_empty() && (foreign || arch::native(&t))
    }
    pub fn runnable(&self) -> bool {
        let t = arch::target(&self.exe);
        arch::native(&t) || self.runner.valid(&t)
    }
    pub(crate) fn template(&self) -> Self {
        let mut e = self.clone();
        e.saves = Default::default();
        e.archive.clear();
        e.receipt.auto = false;
        e.receipt.rating = 0;
        e.receipt.pre_upgrade.clear();
        e.runner = Default::default();
        e.environment.clear();
        e.arguments = match e.rule.as_str() {
            "openrct2" => "--rct2-data-path\n{data}",
            "openloco" => "--locomotion_path\n{data}",
            _ => "",
        }
        .into();
        e
    }
    fn compatible(&self, g: &Game, book: &ludokeep::Catalog) -> bool {
        book.rules
            .engine
            .iter()
            .any(|r| r.id == self.rule && market::matches(&g.data, r))
    }
    fn link(&self, g: &mut Game) {
        g.skip_auto_engine = false;
        if let Some(j) = g.engines.iter().position(|e| {
            e.exe == self.exe || (!self.shared_id.is_empty() && self.shared_id == e.shared_id)
        }) {
            g.engines[j].exe = self.exe.clone();
            g.engines[j].package_root = self.package_root.clone();
            g.active = j + 1;
        } else {
            let mut link = self.template();
            if let Some(settings) = g.sync_launch.get(&link.launch_slot().key()) {
                link.apply_portable(settings);
            }
            if g.engines.iter().any(|e| e.name == link.name) {
                link.name = format!(
                    "{} · {}",
                    link.name,
                    self.shared_id.chars().take(8).collect::<String>()
                );
            }
            g.engines.push(link);
            g.active = g.engines.len();
        }
    }
}
impl Library {
    pub fn index_engines(&mut self) {
        for g in &mut self.games {
            for e in &mut g.engines {
                if !self.show_foreign {
                    e.runner = Default::default();
                }
                if owned::owner(&e.exe).is_some() || !installed(&e.exe) {
                    continue;
                }
                // Preserve the component IDs of queued and scheduled legacy backups.
                let mut e = e.clone();
                if e.shared_id.is_empty() {
                    e.shared_id = e
                        .receipt
                        .release
                        .as_ref()
                        .map(|r| r.sha256.clone())
                        .unwrap_or_else(|| {
                            vault::digest(e.exe.as_os_str().as_encoded_bytes()).unwrap_or_default()
                        });
                }
                if e.mode == Mode::Modern {
                    e.rule = "sa-modern".into();
                }
                if !self
                    .pool
                    .iter()
                    .any(|p| p.shared_id == e.shared_id && installed(&p.exe))
                {
                    self.pool.retain(|p| p.shared_id != e.shared_id);
                    self.pool.push(e.template());
                }
            }
        }
    }
    pub fn choose_native(&mut self, book: &ludokeep::Catalog) {
        for g in &mut self.games {
            if g.skip_auto_engine || !g.data.is_dir() || g.ready() {
                continue;
            }
            if let Some(i) = g.engines.iter().position(|e| e.visible(false)) {
                g.active = i + 1;
            } else if arch::native(&arch::target(&g.launch)) {
                g.active = 0;
            } else if let Some(e) = self
                .pool
                .iter()
                .rev()
                .find(|e| e.visible(false) && e.compatible(g, book))
            {
                e.link(g);
            }
        }
    }
}
pub(crate) fn describe(root: PathBuf, entry: PathBuf, id: String) -> Engine {
    let app = entry
        .ancestors()
        .find(|p| p.extension().is_some_and(|x| x == "app"))
        .unwrap_or(&entry);
    let name = app
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let key = name.to_ascii_lowercase().replace([' ', '-', '_'], "");
    let (rule, mode) = match key.as_str() {
        "samodern" | "gtasapc" | "sanandreasmodern" => ("sa-modern", Mode::Modern),
        "samp" | "resamp" => ("resamp", Mode::External),
        "openmw" | "openloco" | "openrct2" => (key.as_str(), Mode::Data),
        _ => ("", Mode::Data),
    };
    #[cfg(target_os = "macos")]
    let name = arch::app_field(app, "CFBundleShortVersionString")
        .map_or_else(|| name.clone(), |v| format!("{name} {v}"));
    Engine {
        name,
        exe: entry,
        package_root: root,
        shared_id: id,
        mode,
        rule: rule.into(),
        ..Default::default()
    }
    .template()
}
#[cfg(target_os = "macos")]
fn disk_image(image: &Path, copy: impl FnOnce(&Path) -> Result<Engine>) -> Result<Engine> {
    let mount = tempfile::tempdir()?.keep();
    let result = Command::new("/usr/bin/hdiutil")
        .args([
            "attach",
            "-readonly",
            "-nobrowse",
            "-noautoopen",
            "-mountpoint",
        ])
        .arg(&mount)
        .arg(image)
        .stdin(std::process::Stdio::null())
        .output();
    if !result?.status.success() {
        let _ = fs::remove_dir(&mount);
        anyhow::bail!("Cannot mount this disk image. Select the app inside it.");
    }
    let imported = (|| {
        let mut apps = vec![];
        for f in fs::read_dir(&mount)? {
            let f = f?;
            if f.file_type()?.is_dir() && f.path().extension().is_some_and(|s| s == "app") {
                apps.push(f.path());
            }
        }
        ensure!(
            apps.len() == 1,
            "Open the disk image and select the specific .app to import."
        );
        copy(&apps[0])
    })();
    ensure!(
        Command::new("/usr/bin/hdiutil")
            .arg("detach")
            .arg(&mount)
            .output()?
            .status
            .success(),
        "Could not eject disk image at {}",
        mount.display()
    );
    let _ = fs::remove_dir(mount);
    imported
}
pub(crate) fn import(
    home: &Path,
    source: &Path,
    entry: &Path,
    games: &[PathBuf],
    scanner: &Path,
    foreign: bool,
) -> Result<Engine> {
    #[cfg(target_os = "macos")]
    if source.is_file()
        && source
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("dmg"))
    {
        return disk_image(source, |p| import(home, p, p, games, scanner, foreign));
    }
    let root = home.join("Engines");
    fs::create_dir_all(&root)?;
    let source = source.canonicalize()?;
    let entry = arch::executable(entry)?.canonicalize()?;
    ensure!(
        entry.starts_with(&source),
        "Choose an executable inside the engine package."
    );
    for game in games.iter().filter_map(|g| g.canonicalize().ok()) {
        ensure!(
            !game.starts_with(&source) && !source.starts_with(game),
            "Select an engine package separate from your game data."
        );
    }
    collection_ui::Source {
        title: String::new(),
        kind: Kind::Engine(String::new()),
        path: source.clone(),
        entry: entry.clone(),
        remote: String::new(),
    }
    .check(home)?;
    let t = arch::probe(&entry)?;
    #[cfg(unix)]
    if !t.starts_with("windows-") {
        use std::os::unix::fs::PermissionsExt;
        ensure!(
            entry.metadata()?.permissions().mode() & 0o111 != 0,
            "Selected file lacks execute permission"
        );
    }
    ensure!(
        foreign || arch::native(&t),
        "{} build. Enable Show non-native engines to import it.",
        arch::label(&t)
    );
    // Legacy shell launchers can still run, but a script cannot identify an imported build's CPU.
    {
        use std::io::Read;
        let mut magic = [0; 2];
        fs::File::open(&entry)?.read_exact(&mut magic)?;
        ensure!(
            &magic != b"#!",
            "Choose the engine binary itself, not a wrapper script."
        );
    }
    let id = collection::fingerprint(&source, &entry)?;
    let dest = root.join(&id);
    let package = dest.join(source.file_name().context("Missing package name")?);
    let exe = if entry == source {
        package.clone()
    } else {
        package.join(entry.strip_prefix(&source)?)
    };
    if !dest.exists() {
        let (copied, tmp) = if source.is_dir() {
            engines::install(&root, &source, &entry, Path::new(""))?
        } else {
            let tmp = tempfile::tempdir_in(&root)?;
            let to = tmp.path().join(source.file_name().unwrap());
            fs::copy(&source, &to)?;
            (to, tmp)
        };
        let staged = tmp.path().join(source.file_name().unwrap());
        ensure!(
            collection::fingerprint(&staged, &copied)? == id,
            "Engine changed during import"
        );
        market::scan(&staged, scanner)?;
        fs::rename(tmp.path(), &dest)?;
    } else {
        ensure!(
            collection::fingerprint(&package, &exe)? == id,
            "Existing engine has changed. Restore it before reusing this version."
        );
        market::scan(&package, scanner)?;
    }
    ensure!(arch::probe(&exe)? == t, "Installed executable mismatch");
    Ok(describe(package, exe, id))
}
pub fn runner_fields(ui: &mut Ui, e: &mut Engine) {
    let t = arch::target(&e.exe);
    if t.is_empty() || arch::native(&t) {
        return;
    }
    let methods = arch::methods(&t);
    ui.label(arch::label(&t));
    if methods.is_empty() {
        ui.label("No supported compatibility tool on this device.");
        return;
    }
    ui.horizontal_wrapped(|ui| {
        ui.label("Run with");
        for method in methods {
            if ui
                .selectable_label(e.runner.method == method, method)
                .clicked()
            {
                e.runner = arch::Runner {
                    method: method.into(),
                    ..Default::default()
                };
            }
        }
    });
    let r = &mut e.runner;
    if matches!(r.method.as_str(), "CrossOver" | "Wine" | "Proton") {
        field(
            ui,
            if r.method == "Proton" {
                "Proton executable"
            } else {
                "Wine executable"
            },
            &mut r.path,
            &[],
        );
        if r.method == "CrossOver" {
            ui.label("CrossOver bottle");
            ui.text_edit_singleline(&mut r.bottle);
        } else if ui.button("Choose compatibility folder").clicked()
            && let Some(p) = rfd::FileDialog::new().pick_folder()
        {
            r.prefix = p;
        }
    }
}
impl App {
    pub fn register(&mut self, e: Engine, upload: bool) -> String {
        let existing = self
            .db
            .pool
            .iter()
            .find(|p| p.shared_id == e.shared_id && installed(&p.exe))
            .cloned();
        let e = if let Some(existing) = existing {
            existing
        } else {
            self.db.pool.retain(|p| p.shared_id != e.shared_id);
            self.db.pool.push(e.template());
            e
        };
        let mut message = format!("{} installed.", e.name);
        if self.market.open {
            let i = self.market.selected;
            if let Some(g) = self.db.games.get_mut(i) {
                if !e.visible(false) {
                    self.market.more = true;
                    message = "Choose Configure to set up compatibility for this game.".into();
                } else if crate::engines::available(&g.data)
                    && (e.rule.is_empty() || e.compatible(g, &self.rules.book))
                {
                    e.link(g);
                    self.cloud = Default::default();
                    message = format!("{} selected for {}.", e.name, g.title);
                } else {
                    message="Saved to your library. This engine needs matching game files before you can use it.".into();
                }
            }
        } else {
            self.db.choose_native(&self.rules.book);
        }
        if upload {
            self.enqueue_shared(&e);
        }
        self.save();
        message
    }
    pub fn import_button(&mut self, ui: &mut Ui) {
        if let Some(choices) = &self.market.choices {
            let mut selected = None;
            ui.strong("Which executable starts the engine?");
            for entry in &choices.entries {
                if ui
                    .button(
                        entry
                            .strip_prefix(&choices.root)
                            .unwrap_or(entry)
                            .display()
                            .to_string(),
                    )
                    .clicked()
                {
                    selected = Some((choices.root.clone(), entry.clone()));
                }
            }
            if ui.button("Cancel").clicked() {
                if self.market.direct_import {
                    self.close_market();
                } else {
                    self.market.choices = None;
                }
                return;
            }
            if let Some((p, x)) = selected {
                self.market.choices = None;
                self.start_package(p, Some(x));
            }
            return;
        }
        #[cfg(not(target_os = "macos"))]
        if let Some(browser) = &mut self.market.browser {
            let selected = browser.show(ui);
            if ui.button("Cancel").clicked() || selected.is_some() {
                self.market.browser = None;
            }
            if let Some(p) = selected {
                self.start_package(p, None);
            }
            return;
        }
        if ui.add(cinema::primary("Import engine")).clicked() {
            #[cfg(target_os = "macos")]
            if let Some(p) = engine_picker::pick() {
                self.start_package(p, None);
            }
            #[cfg(not(target_os = "macos"))]
            {
                let mut browser = engine_picker::Browser::default();
                browser.open(
                    dirs::download_dir()
                        .or_else(dirs::home_dir)
                        .unwrap_or_default(),
                );
                self.market.browser = Some(browser);
            }
        }
    }
    pub(crate) fn start_package(&mut self, p: PathBuf, selected: Option<PathBuf>) {
        let home = self.path.parent().unwrap().to_owned();
        let games: Vec<_> = self
            .db
            .games
            .iter()
            .filter(|g| crate::engines::available(&g.data))
            .map(|g| g.data.clone())
            .collect();
        let scanner = self.db.scanner.clone();
        let foreign = self.db.show_foreign;
        self.start("Inspecting and copying engine", move |_| {
            let x = if let Some(entry) = selected {
                entry
            } else {
                let mut entries = engine_picker::entries(&p, foreign)?;
                if entries.len() > 1 {
                    return Ok(Task::Choices(engine_picker::Choices { root: p, entries }));
                }
                entries.remove(0)
            };
            Ok(Task::Shared(
                Box::new(import(&home, &p, &x, &games, &scanner, foreign)?),
                true,
            ))
        });
    }
    pub fn compatibility_options(&mut self, ui: &mut Ui) {
        if ui
            .checkbox(&mut self.db.show_foreign, "Show non-native engines")
            .on_hover_text("Requires a compatibility tool chosen separately for each game.")
            .changed()
        {
            self.db.index_engines();
            self.db.choose_native(&self.rules.book);
            self.save();
        }
    }
    pub fn shared_panel(&mut self, ui: &mut Ui) {
        let i = self.market.selected;
        let mut count = 0;
        let mut pool = self.db.pool.clone();
        let g = &self.db.games[i];
        let active = g.engines.get(g.active.wrapping_sub(1));
        pool.sort_by_key(|p| !active.is_some_and(|a| p.same_install(a)));
        let mut changed = false;
        for e in pool {
            let g = &self.db.games[i];
            let linked = g.engines.iter().position(|p| p.same_install(&e));
            let compatible = e.compatible(g, &self.rules.book);
            if !e.visible(self.db.show_foreign)
                || (linked.is_none() && !compatible && (!self.market.more || !e.rule.is_empty()))
            {
                continue;
            }
            let active = linked.is_some_and(|j| j + 1 == g.active) && g.ready();
            let native = e.visible(false);
            let status = self.engine_backup(&e);
            count += 1;
            ui.push_id(&e.shared_id, |ui| {
                Frame::new()
                    .fill(if active {
                        Color32::from_rgb(34, 41, 30)
                    } else {
                        BG
                    })
                    .stroke(Stroke::new(
                        1_f32,
                        if active {
                            Color32::from_rgb(85, 105, 56)
                        } else {
                            cinema::BORDER
                        },
                    ))
                    .corner_radius(12.)
                    .inner_margin(14.)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            let g = &mut self.db.games[i];
                            ui.vertical(|ui| {
                                ui.set_width((ui.available_width() - 184.).max(110.));
                                let name = linked.map_or(&e.name, |j| &g.engines[j].name);
                                ui.add(
                                    Label::new(RichText::new(name).strong().size(16.)).truncate(),
                                )
                                .on_hover_text(e.exe.display().to_string());
                                ui.colored_label(
                                    MUTED,
                                    format!(
                                        "{}   ·   {}",
                                        arch::label(&arch::target(&e.exe)),
                                        status
                                    ),
                                );
                            });
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if let Some(j) = linked
                                    && ui.button("Settings").clicked()
                                {
                                    let mut draft = g.clone();
                                    draft.active = j + 1;
                                    self.manager = Some(draft.select_engine(i));
                                }
                                if active {
                                    ui.colored_label(LIME, "In use");
                                } else if ui
                                    .add_enabled(
                                        crate::engines::available(&g.data),
                                        Button::new(if native { "Use" } else { "Configure" }),
                                    )
                                    .clicked()
                                {
                                    if native {
                                        e.link(g);
                                        self.cloud = Default::default();
                                        changed = true;
                                    } else {
                                        let mut preview = g.clone();
                                        e.link(&mut preview);
                                        let mut m = preview.select_engine(i);
                                        if m.index > g.engines.len() {
                                            m.index = 0;
                                        }
                                        self.manager = Some(m);
                                    }
                                }
                            });
                        });
                    });
            });
            ui.add_space(6.);
        }
        if changed {
            self.save();
        }
        for index in 0..self.snapshots.len() {
            let s = &self.snapshots[index];
            let Kind::Runtime(id) = s.kind.clone() else {
                continue;
            };
            if self.db.games[i].previous_engines.contains_key(&id)
                || (!self.db.show_foreign && !arch::native(&s.platform))
                || self
                    .db
                    .pool
                    .iter()
                    .any(|p| p.shared_id == id && installed(&p.exe))
                || (!self.market.more
                    && !self.db.games[i].engines.iter().any(|e| e.shared_id == id)
                    && !s.path(self.path.parent().unwrap()).is_ok_and(|entry| {
                        describe(PathBuf::new(), entry, id.clone())
                            .compatible(&self.db.games[i], &self.rules.book)
                    }))
            {
                continue;
            }
            count += 1;
            ui.separator();
            let mut download = false;
            ui.horizontal_wrapped(|ui| {
                ui.strong(&s.title);
                ui.colored_label(MUTED, arch::label(&s.platform));
                download = ui.button("Install from cloud").clicked();
            });
            if download {
                let s = s.clone();
                let home = self.path.parent().unwrap().to_owned();
                let scanner = self.db.scanner.clone();
                let id = id.clone();
                self.start("Installing shared engine", move |v| {
                    ensure!(collection::hash(&id), "Invalid engine ID");
                    s.install(&home, &v)?;
                    let entry = s.path(&home)?;
                    let package = s.package_root(&home)?;
                    ensure!(
                        arch::probe(&entry)? == s.platform,
                        "Engine architecture mismatch"
                    );
                    market::scan(&package, &scanner)?;
                    #[cfg(target_os = "macos")]
                    if entry
                        .ancestors()
                        .any(|p| p.extension().is_some_and(|x| x == "app"))
                    {
                        market::quarantine(&entry)?;
                    }
                    let mut e = describe(package, entry, id);
                    e.name = s.title;
                    Ok(Task::Shared(Box::new(e), false))
                });
            }
        }
        if count == 0 {
            ui.colored_label(
                MUTED,
                "No matching engines yet. Import one or check Advanced for other shared engines.",
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(parent: &Path) -> Result<PathBuf> {
        let f = parent.join("native.exe");
        fs::copy(std::env::current_exe()?, &f)?;
        Ok(f)
    }
    #[test]
    fn shared_files_separate_settings() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path();
        let home = dir.join("library");
        let p = fixture(dir)?;
        let e = import(&home, &p, &p, &[], Path::new(""), false)?;
        let second = import(&home, &p, &p, &[], Path::new(""), false)?;
        assert_eq!(e.exe, second.exe);
        assert_ne!(p, e.exe);
        let mut a = Game::default();
        let mut b = Game::default();
        e.link(&mut a);
        a.engines[0].arguments = "secret".into();
        a.engines[0].saves.group = "one".into();
        a.engines[0].link(&mut b);
        assert!(b.engines[0].arguments.is_empty() && b.engines[0].saves.group.is_empty());
        e.link(&mut a);
        assert_eq!(a.engines.len(), 1);
        assert_eq!(a.engines[0].arguments, "secret");
        let mut db = Library {
            games: vec![a, b],
            ..Default::default()
        };
        db.index_engines();
        db.games.clear();
        assert_eq!(db.pool.len(), 1);
        assert!(db.pool[0].visible(false));
        Ok(())
    }
    #[test]
    fn native_match_and_single_backup_job() -> Result<()> {
        let d = tempfile::tempdir()?;
        let home = d.path().join("library");
        let package = d.path().join("bundle");
        fs::create_dir(&package)?;
        let p = package.join("sa_modern.exe");
        fs::rename(fixture(&package)?, &p)?;
        fs::write(package.join("plugin"), b"first")?;
        let engine = import(&home, &package, &p, &[], Path::new(""), false)?;
        fs::write(package.join("plugin"), b"second")?;
        let newer = import(&home, &package, &p, &[], Path::new(""), false)?;
        assert_ne!(engine.shared_id, newer.shared_id);
        assert_eq!(fs::read(engine.package_root.join("plugin"))?, b"first");
        let mut db = Library {
            remote: "testcrypt".into(),
            ..Default::default()
        };
        for name in ["a", "b", "unrelated"] {
            let data = d.path().join(name);
            fs::create_dir_all(data.join("models"))?;
            fs::create_dir_all(data.join("data"))?;
            fs::write(data.join("models/gta3.img"), b"")?;
            if name != "unrelated" {
                fs::write(data.join("data/gta.dat"), b"")?;
            }
            db.games.push(Game {
                title: name.into(),
                data,
                ..Default::default()
            });
        }
        let mut app = App::new(&Context::default(), home.join("library.json"), db);
        app.register(engine, true);
        app.enqueue_engine(0);
        app.enqueue_engine(1);
        assert_eq!(app.db.imports.len(), 1);
        assert!(app.db.games[..2].iter().all(Game::ready));
        assert!(!app.db.games[2].ready());
        assert_eq!(
            app.db.games[0].engines[0].exe,
            app.db.games[1].engines[0].exe
        );
        Ok(())
    }
    #[test]
    fn import_targets_open_game_and_reuses_install() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let home = dir.path().join("library");
        let exe = fixture(dir.path())?;
        let engine = import(&home, &exe, &exe, &[], Path::new(""), false)?;
        let mut db = Library {
            remote: "testcrypt".into(),
            ..Default::default()
        };
        for name in ["One", "Two"] {
            let data = dir.path().join(name);
            fs::create_dir(&data)?;
            db.games.push(Game {
                title: name.into(),
                data,
                ..Default::default()
            });
        }
        let mut app = App::new(&Context::default(), home.join("library.json"), db);
        app.tab = 6;
        app.selected = 1;
        app.find_engine();
        assert_eq!(app.tab, 6);
        assert!(app.market.open);
        app.register(engine.clone(), true);
        assert!(app.db.games[0].engines.is_empty());
        assert!(app.db.games[1].ready());
        app.db.games[1].engines[0].arguments = "only for two".into();
        app.selected = 0;
        app.find_engine();
        app.register(engine, true);
        assert!(app.db.games[0].ready());
        assert!(app.db.games[0].engines[0].arguments.is_empty());
        assert_eq!(app.db.pool.len(), 1);
        assert_eq!(app.db.imports.len(), 1);
        Ok(())
    }
    #[test]
    fn folder_selection() -> Result<()> {
        let root = tempfile::tempdir()?;
        let bin = root.path().join("bin");
        fs::create_dir(&bin)?;
        fs::write(bin.join("notes"), "text")?;
        assert!(engine_picker::entries(root.path(), false).is_err());
        let engine = fixture(&bin)?;
        assert_eq!(
            engine_picker::entries(root.path(), false)?,
            vec![engine.clone()]
        );
        assert_eq!(engine_picker::entries(&engine, false)?, vec![engine]);
        fixture(root.path())?;
        assert_eq!(engine_picker::entries(root.path(), false)?.len(), 2);
        Ok(())
    }
    #[test]
    #[ignore = "isolated encrypted vault"]
    fn automatic_engine_backup() -> Result<()> {
        ensure!(
            std::env::var("LK_DISPOSABLE").as_deref() == Ok("yes"),
            "Isolated vault required"
        );
        let d = tempfile::tempdir()?;
        let home = d.path().join("state");
        let package = d.path().join("EnginePack");
        fs::create_dir(&package)?;
        fixture(&package)?;
        fs::write(package.join("plugin.dat"), b"support file")?;
        let ctx = Context::default();
        let mut app = App::new(
            &ctx,
            home.join("library.json"),
            Library {
                remote: "testcrypt".into(),
                bin: "rclone".into(),
                ..Default::default()
            },
        );
        app.start_package(package, None);
        let start = std::time::Instant::now();
        while app.pending.is_some() || !app.db.imports.is_empty() {
            ensure!(start.elapsed() < Duration::from_secs(60), "Timed out");
            app.poll(&ctx);
            app.import_poll(&ctx);
            std::thread::sleep(Duration::from_millis(30));
        }
        let engine = app.db.pool.first().context("Import failed")?;
        assert_eq!(app.engine_backup(engine), "Backed up");
        let snapshot = app.snapshots.first().context("No backup")?;
        let fresh = d.path().join("restore");
        fs::create_dir(&fresh)?;
        snapshot.install(&fresh, &app.db.vault())?;
        assert_eq!(
            fs::read(snapshot.package_root(&fresh)?.join("plugin.dat"))?,
            b"support file"
        );
        Ok(())
    }
    #[test]
    fn foreign_requires_opt_in() -> Result<()> {
        let d = tempfile::tempdir()?;
        let p = d.path().join("sample.exe");
        let mut bytes = [0u8; 96];
        bytes[..2].copy_from_slice(b"MZ");
        bytes[60] = 64;
        bytes[64..70].copy_from_slice(b"PE\0\0\x4c\x01");
        bytes[86] = 2;
        fs::write(&p, bytes)?;
        assert_eq!(arch::probe(&p)?, "windows-x86");
        if !arch::native("windows-x86") {
            let home = d.path().join("library");
            assert!(import(&home, &p, &p, &[], Path::new(""), false).is_err());
            let e = import(&home, &p, &p, &[], Path::new(""), true)?;
            assert!(!e.visible(false) && e.visible(true) && !e.runnable());
        }
        fs::write(&p, b"not an executable")?;
        assert!(arch::probe(&p).is_err());
        Ok(())
    }
    #[cfg(target_os = "macos")]
    #[test]
    fn disk_image_and_bundle() -> Result<()> {
        let d = tempfile::tempdir()?;
        let files = d.path().join("files");
        let app = files.join("Example.app");
        let bin = app.join("Contents/MacOS");
        fs::create_dir_all(&bin)?;
        fixture(&bin)?;
        fs::write(
            app.join("Contents/Info.plist"),
            r#"<?xml version="1.0"?><plist version="1.0"><dict><key>CFBundleExecutable</key><string>native.exe</string></dict></plist>"#,
        )?;
        let home = d.path().join("lib");
        let dmg = d.path().join("example.dmg");
        ensure!(
            Command::new("/usr/bin/hdiutil")
                .args(["create", "-quiet", "-format", "UDZO", "-srcfolder"])
                .arg(&files)
                .arg(&dmg)
                .status()?
                .success(),
            "Creating fixture disk image failed"
        );
        assert_eq!(engine_picker::entries(&files, false)?, vec![app.clone()]);
        assert_eq!(engine_picker::entries(&app, false)?, vec![app.clone()]);
        assert_eq!(engine_picker::entries(&dmg, false)?, vec![dmg.clone()]);
        let mounted = import(&home, &dmg, &dmg, &[], Path::new(""), false)?;
        let direct = import(&home, &app, &app, &[], Path::new(""), false)?;
        assert_eq!(mounted.exe, direct.exe);
        assert!(direct.exe.is_file());
        Ok(())
    }
    #[test]
    #[ignore = "isolated vault"]
    fn encrypted_restore_shares_cloud_build_but_isolates_installations() -> Result<()> {
        ensure!(
            std::env::var("LK_DISPOSABLE").as_deref() == Ok("yes"),
            "Isolated fixture required"
        );
        let t = tempfile::tempdir()?;
        let home = t.path().join("library");
        let p = fixture(t.path())?;
        let e = import(&home, &p, &p, &[], Path::new(""), false)?;
        let mut games = vec![];
        for name in ["One", "Two"] {
            let data = t.path().join(name);
            fs::create_dir(&data)?;
            fs::write(data.join("level"), name)?;
            let mut g = Game {
                title: name.into(),
                data,
                ..Default::default()
            };
            e.link(&mut g);
            g.engines[0].runner.bottle = "local only".into();
            games.push(g);
        }
        let v = Vault {
            bin: "rclone".into(),
            name: "testcrypt".into(),
        };
        let key = recovery::capture(&v, &home, games)?;
        let restored = recovery::restore(&v, &key, &t.path().join("fresh"), false)?;
        assert_eq!(restored.len(), 2);
        let first = &restored[0].engines[0].exe;
        let second = &restored[1].engines[0].exe;
        assert_ne!(first, second);
        assert!(owned::belongs(&restored[0], first) && owned::belongs(&restored[1], second));
        assert_eq!(
            first.parent().unwrap().file_name(),
            second.parent().unwrap().file_name()
        );
        assert_eq!(fs::read(first)?, fs::read(second)?);
        assert!(restored.iter().all(Game::ready));
        let original = fs::read(second)?;
        fs::write(first, b"updated")?;
        assert_eq!(fs::read(second)?, original);
        assert!(restored[0].engines[0].runner.bottle.is_empty());
        assert!(restored[1].ready());
        Ok(())
    }
}
