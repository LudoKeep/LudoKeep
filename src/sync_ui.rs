mod managed;
mod page;
mod settings;
use super::*;
use saves::{Op, PLATFORM, Profile, View};
use std::{collections::HashMap, process::Child, time::Instant};

struct Job {
    index: usize,
    op: Op,
    rx: mpsc::Receiver<Result<View>>,
}
struct Running {
    started: Instant,
    checkpoint: Instant,
    index: usize,
    child: Child,
    quitting: bool,
    skip_sync: bool,
    _session: Option<tempfile::TempDir>,
    next: Instant,
}
#[derive(Default)]
struct Record {
    profile: Profile,
    view: Option<View>,
    error: String,
    checked: Option<Instant>,
}
pub struct Dialog {
    advanced: bool,
    managed_folder: bool,
    from_page: bool,
    version: Option<String>,
    index: usize,
    draft: Profile,
    confirm: Option<Op>,
    thumbnail: Option<(String, String, TextureHandle)>,
    problem: String,
    launch: bool,
    review: bool,
}
#[derive(Default)]
pub struct Cloud {
    pub page: Option<usize>,
    pub dialog: Option<Dialog>,
    records: HashMap<usize, Record>,
    job: Option<Job>,
    game: Option<Running>,
}
impl Cloud {
    pub fn engaged(&self) -> bool {
        self.job.is_some() || self.game.is_some()
    }
}
fn interval(p: &Profile) -> Duration {
    Duration::from_secs(p.minutes.clamp(1, 60) as u64 * 60)
}
pub(crate) fn save_key(g: &Game) -> String {
    if let Some(p) = g.profiles().find(|p| !p.key.is_empty()) {
        return p.key.clone();
    }
    g.title
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .take(64)
        .collect()
}
impl App {
    fn recovery_save_copy(&self, profile: &Profile) -> bool {
        let folder = profile.folder();
        !profile.enabled
            && self.path.parent().is_some_and(|home| {
                recovery::managed_id(home, &folder)
                    .is_some_and(|id| folder == home.join("Installed").join(id).join("Saves"))
            })
    }
    fn validate_sync(&self, i: usize, original: &Profile, draft: &Profile) -> Result<()> {
        if !draft.enabled {
            return Ok(());
        }
        ensure!(
            !self.db.remote.is_empty(),
            "Choose an encrypted remote under Storage first."
        );
        draft.validate()?;
        let save_dir = draft.folder().canonicalize()?;
        if self.recovery_save_copy(original)
            && let Ok(copy) = original.folder().canonicalize()
        {
            ensure!(
                !save_dir.starts_with(&copy) && !copy.starts_with(&save_dir),
                "Choose the folder the game uses. Keep the recovered copy separate."
            );
        }
        for (j, game) in self.db.games.iter().enumerate() {
            for other in game
                .profiles()
                .filter(|p| p.enabled && !(i == j && std::ptr::eq(*p, original)))
            {
                ensure!(
                    i == j || other.key != draft.key,
                    "Another game uses this save ID."
                );
                let same = i == j && other.key == draft.key && other.group == draft.group;
                if let Ok(path) = other.folder().canonicalize() {
                    ensure!(
                        (same && path == save_dir)
                            || (!path.starts_with(&save_dir) && !save_dir.starts_with(&path)),
                        "This directory overlaps a different save profile."
                    );
                }
            }
            if let Ok(data) = game.data.canonicalize() {
                ensure!(
                    !data.starts_with(&save_dir),
                    "Select a save subfolder, not the game folder."
                );
            }
        }
        ensure!(
            !self.path.starts_with(&save_dir),
            "Choose a separate saves folder."
        );
        Ok(())
    }

    pub(crate) fn server_saves(&self, i: usize) -> bool {
        rules::managed(&self.db.games[i], &self.rules.book)
    }
    pub fn default_saves(&mut self) -> bool {
        let mut changed = false;
        for i in 0..self.db.games.len() {
            match self.managed_default(i) {
                Ok(created) => changed |= created,
                Err(e) => {
                    self.notice = format!(
                        "Review the save folder for {} · {e}",
                        self.db.games[i].title
                    )
                }
            }
        }
        changed
    }
    pub(crate) fn save_warning(&self, i: usize) -> Option<&'static str> {
        let g = &self.db.games[i];
        let cfg = g.profile();
        if !g.ready() || self.server_saves(i) {
            None
        } else if !cfg.enabled {
            Some("Local saves only")
        } else if self.db.remote.is_empty() {
            Some("Connect storage")
        } else if cfg.approved_remote.is_empty() || cfg.folders[PLATFORM].is_empty() {
            Some("Review save folder")
        } else if cfg.approved_remote != self.db.remote {
            Some("Sync paused")
        } else {
            None
        }
    }
    pub fn sync_status(&self, i: usize) -> (&'static str, Color32) {
        if self.server_saves(i) {
            return ("Server saves", MUTED);
        }
        let cfg = self.db.games[i].profile();
        if let Some(text) = self.save_warning(i) {
            return (text, Color32::from_rgb(255, 184, 85));
        }
        if !cfg.enabled {
            return ("Cloud saves", MUTED);
        }
        if self.cloud.job.as_ref().is_some_and(|j| j.index == i) {
            return ("Syncing…", LIME);
        }
        if cfg.approved_remote.is_empty() {
            return ("Review save folder", Color32::from_rgb(255, 184, 85));
        }
        if cfg.approved_remote != self.db.remote {
            return ("Sync paused", MUTED);
        }
        if let Some(rec) = self.cloud.records.get(&i).filter(|r| r.profile == *cfg) {
            if !rec.error.is_empty() {
                return ("Offline", Color32::LIGHT_RED);
            }
            if let Some(v) = &rec.view {
                if v.conflict {
                    return ("Conflict", Color32::from_rgb(255, 174, 82));
                }
                if v.waiting {
                    return ("Pending", MUTED);
                }
                if v.versions.is_empty() && v.local == 0 {
                    return ("Waiting for first save", MUTED);
                }
                return ("Synced", LIME);
            }
        }
        ("Sync enabled", MUTED)
    }
    pub fn open_saves(&mut self, i: usize) {
        let g = &self.db.games[i];
        let mut draft = g.profile().clone();
        if draft.key.is_empty() {
            draft.key = save_key(g);
            draft.minutes = 5;
            if let Some(e) = g.selected_engine()
                && let Err(err) = self.engine_rules(g, e, &mut draft)
            {
                self.notice = err.to_string();
            }
        }
        self.cloud.dialog = Some(Dialog {
            advanced: false,
            managed_folder: g.selected_engine().is_some_and(managed::supports)
                && (managed::managed(self.path.parent().unwrap(), g.profile())
                    || (!draft.custom && draft.folders[PLATFORM].is_empty())),
            from_page: false,
            version: None,
            index: i,
            draft,
            confirm: None,
            thumbnail: None,
            problem: String::new(),
            launch: false,
            review: false,
        });
    }
    pub(crate) fn queue_sync(&mut self, i: usize, op: Op) {
        if self.server_saves(i) || self.cloud.job.is_some() {
            return;
        }
        let cfg = self.db.games[i].profile().clone();
        let v = self.db.vault();
        let home = self.path.parent().unwrap().to_owned();
        let (tx, rx) = mpsc::channel();
        let mode = op.clone();
        let m = self
            .transfers
            .dash
            .begin(true, &format!("Cloud saves · {}", self.db.games[i].title));
        self.transfers.dash.describe(
            &m,
            i,
            &self.db,
            "Cloud saves",
            if matches!(mode, Op::Inspect | Op::Preview(..)) {
                "Checking saves"
            } else {
                "Syncing saves"
            },
        );
        std::thread::spawn(move || {
            traffic::enter(Some(m));
            let result = saves::sync(&cfg, &v, &home, mode);
            let _ = tx.send(result);
        });
        self.cloud.job = Some(Job { index: i, op, rx });
    }
    fn run_game(&mut self, i: usize, skip_sync: bool) {
        if !self.db.show_foreign
            && self.db.games[i]
                .engines
                .get(self.db.games[i].active.wrapping_sub(1))
                .is_some_and(|e| !e.visible(false))
        {
            self.notice =
                "Select a native engine or configure compatibility under Engines → Add engine."
                    .into();
            return;
        }
        let game = &mut self.db.games[i];
        match game.launch_child() {
            Ok((child, session)) => {
                let engine = game
                    .engines
                    .get(game.active.wrapping_sub(1))
                    .map_or_else(|| "Original".to_string(), |e| e.name.clone());
                game.history.start(recovery::now(), engine);
                self.view.recent_index = 0;
                self.cloud.game = Some(Running {
                    started: Instant::now(),
                    checkpoint: Instant::now(),
                    index: i,
                    child,
                    quitting: false,
                    skip_sync,
                    _session: session,
                    next: Instant::now() + interval(game.profile()),
                });
                self.notice = format!(
                    "Playing {}. Keep LudoKeep open until the game closes.",
                    game.title
                );
                self.save();
            }
            Err(e) => self.notice = format!("{e:#}"),
        }
    }
    pub fn running(&self, i: usize) -> bool {
        self.cloud.game.as_ref().is_some_and(|r| r.index == i)
    }
    pub fn play_label(&self, i: usize) -> Option<&'static str> {
        if let Some(r) = self.cloud.game.as_ref().filter(|r| r.index == i) {
            return Some(if r.quitting {
                "Closing…"
            } else if self.can_stop(i) {
                "Quit game"
            } else {
                "Running"
            });
        }
        self.save_activity(i)
    }
    pub(crate) fn save_activity(&self, i: usize) -> Option<&'static str> {
        if self.running(i) {
            return None;
        }
        let job = self.cloud.job.as_ref().filter(|j| j.index == i)?;
        Some(if matches!(job.op, Op::Preflight) {
            "Launching"
        } else {
            "Syncing"
        })
    }
    fn can_stop(&self, i: usize) -> bool {
        let game = &self.db.games[i];
        !cfg!(target_os = "macos")
            || if game.active == 0 {
                !game.launch.is_dir()
            } else {
                game.engines[game.active - 1].receipt.release.is_none()
            }
    }
    fn kill_child(&mut self, i: usize) -> Result<()> {
        ensure!(
            self.running(i) && self.can_stop(i),
            "Close the game from its own window."
        );
        let r = self.cloud.game.as_mut().unwrap();
        if r.child.try_wait()?.is_none() {
            r.child.kill()?;
        }
        r.quitting = true;
        Ok(())
    }
    pub fn quit_game(&mut self, i: usize) {
        if !self.running(i) {
            return;
        }
        if !self.can_stop(i) {
            self.notice = "Close the game from its own window.".into();
            return;
        }
        if self.cloud.game.as_ref().is_some_and(|r| r.quitting) {
            return;
        }
        let yes = rfd::MessageDialog::new()
            .set_title("Quit game?")
            .set_description(format!(
                "Force quit {}? Unsaved progress will be lost. Save in the game first.",
                self.db.games[i].title
            ))
            .set_buttons(rfd::MessageButtons::YesNo)
            .show();
        if yes == rfd::MessageDialogResult::Yes
            && let Err(e) = self.kill_child(i)
        {
            self.notice = e.to_string();
        }
    }
    pub fn request_play(&mut self, i: usize) {
        if self.restore_queued(i) {
            self.transfer_open();
            return;
        }
        if self.cloud.engaged() {
            self.notice = "A game or cloud save operation is already running.".into();
            return;
        }
        match self.managed_default(i) {
            Ok(true) => self.save(),
            Ok(false) => {}
            Err(e) => {
                self.notice = e.to_string();
                self.open_saves(i);
                return;
            }
        }
        let profile = self.db.games[i].profile();
        if !self.server_saves(i) && profile.enabled && profile.approved_remote.is_empty() {
            self.open_saves(i);
            self.cloud.dialog.as_mut().unwrap().review = true;
            return;
        }
        if !self.server_saves(i) && self.db.games[i].profile().enabled {
            self.queue_sync(i, Op::Preflight)
        } else {
            self.run_game(i, true)
        }
    }
    pub fn cloud_poll(&mut self, ctx: &Context) {
        if self.cloud.engaged() {
            ctx.request_repaint_after(Duration::from_millis(240))
        }
        if let Some(j) = &self.cloud.job {
            let result = match j.rx.try_recv() {
                Ok(r) => r,
                Err(mpsc::TryRecvError::Empty) => return,
                _ => Err(anyhow::anyhow!("Sync worker stopped")),
            };
            let i = j.index;
            let launch = matches!(j.op, Op::Preflight);
            let tick = matches!(j.op, Op::Tick);
            self.cloud.job = None;
            self.transfers.dash.finish(
                true,
                match &result {
                    Err(e) => Some(e.to_string()),
                    Ok(v) if v.conflict => Some("Save conflict".into()),
                    _ => None,
                },
            );
            let rec = self.cloud.records.entry(i).or_default();
            rec.profile = self.db.games[i].profile().clone();
            let prompt = match result {
                Ok(view) => {
                    let conflict = view.conflict;
                    rec.view = Some(view);
                    rec.error.clear();
                    rec.checked = Some(Instant::now());
                    conflict
                }
                Err(e) => {
                    rec.error = format!("{e:#}");
                    true
                }
            };
            if launch && !prompt {
                self.run_game(i, false)
            }
            if prompt && !tick && (launch || self.cloud.page != Some(i)) {
                if self.cloud.dialog.is_none() {
                    self.open_saves(i);
                }

                if let Some(d) = self.cloud.dialog.as_mut() {
                    d.launch |= launch && d.index == i;
                }
            }
        }
        if let Some(r) = self.cloud.game.as_mut() {
            let i = r.index;
            let result = r.child.try_wait();
            if matches!(result, Ok(Some(_))) || r.checkpoint.elapsed() >= Duration::from_secs(60) {
                self.db.games[i].history.update(r.started.elapsed());
                r.checkpoint = Instant::now();
                if let Err(e) = self.db.save(&self.path) {
                    self.notice = format!("Could not record playtime: {e}")
                }
            }
            let cfg = self.db.games[i].profile();
            match result {
                Ok(Some(status)) => {
                    self.notice = if r.quitting {
                        format!("{} closed.", self.db.games[i].title)
                    } else if status.success() {
                        String::new()
                    } else {
                        format!("Game exited with {status}")
                    };
                    let skip = r.skip_sync;
                    self.cloud.game = None;
                    if skip {
                        return;
                    }
                    if self.db.games[i].profile().enabled {
                        self.queue_sync(i, Op::Finish)
                    }
                }
                Ok(None) if !r.skip_sync && Instant::now() >= r.next => {
                    r.next = Instant::now() + interval(cfg);
                    if self.db.games[i].profile().enabled {
                        self.queue_sync(i, Op::Tick)
                    }
                }
                Err(e) => self.notice = e.to_string(),
                _ => {}
            }
        }
    }
    pub fn sync_dialog(&mut self, ctx: &Context) {
        let Some(mut d) = self.cloud.dialog.take() else {
            return;
        };
        let i = d.index;
        let g = &self.db.games[i];
        let record = self
            .cloud
            .records
            .get(&i)
            .filter(|r| r.profile == *g.profile());
        let view = record.and_then(|r| r.view.as_ref());
        let error = record.map_or("", |r| r.error.as_str());
        let busy = self.cloud.engaged();
        let mut close = false;
        let mut apply = false;
        let mut offline = false;
        let mut op = None;
        let mut storage = false;
        let (status, color) = self.sync_status(i);
        let mut contents = |ui: &mut Ui| {
            if d.advanced && !self.server_saves(i) {
                let action = self.advanced_settings(ui, &mut d);
                apply = action == settings::Action::Apply;
                storage = action == settings::Action::Storage;
                close = storage || action == settings::Action::Cancel;
                return;
            }
            ui.set_width(540.);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(if d.version.is_some() {
                        "SAVE FILES"
                    } else {
                        "CLOUD SAVES"
                    })
                    .color(LIME)
                    .size(12.),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(
                        RichText::new(if g.profile().enabled { status } else { "Off" })
                            .color(color),
                    );
                });
            });
            ui.heading(&g.title);
            if self.server_saves(i) {
                ui.label("This standalone app manages its own progress.");
                if ui.button("Close").clicked() {
                    close = true
                }
                return;
            }
            let mismatch = g.profile().enabled && g.profile().approved_remote != self.db.remote;
            ui.horizontal(|ui| {
                if self.db.remote.is_empty() {
                    ui.label("Choose encrypted storage for archives and saves.");
                } else {
                    ui.label(RichText::new(format!("{}:LudoKeep/v1", self.db.remote)).color(LIME));
                    ui.label("Game archives and saves");
                }
                if ui.add_enabled(!busy, Button::new("Storage…")).clicked() {
                    storage = true;
                    close = true
                }
            });
            if d.review {
                ui.colored_label(
                    LIME,
                    "Choose the folder this game uses for saves, or play without syncing.",
                );
            }
            if mismatch {
                ui.colored_label(
                    Color32::LIGHT_RED,
                    if g.profile().approved_remote.is_empty() {
                        "Review the synced rules and choose the save folder on this device."
                    } else {
                        "Destination changed. Apply settings to use the new vault."
                    },
                );
            }
            if let Some(choice) = d.confirm.clone() {
                match &choice {
                    Op::One(_, _, name) => {
                        ui.strong(format!("Restore only {name}?"));
                        ui.label("Other files stay unchanged. A new cloud version will be created. If the game uses linked files, restore the whole version instead.");
                    }
                    Op::Choose(_, Some(id)) => {
                        if let Some((_, text, _)) =
                            view.and_then(|v| v.versions.iter().find(|(k, _, _)| k == id))
                        {
                            ui.strong(text);
                        }
                        if let Some(v) = view
                            && let Some(files) = v.entries.get(id)
                        {
                            let unchanged = files.iter().filter(|(_, changed)| !*changed).count();
                            let moved = v.local.saturating_sub(unchanged);
                            ui.label(format!(
                                "{} files in the selected version · {} unchanged",
                                files.len(),
                                unchanged
                            ));
                            if moved > 0 {
                                ui.colored_label(Color32::GOLD,format!("{moved} local {} will move to a recovery folder before the restore.",if moved==1{"file"}else{"files"}));
                            }
                        }
                        ui.label("Restore this version to the local save folder and make it current across devices?");
                        let location = g.profile().folder().display().to_string();
                        ui.add(Label::new(RichText::new(&location).color(MUTED)).truncate())
                            .on_hover_text(location);
                    }
                    _ => {
                        ui.label("Make this device’s files current? Previous cloud versions stay in history.");
                    }
                }
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            !busy,
                            cinema::primary(match &choice {
                                Op::One(..) => "Restore file",
                                Op::Choose(_, Some(_)) => "Restore version",
                                _ => "Keep this device",
                            }),
                        )
                        .clicked()
                    {
                        close = d.from_page;
                        op = Some(choice);
                        d.confirm = None;
                    }
                    if ui.button("Back").clicked() {
                        close = d.from_page;
                        d.confirm = None;
                    }
                });
                return;
            }
            if !error.is_empty() {
                ui.colored_label(Color32::LIGHT_RED, error);
            }
            if !d.problem.is_empty() {
                ui.colored_label(Color32::LIGHT_RED, &d.problem);
            }
            if let Some(v) = view.filter(|_| !mismatch) {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "{} local file{}    ·    {} version{}",
                            v.local,
                            if v.local == 1 { "" } else { "s" },
                            v.versions.len(),
                            if v.versions.len() == 1 { "" } else { "s" }
                        ))
                        .color(MUTED),
                    );
                    if let Some(t) = record.and_then(|r| r.checked) {
                        let mins = t.elapsed().as_secs() / 60;
                        ui.label(if mins == 0 {
                            "Checked just now".into()
                        } else {
                            format!("Checked {mins} min ago")
                        });
                    }
                });
                if v.conflict {
                    ui.colored_label(
                        Color32::from_rgb(255, 186, 96),
                        "Progress differs. Choose this device or a cloud version below.",
                    );
                }
            }
            if busy {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(if self.cloud.game.is_some() {
                        "Automatic saves are managed while playing."
                    } else {
                        "Checking encrypted saves…"
                    });
                });
            }
            ui.separator();
            ScrollArea::vertical()
                .id_salt("sync-body")
                .max_height((ctx.screen_rect().height() - 336.).max(190.))
                .show(ui, |ui| {
                    ui.set_width(516.);
                    if !d.advanced && g.profile().enabled && !mismatch {
                        ui.add_enabled_ui(!busy, |ui| {
                            ui.horizontal(|ui| {
                                if ui.add(cinema::primary("Sync now")).clicked() {
                                    op = Some(Op::Sync)
                                }
                                if ui.button("Refresh history").clicked() {
                                    op = Some(Op::Inspect)
                                }
                                if view.is_some_and(|v| v.conflict && v.local > 0)
                                    && ui.button("Keep this device").clicked()
                                {
                                    d.confirm = view.map(|v| Op::Choose(v.stamp.clone(), None));
                                }
                            });
                            if let Some(v) = view {
                                if v.waiting || v.conflict {
                                    ui.small(
                                        "Sync or resolve conflicts to restore individual files.",
                                    );
                                }
                                for (id, text, tip) in &v.versions {
 if d.version.as_ref().is_some_and(|one|one!=id){continue;}
                                    let files = &v.entries[id];
                                    Frame::group(ui.style()).show(ui, |ui| {
                                        ui.set_min_width(480.);
                                        ui.horizontal(|ui| {
                                            if *tip {
                                                ui.colored_label(
                                                    LIME,
                                                    if v.conflict { "Branch" } else { "Latest" },
                                                );
                                            }
                                            ui.strong(text).on_hover_text(id);
                                        });
                                        ui.horizontal(|ui| {
                                            let count = files.iter().filter(|(_,diff)|*diff).count();
                                            let local_only = v.local.saturating_sub(files.len()-count);
                                            if count==0 && local_only==0 && !v.conflict {
                                                ui.colored_label(MUTED,"Matches this device");
                                            } else {
                                                if ui.button(if *tip {"Use cloud"}else{"Restore all"}).clicked(){
                                                    d.confirm=Some(Op::Choose(v.stamp.clone(),Some(id.clone())));
                                                }
                                                ui.label(format!("{count} new or changed  ·  {local_only} only on device"));
                                            }
                                        });
                                        CollapsingHeader::new("View files").default_open(d.version.is_some())
                                            .id_salt(("files", id))
                                            .show(ui, |ui| {
                                                for (name, diff) in files {
                                                    ui.horizontal_wrapped(|ui| {
                                                        if *diff
                                                            && ui
                                                                .add_enabled(
                                                                    !v.conflict && !v.waiting,
                                                                    Button::new("Restore file"),
                                                                )
                                                                .clicked()
                                                        {
                                                            d.confirm = Some(Op::One(
                                                                v.stamp.clone(),
                                                                id.clone(),
                                                                name.clone(),
                                                            ));
                                                        }
                                                        if name.rsplit_once('.').is_some_and(
                                                            |(_, ext)| {
                                                                matches!(
                                                                    ext.to_ascii_lowercase()
                                                                        .as_str(),
                                                                    "png" | "jpg" | "jpeg"
                                                                )
                                                            },
                                                        ) && ui.button("Preview").clicked()
                                                        {
                                                            op = Some(Op::Preview(
                                                                id.clone(),
                                                                name.clone(),
                                                            ));
                                                        }
                                                        ui.label(name);
                                                    });
                                                    if let Some((key, file, pixels)) = &v.preview
                                                        && key == id
                                                        && name == file
                                                    {
                                                        if !d.thumbnail.as_ref().is_some_and(
                                                            |(a, b, _)| a == key && b == file,
                                                        ) {
                                                            d.thumbnail = Some((
                                                                key.clone(),
                                                                file.clone(),
                                                                ctx.load_texture(
                                                                    "save-shot",
                                                                    pixels.clone(),
                                                                    TextureOptions::LINEAR,
                                                                ),
                                                            ));
                                                        }
                                                        if let Some((_, _, tex)) = &d.thumbnail {
                                                            ui.add(
                                                                Image::new(tex)
                                                                    .max_size(vec2(380., 200.)),
                                                            );
                                                        }
                                                    }
                                                }
                                            });
                                    });
                                }
                            } else {
                                ui.label("Refresh history to see recovery points.");
                            }
                        });
                    }
                    ui.add_enabled_ui(!busy, |ui| {
                        if d.version.is_some(){return;}
                        if ui.button("Cloud save settings…").clicked() { d.advanced = true; }
                    });
                });
            ui.separator();
            ui.horizontal(|ui| {
                if ui.button("Close").clicked() {
                    close = true
                }
                if d.review && !busy && ui.button("Play without syncing").clicked(){ offline=true;close=true; }
                if d.launch && !error.is_empty() && !busy && ui.button("Play offline").on_hover_text("Start with local saves. LudoKeep retries at the next interval and after exit.").clicked() {
                    offline = true;
                    close = true
                }
            });
        };
        let resp = cinema::popup("saves").show(ctx, &mut contents);
        if apply {
            d.draft.approved_remote = self.db.remote.clone();
            let original = self.db.games[i].profile();
            let starting = d.draft.enabled
                && (!original.enabled
                    || original.approved_remote != self.db.remote
                    || original.folder() != d.draft.folder());
            let check = self.check_folder(i, original, &mut d);
            if let Err(e) = check {
                d.problem = e.to_string()
            } else {
                *self.db.games[i].profile_mut() = d.draft.clone();
                self.save();
                self.cloud.records.remove(&i);
                d.problem.clear();
                if d.advanced {
                    close = true;
                }
                if d.review {
                    close = true;
                    if d.draft.enabled {
                        op = Some(Op::Preflight)
                    } else {
                        offline = true
                    }
                } else if d.draft.enabled {
                    op = Some(if starting { Op::Sync } else { Op::Inspect })
                } else {
                    close = true
                }
            }
        }
        if let Some(mode) = op {
            self.queue_sync(i, mode);
            d.launch = false;
        }
        if storage {
            self.cloud.page = None;
            self.storage_page = cinema::StoragePage::Connection;
            self.tab = 4;
            self.scanned = false;
        }
        if offline {
            self.run_game(i, d.review && !apply)
        }
        if !close && !resp.should_close() {
            self.cloud.dialog = Some(d)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn game_writer() {
        if !Path::new(".ludokeep-test-child").is_file() {
            return;
        }
        assert_eq!(fs::read("slot").unwrap(), b"cloud");
        fs::write("slot", b"playing").unwrap();
        for _ in 0..600 {
            if Path::new(".finish").exists() {
                fs::write("slot", b"finished").unwrap();
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("Test parent never requested shutdown")
    }
    #[test]
    #[ignore = "isolated crypt fixture only"]
    fn full_session() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path();
        let data = dir.join("saves");
        fs::create_dir(&data)?;
        fs::write(data.join(".ludokeep-test-child"), b"")?;
        let mut saves = Profile {
            enabled: true,
            minutes: 1,
            key: "process".into(),
            approved_remote: "testcrypt".into(),
            ..Default::default()
        };
        saves.folders[PLATFORM] = data.display().to_string();
        let engine = Engine {
            saves: saves.clone(),
            exe: std::env::current_exe()?,
            arguments: "--exact\nsync_ui::tests::game_writer".into(),
            ..Default::default()
        };
        let g = Game {
            title: "Test session".into(),
            data: data.clone(),
            active: 1,
            engines: vec![engine],

            ..Default::default()
        };
        let db = Library {
            games: vec![g],
            remote: "testcrypt".into(),
            bin: "rclone".into(),
            ..Default::default()
        };
        fs::write(data.join("slot"), b"cloud")?;
        saves::sync(&saves, &db.vault(), dir, Op::Sync)?;
        fs::remove_file(data.join("slot"))?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, dir.join("db.json"), db);
        app.request_play(0);
        let deadline = Instant::now() + Duration::from_secs(24);
        let mut triggered = false;
        while app.cloud.engaged() {
            ensure!(Instant::now() < deadline, "session timed out");
            app.cloud_poll(&ctx);
            if let Some(r) = app.cloud.game.as_mut()
                && !triggered
                && fs::read(data.join("slot"))? == b"playing"
            {
                r.next = Instant::now();
                triggered = true;
            }
            if app
                .cloud
                .records
                .get(&0)
                .and_then(|r| r.view.as_ref())
                .is_some_and(|v| v.versions.len() == 2)
            {
                fs::write(data.join(".finish"), b"")?
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(triggered);
        let recorded = Library::load(&dir.join("db.json"))?;
        assert_eq!(recorded.games[0].history.sessions, 1);
        assert!(recorded.games[0].history.millis > 0);
        assert_eq!(
            recorded.games[0].history.millis,
            recorded.games[0].history.recent[0].millis
        );
        assert_eq!(app.sync_status(0).0, "Synced");
        let view = app.cloud.records[&0].view.as_ref().unwrap();
        assert_eq!(view.versions.len(), 3);
        let dest = dir.join("new");
        fs::create_dir(&dest)?;
        saves.folders[PLATFORM] = dest.display().to_string();
        saves::sync(&saves, &app.db.vault(), dir, Op::Preflight)?;
        assert_eq!(fs::read(dest.join("slot"))?, b"finished");
        app.db.remote = "plain".into();
        app.request_play(0);
        while app.cloud.engaged() {
            app.cloud_poll(&ctx);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(app.cloud.dialog.as_ref().is_some_and(|d| d.launch));
        assert_eq!(app.sync_status(0).0, "Sync paused");
        app.db.remote = "testcrypt".into();
        app.db.bin = dir.join("missing-rclone");
        app.request_play(0);
        while app.cloud.engaged() {
            app.cloud_poll(&ctx);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(app.sync_status(0).0, "Offline");
        Ok(())
    }
    #[test]
    #[ignore = "isolated crypt vault"]
    fn stop_session() -> Result<()> {
        ensure!(
            std::env::var("LK_DISPOSABLE").as_deref() == Ok("yes"),
            "Use fixture vaults"
        );
        let tmp = tempfile::tempdir()?;
        let data = tmp.path().join("game");
        fs::create_dir(&data)?;
        fs::write(data.join(".ludokeep-test-child"), [])?;
        fs::write(data.join("slot"), b"cloud")?;
        let mut saves = Profile {
            enabled: true,
            approved_remote: "testcrypt".into(),
            key: "quit-fixture".into(),
            ..Default::default()
        };
        saves.folders[PLATFORM] = data.display().to_string();
        let engine = Engine {
            exe: std::env::current_exe()?,
            arguments: "--exact\nsync_ui::tests::game_writer".into(),
            saves: saves.clone(),
            ..Default::default()
        };
        let g = Game {
            title: "Quit fixture".into(),
            active: 1,
            engines: vec![engine],
            data: data.clone(),
            ..Default::default()
        };
        let db = Library {
            remote: "testcrypt".into(),
            bin: "rclone".into(),
            games: vec![g],
            ..Default::default()
        };
        let ctx = Context::default();
        let mut app = App::new(&ctx, tmp.path().join("db.json"), db);
        app.request_play(0);
        assert_eq!(app.play_label(0), Some("Launching"));
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut killed = false;
        while app.cloud.engaged() {
            ensure!(Instant::now() < deadline, "Timeout");
            app.cloud_poll(&ctx);
            if !killed && app.running(0) && fs::read(data.join("slot"))? == b"playing" {
                assert_eq!(app.play_label(0), Some("Quit game"));
                assert!(app.kill_child(1).is_err());
                app.kill_child(0)?;
                assert_eq!(app.play_label(0), Some("Closing…"));
                killed = true;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        assert!(killed && app.play_label(0).is_none());
        assert_eq!(app.db.games[0].history.sessions, 1);
        assert_eq!(app.sync_status(0).0, "Synced");
        let dest = tmp.path().join("restore");
        fs::create_dir(&dest)?;
        saves.folders[PLATFORM] = dest.display().to_string();
        saves::sync(&saves, &app.db.vault(), tmp.path(), Op::Preflight)?;
        assert_eq!(fs::read(dest.join("slot"))?, b"playing");
        Ok(())
    }
}

#[cfg(test)]
#[test]
fn restored_profile_reviews_before_launch() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut app = App::new(
        &Context::default(),
        tmp.path().join("library.json"),
        Library::default(),
    );
    app.db.remote = "fixture".into();
    let mut e = Engine::default();
    e.saves.key = "remote-save".into();
    e.saves.enabled = true;
    e.saves.minutes = 10;
    e.saves.include = vec!["*.sav".into()];
    assert!(e.saves.unbound() && e.saves.can_restore_copy());
    app.db.games.push(Game {
        active: 1,
        engines: vec![e],
        ..Default::default()
    });
    app.request_play(0);
    let draft = app.cloud.dialog.as_ref().unwrap();
    assert!(draft.review && draft.draft.key == "remote-save" && draft.draft.include == ["*.sav"]);
    assert!(app.cloud.job.is_none() && app.cloud.game.is_none());
    let p = app.db.games[0].profile_mut();
    p.folders[PLATFORM] = tmp.path().display().to_string();
    assert!(!p.unbound() && !p.can_restore_copy());
    Ok(())
}

impl App {
    pub(crate) fn engine_save_folder(&mut self, ui: &mut Ui, i: usize, g: &Game, idle: bool) {
        if self.server_saves(i) {
            ui.label("This engine manages progress on the server.");
            return;
        }
        let home = self.path.parent().unwrap().to_owned();
        let profile = g.profile();
        let supports = g.selected_engine().is_some_and(managed::supports);
        let folder = profile.folder();
        if let Some((original, mut d)) = self.engines_ui.folder.take() {
            if d.index != i || original != *profile {
                self.notice = "Save settings changed. Review the current location.".into();
                return;
            }
            let mut close = false;
            ui.add_enabled_ui(idle, |ui| {
                settings::folder(ui, &mut d, supports, &home);
                ui.checkbox(&mut d.draft.enabled, "Automatic sync");
                if d.draft.enabled {
                    ui.colored_label(MUTED, format!("Encrypted storage · {}", self.db.remote));
                }
                if !d.problem.is_empty() {
                    ui.colored_label(Color32::LIGHT_RED, &d.problem);
                }
                ui.horizontal_wrapped(|ui| {
                    close = ui.button("Cancel").clicked();
                    if ui.add(cinema::primary("Apply settings")).clicked() {
                        d.draft.approved_remote = self.db.remote.clone();
                        let original = self.db.games[i].profile();
                        let check = self.check_folder(i, original, &mut d);
                        match check {
                            Err(error) => d.problem = error.to_string(),
                            Ok(()) => {
                                *self.db.games[i].profile_mut() = d.draft.clone();
                                self.cloud.records.remove(&i);
                                self.save();
                                if d.draft.enabled {
                                    self.queue_sync(i, Op::Sync);
                                }
                                close = true;
                            }
                        }
                    }
                });
            });
            if !close {
                self.engines_ui.folder = Some((original, d));
            }
            return;
        }
        let managed = supports && managed::managed(&home, profile);
        cinema::section().inner_margin(16.).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.strong(if managed {
                "Managed by LudoKeep"
            } else if folder.as_os_str().is_empty() {
                "No folder selected"
            } else {
                "Custom folder"
            });
            if managed {
                ui.colored_label(
                    MUTED,
                    "Saves stay on this device when you uninstall the game.",
                );
            }
            if !folder.as_os_str().is_empty() {
                ui.add(Label::new(folder.display().to_string()).wrap());
            }
            let (text, c) = self.sync_status(i);
            ui.colored_label(c, text);
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(idle, Button::new("Change location"))
                    .clicked()
                {
                    self.open_saves(i);
                    if let Some(d) = self.cloud.dialog.take() {
                        self.engines_ui.folder = Some((profile.clone(), d));
                    }
                }
                if folder.is_dir()
                    && ui
                        .button(if cfg!(target_os = "macos") {
                            "Show in Finder"
                        } else {
                            "Open folder"
                        })
                        .clicked()
                {
                    self.reveal_path(&folder);
                }
                if ui.button("Cloud saves").clicked() {
                    self.open_game(i, cinema::Page::Saves);
                }
            });
        });
    }
}
