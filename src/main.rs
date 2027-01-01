#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]
mod arch;
mod asset_scan;
mod assets;
mod cinema;
mod collection;
mod collection_ui;
mod engine_picker;
mod engines;
mod imports;
mod install;
mod key_kit;
mod library_ui;
mod market;
mod market_ui;
mod metadata;
mod migration;
#[cfg(target_os = "macos")]
mod modern;
mod mods;
mod owned;
#[cfg(target_os = "macos")]
mod portable;
mod recovery;
mod recovery_ui;
mod restore;
mod rules;
mod saves;
mod setup;
mod shared;
#[cfg(all(target_os = "macos", feature = "sparkle"))]
mod sparkle;
mod stores;
mod sync_stage;
mod sync_ui;
mod toast;
mod traffic;
mod update_guard;
mod vault;
use anyhow::{Context as _, Result, ensure};
use eframe::egui::*;
use engines::{Engine, Manager};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::mpsc,
    time::Duration,
};
use vault::{Backup, Vault};

fn empty_path(path: &Path) -> bool {
    path.as_os_str().is_empty()
}
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Game {
    #[serde(skip_serializing_if = "String::is_empty")]
    install_id: String,
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    removed_mods: std::collections::BTreeMap<String, String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    sync_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    sync_vault: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    sync_data: String,
    // Device-local consent and an inventory accelerator. Neither is a backup receipt.
    #[serde(skip_serializing_if = "String::is_empty")]
    auto_data_scope: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    data_checked: String,
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    sync_assets: std::collections::BTreeMap<String, String>,
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    previous_engines: std::collections::BTreeMap<String, String>,
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    sync_launch: std::collections::BTreeMap<String, ludokeep::journal::LaunchSettings>,
    #[serde(skip_serializing_if = "empty_path")]
    mods: PathBuf,
    #[serde(default, skip_serializing_if = "mods::LibraryMods::empty")]
    mod_library: mods::LibraryMods,
    #[serde(skip_serializing_if = "String::is_empty")]
    mods_remote: String,
    #[serde(default)]
    skip_auto_engine: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    servers: Option<serde_json::Value>,
    info: metadata::Info,
    history: metadata::History,
    cover: PathBuf,
    saves: saves::Profile,
    title: String,
    launch: PathBuf,
    data: PathBuf,
    engines: Vec<Engine>,
    active: usize,
    archive: PathBuf,
    art: PathBuf,
    favorite: bool,
}
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Library {
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pause_assets: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pause_integrity: bool,
    pool: Vec<Engine>,
    show_foreign: bool,
    imports: Vec<imports::Job>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    restores: Vec<install::queue::Ticket>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    transfer_history: Vec<imports::Completed>,
    receipts: Vec<imports::Receipt>,
    // Older builds wrote online_info=false even for untouched libraries.
    // Store an explicit opt-out separately from that legacy default.
    manual_details: bool,
    list_view: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    collapse_home: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    expand_compact_home: bool,
    package_key: String,
    scanner: PathBuf,
    recovery: recovery_ui::Settings,
    plans: Vec<collection_ui::Plan>,
    feed: rules::Feed,
    per_engine: bool,
    games: Vec<Game>,
    remote: String,
    bin: PathBuf,
}
impl Library {
    fn load(path: &Path) -> Result<Self> {
        if path.try_exists()? {
            let mut db: Self = serde_json::from_slice(&fs::read(path)?)?;
            if !db.per_engine {
                for g in &mut db.games {
                    if let Some(index) = g
                        .engines
                        .iter()
                        .position(|e| e.mode == engines::Mode::Modern)
                        .or_else(|| g.active.checked_sub(1).filter(|_| !g.server()))
                        && let Some(engine) = g.engines.get_mut(index)
                    {
                        engine.saves = std::mem::take(&mut g.saves);
                    }
                }
                db.per_engine = true;
            }
            // Preserve old entries, handing multiplayer off to its separate app.
            if let Some(dir) = std::env::current_exe()?.ancestors().nth(4) {
                let browser = dir.join("SA-MP.app");
                if installed(&browser) {
                    for game in &mut db.games {
                        for engine in &mut game.engines {
                            if engine.mode == engines::Mode::External
                                && engine.exe.ends_with("ReSAMP.app/Contents/MacOS/gta_sa")
                            {
                                engine.exe = browser.clone();
                                engine.arguments.clear();
                            }
                        }
                    }
                }
            }
            return Ok(db);
        }
        let mut l = Self {
            per_engine: true,
            ..Self::default()
        };
        // The private Mac build can sit beside the existing launcher and backup.
        if let Some(dir) = std::env::current_exe()?.ancestors().nth(4)
            && let Some(game) = engines::detected(dir)
        {
            l.games.push(game);
        }
        Ok(l)
    }
    fn save(&self, path: &Path) -> Result<()> {
        let dir = path.parent().context("Missing data directory")?;
        fs::create_dir_all(dir)?;
        let f = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer_pretty(&f, self)?;
        f.as_file().sync_all()?;
        f.persist(path)?;
        Ok(())
    }
    fn bundled_rclone() -> Option<PathBuf> {
        let exe = std::env::current_exe().ok()?;
        let path = exe.with_file_name(format!("rclone{}", std::env::consts::EXE_SUFFIX));
        path.is_file().then_some(path)
    }
    fn vault(&self) -> Vault {
        let bin = if !self.bin.as_os_str().is_empty() {
            self.bin.clone()
        } else if let Some(path) = Self::bundled_rclone() {
            path
        } else {
            #[cfg(target_os = "macos")]
            let shim = dirs::home_dir()
                .map(|h| h.join(".local/share/mise/shims/rclone"))
                .filter(|p| p.is_file());
            #[cfg(not(target_os = "macos"))]
            let shim: Option<PathBuf> = None;
            shim.unwrap_or_else(|| "rclone".into())
        };
        Vault {
            bin,
            name: self.remote.clone(),
        }
    }
}
fn installed(p: &Path) -> bool {
    p.is_absolute()
        && (p.is_file()
            || (cfg!(target_os = "macos")
                && p.is_dir()
                && p.extension().is_some_and(|e| e == "app")))
}
fn play(path: &Path) -> Result<std::process::Child> {
    ensure!(
        arch::native(&arch::probe(path)?),
        "Choose a native engine or configure compatibility under Engines → Add engine"
    );
    ensure!(installed(path), "Game not found. Edit its location first.");
    let mut c = Command::new(path);
    #[cfg(target_os = "macos")]
    if path.is_dir() {
        c = Command::new("/usr/bin/open");
        c.arg("-W").arg(path);
    }
    Ok(c.current_dir(path.parent().context("Invalid path")?)
        .spawn()?)
}
enum Task {
    Asset(Box<assets::Restored>),
    Choices(engine_picker::Choices),
    Shared(Box<Engine>, bool),
    ReplaceEngine(usize, Box<Engine>, Box<Engine>),
    Connected(String, Vec<Backup>, Vec<collection::Snapshot>),
    Engine(Box<market::Ready>),

    Recovery(recovery_ui::Event),
    Evicted,
    Uninstalled(imports::Removal),
    Cleaned(imports::cleanup::Outcome),
    Verified,
    RemovedVersion(String),
    Remotes(Vec<vault::Remote>),
    List(Vec<Backup>, Vec<collection::Snapshot>),
    Component(Box<(collection_ui::Source, collection::Snapshot)>),
    Installed(usize),
    SeparateCopy(PathBuf),
    Uploaded(Backup),
    Restored,
}
struct App {
    closing_for_update: bool,
    organizer: owned::Organizer,
    restore: Option<restore::Wizard>,
    download: Option<install::queue::Worker>,
    live: sync_stage::Live,
    store: stores::Picker,
    transfers: imports::Panel,
    meta: metadata::Service,
    view: library_ui::View,
    market: market_ui::Panel,
    recovery: recovery_ui::Panel,
    rules: rules::Service,
    cloud: sync_ui::Cloud,
    db: Library,
    path: PathBuf,
    tab: usize,
    storage_page: cinema::StoragePage,
    storage_view: cinema::StorageView,
    selected: usize,
    query: String,
    notice: String,
    manager: Option<Manager>,
    engines_ui: cinema::EnginesUi,
    edit: Option<(usize, Game)>,
    tiles: std::collections::HashMap<usize, TextureHandle>,
    covers: std::collections::HashMap<usize, TextureHandle>,
    default: TextureHandle,
    snapshots: Vec<collection::Snapshot>,
    backups: Vec<Backup>,
    remotes: Vec<vault::Remote>,
    setup: Option<setup::Wizard>,
    scanned: bool,
    listed: bool,
    pending: Option<mpsc::Receiver<Result<Task>>>,
    busy: String,
    toast: toast::Toast,
    integrity: collection::integrity::Maintenance,
}
impl App {
    fn save(&mut self) {
        self.default_saves();
        if let Err(e) = self.db.save(&self.path) {
            self.notice = format!("Could not save: {e}")
        } else {
            self.live.changed();
        }
    }
    fn start(&mut self, msg: &str, f: impl FnOnce(Vault) -> Result<Task> + Send + 'static) {
        self.start_scoped(msg, None, f);
    }
    fn start_scoped(
        &mut self,
        msg: &str,
        game: Option<(usize, &str)>,
        f: impl FnOnce(Vault) -> Result<Task> + Send + 'static,
    ) {
        if self.pending.is_some() {
            return;
        }
        let v = self.db.vault();
        let (tx, rx) = mpsc::channel();
        self.pending = Some(rx);
        self.busy = msg.into();
        self.toast.started = Some(std::time::Instant::now());
        self.notice.clear();
        let m = self.transfers.dash.begin(false, msg);
        if let Some((i, component)) = game {
            self.transfers
                .dash
                .describe(&m, i, &self.db, component, msg);
        }
        std::thread::spawn(move || {
            traffic::enter(Some(m));
            let _ = tx.send(f(v));
        });
    }
    fn poll(&mut self, ctx: &Context) {
        let Some(rx) = &self.pending else { return };
        let res = match rx.try_recv() {
            Ok(r) => r,
            Err(mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(150));
                return;
            }
            _ => Err(anyhow::anyhow!("Transfer stopped")),
        };
        self.pending = None;
        self.transfers
            .dash
            .finish(false, res.as_ref().err().map(ToString::to_string));
        self.notice = match res {
            Ok(Task::Asset(item)) => self.finish_asset(*item).unwrap_or_else(|e| e.to_string()),
            Ok(Task::Choices(c)) => {
                self.market.choices = Some(c);
                String::new()
            }
            Ok(Task::ReplaceEngine(i, old, new)) => self
                .replace_engine(i, &old, *new)
                .unwrap_or_else(|e| e.to_string()),
            Ok(Task::Shared(e, upload)) => self.register(*e, upload),
            Ok(Task::Engine(item)) => self
                .market_received(*item)
                .unwrap_or_else(|e| e.to_string()),
            Ok(Task::Recovery(event)) => self
                .recovery_event(event)
                .unwrap_or_else(|e| format!("{e:#}")),
            Ok(Task::Cleaned(result)) => {
                self.cleanup_done(result).unwrap_or_else(|e| e.to_string())
            }
            Ok(Task::Uninstalled(removal)) => self
                .finish_removal(removal)
                .unwrap_or_else(|e| e.to_string()),
            Ok(Task::Evicted) => {
                self.tiles.clear();
                self.covers.clear();
                "Local copy removed. Install again from Cloud library.".into()
            }
            Ok(Task::RemovedVersion(id)) => {
                self.snapshots.retain(|s| s.listed_id != id);
                self.db
                    .receipts
                    .retain(|r| r.id != id || r.source.remote != self.db.remote);
                self.save();
                self.file_projection_changed();
                "Previous engine version removed from cloud.".into()
            }
            Ok(Task::Verified) => "Cloud copy verified by full readback.".into(),
            Ok(Task::Remotes(items)) => {
                self.remotes = items;
                String::new()
            }
            Ok(Task::Component(pair)) => {
                let (source, snapshot) = *pair;
                self.received(source, snapshot);
                return;
            }
            Ok(Task::SeparateCopy(path)) => format!("Verified separate copy at {}", path.display()),
            Ok(Task::Installed(reused)) => format!(
                "Install verified. Reused {reused} blocks. Choose Use in library to link it."
            ),
            Ok(Task::Connected(remote, b, items)) => {
                let old = std::mem::replace(&mut self.db.remote, remote);
                let count = self.db.games.len();
                if old.is_empty() {
                    self.populate_library(&items);
                }
                match self.db.save(&self.path) {
                    Ok(()) => {
                        if self.default_saves() {
                            self.save();
                        }
                        self.snapshots = items;
                        self.backups = b;
                        self.listed = true;
                        format!("Library connected to {}", self.db.remote)
                    }
                    Err(e) => {
                        self.db.games.truncate(count);
                        self.db.remote = old;
                        format!("Could not save library settings. {e}")
                    }
                }
            }
            Ok(Task::List(b, items)) => {
                self.snapshots = items;
                self.listed = true;
                self.backups = b;
                format!(
                    "{} components and {} archives found",
                    self.snapshots.len(),
                    self.backups.len()
                )
            }
            Ok(Task::Uploaded(b)) => {
                if !self.backups.contains(&b) {
                    self.backups.push(b)
                }
                "Backup verified by SHA-256 readback".into()
            }
            Ok(Task::Restored) => {
                "Restored and verified. Open the archive to install the game.".into()
            }
            Err(e) => format!("{e:#}"),
        };
        // Keep the game target until registration or an ambiguous folder is resolved.
        if self.market.direct_import && self.market.choices.is_none() {
            self.close_market();
        }
    }
}
const BG: Color32 = Color32::from_rgb(14, 15, 17);
const PANEL: Color32 = Color32::from_rgb(24, 26, 29);
const INK: Color32 = Color32::from_rgb(246, 244, 232);
const MUTED: Color32 = Color32::from_rgb(167, 172, 176);
const LIME: Color32 = Color32::from_rgb(194, 250, 62);
fn tex(ctx: &Context, img: image::DynamicImage) -> TextureHandle {
    let limit = ctx.input(|i| i.max_texture_side) as u32;
    let img = if img.width().max(img.height()) > limit {
        img.thumbnail(limit, limit)
    } else {
        img
    };
    let img = img.to_rgba8();
    ctx.load_texture(
        "art",
        ColorImage::from_rgba_unmultiplied([img.width() as _, img.height() as _], img.as_raw()),
        TextureOptions::LINEAR,
    )
}
fn load_image(ctx: &Context, path: &Path, width: u32, height: u32) -> Option<TextureHandle> {
    let mut r = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?;
    let mut limit = image::Limits::default();
    limit.max_image_width = Some(8192);
    limit.max_image_height = Some(8192);
    limit.max_alloc = Some(128 << 20);
    r.limits(limit);
    Some(tex(ctx, r.decode().ok()?.thumbnail(width, height)))
}
fn load_art(ctx: &Context, g: &Game) -> Option<TextureHandle> {
    if !g.art.as_os_str().is_empty() {
        return load_image(ctx, &g.art, 1920, 1080);
    }
    // Optional local loading screen from the user's installed game, never distributed.
    let art = g.data.join("models/txd/loadsc2.txd");
    if !art.is_file() || art.metadata().ok()?.len() > 1_000_000 {
        return None;
    }
    let data = fs::read(art).ok()?;
    if data.len() < 131216 || &data[128..136] != b"DXT1\0\x02\0\x02" {
        return None;
    }
    let color = |i: usize| {
        let v = u16::from_le_bytes([data[i], data[i + 1]]) as u32;
        [
            (v >> 11) * 255 / 31,
            ((v >> 5) & 63) * 255 / 63,
            (v & 31) * 255 / 31,
        ]
    };
    let img = image::RgbImage::from_fn(512, 512, |x, y| {
        let i = 144 + ((y / 4 * 128 + x / 4) * 8) as usize;
        let a = color(i);
        let b = color(i + 2);
        let w = [3, 0, 2, 1][((data[i + 4 + (y % 4) as usize] >> (2 * (x % 4))) & 3) as usize];
        image::Rgb(std::array::from_fn(|c| {
            ((a[c] * w + b[c] * (3 - w)) / 3) as u8
        }))
    });
    Some(tex(ctx, image::DynamicImage::ImageRgb8(img)))
}
fn paint_image(p: &Painter, r: Rect, t: &TextureHandle) {
    let k = t.aspect_ratio() / r.aspect_ratio();
    let size = vec2((1. / k).min(1.), k.min(1.));
    p.image(
        t.id(),
        r,
        Rect::from_center_size(
            pos2(0.5, if r.width() > 500. { size.y * 0.5 } else { 0.5 }),
            size,
        ),
        Color32::WHITE,
    );
}
fn fade(p: &Painter, r: Rect, horizontal: bool, a: u8, b: u8) {
    let mut m = Mesh::default();
    let shade = |v| Color32::from_rgba_unmultiplied(14, 15, 17, v);
    for (pos, alpha) in [
        (r.left_top(), a),
        (r.right_top(), if horizontal { b } else { a }),
        (r.right_bottom(), b),
        (r.left_bottom(), if horizontal { a } else { b }),
    ] {
        m.colored_vertex(pos, shade(alpha))
    }
    m.add_triangle(0, 1, 2);
    m.add_triangle(0, 2, 3);
    p.add(m);
}
fn castle(p: &Painter, pos: Pos2, s: f32) {
    for (y, row) in [
        "     ++++   ",
        "     +++    ",
        "     +      ",
        "# # ### # # ",
        "### ### ### ",
        "########### ",
        "# # ### # # ",
        "########### ",
        "####   #### ",
        "####   #### ",
        "####   #### ",
    ]
    .iter()
    .enumerate()
    {
        for (x, c) in row.bytes().enumerate() {
            if c != 32 {
                p.rect_filled(
                    Rect::from_min_size(pos + vec2(x as f32, y as f32) * s, Vec2::splat(s)),
                    0.,
                    if c == 43 { LIME } else { INK },
                );
            }
        }
    }
}
fn field(ui: &mut Ui, label: &str, path: &mut PathBuf, filter: &[&str]) {
    ui.label(RichText::new(label).color(MUTED));
    ui.horizontal(|ui| {
        let chosen = !path.as_os_str().is_empty();
        if ui
            .button(if chosen { "Change…" } else { "Browse…" })
            .clicked()
        {
            let mut dlg = rfd::FileDialog::new();
            if !filter.is_empty() {
                dlg = dlg.add_filter(label, filter);
            }
            if let Some(p) = dlg.pick_file() {
                *path = p;
            }
        }
        if chosen {
            if ui
                .small_button("×")
                .on_hover_text("Clear selection")
                .clicked()
            {
                *path = Default::default();
            }
            ui.add(Label::new(path.file_name().unwrap_or_default().to_string_lossy()).truncate())
                .on_hover_text(path.display().to_string());
        }
    });
}
impl App {
    fn new(ctx: &Context, path: PathBuf, mut db: Library) -> Self {
        cinema::skin(ctx);
        db.index_engines();
        let rules = rules::Service::new(path.parent().unwrap(), &db.feed);
        db.choose_native(&rules.book);
        for g in &mut db.games {
            g.local_info();
            g.steam_art(&rules.book)
        }
        let mut app = Self {
            closing_for_update: false,
            organizer: Default::default(),
            restore: None,
            download: None,
            live: sync_stage::Live::new(&path, &db.remote),
            store: Default::default(),
            transfers: Default::default(),
            meta: Default::default(),
            view: Default::default(),
            market: Default::default(),
            recovery: Default::default(),
            rules,
            cloud: Default::default(),
            db,
            path,
            tab: 0,
            storage_page: Default::default(),
            storage_view: Default::default(),
            selected: 0,
            query: String::new(),
            notice: String::new(),
            manager: None,
            engines_ui: Default::default(),
            edit: None,
            tiles: Default::default(),
            covers: Default::default(),
            default: tex(
                ctx,
                image::load_from_memory(include_bytes!("../keep.png")).unwrap(),
            ),
            snapshots: vec![],
            backups: vec![],
            remotes: vec![],
            setup: None,
            scanned: false,
            listed: false,
            pending: None,
            busy: String::new(),
            toast: Default::default(),
            integrity: Default::default(),
        };
        if app.default_saves() {
            app.save();
        }
        app
    }
    fn add(&mut self) {
        self.store = Default::default();
        self.edit = Some((self.db.games.len(), Game::default()))
    }
    fn editor(&mut self, ctx: &Context) {
        let Some((i, mut g)) = self.edit.take() else {
            return;
        };
        if i >= self.db.games.len() {
            match self.store.dialog(
                ctx,
                &mut g,
                &self.db,
                &self.rules.book,
                &self.default,
                self.cloud.engaged() || self.pending.is_some(),
            ) {
                stores::Decision::Stay => {
                    self.edit = Some((i, g));
                    return;
                }
                stores::Decision::Import => {
                    g.title = g.title.trim().to_string();
                    self.store.matches.apply(&mut g, &self.rules.book);
                    g.local_info();
                    g.steam_art(&self.rules.book);
                    self.view.reset();
                    self.query.clear();
                    self.tab = 0;
                    self.enqueue_import(&g);
                    self.selected = self.db.games.len();
                    self.db.games.push(g);
                    self.db.choose_native(&self.rules.book);
                    self.save();
                }
                stores::Decision::Cancel => {}
            }
            self.store = Default::default();
            return;
        }
        let mut keep = true;
        let response = cinema::popup("editor").show(ctx, |ui| {
            ui.set_width(492.);
            ui.heading("Edit game");
            ui.add_space(10.);
            ScrollArea::vertical()
                .id_salt("editor")
                .max_height(ctx.screen_rect().height() - 264.)
                .show(ui, |ui| {
                    ui.label(RichText::new("Title").color(MUTED));
                    ui.add(
                        TextEdit::singleline(&mut g.title)
                            .desired_width(442.)
                            .margin(Margin::symmetric(11, 9))
                            .char_limit(60),
                    );
                    ui.horizontal(|ui| {
                        if ui.button("ISO…").clicked()
                            && let Some(d) = engines::pick_disc()
                        {
                            g.data = d;
                            g.launch.clear();
                        }
                        if ui.button("Game data folder…").clicked()
                            && let Some(d) = rfd::FileDialog::new().pick_folder()
                        {
                            g.data = d;
                            if g.title.is_empty() {
                                g.title = g
                                    .data
                                    .file_name()
                                    .unwrap_or_default()
                                    .to_string_lossy()
                                    .into()
                            }
                        }
                        ui.add(
                            Label::new(g.data.file_name().unwrap_or_default().to_string_lossy())
                                .truncate(),
                        )
                        .on_hover_text(g.data.display().to_string());
                    });
                    ui.checkbox(
                        &mut g.info.skip_match,
                        "Keep this game’s details and artwork local",
                    );
                    advanced_fields(ui, &mut g, None);
                });
            if !g.data.as_os_str().is_empty() {
                ui.add(
                    Label::new(
                        RichText::new(g.data.display().to_string())
                            .size(12.)
                            .color(MUTED),
                    )
                    .truncate(),
                )
                .on_hover_text(g.data.display().to_string());
            }
            ui.separator();
            ui.add_space(8.);
            ui.horizontal(|ui| {
                let valid = !g.title.trim().is_empty()
                    && !self.cloud.engaged()
                    && (g.data == self.db.games[i].data
                        || !engines::disc(&g.data)
                        || engines::available(&g.data));
                if ui
                    .add_enabled(valid, cinema::primary("Save game"))
                    .clicked()
                {
                    g.title = g.title.trim().to_string();
                    let old = &self.db.games[i];
                    g.track_cleared(old);
                    g.history = old.history.clone();
                    if old.info.steam_id != g.info.steam_id {
                        g.info.steam_match.clear();
                        g.info.wikidata.clear();
                        g.info.wiki_page = 0;
                        g.info.alternate = false;
                    }
                    if old.info.steam_id != g.info.steam_id
                        || (old.title != g.title
                            && g.info.wikidata.is_empty()
                            && g.info.steam_match.is_empty())
                    {
                        g.info.matched.clear();
                        g.info.screenshots.clear();
                    }
                    g.local_info();
                    g.steam_art(&self.rules.book);
                    self.db.games[i] = g.clone();
                    self.covers.remove(&i);
                    self.tiles.remove(&i);
                    self.selected = i;
                    self.save();
                    keep = false;
                }
                if ui.button("Cancel").clicked() {
                    keep = false
                }
                if !self.cloud.engaged()
                    && self.download.is_none()
                    && ui
                        .button("Remove from library")
                        .on_hover_text("Keeps all files on disk and in storage")
                        .clicked()
                {
                    self.cloud = Default::default();
                    self.view.game = None;
                    self.db.games.remove(i);
                    self.covers.clear();
                    self.tiles.clear();
                    self.selected = 0;
                    self.save();
                    keep = false;
                }
            });
        });
        if keep && !response.should_close() {
            self.edit = Some((i, g))
        }
    }
}
fn advanced_fields(ui: &mut Ui, g: &mut Game, matches: Option<&mut metadata::matching::Matches>) {
    CollapsingHeader::new("Advanced · launch options, artwork and tags")
        .id_salt(("more", matches.is_some()))
        .default_open(false)
        .show(ui, |ui| {
            if !engines::disc(&g.data) {
                ui.push_id("launch", |ui| {
                    field(ui, "Original application · optional", &mut g.launch, &[])
                });
            }
            if g.title.is_empty()
                && let Some(s) = g.launch.file_stem()
            {
                g.title = s.to_string_lossy().into()
            }
            ui.push_id("archive", |ui| {
                field(
                    ui,
                    "Backup archive · optional",
                    &mut g.archive,
                    &["zip", "dmg", "7z", "tar", "gz", "zst"],
                )
            });
            if let Some(matches) = matches {
                matches.advanced(ui);
            }
            ui.push_id("art", |ui| {
                field(ui, "Banner · optional", &mut g.art, &["png", "jpg", "jpeg"])
            });
            library_ui::fields(ui, g);
            ui.checkbox(&mut g.favorite, "Favorite");
        });
}
impl eframe::App for App {
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        #[cfg(all(target_os = "macos", feature = "sparkle"))]
        if self.sparkle_frame(ctx) {
            return;
        }
        if self.update_requested() {
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return;
        }
        ctx.request_repaint_after(Duration::from_secs(1));
        if ctx.input(|i| i.viewport().close_requested()) {
            if self.setup.is_some() {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                self.notice = "Finish or cancel storage setup before quitting.".into();
            } else if !self.transfer_busy() {
                return;
            } else {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                self.notice =
                    "Close the game and let transfers finish before quitting LudoKeep.".into();
            }
        }
        self.poll(ctx);
        self.poll_restore(ctx);
        self.poll_downloads(ctx);
        self.organize(ctx);
        if self.db.remote.is_empty() {
            self.setup_library(ctx);
            self.setup_dialog(ctx);
            return;
        }
        self.sync_library(ctx);
        self.library_poll(ctx);
        self.feed_poll(ctx);
        self.metadata_poll(ctx);
        self.import_poll(ctx);
        self.recovery_poll(ctx);
        self.scheduled(ctx);
        self.integrity_tick(ctx);
        self.auto_engines(ctx);
        self.cloud_poll(ctx);
        self.poll_file_checks(ctx);
        self.transfer_tick(ctx);
        CentralPanel::default()
            .frame(Frame::NONE.fill(BG))
            .show(ctx, |ui| {
                if matches!(self.tab, 4..=7) {
                    self.utility_page(ui);
                } else {
                    ui.add_enabled_ui(self.pending.is_none(), |ui| self.library(ui));
                }
            });
        self.editor(ctx);
        self.match_dialog(ctx);
        self.close_inactive_engine_editors();
        self.manager(ctx);
        self.sync_dialog(ctx);
        self.library_dialogs(ctx);
        self.file_review(ctx);
        self.show_toast(ctx);
        self.setup_dialog(ctx);
    }
}
fn main() -> anyhow::Result<()> {
    if std::env::args_os().any(|a| a == "--verify-bundled-rclone") {
        let vault = Library::default().vault();
        ensure!(
            Some(&vault.bin) == Library::bundled_rclone().as_ref(),
            "Missing packaged rclone"
        );
        let output = vault.cmd().arg("version").output()?;
        ensure!(
            output.status.success() && output.stdout.starts_with(b"rclone v"),
            "Bundled rclone failed"
        );
        println!(
            "Bundled {}",
            String::from_utf8_lossy(&output.stdout)
                .lines()
                .next()
                .unwrap_or_default()
        );
        return Ok(());
    }
    #[cfg(all(target_os = "macos", feature = "sparkle"))]
    if std::env::args_os().any(|a| a == "--verify-update-menu") {
        return sparkle::verify_menu();
    }
    let path = dirs::data_local_dir()
        .context("Local data directory unavailable")?
        .join("LudoKeep/library.json");
    if std::env::args_os().any(|a| a == "--migrate-owned") {
        return owned::migrate(&path);
    }
    if let Some(action) = sync_stage::action()? {
        return sync_stage::run(&path, action);
    }
    let db = Library::load(&path).inspect_err(|e| {
        rfd::MessageDialog::new()
            .set_title("LudoKeep")
            .set_description(format!("Cannot load library. Your file is unchanged. {e}"))
            .show();
    })?;
    let opts = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_icon(
                eframe::icon_data::from_png_bytes(include_bytes!("../mark.png"))
                    .expect("Included mark"),
            )
            .with_inner_size([1220., 800.])
            .with_min_inner_size([860., 620.]),
        ..Default::default()
    };
    eframe::run_native(
        "LudoKeep",
        opts,
        Box::new(move |cc| {
            let mut app = App::new(&cc.egui_ctx, path, db);
            if std::env::args_os().any(|a| a == "--transfers") {
                app.transfer_open();
                if std::env::args_os().any(|a| a == "--retry-failed") {
                    app.retry_failed();
                }
            }
            Ok(Box::new(app))
        }),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
}
