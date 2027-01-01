//! Game-local launch settings and version management. Selection follows Play.
use super::*;

#[derive(Default, PartialEq, Copy, Clone, Hash)]
enum Tab {
    #[default]
    Launch,
    Saves,
    Versions,
}

#[derive(Default)]
pub(crate) struct EnginesUi {
    game: Option<usize>,
    tab: Tab,
    pub(crate) folder: Option<(saves::Profile, sync_ui::Dialog)>,
}

fn menu(ui: &mut Ui, glyph: char, name: &str, subtitle: Option<&str>, selected: bool) -> bool {
    let (r, response) = ui.allocate_exact_size(
        vec2(
            ui.available_width(),
            if subtitle.is_some() { 65. } else { 42. },
        ),
        Sense::click(),
    );
    response.widget_info(|| {
        WidgetInfo::selected(WidgetType::SelectableLabel, ui.is_enabled(), selected, name)
    });
    let p = ui.painter_at(r);
    if selected || response.hovered() {
        p.rect_filled(
            r,
            9.,
            if selected {
                Color32::from_rgb(37, 49, 23)
            } else {
                BORDER
            },
        );
    }
    let c = if selected { LIME } else { INK };
    icon(&p, r.left_center() + vec2(21., 0.), glyph, 19., c);
    let text = Rect::from_min_max(r.min + vec2(41., 0.), r.max - vec2(6., 0.));
    let p = p.with_clip_rect(text.intersect(p.clip_rect()));
    let top = text.min + vec2(0., 11.);
    clipped(
        &p,
        Rect::from_min_size(top, vec2(text.width(), 20.)),
        name,
        14.,
        if subtitle.is_some() { INK } else { c },
    );
    if let Some(sub) = subtitle {
        label(
            &p,
            top + vec2(0., 22.),
            sub,
            12.,
            if selected { LIME } else { MUTED },
        );
    }
    response
        .on_hover_text(name)
        .on_hover_cursor(CursorIcon::PointingHand)
        .clicked()
}

fn title(ui: &mut Ui, s: &str) {
    ui.label(RichText::new(s).font(face("display", 23.)).color(INK));
}

impl App {
    pub(super) fn engine_panel(&mut self, ui: &mut Ui, i: usize, g: &Game) {
        if self.engines_ui.game != Some(i) {
            self.engines_ui = EnginesUi {
                game: Some(i),
                ..Default::default()
            };
        }
        let editing = self.manager.is_some() || self.engines_ui.folder.is_some();
        let idle = !self.cloud.engaged() && self.pending.is_none() && !self.restore_queued(i);
        let area = ui.available_rect_before_wrap();
        let (top, body) = area.split_top_bottom_at_y(area.top() + 75.);
        let p = ui.painter_at(top);
        label(&p, top.min + vec2(23., 18.), "Engines", 29., INK);
        p.hline(top.x_range(), top.bottom() - 1., Stroke::new(1_f32, BORDER));
        let mut header = ui.new_child(
            UiBuilder::new()
                .max_rect(top.shrink2(vec2(20., 10.)))
                .layout(Layout::right_to_left(Align::Center)),
        );
        header.spacing_mut().button_padding = vec2(14., 8.);
        let catalog = self.market.open && !self.market.direct_import;
        if header
            .add_enabled(
                idle && !editing && !self.market.direct_import,
                Button::new(if catalog { "Done" } else { "+  Add engine…" }),
            )
            .clicked()
        {
            if catalog {
                self.close_market();
            } else {
                #[cfg(target_os = "macos")]
                if let Some(path) = engine_picker::pick() {
                    self.market.selected = i;
                    self.market.open = true;
                    self.market.direct_import = true;
                    self.start_package(path, None);
                }
                #[cfg(not(target_os = "macos"))]
                self.find_engine();
            }
        }
        let width = (body.width() * 0.241).clamp(174., 242.);
        let (rail, detail) = body.split_left_right_at_x(body.left() + width);
        let p = ui.painter_at(rail);
        p.rect_filled(rail, 0., Color32::from_rgb(17, 19, 21));
        p.vline(
            rail.right() - 1.,
            rail.y_range(),
            Stroke::new(1_f32, BORDER),
        );
        let mut side = ui.new_child(
            UiBuilder::new()
                .id_salt("engine-rail")
                .max_rect(rail.shrink2(vec2(10., 18.))),
        );
        side.set_clip_rect(rail.intersect(ui.clip_rect()));
        if editing {
            side.disable();
        }
        ScrollArea::vertical()
            .id_salt("installed-engines")
            .show(&mut side, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    RichText::new("  Installed")
                        .font(face("medium", 17.))
                        .strong(),
                );
                ui.add_space(7.);
                let mut next = g.active;
                ui.add_enabled_ui(idle, |ui| {
                    let mut count = 0;
                    for (j, e) in g
                        .engines
                        .iter()
                        .enumerate()
                        .filter(|(_, e)| e.visible(self.db.show_foreign))
                        .map(|(j, e)| (j + 1, Some(e)))
                        .chain(arch::native(&arch::target(&g.launch)).then_some((0, None)))
                    {
                        count += 1;
                        let on = g.active == j;
                        let name = e.map_or("Original launcher", |e| e.name.as_str());
                        let (name, kind) =
                            name.split_once("  ·  ").unwrap_or((name, "Use for launch"));
                        let sub = if on { "Default engine" } else { kind };
                        if menu(ui, '\u{e610}', name, Some(sub), on) {
                            next = j;
                        }
                    }
                    if count == 0 {
                        ui.colored_label(MUTED, "No engines installed");
                    }
                });
                ui.add_space(10.);
                ui.separator();
                ui.add_space(10.);
                ui.label(RichText::new("  Configuration").color(MUTED).strong());
                ui.add_space(6.);
                for (tab, name, glyph) in [
                    (Tab::Launch, "Launch options", '\u{e3d0}'),
                    (Tab::Saves, "Save location", '\u{e256}'),
                    (Tab::Versions, "Versions", '\u{e19a}'),
                ] {
                    if menu(
                        ui,
                        glyph,
                        name,
                        None,
                        self.engines_ui.tab == tab && !catalog,
                    ) {
                        self.close_market();
                        self.engines_ui.tab = tab;
                    }
                }
                if next != g.active {
                    self.close_market();
                    self.db.games[i].active = next;
                    self.cloud = Default::default();
                    self.save();
                }
            });
        let padding = if detail.width() < 520. { 13. } else { 24. };
        let mut right = ui.new_child(UiBuilder::new().max_rect(detail.shrink2(vec2(padding, 18.))));
        right.set_clip_rect(detail.shrink(6.).intersect(ui.clip_rect()));
        right.spacing_mut().item_spacing = vec2(9., 9.);
        right.spacing_mut().button_padding = vec2(11., 7.);
        ScrollArea::vertical()
            .id_salt((
                "engine-details",
                g.active,
                self.engines_ui.tab,
                self.market.open,
                editing,
            ))
            .show(&mut right, |ui| {
                ui.set_width(ui.available_width() - 6.);
                if let Some(mut m) = self.manager.take() {
                    title(ui, "Launch options");
                    let ctx = ui.ctx().clone();
                    if m.game == i
                        && !self.cloud.engaged()
                        && !self.engine_form(ui, &ctx, &mut m, true)
                    {
                        self.manager = Some(m);
                    }
                    return;
                }
                if self.market.direct_import && self.market.choices.is_some() {
                    self.import_button(ui);
                    return;
                }
                if catalog {
                    title(ui, "Add engine");
                    ui.add_enabled_ui(idle, |ui| self.engine_catalog(ui));
                    return;
                }
                if self.engines_ui.tab == Tab::Saves
                    && (g.selected_engine().is_some() || installed(&g.launch))
                {
                    title(ui, "Save location");
                    self.engine_save_folder(ui, i, g, idle);
                    return;
                }
                let Some(e) = g.selected_engine() else {
                    if g.active == 0 && installed(&g.launch) {
                        title(ui, "Original launcher");
                        ui.colored_label(
                            MUTED,
                            "This game launches directly. Select an engine to configure it.",
                        );
                    } else {
                        title(ui, "Choose an engine");
                        ui.colored_label(
                            MUTED,
                            "Add a compatible engine or restore an existing cloud copy.",
                        );
                    }
                    self.asset_rows(ui, i, true);
                    return;
                };
                if self.engines_ui.tab == Tab::Versions {
                    ui.horizontal_wrapped(|ui| {
                        title(ui, "Engine versions");
                        if !e.shared_id.is_empty()
                            && e.receipt.release.is_none()
                            && ui
                                .add_enabled(
                                    idle && !self.importing(),
                                    Button::new("Replace build…"),
                                )
                                .clicked()
                        {
                            self.pick_replacement(i, e);
                        }
                    });
                    self.engine_versions(ui, i, g, e, idle && !self.importing());
                    return;
                }
                ui.horizontal_wrapped(|ui| {
                    title(ui, "Launch options");
                    if ui.add_enabled(idle, Button::new("Edit")).clicked() {
                        self.manager = Some(g.select_engine(i));
                    }
                });
                ui.add(Label::new(RichText::new(&e.name).color(MUTED)).truncate())
                    .on_hover_text(&e.name);
                section().inner_margin(16.).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.strong("Executable");
                    let file = e.exe.file_name().unwrap_or_default().to_string_lossy();
                    ui.add(Label::new(file.as_ref()).truncate())
                        .on_hover_text(e.exe.display().to_string());
                    ui.separator();
                    ui.strong("Launch mode");
                    ui.label(engines::mode_label(e.mode));
                    ui.separator();
                    ui.strong("Launch arguments");
                    if e.arguments.is_empty() {
                        ui.colored_label(MUTED, "None");
                    } else {
                        ui.monospace(&e.arguments);
                    }
                    ui.separator();
                    ui.strong("Environment variables");
                    let keys = e
                        .environment
                        .lines()
                        .filter_map(|line| line.split_once('=').map(|p| p.0))
                        .collect::<Vec<_>>()
                        .join(", ");
                    ui.label(if keys.is_empty() { "None" } else { &keys });
                });
                if e.portable().is_none() {
                    ui.colored_label(MUTED, "Some settings are local to this device.");
                }
                if !g.ready() {
                    ui.colored_label(
                        MUTED,
                        "Check this engine’s location and compatibility before playing.",
                    );
                }
            });
    }
}

impl App {
    fn pick_replacement(&mut self, i: usize, e: &Engine) {
        #[cfg(target_os = "macos")]
        let selected = engine_picker::pick();
        #[cfg(not(target_os = "macos"))]
        let selected = if e.package_root.is_dir() {
            rfd::FileDialog::new().pick_folder()
        } else {
            rfd::FileDialog::new().pick_file()
        };
        let Some(path) = selected else {
            return;
        };
        let home = self.path.parent().unwrap().to_owned();
        let games = self
            .db
            .games
            .iter()
            .filter(|g| engines::available(&g.data))
            .map(|g| g.data.clone())
            .collect::<Vec<_>>();
        let scanner = self.db.scanner.clone();
        let old = e.clone();
        let foreign = self.db.show_foreign;
        self.start("Checking replacement engine", move |_| {
            let build = import_replacement(&old, &home, &path, &games, &scanner, foreign)?;
            Ok(Task::ReplaceEngine(i, Box::new(old), Box::new(build)))
        });
    }
}
fn import_replacement(
    old: &Engine,
    home: &Path,
    path: &Path,
    games: &[PathBuf],
    scanner: &Path,
    foreign: bool,
) -> Result<Engine> {
    let package = if old.package_root.as_os_str().is_empty() {
        &old.exe
    } else {
        &old.package_root
    };
    ensure!(
        path.file_name() == package.file_name(),
        "Select the same engine package. Use Add engine for a different launcher."
    );
    let entry = path.join(old.exe.strip_prefix(package)?);
    let entry = if path.is_file() {
        path.to_path_buf()
    } else {
        entry
    };
    ensure!(
        arch::probe(&entry)? == arch::probe(&old.exe)?,
        "Platform changed. Use Add engine for a different platform."
    );
    shared::import(home, path, &entry, games, scanner, foreign)
}
impl App {
    pub(crate) fn replace_engine(
        &mut self,
        i: usize,
        old: &Engine,
        mut new: Engine,
    ) -> Result<String> {
        let g = self
            .db
            .games
            .get_mut(i)
            .context("Game is no longer available")?;
        let j = g
            .active
            .checked_sub(1)
            .context("Engine selection changed")?;
        let current = g.engines.get(j).context("Engine selection changed")?;
        ensure!(
            serde_json::to_vec(current)? == serde_json::to_vec(old)?,
            "Engine settings changed. Select the build again."
        );
        ensure!(
            !new.shared_id.is_empty() && new.shared_id != old.shared_id,
            "This build is already installed."
        );
        ensure!(
            !g.engines.iter().any(|e| e.shared_id == new.shared_id)
                && !g.previous_engines.contains_key(&new.shared_id),
            "This build already belongs to the game or its version history."
        );
        let template = new.template();
        new.saves = old.saves.clone();
        new.arguments = old.arguments.clone();
        new.environment = old.environment.clone();
        new.runner = old.runner.clone();
        new.rule = old.rule.clone();
        new.mode = old.mode;
        new.archive = old.archive.clone();
        if g.engines
            .iter()
            .enumerate()
            .any(|(idx, e)| idx != j && e.name == new.name)
        {
            new.name = format!(
                "{} · {}",
                new.name,
                new.shared_id.chars().take(8).collect::<String>()
            );
        }
        let previous_pool = self.db.pool.clone();
        // A replaced package can still be in use by another installation.
        // Release only this game's unused template. Never remove files here.
        let insert = !self.db.pool.iter().any(|p| p.shared_id == new.shared_id);
        if insert {
            self.db.pool.push(template);
        }
        g.engines[j] = new;
        if !self
            .db
            .games
            .iter()
            .any(|game| game.engines.iter().any(|e| e.shared_id == old.shared_id))
        {
            self.db.pool.retain(|e| e.shared_id != old.shared_id);
        }
        if let Err(err) = self.db.save(&self.path) {
            self.db.games[i].engines[j] = old.clone();
            self.db.pool = previous_pool;
            return Err(err);
        }
        self.cloud = Default::default();
        self.enqueue_engine(i);
        self.live.changed();
        self.file_projection_changed();
        Ok("Replacement selected. The previous files are still on disk.".into())
    }
}

#[test]
#[cfg(target_os = "macos")]
fn replacement_import_checks_bundle_and_keeps_original() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let home = dir.path().join("library");
    let first = arch::fixture_app(&dir.path().join("first"))?;
    let old = shared::import(&home, &first, &first, &[], Path::new(""), false)?;
    let second = arch::fixture_app(&dir.path().join("next"))?;
    fs::write(second.join("Contents/revision"), "two")?;
    let new = import_replacement(&old, &home, &second, &[], Path::new(""), false)?;
    assert_ne!(new.shared_id, old.shared_id);
    assert_eq!(
        collection::fingerprint(&old.package_root, &old.exe)?,
        old.shared_id
    );
    assert_eq!(
        collection::fingerprint(&new.package_root, &new.exe)?,
        new.shared_id
    );
    let different = second.with_file_name("Another.app");
    fs::rename(second, &different)?;
    assert!(import_replacement(&old, &home, &different, &[], Path::new(""), false).is_err());
    Ok(())
}
