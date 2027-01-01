use super::*;

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Engine {
    pub shared_id: String,
    pub runner: arch::Runner,
    pub receipt: market::Receipt,
    pub package_root: PathBuf,
    pub saves: saves::Profile,
    pub rule: String,
    pub name: String,
    pub exe: PathBuf,
    pub arguments: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub environment: String,
    pub archive: PathBuf,
    pub mode: Mode,
}
pub(crate) use ludokeep::journal::LaunchMode as Mode;
pub(crate) fn mode_label(mode: Mode) -> &'static str {
    match mode {
        Mode::Data => "Run in data folder",
        Mode::Executable => "Run beside engine",
        Mode::Modern => "sa_modern",
        Mode::External => "Standalone app",
    }
}
#[derive(Default)]
pub struct Manager {
    pub game: usize,
    pub index: usize,
    pub draft: Engine,
    pub package: PathBuf,
    pub copy: bool,
    pub error: String,
}
pub(crate) fn disc(p: &Path) -> bool {
    p.extension().is_some_and(|x| x.eq_ignore_ascii_case("iso"))
}
pub(crate) fn available(p: &Path) -> bool {
    if disc(p) {
        p.is_absolute()
            && p.symlink_metadata()
                .is_ok_and(|m| m.is_file() && m.len() > 0)
    } else {
        p.is_dir()
    }
}
pub(crate) fn pick_disc() -> Option<PathBuf> {
    rfd::FileDialog::new()
        .add_filter("Disc image", &["iso", "ISO"])
        .pick_file()
        .filter(|p| disc(p))
}
impl Game {
    pub(crate) fn from_disc(data: PathBuf) -> Self {
        let stem = data.file_stem().unwrap_or_default().to_string_lossy();
        let title = stem
            .split(" [")
            .next()
            .unwrap_or_default()
            .trim()
            .to_owned();
        Self {
            title,
            data,
            ..Default::default()
        }
    }
    pub(crate) fn link_disc_engine(&mut self, exe: PathBuf) {
        let name = exe
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        self.engines = vec![Engine {
            exe,
            name,
            mode: Mode::Executable,
            ..Default::default()
        }];
        self.active = 1;
    }

    pub(crate) fn primary_path(&self) -> &Path {
        if self.data.as_os_str().is_empty() {
            &self.launch
        } else {
            &self.data
        }
    }
    pub(crate) fn standalone_app(&self) -> bool {
        self.data.as_os_str().is_empty() && arch::app_path(&self.launch)
    }
    pub(crate) fn mac_game(&self) -> bool {
        cfg!(target_os = "macos")
            && arch::app_path(&self.launch)
            && (!self.launch.exists() || arch::native(&arch::target(&self.launch)))
    }
    pub(crate) fn simple_mac_game(&self) -> bool {
        self.active == 0 && self.engines.is_empty() && self.mac_game()
    }
    pub(crate) fn detect_app(&mut self) {
        if !cfg!(target_os = "macos")
            || !self.launch.as_os_str().is_empty()
            || self.data.as_os_str().is_empty()
        {
            return;
        }
        if arch::app_path(&self.data) && arch::native(&arch::target(&self.data)) {
            self.launch = std::mem::take(&mut self.data);
            if self.title
                == self
                    .launch
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
            {
                self.title = self
                    .launch
                    .file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
            }
        } else if let Some(app) = arch::folder_app(&self.data) {
            self.launch = app;
        }
    }
    pub fn ready(&self) -> bool {
        if self.active == 0 {
            return !disc(&self.data) && arch::native(&arch::target(&self.launch));
        }
        (available(&self.data) || self.standalone_app() && self.launch.is_dir())
            && self.engines.get(self.active - 1).is_some_and(|e| {
                e.runnable()
                    && (!disc(&self.data) || matches!(e.mode, Mode::Data | Mode::Executable))
            })
    }
    pub fn select_engine(&self, i: usize) -> Manager {
        Manager {
            game: i,
            index: self.active,
            draft: self
                .engines
                .get(self.active.wrapping_sub(1))
                .cloned()
                .unwrap_or_default(),
            ..Default::default()
        }
    }
    pub fn launch_child(&self) -> Result<(std::process::Child, Option<tempfile::TempDir>)> {
        if self.active == 0 {
            ensure!(!disc(&self.data), "Choose an engine for this disc image");
            return Ok((play(&self.launch)?, None));
        }
        let engine = self
            .engines
            .get(self.active - 1)
            .context("Choose an engine")?;
        let mut configured = engine.clone();
        if engine.arguments.contains("{mod}") {
            ensure!(
                !matches!(engine.mode, Mode::External),
                "External launchers manage their own mods"
            );
            configured.arguments = self.mod_library.expand(&engine.name, &engine.arguments)?;
        }
        let (mut cmd, session) = configured.prepare(self.primary_path())?;
        Ok((cmd.spawn().context("Engine failed to start")?, session))
    }
}
pub fn detected(dir: &Path) -> Option<Game> {
    let root = dir.join("LudoKeep Library");
    let data = root.join("Games/San Andreas");
    let sp = root.join("Engines/sa_modern.app/Contents/MacOS/gtasa-pc");
    let mp = dir.join("SA-MP.app");
    if !cfg!(target_os = "macos") || !data.join("models/gta3.img").is_file() || !sp.is_file() {
        return None;
    }
    let available = installed(&mp);
    let mut game = Game {
        title: "GTA San Andreas".into(),
        data,
        active: 1,
        art: root.join("Los Santos.png"),
        engines: vec![
            Engine {
                name: "sa_modern  ·  Single player".into(),
                exe: sp,
                mode: Mode::Modern,
                ..Default::default()
            },
            Engine {
                name: "ReSAMP R5  ·  Multiplayer".into(),
                exe: mp,
                mode: Mode::External,
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    if !available {
        game.engines.pop();
    }
    Some(game)
}
impl Engine {
    pub(crate) fn launch_slot(&self) -> ludokeep::journal::Asset {
        use ludokeep::journal::Asset;
        if self.shared_id.is_empty() {
            Asset::Engine(self.name.clone())
        } else {
            Asset::Runtime(self.shared_id.clone())
        }
    }
    pub(crate) fn portable(&self) -> Option<ludokeep::journal::LaunchSettings> {
        let settings = ludokeep::journal::LaunchSettings {
            arguments: self.arguments.clone(),
            environment: self.environment.clone(),
            beside_engine: self.mode == Mode::Executable,
            config: Some(ludokeep::journal::EngineConfig {
                mode: self.mode,
                rule: self.rule.clone(),
                saves: self.saves.portable_settings(),
            }),
        };
        settings.validate().ok().map(|_| settings)
    }

    pub(crate) fn apply_portable(&mut self, value: &ludokeep::journal::LaunchSettings) {
        if value.validate().is_err() {
            return;
        }
        if let Some(config) = &value.config {
            let scope_changed = self.mode != config.mode || self.rule != config.rule;
            self.mode = config.mode;
            self.rule.clone_from(&config.rule);
            self.saves.apply_settings(&config.saves, scope_changed);
        } else if matches!(self.mode, Mode::Data | Mode::Executable) {
            // Legacy records never carried a save profile or a specialized mode.
            self.mode = if value.beside_engine {
                Mode::Executable
            } else {
                Mode::Data
            };
        } else {
            return;
        }
        self.arguments.clone_from(&value.arguments);
        self.environment.clone_from(&value.environment);
    }
    pub(crate) fn uses_save_path(&self) -> bool {
        self.arguments.contains("{saves}")
            || self
                .environment
                .lines()
                .any(|line| matches!(line, "GLUE5_SAVE_DIR={saves}" | "REVC_SAVE_DIR={saves}"))
    }
    fn overrides(&self, data: &Path) -> Result<Vec<(&str, String)>> {
        ludokeep::journal::LaunchSettings {
            arguments: String::new(),
            environment: self.environment.clone(),
            beside_engine: false,
            config: None,
        }
        .validate()?;
        self.environment
            .lines()
            .filter(|s| !s.is_empty())
            .map(|line| {
                let (name, value) = line.split_once('=').context("Use NAME=value")?;
                let resolved = match value {
                    "{saves}" => {
                        let dir = self.saves.folder();
                        ensure!(
                            dir.is_absolute() && dir.is_dir() && dir.parent().is_some(),
                            "Choose the local save folder first."
                        );
                        let text = dir.to_str().context("Use UTF-8 paths")?;
                        ensure!(
                            name != "REVC_SAVE_DIR" || text.len() <= 200,
                            "Choose a shorter reVC save path (up to 200 bytes)."
                        );
                        text.to_owned()
                    }
                    "{data}" => data.to_str().context("Use UTF-8 paths")?.to_owned(),
                    _ => value.to_owned(),
                };
                Ok((name, resolved))
            })
            .collect()
    }
    fn prepare(&self, data: &Path) -> Result<(Command, Option<tempfile::TempDir>)> {
        ensure!(
            data.is_absolute() && available(data),
            "Choose a game folder or nonempty ISO under Edit."
        );
        ensure!(
            installed(&self.exe),
            "Engine missing. Check Engines → Add engine."
        );
        let image = disc(data);
        ensure!(
            !image || matches!(self.mode, Mode::Data | Mode::Executable),
            "Use an engine that accepts an ISO path"
        );
        if self.arguments.contains("{saves}") {
            let folder = self.saves.folder();
            ensure!(
                folder.is_absolute() && folder.is_dir(),
                "Choose the local save folder first."
            );
        }
        let prepend = image && !self.arguments.contains("{data}");
        let exe = arch::executable(&self.exe)?;
        let target = arch::probe(&exe)?;
        #[cfg(windows)]
        ensure!(
            exe.extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("exe")),
            "Choose an .exe file"
        );
        #[cfg(target_os = "macos")]
        if self.receipt.release.is_some() && arch::native(&target) {
            let app = exe
                .ancestors()
                .find(|p| p.extension().is_some_and(|s| s == "app"))
                .context("Missing Mac app")?;
            let mut command = Command::new("/usr/bin/open");
            command.args(["-W", "-n"]);
            for (key, value) in self.overrides(data)? {
                command.arg("--env").arg(format!("{key}={value}"));
            }
            command.arg(app).arg("--args");
            if prepend {
                command.arg(data);
            }

            for arg in self.arguments.lines().filter(|s| !s.is_empty()) {
                command.arg(
                    arg.replace("{data}", data.to_str().context("Use UTF-8 paths")?)
                        .replace(
                            "{saves}",
                            self.saves.folder().to_str().context("Use UTF-8 paths")?,
                        ),
                );
            }
            return Ok((command, None));
        }
        let mut cmd = if arch::native(&target) {
            Command::new(&exe)
        } else {
            self.runner.command(&exe, &target)?
        };
        cmd.envs(self.overrides(data)?);
        let parent = exe.parent().context("Invalid engine path")?;
        #[allow(unused_mut)]
        let mut session = None;
        cmd.current_dir(if image { parent } else { data });
        if prepend {
            cmd.arg(data);
        }
        match self.mode {
            Mode::Data => {}
            Mode::Executable => {
                cmd.current_dir(parent);
            }
            Mode::Modern => {
                for (k, _) in std::env::vars_os() {
                    if k.to_string_lossy().starts_with("SA_") {
                        cmd.env_remove(k);
                    }
                }
                #[cfg(target_os = "macos")]
                {
                    session = modern::view(data)?;
                }
                let view = session.as_ref().map_or(data, tempfile::TempDir::path);
                cmd.arg("--data").arg(view).env("GTASA_PORT_SELECT", "skip");
                if let Some(d) = dirs::data_local_dir() {
                    let folder = self.saves.folder();
                    cmd.env(
                        "GTASA_USER_DIR",
                        if folder.is_absolute() && folder.is_dir() {
                            folder
                        } else {
                            d.join("gtasa-pc")
                        },
                    );
                }
            }
            Mode::External => {
                #[cfg(target_os = "macos")]
                if portable::browser(&self.exe) {
                    cmd.env("LUDOKEEP_GAME_DATA", data);
                }
                ensure!(
                    !self.exe.ends_with("ReSAMP.app/Contents/MacOS/gta_sa"),
                    "Link the standalone SA-MP app first."
                );
                cmd.current_dir(parent);
            }
        }
        for arg in self.arguments.lines().filter(|a| !a.is_empty()) {
            let mut value = arg.replace("{data}", data.to_str().context("Use UTF-8 paths")?);
            if arg.contains("{saves}") {
                let folder = self.saves.folder();
                ensure!(
                    folder.is_absolute() && folder.is_dir(),
                    "Choose the local save folder first."
                );
                value = value.replace("{saves}", folder.to_str().context("Use UTF-8 paths")?);
            }
            cmd.arg(value);
        }
        Ok((cmd, session))
    }
}
// Never follow directory links into unrelated data, or merge two engine versions.
fn copy_tree(source: &Path, to: &Path) -> Result<()> {
    let meta = source.symlink_metadata()?;
    ensure!(
        !meta.is_symlink(),
        "Linked files are not supported here. Use Link instead."
    );
    if meta.is_dir() {
        fs::create_dir(to)?;
        for f in fs::read_dir(source)? {
            let f = f?;
            copy_tree(&f.path(), &to.join(f.file_name()))?
        }
    } else {
        ensure!(meta.is_file(), "Expected ordinary files");
        fs::copy(source, to)?;
    }
    Ok(())
}
pub(crate) fn install(
    root: &Path,
    source: &Path,
    exe: &Path,
    data: &Path,
) -> Result<(PathBuf, tempfile::TempDir)> {
    let source = source.canonicalize()?;
    let exe = exe.canonicalize()?;
    let rel = exe
        .strip_prefix(&source)
        .context("Pick an executable inside the package.")?;
    ensure!(
        source.is_dir() && installed(&exe),
        "Select an unpacked engine folder and executable."
    );
    if let Ok(game) = data.canonicalize() {
        ensure!(
            !game.starts_with(&source) && !source.starts_with(&game),
            "Choose an engine-only folder separate from the game data."
        )
    }
    fs::create_dir_all(root)?;
    ensure!(
        !root.canonicalize()?.starts_with(&source),
        "Engine folder contains the installation directory."
    );
    let tmp = tempfile::Builder::new()
        .prefix("engine-")
        .tempdir_in(root)?;
    let dest = tmp
        .path()
        .join(source.file_name().context("Select an engine folder")?);
    #[cfg(target_os = "macos")]
    if source.extension().is_some_and(|e| e == "app") {
        ensure!(
            Command::new("/usr/bin/ditto")
                .arg(&source)
                .arg(&dest)
                .status()?
                .success(),
            "App copy failed"
        );
    } else {
        copy_tree(&source, &dest)?;
    }
    #[cfg(not(target_os = "macos"))]
    copy_tree(&source, &dest)?;
    let target = if rel.as_os_str().is_empty() {
        dest
    } else {
        dest.join(rel)
    };
    ensure!(installed(&target), "Executable missing after installation");
    Ok((target, tmp))
}
impl App {
    pub fn manager(&mut self, ctx: &Context) {
        let Some(mut m) = self.manager.take() else {
            return;
        };
        if self.cloud.engaged() {
            self.notice = "Finish the current session before changing engines.".into();
            return;
        }
        if self.view.game == Some((m.game, cinema::Page::Engines)) && self.tab < 4 {
            self.manager = Some(m);
            return;
        }
        let modal = cinema::popup("engine-manager")
            .show(ctx, |ui| self.engine_form(ui, ctx, &mut m, false));
        if !modal.inner && !modal.should_close() {
            self.manager = Some(m);
        }
    }
    pub(crate) fn engine_form(
        &mut self,
        ui: &mut Ui,
        ctx: &Context,
        m: &mut Manager,
        inline: bool,
    ) -> bool {
        let g = &mut self.db.games[m.game];
        let mut close = false;
        let mut upload = false;
        let mut dirty = false;
        ui.scope(|ui| {
            engine_fields(ui, ctx, g, m, self.db.show_foreign, inline);
            if self.db.show_foreign {
                shared::runner_fields(ui, &mut m.draft);
            }
            if matches!(m.draft.mode, Mode::Executable | Mode::Data) {
                let list = &self.rules.book.rules.engine;
                ComboBox::from_label("Save compatibility")
                    .selected_text(
                        list.iter()
                            .find(|r| r.id == m.draft.rule)
                            .map_or("Separate saves", |r| &r.name),
                    )
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut m.draft.rule, String::new(), "Separate saves");
                        for r in list.iter().filter(|r| !r.saves.server_managed) {
                            ui.selectable_value(
                                &mut m.draft.rule,
                                r.id.clone(),
                                format!("{}  ·  {}", r.name, r.saves.group()),
                            );
                        }
                    });
            } else if m.draft.mode == Mode::Modern {
                m.draft.rule = "sa-modern".into();
            }

            if !m.error.is_empty() {
                ui.colored_label(Color32::LIGHT_RED, &m.error);
            }
            ui.horizontal_wrapped(|ui| {
                let valid = !m.draft.name.trim().is_empty()
                    && m.draft.visible(self.db.show_foreign)
                    && m.draft.runnable()
                    && m.draft.overrides(Path::new("data")).is_ok();
                let copy = m.copy;
                let action = if copy {
                    "Install & use"
                } else if m.index == 0 {
                    "Link & use"
                } else {
                    "Save & use"
                };
                if ui
                    .add_enabled(
                        valid && (!copy || m.package.is_dir()),
                        cinema::primary(action),
                    )
                    .clicked()
                {
                    if g.engines
                        .iter()
                        .enumerate()
                        .any(|(i, e)| e.name == m.draft.name && (i + 1 != m.index || copy))
                    {
                        m.error = "Give each version a unique name.".into();
                        return;
                    }
                    if copy {
                        match install(
                            &self.path.parent().unwrap().join("Engines"),
                            &m.package,
                            &m.draft.exe,
                            g.primary_path(),
                        ) {
                            Ok((exe, tmp)) => {
                                m.draft.package_root = fs::read_dir(tmp.path())
                                    .ok()
                                    .and_then(|mut it| it.next()?.ok())
                                    .map(|e| e.path())
                                    .unwrap_or_default();
                                m.draft.exe = exe;
                                let _ = tmp.keep();
                                m.index = 0;
                            }
                            Err(e) => {
                                m.error = e.to_string();
                                return;
                            }
                        }
                    }
                    if m.index == 0
                        || g.engines.get(m.index - 1).is_some_and(|e| {
                            e.mode != m.draft.mode || e.rule != m.draft.rule || e.exe != m.draft.exe
                        })
                    {
                        m.draft.receipt = Default::default();
                        let opted_out = m.index != 0
                            && !m.draft.saves.enabled
                            && m.draft.saves != saves::Profile::default();
                        let key = std::mem::take(&mut m.draft.saves.key);
                        m.draft.saves = Default::default();
                        if opted_out {
                            m.draft.saves.key = key;
                            m.draft.saves.minutes = 5;
                        }
                    }
                    if m.index == 0 {
                        g.engines.push(m.draft.clone());
                        m.index = g.engines.len()
                    } else {
                        g.engines[m.index - 1] = m.draft.clone()
                    }
                    g.active = m.index;
                    upload = true;
                    dirty = true;
                    close = true;
                }
                if m.index > 0
                    && ui
                        .button("Unlink")
                        .on_hover_text("Keeps installed files")
                        .clicked()
                {
                    g.engines.remove(m.index - 1);
                    g.skip_auto_engine = true;
                    g.active = g
                        .engines
                        .iter()
                        .position(|e| e.visible(false))
                        .map_or(0, |i| i + 1);
                    dirty = true;
                    close = true;
                }
                if ui.button("Cancel").clicked() {
                    close = true
                }
            });
        });
        if upload {
            self.db.index_engines();
            self.enqueue_engine(m.game);
        }
        if dirty {
            self.cloud = Default::default();
            self.save()
        }
        close
    }
}

fn engine_fields(
    ui: &mut Ui,
    ctx: &Context,
    g: &Game,
    m: &mut Manager,
    foreign: bool,
    inline: bool,
) {
    if !inline {
        ui.set_width(500.);
        ui.label(RichText::new(g.title.to_uppercase()).size(12.).color(LIME));
        ui.heading("Engine settings");
        ui.label(
            RichText::new(format!(
                "Shared data    /    {}",
                g.primary_path()
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
            ))
            .color(MUTED),
        )
        .on_hover_text(g.primary_path().display().to_string());
        ui.add_space(4.);
        let mut sel = m.index;
        ui.horizontal(|ui| {
            ComboBox::from_id_salt("versions")
                .width(300.)
                .selected_text(if sel == 0 {
                    "New engine"
                } else {
                    &g.engines[sel - 1].name
                })
                .show_ui(ui, |ui| {
                    for (j, e) in g.engines.iter().enumerate() {
                        if !e.visible(foreign) {
                            continue;
                        }
                        ui.selectable_value(&mut sel, j + 1, &e.name);
                    }
                });
        });
        if sel != m.index {
            *m = Manager {
                game: m.game,
                index: sel,
                draft: g
                    .engines
                    .get(sel.wrapping_sub(1))
                    .cloned()
                    .unwrap_or_default(),
                ..Default::default()
            };
        }
        ui.separator();
    }
    let mut fields = |ui: &mut Ui| {
        ui.label(RichText::new("Engine name and version").color(MUTED));
        ui.add(
            TextEdit::singleline(&mut m.draft.name)
                .margin(Margin::symmetric(11, 9))
                .hint_text("Example: OpenMW 0.49")
                .desired_width(ui.available_width() - 26.)
                .char_limit(55),
        );
        if m.index == 0 && m.draft.shared_id.is_empty() {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut m.copy, false, "Link existing");
                ui.selectable_value(&mut m.copy, true, "Install a copy");
            });
            ui.label(
                RichText::new(if m.copy {
                    "Choose the unpacked engine folder and its executable."
                } else {
                    "The engine stays in its current location."
                })
                .color(MUTED),
            );
        }
        if m.draft.shared_id.is_empty() {
            ui.push_id("executable", |ui| {
                field(ui, "Engine executable or Mac app", &mut m.draft.exe, &[])
            });
        }
        if m.copy {
            ui.horizontal_wrapped(|ui| {
                if ui.button("Package folder…").clicked()
                    && let Some(p) = rfd::FileDialog::new().pick_folder()
                {
                    m.package = p;
                }
                #[cfg(target_os = "macos")]
                if m.draft.exe.is_dir() && ui.button("Use this app").clicked() {
                    m.package = m.draft.exe.clone();
                }
                if m.package.is_dir() {
                    ui.label(m.package.file_name().unwrap_or_default().to_string_lossy());
                }
            });
        }
        ui.horizontal(|ui| {
            if disc(&g.data) {
                m.draft.mode = Mode::Executable;
                ui.label(
                    "Runs beside the engine. The ISO is the first argument unless you use {data}.",
                );
                return;
            }
            ui.label(RichText::new("Launch mode").color(MUTED));
            ComboBox::from_id_salt("mode")
                .width(240.)
                .selected_text(mode_label(m.draft.mode))
                .show_ui(ui, |ui| {
                    for mode in [Mode::Data, Mode::Executable, Mode::Modern, Mode::External] {
                        ui.selectable_value(&mut m.draft.mode, mode, mode_label(mode));
                    }
                });
        });
        if m.draft.mode == Mode::External {
            ui.label("The standalone application manages its own progress.");
        }
        CollapsingHeader::new("Launch arguments")
            .default_open(inline)
            .show(ui, |ui| {
                ui.label("One per line. Use {data} and {saves} for paths.");
                if m.draft.mode != Mode::External {
                    ui.label("Lines with {mod} repeat for each enabled mod in profile order.");
                }
                ui.add(
                    TextEdit::multiline(&mut m.draft.arguments)
                        .margin(9.)
                        .desired_rows(4)
                        .desired_width(ui.available_width() - 22.),
                );
            });
        ui.collapsing("Environment variables", |ui| {
                ui.label("One NAME=value per line. Glue 5 accepts GLUE5_GAME_DIR={data} and GLUE5_SAVE_DIR={saves}. Do not enter secrets.");
                ui.add(TextEdit::multiline(&mut m.draft.environment)
                    .desired_rows(2).desired_width(ui.available_width()-22.));
                if let Err(e) = m.draft.overrides(Path::new("data")) {
                    ui.colored_label(Color32::LIGHT_RED,e.to_string());
                }
            });
        if m.draft.portable().is_none() {
            ui.colored_label(MUTED,"Unsupported options keep this configuration local. Recovery points still include launch arguments.");
        }
        ui.collapsing("Engine backup", |ui| {
            field(
                ui,
                "Separate archive",
                &mut m.draft.archive,
                &["zip", "dmg", "7z", "tar", "gz", "zst", "iso"],
            )
        });
    };
    if inline {
        fields(ui);
    } else {
        ScrollArea::vertical()
            .id_salt("eng-form")
            .max_height((ctx.screen_rect().height() - 320.).max(225.))
            .show(ui, |ui| {
                ui.set_min_width(470.);
                fields(ui);
            });
    }
    ui.separator();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn portable_configuration_all_modes() -> Result<()> {
        for mode in [Mode::Data, Mode::Executable, Mode::Modern, Mode::External] {
            let mut e = Engine {
                mode,
                rule: "sa-modern".into(),
                arguments: "--save-dir\n{saves}".into(),
                environment: "SDL_RENDER_VSYNC=1".into(),
                saves: saves::Profile {
                    key: "game-1".into(),
                    custom: false,
                    enabled: true,
                    group: "gtasa-pc-v1".into(),
                    minutes: 5,
                    slots: true,
                    include: vec!["GTASAsf*.b".into()],
                    exclude: vec!["*.tmp".into()],
                    approved_remote: "private-vault".into(),
                    folders: std::array::from_fn(|_| "/private/device".into()),
                },
                ..Default::default()
            };
            let portable = e.portable().unwrap();
            let bytes = serde_json::to_string(&portable)?;
            assert!(
                !bytes.contains("private")
                    && !bytes.contains("folders")
                    && !bytes.contains("approved_remote")
            );
            let mut restored = Engine::default();
            restored.apply_portable(&serde_json::from_str(&bytes)?);
            assert_eq!(restored.portable().unwrap(), portable);
            assert!(
                restored.saves.folder().as_os_str().is_empty()
                    && restored.saves.approved_remote.is_empty()
            );
            restored.saves.folders[saves::PLATFORM] = "/this/mac".into();
            restored.saves.approved_remote = "local".into();
            e.saves.minutes = 10;
            restored.apply_portable(&e.portable().unwrap());
            assert_eq!(restored.saves.minutes, 10);
            assert_eq!(restored.saves.approved_remote, "local");
            e.saves.include.clear();
            restored.apply_portable(&e.portable().unwrap());
            assert!(restored.saves.approved_remote.is_empty());
            assert_eq!(restored.saves.folder(), Path::new("/this/mac"));
            e.saves.exclude = vec!["../unsafe".into()];
            assert!(e.portable().is_none());
            e.saves.exclude.clear();
            e.environment = "API_KEY=secret".into();
            assert!(e.portable().is_none());
        }
        Ok(())
    }
    #[test]
    fn legacy_settings_keep_save_binding_and_specialized_mode() -> Result<()> {
        let raw = r#"{"arguments":"--fullscreen","environment":"","beside_engine":true}"#;
        let old: ludokeep::journal::LaunchSettings = serde_json::from_str(raw)?;
        assert_eq!(serde_json::to_string(&old)?, raw);
        let mut e = Engine {
            mode: Mode::Modern,
            ..Default::default()
        };
        e.saves.key = "prior".into();
        e.apply_portable(&old);
        assert_eq!(e.mode, Mode::Modern);
        e.mode = Mode::Data;
        e.apply_portable(&old);
        assert_eq!(e.mode, Mode::Executable);
        assert_eq!(e.saves.key, "prior");
        assert_eq!(e.arguments, "--fullscreen");
        Ok(())
    }
    #[test]
    fn portable_save_environment_resolves_only_local_folders() -> Result<()> {
        let root = tempfile::tempdir()?;
        let dir = root.path().join("Managed Saves");
        fs::create_dir(&dir)?;
        for name in ["GLUE5_SAVE_DIR", "REVC_SAVE_DIR"] {
            let mut e = Engine {
                exe: std::env::current_exe()?,
                mode: Mode::Data,
                environment: format!("GLUE5_GAME_DIR={{data}}\n{name}={{saves}}"),
                ..Default::default()
            };
            assert!(e.prepare(root.path()).is_err());
            e.saves.folders[saves::PLATFORM] = dir.display().to_string();
            let (cmd, _) = e.prepare(root.path())?;
            assert!(
                cmd.get_envs()
                    .any(|(k, v)| k == name && v == Some(dir.as_os_str()))
            );
            assert!(
                cmd.get_envs()
                    .any(|(k, v)| k == "GLUE5_GAME_DIR" && v == Some(root.path().as_os_str()))
            );
            assert!(e.portable().is_some());
            e.environment = format!("{name}=/tmp/unsafe");
            assert!(e.portable().is_none() && e.prepare(root.path()).is_err());
        }
        Ok(())
    }
    #[test]
    fn standalone_receives_arguments_and_overrides() -> Result<()> {
        let root = tempfile::tempdir()?;
        let e = Engine {
            exe: std::env::current_exe()?,
            mode: Mode::External,
            arguments: "--data\n{data}\n--fullscreen".into(),
            environment: "SDL_RENDER_VSYNC=1".into(),
            ..Default::default()
        };
        let (cmd, _) = e.prepare(root.path())?;
        assert_eq!(cmd.get_args().nth(1), Some(root.path().as_os_str()));
        assert!(
            cmd.get_envs()
                .any(|(k, v)| k == "SDL_RENDER_VSYNC" && v == Some(std::ffi::OsStr::new("1")))
        );
        Ok(())
    }
    #[test]
    #[cfg(unix)]
    fn iso_launch_real_process() -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir()?;
        let root = t.path().canonicalize()?;
        let dir = root.join("Game data");
        fs::create_dir(&dir)?;
        let image = dir.join("A & B [NTSC] $HOME.iso");
        fs::write(&image, b"example")?;
        let player = root.join("Test Player");
        fs::write(
            &player,
            r#"#!/bin/sh
test "$#" = 1 || exit 2
printf '%s' "$1" > received
"#,
        )?;
        fs::set_permissions(&player, fs::Permissions::from_mode(0o700))?;
        let mut game = Game::from_disc(image.clone());
        game.link_disc_engine(player);
        assert!(game.launch_child()?.0.wait()?.success());
        assert_eq!(
            fs::read_to_string(root.join("received"))?,
            image.to_string_lossy()
        );
        Ok(())
    }
    #[test]
    fn iso_launch_and_scope() -> Result<()> {
        let t = tempfile::tempdir()?;
        let root = t.path().canonicalize()?;
        let disc = root.join("My Game [NTSC] [DVD-5].IsO");
        fs::write(&disc, b"sample")?;
        let mut game = Game::from_disc(disc.clone());
        assert_eq!(game.title, "My Game");
        assert!(!game.ready() && game.launch_child().is_err());
        game.link_disc_engine(std::env::current_exe()?);
        assert!(game.ready());
        let e = &mut game.engines[0];
        let (cmd, _) = e.prepare(&disc)?;
        assert_eq!(cmd.get_args().collect::<Vec<_>>(), [disc.as_os_str()]);
        assert_eq!(cmd.get_current_dir(), e.exe.parent());
        e.arguments = "--image\n{data}\n--fullscreen".into();
        let (cmd, _) = e.prepare(&disc)?;
        assert_eq!(cmd.get_args().count(), 3);
        assert_eq!(cmd.get_args().nth(1), Some(disc.as_os_str()));
        e.mode = Mode::Modern;
        assert!(e.prepare(&disc).is_err());
        e.mode = Mode::Data;
        let other = root.join("other.img");
        fs::write(&other, b"private")?;
        assert!(e.prepare(&other).is_err());
        fs::write(&disc, b"")?;
        assert!(!game.ready());
        fs::remove_file(&disc)?;
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&other, &disc)?;
            assert!(!game.ready());
            fs::remove_file(&disc)?;
        }
        fs::create_dir(&disc)?;
        assert!(!game.ready());
        assert!(
            !collection_ui::sources(&game, "test")
                .iter()
                .any(|s| s.kind == collection::Kind::Data)
        );
        Ok(())
    }
    #[test]
    fn installs_are_isolated() -> Result<()> {
        let root = tempfile::tempdir()?;
        let dir = root.path();
        let data = dir.join("My Data");
        let pkg = dir.join("pkg");
        let base = dir.join("installed");
        fs::create_dir(&data)?;
        fs::create_dir(&pkg)?;
        fs::write(data.join("assets"), b"game")?;
        let exe = pkg.join("engine.exe");
        fs::write(&exe, b"1")?;
        let (a, _one) = install(&base, &pkg, &exe, &data)?;
        fs::write(&exe, b"2")?;
        let (b, _two) = install(&base, &pkg, &exe, &data)?;
        assert_eq!(fs::read(&a)?, b"1");
        assert_eq!(fs::read(&b)?, b"2");
        assert!(install(&base, &data, &data.join("assets"), &data).is_err());
        assert!(install(&base, &pkg, &data.join("assets"), &data).is_err());
        assert_eq!(fs::read(data.join("assets"))?, b"game");
        let mut game = Game {
            data: data.clone(),
            active: 1,
            ..Default::default()
        };
        for file in [a, b] {
            fs::copy(std::env::current_exe()?, &file)?;
            game.engines.push(Engine {
                exe: file,
                arguments: "--assets\n{data}\nname with spaces".into(),
                ..Default::default()
            })
        }
        assert!(game.ready());
        game.active = 2;
        let p = dir.join("library.json");
        Library {
            games: vec![game],
            ..Default::default()
        }
        .save(&p)?;
        let db = Library::load(&p)?;
        let g = &db.games[0];
        assert_eq!(g.active, 2);
        let (cmd, _) = g.engines[g.active - 1].prepare(&data)?;
        assert_eq!(cmd.get_program(), g.engines[1].exe.as_os_str());
        assert_eq!(cmd.get_args().nth(1), Some(data.as_os_str()));
        assert_eq!(cmd.get_args().count(), 3);
        assert_eq!(cmd.get_current_dir(), Some(data.as_path()));
        Ok(())
    }
    #[cfg(unix)]
    #[test]
    fn reject_links() -> Result<()> {
        let d = tempfile::tempdir()?;
        let s = d.path().join("link");
        std::os::unix::fs::symlink(d.path(), &s)?;
        assert!(copy_tree(&s, &d.path().join("out")).is_err());
        Ok(())
    }
}
