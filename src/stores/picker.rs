mod thumbnails;
use super::*;
use cinema::{BORDER, clipped, face, picture};
use std::time::Instant;

#[derive(PartialEq)]
pub enum Decision {
    Stay,
    Import,
    Cancel,
}

impl Source {
    fn name(self) -> &'static str {
        match self {
            Self::Steam => "Steam",
            Self::Gog => "GOG",
            Self::Local => "Local",
        }
    }
}
type Scan = (Vec<Install>, Vec<String>);
#[derive(Default)]
pub struct Picker {
    pub matches: metadata::matching::Matches,
    rx: Option<mpsc::Receiver<Scan>>,
    games: Option<Vec<Install>>,
    extra: Vec<PathBuf>,
    imported: BTreeSet<PathBuf>,
    query: String,
    source: Option<Source>,
    show_imported: bool,
    review: bool,
    local_previews: bool,
    message: String,
    preview: Preview,
    thumbs: thumbnails::Thumbnails,
}

#[derive(Default)]
struct Preview {
    key: Option<(PathBuf, PathBuf, PathBuf, Option<u32>)>,
    art: Option<TextureHandle>,
    due: Option<Instant>,
    job: Option<(u32, mpsc::Receiver<Option<TextureHandle>>)>,
    cache: std::collections::HashMap<u32, Option<TextureHandle>>,
}
impl Preview {
    fn update(
        &mut self,
        ctx: &Context,
        g: &Game,
        matches: &metadata::matching::Matches,
        book: &ludokeep::Catalog,
        local_only: bool,
    ) {
        let id = matches.preview_id().filter(|_| !local_only);
        let key = (
            g.primary_path().to_owned(),
            g.art.clone(),
            g.cover.clone(),
            id,
        );
        if self.key.as_ref() != Some(&key) {
            self.key = Some(key);
            let mut local = g.clone();
            local.info.steam_id = id.map(|n| n.to_string()).unwrap_or_default();
            local.info.skip_match = true;
            local.local_info();
            local.steam_art(book);
            self.art = load_art(ctx, &local);
            self.due = None;
            if self.art.is_none()
                && let Some(id) = id
            {
                if let Some(t) = self.cache.get(&id) {
                    self.art = t.clone();
                } else {
                    self.due = Some(Instant::now() + Duration::from_millis(320));
                }
            }
        }
        if let Some((old, rx)) = &self.job {
            let result = match rx.try_recv() {
                Ok(t) => t,
                Err(mpsc::TryRecvError::Empty) => return,
                Err(_) => None,
            };
            if Some(*old) == id && self.art.is_none() {
                self.art = result.clone();
                self.due = None;
            }
            if self.cache.len() >= 16 {
                self.cache.clear();
            }
            self.cache.insert(*old, result);
            self.job = None;
        }
        if let (Some(at), Some(id)) = (self.due, id) {
            if let Some(delay) = at.checked_duration_since(Instant::now()) {
                ctx.request_repaint_after(delay);
                return;
            }
            self.due = None;
            let (tx, rx) = mpsc::channel();
            self.job = Some((id, rx));
            let wake = ctx.clone();
            std::thread::spawn(move || {
                let art = metadata::preview_banner(id).map(|img| tex(&wake, img));
                let _ = tx.send(art);
                wake.request_repaint();
            });
        }
    }
}

impl Picker {
    fn scan(&mut self, ctx: &Context, book: &ludokeep::Catalog, db: &Library) {
        let paths = self.extra.clone();
        let rules = book.rules.engine.clone();
        self.message.clear();
        self.imported = db
            .games
            .iter()
            .filter(|g| !g.primary_path().as_os_str().is_empty())
            .map(|g| canonical(g.primary_path()))
            .collect();
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        let wake = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(discover(&paths, &rules));
            wake.request_repaint();
        });
    }
    fn poll(&mut self, ctx: &Context, book: &ludokeep::Catalog, db: &Library) {
        if self.games.is_none() && self.rx.is_none() {
            self.scan(ctx, book, db);
        }
        if let Some(rx) = &self.rx {
            match rx.try_recv() {
                Ok((games, errors)) => {
                    self.games = Some(games);
                    self.message = errors.join("\n");
                    self.thumbs.refresh();
                }
                Err(mpsc::TryRecvError::Empty) => return,
                Err(_) => {
                    self.message = "Scan interrupted. Try refreshing.".into();
                    self.games.get_or_insert_default();
                }
            }
            self.rx = None;
        }
    }
    fn results(&self) -> ([usize; 4], Vec<usize>) {
        let q = self.query.trim().to_lowercase();
        let mut counts = [0; 4];
        let mut rows = vec![];
        for (idx, item) in self.games.as_deref().unwrap_or_default().iter().enumerate() {
            if (!self.show_imported && self.imported.contains(&item.path))
                || !q.split_whitespace().all(|word| item.search.contains(word))
            {
                continue;
            }
            counts[0] += 1;
            counts[item.source as usize + 1] += 1;
            if self.source.is_none_or(|s| s == item.source) {
                rows.push(idx);
            }
        }
        (counts, rows)
    }
    fn pick(&mut self, g: &mut Game, mut next: Game) {
        next.detect_app();
        if g.data != next.data || next.data.as_os_str().is_empty() {
            *g = next;
            self.matches.clear_selection();
        }
        self.review = true;
    }
    fn browse(&mut self, ui: &mut Ui, g: &mut Game, db: &Library, book: &ludokeep::Catalog) {
        ui.horizontal(|ui| {
            let w = ui.available_width();
            ui.add(
                TextEdit::singleline(&mut self.query)
                    .margin(9.)
                    .desired_width(w - 77.)
                    .hint_text("Search games, paths or Steam IDs"),
            );
            if ui
                .add_enabled(
                    self.rx.is_none(),
                    Button::new(RichText::new("\u{e038}").font(face("icons", 19.)))
                        .min_size(vec2(39., 36.)),
                )
                .on_hover_text("Refresh all sources")
                .clicked()
            {
                self.scan(ui.ctx(), book, db);
            }
        });
        let (counts, rows) = self.results();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.;
            ui.spacing_mut().button_padding.x = if counts[0] >= 100 { 5. } else { 9. };
            for (k, source) in [
                None,
                Some(Source::Steam),
                Some(Source::Gog),
                Some(Source::Local),
            ]
            .into_iter()
            .enumerate()
            {
                let name = format!("{}  {}", source.map_or("All", Source::name), counts[k]);
                let button = if source == self.source {
                    cinema::primary(&name)
                } else {
                    Button::new(&name)
                };
                if ui.add(button).clicked() {
                    self.source = source;
                }
            }
        });
        ui.horizontal(|ui| {
            if self.rx.is_some() {
                ui.spinner();
                ui.label("Scanning…");
            } else {
                ui.colored_label(MUTED, format!("{} found", rows.len()));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let mut hide = !self.show_imported;
                if ui.checkbox(&mut hide, "Hide imported").changed() {
                    self.show_imported = !hide;
                }
            });
        });
        if !self.message.is_empty() {
            ui.add(Label::new(RichText::new(&self.message).color(Color32::LIGHT_RED)).truncate())
                .on_hover_text(&self.message);
        }
        let avail = ui.available_height() - 52.;
        let (list, _) = ui.allocate_exact_size(vec2(ui.available_width(), avail), Sense::hover());
        let mut chosen = None;
        self.thumbs.poll();
        let mut area = ui.new_child(UiBuilder::new().max_rect(list));
        if rows.is_empty() {
            area.add_space(24.);
            area.vertical_centered(|ui| {
                if self.rx.is_none() {
                    ui.strong("No games to show");
                    if self.source.is_some() || !self.query.is_empty() {
                        if ui.button("Clear search and source").clicked() {
                            self.source = None;
                            self.query.clear();
                        }
                    } else {
                        ui.colored_label(MUTED, "Scan another library or choose a game.");
                    }
                }
            });
        } else {
            let games = self.games.as_ref().unwrap();
            area.spacing_mut().item_spacing.y = 5.;
            ScrollArea::vertical()
                .id_salt((
                    "installs",
                    self.source.map(Source::name),
                    &self.query,
                    self.show_imported,
                ))
                .show_rows(&mut area, 66., rows.len(), |ui, range| {
                    for j in range {
                        let item = &games[rows[j]];
                        let in_library = self.imported.contains(&item.path);
                        let selected = g.primary_path() == item.game.data;
                        let (r, res) = ui.allocate_exact_size(
                            vec2(list.width() - 10., 66.),
                            if in_library {
                                Sense::hover()
                            } else {
                                Sense::click()
                            },
                        );
                        let p = ui.painter_at(r);
                        let bg = if selected {
                            Color32::from_rgb(37, 46, 23)
                        } else if res.hovered() && !in_library {
                            BORDER
                        } else {
                            BG
                        };
                        p.rect_filled(r, 10., bg);
                        p.rect_stroke(
                            r,
                            10.,
                            Stroke::new(1_f32, if selected { LIME } else { BORDER }),
                            StrokeKind::Inside,
                        );
                        let thumb = Rect::from_min_size(r.min + vec2(9., 9.), vec2(64., 48.));
                        if let Some(t) = self.thumbs.get(ui.ctx(), item, book, !self.local_previews)
                        {
                            picture(&p, thumb, t, 6);
                        } else {
                            p.rect_filled(thumb, 7., Color32::from_rgb(39, 43, 46));
                            p.text(
                                thumb.center(),
                                Align2::CENTER_CENTER,
                                if item.source == Source::Local {
                                    "\u{e256}"
                                } else {
                                    "\u{e26e}"
                                },
                                face("icons", 25.),
                                if selected { LIME } else { MUTED },
                            );
                        }
                        let state = if in_library {
                            "In library"
                        } else {
                            item.source.name()
                        };
                        let badge = p.text(
                            r.right_center() - vec2(12., 0.),
                            Align2::RIGHT_CENTER,
                            state,
                            face("medium", 12.),
                            if selected { LIME } else { MUTED },
                        );
                        let line = Rect::from_min_size(
                            r.min + vec2(84., 12.),
                            vec2(badge.left() - r.left() - 94., 20.),
                        );
                        clipped(
                            &p,
                            line,
                            &item.game.title,
                            15.,
                            if in_library { MUTED } else { INK },
                        );
                        clipped(
                            &p,
                            line.translate(vec2(0., 22.)),
                            &item.game.data.display().to_string(),
                            12.,
                            MUTED,
                        );
                        let res = res.on_hover_text(item.game.data.display().to_string());
                        if !in_library && res.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                            chosen = Some(item.game.clone());
                        }
                    }
                });
        }
        if let Some(next) = chosen {
            self.pick(g, next);
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().button_padding.x = 6.;
            if ui
                .add_enabled(self.rx.is_none(), Button::new("Scan…"))
                .on_hover_text("Find games inside another library")
                .clicked()
                && let Some(path) = rfd::FileDialog::new().pick_folder()
            {
                if !self.extra.contains(&path) {
                    self.extra.push(path);
                }
                self.query.clear();
                self.source = None;
                self.scan(ui.ctx(), book, db);
            }
            if ui
                .button("Folder…")
                .on_hover_text("Add a single game folder")
                .clicked()
                && let Some(data) = rfd::FileDialog::new().pick_folder()
            {
                let title = data
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                let path = canonical(&data);
                let game = self
                    .games
                    .as_deref()
                    .unwrap_or_default()
                    .iter()
                    .find(|item| item.path == path)
                    .map(|item| item.game.clone())
                    .unwrap_or_else(|| Game {
                        data,
                        title,
                        ..Default::default()
                    });
                self.pick(g, game);
            }
            if ui
                .button("ISO…")
                .on_hover_text("Add a single disc image")
                .clicked()
                && let Some(data) = crate::engines::pick_disc()
            {
                self.pick(g, Game::from_disc(data));
            }
            if cfg!(target_os = "macos")
                && ui.button("Mac app…").clicked()
                && let Some(launch) = rfd::FileDialog::new()
                    .add_filter("Mac application", &["app"])
                    .pick_file()
            {
                let title = launch
                    .file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                self.pick(
                    g,
                    Game {
                        launch,
                        title,
                        ..Default::default()
                    },
                );
            }
            ui.menu_button("Other…", |ui| {
                for (archive, label) in [
                    (
                        false,
                        if cfg!(target_os = "macos") {
                            "Choose executable…"
                        } else {
                            "Choose application…"
                        },
                    ),
                    (true, "Choose backup archive…"),
                ] {
                    if ui.button(label).clicked() {
                        ui.close_menu();
                        let mut dlg = rfd::FileDialog::new();
                        if archive {
                            dlg = dlg.add_filter(
                                "Backup archive",
                                &["zip", "dmg", "7z", "tar", "gz", "zst"],
                            );
                        }
                        if let Some(path) = dlg.pick_file() {
                            let title = path
                                .file_stem()
                                .unwrap_or_default()
                                .to_string_lossy()
                                .into_owned();
                            let mut game = Game {
                                title,
                                ..Default::default()
                            };
                            if crate::engines::disc(&path) {
                                game = Game::from_disc(path);
                            } else if archive {
                                game.archive = path;
                            } else {
                                game.launch = path;
                            }
                            self.pick(g, game);
                        }
                    }
                }
            });
        });
    }
    fn details(
        &mut self,
        ui: &mut Ui,
        g: &mut Game,
        book: &ludokeep::Catalog,
        default: &TextureHandle,
    ) {
        if !self.review {
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 145.), Sense::hover());
            picture(ui.painter(), r, default, 12);
            ui.add_space(20.);
            ui.vertical_centered(|ui| {
                ui.heading("Choose a game");
                ui.colored_label(
                    MUTED,
                    "Select an installation to review its artwork and edition.",
                );
                ui.add_space(8.);
                ui.label("Scan library finds games in a collection of folders.");
                ui.label("Choose folder adds a single installation.");
            });
            return;
        }
        self.matches.refresh(g, book);
        self.preview
            .update(ui.ctx(), g, &self.matches, book, self.local_previews);
        ScrollArea::vertical()
            .id_salt(("review", g.primary_path()))
            .show(ui, |ui| {
                ui.set_width(ui.available_width() - 10.);
                let (hero, _) = ui.allocate_exact_size(
                    vec2(
                        ui.available_width(),
                        (ui.available_height() * 0.3).clamp(92., 176.),
                    ),
                    Sense::hover(),
                );
                picture(
                    ui.painter(),
                    hero,
                    self.preview.art.as_ref().unwrap_or(default),
                    10,
                );
                if self.preview.art.is_none() {
                    fade(ui.painter(), hero, false, 40, 230);
                    let msg = if self.preview.due.is_some()
                        || (!self.local_previews
                            && self
                                .preview
                                .job
                                .as_ref()
                                .is_some_and(|(id, _)| Some(*id) == self.matches.preview_id()))
                    {
                        "Loading artwork…"
                    } else {
                        "Artwork preview unavailable"
                    };
                    ui.painter().text(
                        hero.left_bottom() + vec2(16., -14.),
                        Align2::LEFT_BOTTOM,
                        msg,
                        face("medium", 14.),
                        INK,
                    );
                }
                self.matches.show(ui, g, book);
                ui.label(RichText::new("Library title").color(MUTED));
                ui.add(
                    TextEdit::singleline(&mut g.title)
                        .desired_width(ui.available_width() - 18.)
                        .margin(8.)
                        .char_limit(60),
                );
                let (label, path) = if !g.data.as_os_str().is_empty() {
                    (if crate::engines::disc(&g.data) {"Disc image"} else {"Game folder"}, &g.data)
                } else if !g.launch.as_os_str().is_empty() {
                    ("Application", &g.launch)
                } else {
                    ("Backup archive", &g.archive)
                };
                ui.label(RichText::new(label).color(MUTED));
                ui.add(Label::new(path.display().to_string()).wrap());
                if g.mac_game() {
                    ui.colored_label(LIME, "macOS app · Plays directly");
                    if !g.standalone_app() {
                        ui.label(format!(
                            "Opens {} · Backs up the entire game folder",
                            g.launch.file_name().unwrap_or_default().to_string_lossy()
                        ));
                    }
                }
                if crate::engines::disc(&g.data) {
                    if !crate::engines::available(&g.data) { ui.colored_label(Color32::LIGHT_RED,"Select a nonempty ISO file, not a link."); }
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("Choose engine…").clicked() && let Some(exe)=rfd::FileDialog::new().set_title("Choose the executable that opens this ISO").pick_file(){
                            g.link_disc_engine(exe);
                        }
                        if let Some(e)=g.engines.first() {
                            ui.label(&e.name).on_hover_text(e.exe.display().to_string());
                            if ui.button("Clear").clicked(){ g.engines.clear();g.active=0; }
                        } else { ui.label("Optional · link an engine later"); }
                    });
                    if let Some(e)=g.engines.first() && !e.runnable(){ui.colored_label(Color32::LIGHT_RED,"Choose a compatible engine or clear the selection.");}
                    ui.label("Launch passes the ISO as the first argument. Adjacent settings and mods are separate.");
                }
                advanced_fields(ui, g, Some(&mut self.matches));
            });
    }
    pub fn dialog(
        &mut self,
        ctx: &Context,
        g: &mut Game,
        db: &Library,
        book: &ludokeep::Catalog,
        default: &TextureHandle,
        busy: bool,
    ) -> Decision {
        self.poll(ctx, book, db);
        let wide = ctx.screen_rect().width() >= 1040.;
        let width = if wide {
            (ctx.screen_rect().width() - 92.).min(1100.)
        } else {
            618.
        };
        let height = (ctx.screen_rect().height() - 228.).clamp(350., 625.);
        let mut decision = Decision::Stay;
        let resp = cinema::popup("import-game").show(ctx, |ui| {
            ui.set_width(width);
            ui.horizontal(|ui| {
                ui.heading(if !wide && self.review {
                    "Review game"
                } else {
                    "Import game"
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("Cancel").clicked() {
                        decision = Decision::Cancel;
                    }
                    if wide || !self.review {
                        let mut online = !self.local_previews;
                        let hint = "Fetch visible thumbnails and the selected banner by Steam app ID. Turn off for local previews only.";
                        if ui.checkbox(&mut online, "Steam previews").on_hover_text(hint).changed() {
                            self.local_previews = !online;
                        }
                    }
                    if !wide {
                        ui.colored_label(MUTED, if self.review { "2 of 2" } else { "1 of 2" });
                    }
                });
            });
            ui.separator();
            let (body, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
            let mut left = body;
            let mut right = body;
            if wide {
                left.set_width(width * 0.44);
                right.min.x = left.right() + 40.;
                ui.painter().vline(
                    left.right() + 20.,
                    body.y_range(),
                    Stroke::new(1_f32, BORDER),
                );
            }
            let browse_only = !wide && !self.review;
            if wide || browse_only {
                self.browse(
                    &mut ui.new_child(UiBuilder::new().id_salt("sources").max_rect(left)),
                    g,
                    db,
                    book,
                );
            }
            if !browse_only {
                self.details(
                    &mut ui.new_child(UiBuilder::new().id_salt("review").max_rect(right)),
                    g,
                    book,
                    default,
                );
            }
            ui.separator();
            ui.horizontal(|ui| {
                if !wide && !browse_only && ui.button("Back").clicked() {
                    self.review = false;
                }
                if browse_only {
                    ui.colored_label(
                        MUTED,
                        "Choose an installation to review. Nothing uploads until you confirm.",
                    );
                    return;
                }
                let duplicate =
                    !g.primary_path().as_os_str().is_empty() && self.imported.contains(&canonical(g.primary_path()));
                let valid = self.review
                    && !busy
                    && !duplicate
                    && !g.title.trim().is_empty()
                    && if crate::engines::disc(&g.data) {crate::engines::available(&g.data) && g.engines.iter().all(|e|e.runnable())} else {g.data.is_dir() || installed(&g.launch) || g.archive.is_file()};
                ui.vertical(|ui| {
                    ui.set_width(ui.available_width() - 160.);
                    if duplicate {
                        ui.colored_label(
                            Color32::LIGHT_RED,
                            "This game is already in your library.",
                        );
                    } else {
                        ui.add(
                            Label::new(
                                RichText::new(format!("Backup to {}", db.remote)).color(LIME),
                            )
                            .truncate(),
                        );
                        ui.label(
                            RichText::new(
                                if crate::engines::disc(&g.data) {"ISO and selected components only. Other files beside the ISO stay local."} else {"Includes hidden files. Check for personal files or mods."},
                            )
                            .size(13.)
                            .color(MUTED),
                        );
                    }
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add_enabled(valid, cinema::primary("Import game"))
                        .clicked()
                    {
                        decision = Decision::Import;
                    }
                });
            });
        });
        if resp.should_close() {
            Decision::Cancel
        } else {
            decision
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn install(title: &str, dir: &Path, source: Source) -> Install {
        let mut g = Game {
            title: title.into(),
            data: dir.to_owned(),
            ..Default::default()
        };
        if source == Source::Steam {
            g.info.steam_id = "12110".into();
        }
        Install::new(g, source)
    }
    #[test]
    fn source_counts_search_and_duplicates() -> Result<()> {
        let t = tempfile::tempdir()?;
        let folder = t.path().join("Games");
        fs::create_dir(&folder)?;
        let games = unique(vec![
            install("Vice City", &folder, Source::Steam),
            install("Duplicate", &folder.join("."), Source::Local),
            install("City Lights", &t.path().join("Galaxy"), Source::Gog),
            install("OpenMW", &t.path().join("Custom"), Source::Local),
        ]);
        let mut p = Picker {
            games: Some(games),
            ..Default::default()
        };
        assert_eq!(p.results().0, [3, 1, 1, 1]);
        p.source = Some(Source::Gog);
        p.query = "CITY galaXY".into();
        assert_eq!(p.results(), ([1, 0, 1, 0], vec![0]));
        p.query = "12110".into();
        assert_eq!(p.results(), ([1, 1, 0, 0], vec![]));
        p.imported.insert(canonical(&folder));
        p.source = None;
        assert!(p.results().1.is_empty());
        p.show_imported = true;
        assert_eq!(p.results().1.len(), 1);
        Ok(())
    }
    #[test]
    fn stale_preview_is_never_shown() -> Result<()> {
        let ctx = Context::default();
        let book = ludokeep::Catalog::bundled()?;
        let (tx, rx) = mpsc::channel();
        tx.send(Some(ctx.load_texture(
            "old",
            ColorImage::new([2, 2], LIME),
            TextureOptions::LINEAR,
        )))
        .unwrap();
        let mut preview = Preview {
            job: Some((12110, rx)),
            ..Default::default()
        };
        let g = Game {
            title: "OpenTTD".into(),
            ..Default::default()
        };
        let mut matches = metadata::matching::Matches::default();
        matches.refresh(&g, &book);
        preview.update(&ctx, &g, &matches, &book, false);
        assert!(preview.art.is_none() && preview.due.is_some());
        preview.update(&ctx, &g, &matches, &book, true);
        assert!(preview.due.is_none() && preview.job.is_none());
        Ok(())
    }
    fn frame(ctx: &Context, a: &mut App, size: Vec2, events: Vec<Event>) {
        let _ = ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                events,
                ..Default::default()
            },
            |ctx| a.editor(ctx),
        );
    }
    fn click(ctx: &Context, a: &mut App, size: Vec2, pos: Pos2) {
        for _ in 0..4 {
            frame(ctx, a, size, vec![Event::PointerMoved(pos)]);
        }
        for pressed in [true, false] {
            frame(
                ctx,
                a,
                size,
                vec![Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::default(),
                }],
            );
        }
        frame(ctx, a, size, vec![]);
    }
    #[test]
    fn iso_review_and_import() -> Result<()> {
        for small in [true, false] {
            let t = tempfile::tempdir()?;
            let image = t.path().canonicalize()?.join("Motor City [DVD-5].iso");
            fs::write(&image, b"image")?;
            let ctx = Context::default();
            let mut app = App::new(
                &ctx,
                t.path().join("Profile/library.json"),
                Library {
                    remote: "fixture".into(),
                    ..Default::default()
                },
            );
            app.add();
            app.store.games = Some(vec![]);
            app.store.local_previews = true;
            let g = &mut app.edit.as_mut().unwrap().1;
            app.store.pick(g, Game::from_disc(image.clone()));
            g.info.skip_match = true;
            g.link_disc_engine(std::env::current_exe()?);
            let (size, action) = if small {
                (vec2(860., 620.), pos2(686., 545.))
            } else {
                (vec2(1220., 800.), pos2(1096., 730.))
            };
            click(&ctx, &mut app, size, action);
            assert!(app.edit.is_none());
            let imported = &app.db.games[0];
            assert_eq!(imported.title, "Motor City");
            assert_eq!(imported.data, image);
            assert!(imported.ready() && imported.archive.as_os_str().is_empty());
            assert_eq!(app.db.imports.len(), 2);
        }
        Ok(())
    }
    #[test]
    fn select_review_back_and_confirm() -> Result<()> {
        for small in [true, false] {
            let t = tempfile::tempdir()?;
            let data = t.path().join("Games");
            fs::create_dir(&data)?;
            let ctx = Context::default();
            let file = t.path().join("Profile/library.json");
            let mut app = App::new(
                &ctx,
                file.clone(),
                Library {
                    remote: "fixture".into(),
                    ..Default::default()
                },
            );
            app.add();
            app.store.games = Some(vec![install("City Lights", &data, Source::Gog)]);
            app.store.local_previews = true;
            let size = if small {
                vec2(860., 620.)
            } else {
                vec2(1220., 800.)
            };
            let row = pos2(265., 275.);
            click(&ctx, &mut app, size, row);
            assert!(app.store.review);
            assert_eq!(app.edit.as_ref().unwrap().1.data, data);
            if small {
                click(&ctx, &mut app, size, pos2(153., 540.));
                assert!(!app.store.review);
                click(&ctx, &mut app, size, row);
                assert!(app.store.review);
            }
            assert!(!file.exists() && app.db.imports.is_empty());
            let action = if small {
                pos2(686., 545.)
            } else {
                pos2(1096., 730.)
            };
            click(&ctx, &mut app, size, action);
            assert!(app.edit.is_none() && file.exists());
            assert_eq!(app.db.games.len(), 1);
            assert_eq!(app.db.games[0].data, data);
            assert_eq!(app.db.imports.len(), 1);
        }
        Ok(())
    }
}
