//! One row per package. A linked copy, a content match and an unlinked
//! version with the same title are intentionally different states.
use super::*;

const DEVICE: &str = if cfg!(target_os = "macos") {
    "This Mac"
} else {
    "This device"
};
const FINDER: &str = if cfg!(target_os = "macos") {
    "Show in Finder"
} else {
    "Open location"
};

fn menu_title(label: &str) -> text::LayoutJob {
    let mut job = text::LayoutJob::default();
    job.append(label, 0., TextFormat::simple(face("medium", 14.), INK));
    job.append("\u{e136}", 8., TextFormat::simple(face("icons", 14.), INK));
    job
}

fn panel() -> Frame {
    Frame::new()
        .fill(PANEL)
        .stroke(Stroke::new(1_f32, BORDER))
        .corner_radius(11.)
        .inner_margin(Margin::symmetric(14, 1))
}

fn divider(ui: &Ui) {
    let r = ui.available_rect_before_wrap();
    ui.painter()
        .hline(r.x_range(), r.top(), Stroke::new(1_f32, BORDER));
}
fn symbol(ui: &Ui, at: Pos2, icon: char, color: Color32) {
    ui.painter()
        .text(at, Align2::CENTER_CENTER, icon, face("icons", 22.), color);
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Action {
    Details,
    Backup,
    Transfer,
    Review,
    Navigate,
}
impl Action {
    fn title(self) -> &'static str {
        match self {
            Self::Details => "Details",
            Self::Backup => "Back up",
            Self::Transfer => "Transfer",
            Self::Review => "Review",
            Self::Navigate => "",
        }
    }
}

struct Row {
    name: String,
    icon: char,
    size: String,
    status: &'static str,
    color: Color32,
    action: Action,
}

impl Part {
    fn row_id(&self) -> Id {
        Id::new((&self.path, format!("{:?}", self.kind)))
    }
    fn title(&self, g: &Game, snapshots: &[Snapshot]) -> String {
        match &self.kind {
            Some(Kind::Launcher) if g.standalone_app() => g.title.clone(),
            Some(Kind::Data) if crate::engines::disc(&g.data) => g
                .data
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            Some(Kind::Data) => g.title.clone(),
            Some(Kind::Engine(name)) => name.clone(),
            Some(Kind::Runtime(id)) => g
                .engines
                .iter()
                .find(|e| &e.shared_id == id)
                .map(|e| e.name.clone())
                .or_else(|| self.current(snapshots).map(|s| s.title.clone()))
                .unwrap_or_else(|| "Shared engine".into()),
            Some(Kind::Mods) => self
                .path
                .file_name()
                .and_then(|s| s.to_str())
                .filter(|s| !collection::hash(s))
                .unwrap_or("Mod folder")
                .into(),
            Some(k) => label(k),
            None => "Archive".into(),
        }
    }
}

impl Row {
    fn draw(&self, ui: &mut Ui, expanded: bool, art: Option<&Path>) -> Option<Action> {
        let (rect, _) = ui.allocate_exact_size(
            vec2(ui.available_width(), if art.is_some() { 53. } else { 45. }),
            Sense::hover(),
        );
        let narrow = rect.width() < 650.;
        let action_width = if self.action == Action::Navigate {
            22.
        } else if narrow {
            83.
        } else {
            104.
        };
        let action_x = rect.right() - action_width;
        let separate = !expanded && matches!(self.action, Action::Backup | Action::Transfer);
        let hit = Rect::from_min_max(
            rect.min,
            if separate {
                pos2(action_x, rect.bottom())
            } else {
                rect.max
            },
        );
        let res = ui
            .interact(hit, ui.id().with("details"), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        let shortcut = separate.then(|| {
            ui.interact(
                Rect::from_min_max(pos2(action_x, rect.top()), rect.max),
                ui.id().with("shortcut"),
                Sense::click(),
            )
            .on_hover_cursor(CursorIcon::PointingHand)
        });
        let hover = res.hovered() || shortcut.as_ref().is_some_and(Response::hovered);
        let painter = ui.painter();
        if hover || res.has_focus() || shortcut.as_ref().is_some_and(Response::has_focus) {
            painter.rect_filled(
                rect.expand2(vec2(7., 0.)),
                7.,
                Color32::from_white_alpha(11),
            );
        }
        let width = rect.width();
        let status_x = if narrow {
            action_x - 147.
        } else {
            rect.left() + width * 0.54
        };
        let size_x = if narrow {
            status_x - 98.
        } else {
            rect.left() + width * 0.36
        };
        let left = if let Some(path) = art {
            let thumb = Rect::from_center_size(rect.left_center() + vec2(25., 0.), vec2(50., 34.));
            art::preview(ui, thumb, path);
            thumb.right() + 11.
        } else {
            symbol(ui, rect.left_center() + vec2(11., 0.), self.icon, LIME);
            rect.left() + 34.
        };
        let col = |a: f32, b: f32| Rect::from_x_y_ranges(a..=b, rect.y_range());
        let has_size = self.action != Action::Navigate;
        caption(
            ui,
            col(left, if has_size { size_x } else { status_x } - 10.),
            &self.name,
            INK,
            true,
        );
        if has_size {
            caption(
                ui,
                col(size_x + 6., status_x - 8.),
                &self.size,
                MUTED,
                false,
            );
        }
        for x in [size_x - 5., status_x - 6.] {
            if has_size || x == status_x - 6. {
                painter.vline(
                    x,
                    rect.shrink2(vec2(0., (rect.height() - 19.) / 2.)).y_range(),
                    Stroke::new(1_f32, BORDER),
                );
            }
        }
        let status_icon = if self.action == Action::Navigate && self.icon != '\u{e1aa}' {
            '\u{e19a}'
        } else {
            '\u{e1aa}'
        };
        symbol(
            ui,
            pos2(status_x + 14., rect.center().y),
            status_icon,
            self.color,
        );
        caption(
            ui,
            col(status_x + 31., action_x - 4.),
            self.status,
            self.color,
            false,
        );
        let color = if hover || expanded { LIME } else { INK };
        let text = if expanded {
            "Details"
        } else {
            self.action.title()
        };
        painter.text(
            rect.right_center() - vec2(20., 0.),
            Align2::RIGHT_CENTER,
            text,
            face("medium", 14.),
            color,
        );
        let c = rect.right_center() - vec2(5., 0.);
        let arrow = if expanded {
            vec![c + vec2(-4., 2.), c - vec2(0., 2.), c + vec2(4., 2.)]
        } else {
            vec![c - vec2(2., 4.), c + vec2(2., 0.), c + vec2(-2., 4.)]
        };
        painter.add(Shape::line(arrow, Stroke::new(1.6_f32, color)));
        if res.clicked() {
            Some(if self.action == Action::Navigate {
                Action::Navigate
            } else {
                Action::Details
            })
        } else if shortcut.is_some_and(|s| s.clicked()) {
            Some(self.action)
        } else {
            None
        }
    }
}

impl App {
    pub(crate) fn open_engine_files(&mut self, i: usize) {
        self.open_game(i, Page::Files);
        self.transfers.files = State {
            owner: Some(self.file_owner(i)),
            open: Some(Engines),
            focus: true,
            ..Default::default()
        };
    }
    fn package_row(&self, g: &Game, idx: usize, p: &Part) -> Row {
        let current = p.current(&self.snapshots);
        let scan = self.transfers.files.checks.get(idx);
        let local = p.item.is_some();
        let check = scan.and_then(|r| r.as_ref().ok());
        let size = if local {
            check.map(|c| bytes(c.size)).unwrap_or_else(|| {
                if scan.is_none() {
                    "Checking…".into()
                } else {
                    "—".into()
                }
            })
        } else {
            current
                .map(|s| bytes(s.size()))
                .unwrap_or_else(|| "—".into())
        };
        let (status, color, action) = if let Some(j) = p.job {
            (
                if self.db.imports[j].error.is_some() {
                    "Needs review"
                } else {
                    "In transfers"
                },
                WARN,
                Action::Transfer,
            )
        } else if scan.is_some_and(Result::is_err) {
            ("Check files", WARN, Action::Review)
        } else if self.transfers.unavailable {
            ("Offline", WARN, Action::Details)
        } else if !local
            && !p.path.as_os_str().is_empty()
            && recovery::managed_id(self.path.parent().unwrap(), &p.path).is_none()
        {
            ("Check location", WARN, Action::Review)
        } else if check.is_some_and(|c| !c.differences.is_empty()) {
            ("Changes found", WARN, Action::Review)
        } else if current.is_some() {
            (
                if !local {
                    "Cloud only"
                } else if check.is_some_and(|c| c.matched) {
                    "Matches backup"
                } else {
                    "Cloud copy"
                },
                LIME,
                Action::Details,
            )
        } else if p.reference.is_some() {
            ("Unconfirmed", MUTED, Action::Details)
        } else if !p.versions.is_empty()
            || p.kind.is_none() && self.backups.iter().any(|b| b.title == g.title)
        {
            ("Check versions", WARN, Action::Review)
        } else if !self.listed {
            ("Unconfirmed", MUTED, Action::Details)
        } else if local {
            ("Local only", WARN, Action::Backup)
        } else {
            ("Unavailable", MUTED, Action::Details)
        };
        let icon = match p.group {
            Data => '\u{e26e}',
            Engines => '\u{e610}',
            Mods => '\u{e256}',
            _ => '\u{e2ca}',
        };
        Row {
            name: p.title(g, &self.snapshots),
            icon,
            size,
            status,
            color,
            action,
        }
    }
    fn group_heading(&mut self, ui: &mut Ui, i: usize, g: &Game, group: Group, idle: bool) {
        let (heading, link) = match group {
            Data if g.standalone_app() => ("Mac application", None),
            Data => ("Original game data", None),
            Engines => ("Engines", Some(("Manage engines", Page::Engines))),
            Mods => ("Mods", Some(("Manage mods", Page::Mods))),
            Art => ("Artwork", Some(("Manage artwork", Page::Artwork))),
        };
        ui.horizontal(|ui| {
            ui.label(RichText::new(heading).font(face("medium", 18.)).color(INK));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if let Some((text, page)) = link {
                    if ui
                        .add(Button::new(format!("{text}   ›")).frame(false))
                        .clicked()
                    {
                        self.open_game(i, page);
                    }
                } else if self.needs_install(i) {
                    if ui.add_enabled(idle, cinema::primary("Install…")).clicked() {
                        self.open_restore(i);
                    }
                } else {
                    ui.menu_button(menu_title("Manage"), |ui| {
                        ui.set_min_width(186.);
                        let path = main_path(g);
                        let exists = path.exists();
                        if ui.add_enabled(exists, Button::new(FINDER)).clicked() {
                            ui.close_menu();
                            self.reveal_path(path);
                        }
                        if ui
                            .add_enabled(!self.cloud.engaged(), Button::new("Edit paths…"))
                            .clicked()
                        {
                            ui.close_menu();
                            self.edit = Some((i, g.clone()));
                        }
                        if exists {
                            ui.separator();
                            if self.removal_ui(ui, i, g) {
                                ui.close_menu();
                            }
                        }
                    });
                }
            });
        });
    }
    fn package_group(
        &mut self,
        ui: &mut Ui,
        i: usize,
        g: &Game,
        group: Group,
        parts: &[Part],
        idle: bool,
    ) {
        let rows = parts
            .iter()
            .enumerate()
            .filter(|(_, p)| p.group == group)
            .collect::<Vec<_>>();
        if rows.is_empty() && group != Data {
            return;
        }
        ui.push_id(group, |ui| {
            ui.add_space(4.);
            self.group_heading(ui, i, g, group, idle);
            panel().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 0.;
                if rows.is_empty() {
                    ui.colored_label(MUTED, "No linked game data.");
                }
                for (n, (idx, p)) in rows.into_iter().enumerate() {
                    ui.push_id(p.row_id(), |ui| {
                        if n > 0 {
                            divider(ui);
                        }
                        let state = &self.transfers.files;
                        let open = state.open == Some(group)
                            && state.expanded.map_or(n == 0, |key| key == p.row_id());
                        if state.focus && (open || n == 0) && state.open == Some(group) {
                            ui.scroll_to_cursor(Some(Align::Center));
                            self.transfers.files.focus = false;
                        }
                        let row = self.package_row(g, idx, p);
                        let art = (group == Art).then_some(p.path.as_path());
                        match row.draw(ui, open, art) {
                            Some(Action::Backup) if idle => {
                                if let Some(item) = &p.item {
                                    self.confirm_backup(i, vec![item.clone()]);
                                }
                            }
                            Some(Action::Transfer) => self.transfer_open(),
                            Some(_) => {
                                self.transfers.files.open = (!open).then_some(group);
                                self.transfers.files.expanded = (!open).then(|| p.row_id());
                            }
                            None => {}
                        }
                        if open {
                            divider(ui);
                            ui.scope(|ui| {
                                ui.spacing_mut().item_spacing.y = 7.;
                                ui.add_space(7.);
                                self.package_details(ui, i, g, idx, p, idle);
                                ui.add_space(5.);
                            });
                        }
                    });
                }
            });
        });
    }
    fn related_rows(&mut self, ui: &mut Ui, i: usize) {
        let (state, color) = self.sync_status(i);
        let config = Row {
            name: "Configuration".into(),
            icon: '\u{e434}',
            size: String::new(),
            status: "Recovery points",
            color: MUTED,
            action: Action::Navigate,
        };
        let saves = Row {
            name: "Cloud saves".into(),
            icon: '\u{e1aa}',
            size: String::new(),
            status: if state == "Cloud saves" {
                "Not configured"
            } else {
                state
            },
            color,
            action: Action::Navigate,
        };
        ui.add_space(8.);
        panel().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.;
            for (j, (row, page)) in [(config, Page::Configuration), (saves, Page::Saves)]
                .into_iter()
                .enumerate()
            {
                if j > 0 {
                    divider(ui);
                }
                ui.push_id(j, |ui| {
                    if row.draw(ui, false, None).is_some() {
                        self.open_game(i, page);
                    }
                });
            }
        });
    }
}

fn location(ui: &mut Ui, icon: char, title: &str, description: &str) {
    let (r, res) = ui.allocate_exact_size(vec2(ui.available_width(), 43.), Sense::hover());
    symbol(ui, r.left_center() + vec2(12., 0.), icon, MUTED);
    let line = |dy| Rect::from_min_size(r.min + vec2(32., dy), vec2(r.width() - 32., 21.));
    caption(ui, line(0.), title, INK, true);
    caption(ui, line(21.), description, MUTED, false);
    res.on_hover_text(format!("{title}\n{description}"));
}

fn link(ui: &mut Ui, icon: char, text: &str, enabled: bool) -> Response {
    let mut job = text::LayoutJob::default();
    job.append(
        &icon.to_string(),
        0.,
        TextFormat::simple(face("icons", 18.), MUTED),
    );
    job.append(text, 7., TextFormat::simple(face("medium", 14.), INK));
    ui.add_enabled(enabled, Button::new(job).frame(false))
        .on_hover_cursor(CursorIcon::PointingHand)
}

impl App {
    fn package_details(
        &mut self,
        ui: &mut Ui,
        i: usize,
        g: &Game,
        idx: usize,
        p: &Part,
        idle: bool,
    ) {
        let exists = p.path.exists();
        let local = if !exists {
            "Not installed"
        } else if p.path == main_path(g) {
            self.installation_source(g)
        } else {
            p.path
                .file_name()
                .and_then(|v| v.to_str())
                .unwrap_or("Local file")
        };
        let remote = if self.db.remote.is_empty() {
            "Cloud storage"
        } else {
            &self.db.remote
        };
        let current = p.current(&self.snapshots);
        let size = current
            .map(|s| bytes(s.size()))
            .unwrap_or_else(|| "No linked version".into());
        let mut transfer = false;
        let mut backup = false;
        let mut reveal = false;
        let mut verify = false;
        let wide = ui.available_width() >= 490.;
        if wide {
            let r = ui.available_rect_before_wrap();
            ui.painter().vline(
                r.center().x,
                r.top()..=r.top() + 79.,
                Stroke::new(1_f32, BORDER),
            );
        }
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing=vec2(26.,4.);
            ui.spacing_mut().button_padding=vec2(6.,4.);
            ui.columns(if wide{2}else{1},|cols|{
                location(&mut cols[0],'\u{e256}',DEVICE,local);
                reveal=link(&mut cols[0],'\u{e256}',FINDER,exists).clicked();
                let ui=&mut cols[usize::from(wide)];
                if !wide {ui.add_space(7.);}
                location(ui,'\u{e1aa}',remote,&size);
                ui.horizontal_wrapped(|ui|{
                    ui.spacing_mut().item_spacing.x=6.;
                    verify=link(ui,'\u{e184}',"Verify",idle && current.is_some())
                        .on_hover_text("Download every block and verify its contents.").clicked();
                    if p.job.is_some(){
                        ui.separator();
                        transfer=ui.add(Button::new("View transfer").frame(false)).clicked();
                    }else if p.item.is_some(){
                        ui.separator();
                        backup=link(ui,'\u{e1ae}',"Back up…",idle)
                        .on_hover_text(if p.group==Data{
                            "Folder backups include hidden files. Back up again after store updates."
                        }else{
                            "Automatic checks pause for added, removed, hidden or potentially private files."
                        }).clicked();
                    }
                });
            });
        });
        divider(ui);
        ui.add_space(4.);
        if verify && let Some(s) = current {
            let snap = s.clone();
            let home = self.path.parent().unwrap().to_owned();
            self.start_scoped(
                "Checking every cloud block",
                Some((i, &collection_ui::label(&snap.kind))),
                move |v| {
                    collection::integrity::verify(&home, &v, &snap)?;
                    Ok(Task::Verified)
                },
            );
        }
        if transfer {
            self.transfer_open();
        }
        if backup && let Some(item) = &p.item {
            self.confirm_backup(i, vec![item.clone()]);
        }
        if reveal {
            self.reveal_path(&p.path);
        }
        if p.kind == Some(Kind::Data) || g.standalone_app() && p.kind == Some(Kind::Launcher) {
            self.game_data_setting(ui, i);
        }
        if let Some(j) = p.job
            && let Some(error) = &self.db.imports[j].error
        {
            ui.colored_label(WARN, error);
        }
        if p.item.is_some()
            && let Some(report) = self.transfers.files.checks.get(idx)
        {
            match report {
                Err(e) => {
                    ui.colored_label(WARN, e);
                }
                Ok(c) => {
                    if !c.differences.is_empty() {
                        ui.collapsing(quantity(c.differences.len(), "difference"), |ui| {
                            ScrollArea::vertical()
                                .id_salt(("diff", idx))
                                .max_height(180.)
                                .show_rows(ui, 18., c.differences.len(), |ui, range| {
                                    for n in range {
                                        ui.add(Label::new(&c.differences[n]).truncate())
                                            .on_hover_text(&c.differences[n]);
                                    }
                                });
                        });
                    }
                }
            }
        }

        if !p.path.as_os_str().is_empty() {
            let path = p.path.display().to_string();
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.small_button("Copy path").on_hover_text(&path).clicked() {
                        ui.ctx().copy_text(path.clone());
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(
                            Label::new(RichText::new(breadcrumb(&p.path)).color(MUTED).size(13.))
                                .truncate(),
                        )
                        .on_hover_text(path);
                    });
                });
            });
        }
        divider(ui);
        ui.add_space(3.);
        let key = ui.make_persistent_id(("versions", i));
        let mut open = ui.data(|m| m.get_temp::<bool>(key).unwrap_or(false));
        let label = if p.kind.is_none() {
            "Archive details".into()
        } else {
            format!("Versions & files   ·   {}", p.versions.len())
        };
        let (r, res) = ui.allocate_exact_size(vec2(ui.available_width(), 33.), Sense::click());
        let tone = if open || res.hovered() { LIME } else { INK };
        ui.painter().text(
            r.left_center(),
            Align2::LEFT_CENTER,
            &label,
            face("medium", 14.),
            tone,
        );
        let c = r.right_center() - vec2(6., 0.);
        let arrow = if open {
            vec![c + vec2(-4., 2.), c - vec2(0., 2.), c + vec2(4., 2.)]
        } else {
            vec![c - vec2(2., 4.), c + vec2(2., 0.), c + vec2(-2., 4.)]
        };
        ui.painter()
            .add(Shape::line(arrow, Stroke::new(1.6_f32, tone)));
        res.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), &label));
        if res.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            open = !open;
            ui.data_mut(|m| m.insert_temp(key, open));
        }
        if open {
            self.package_versions(ui, i, idx, p, idle);
            ui.add_space(5.);
        }
    }
    fn package_versions(&mut self, ui: &mut Ui, i: usize, idx: usize, p: &Part, idle: bool) {
        if p.kind.is_none() {
            for b in self
                .backups
                .iter()
                .filter(|b| b.title == self.db.games[i].title)
            {
                ui.label(format!(
                    "Archive   ·   {}   ·   {}",
                    b.kind,
                    b.hash.chars().take(12).collect::<String>()
                ));
            }
            if ui.button("Manage archives in Storage").clicked() {
                self.storage_page = cinema::StoragePage::Archives;
                self.tab = 4;
            }
            return;
        }
        if p.versions.is_empty() {
            ui.colored_label(MUTED, "No matching versions in the current inventory.");
        }
        for &n in &p.versions {
            let s = &self.snapshots[n];
            let current = Some(&s.listed_id) == p.reference.as_ref();
            let status = if current {
                "Linked version"
            } else if matches!(s.kind, Kind::Runtime(_)) {
                "Other version"
            } else {
                "Title match"
            };
            let mut verify = false;
            let mut restore = false;
            ui.push_id((&s.listed_id, idx), |ui| {
                Frame::new()
                    .fill(BG)
                    .stroke(Stroke::new(1_f32, BORDER))
                    .corner_radius(9.)
                    .inner_margin(12.)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        collection_ui::version_summary(ui, s, status, current, |ui| {
                            if !current {
                                verify = ui
                                    .add_enabled(idle, Button::new("Verify"))
                                    .on_hover_text("Download every block and verify its contents.")
                                    .clicked();
                            }
                            if s.kind == Kind::Data && current && !p.path.exists() {
                                restore = ui.add_enabled(idle, Button::new("Restore…")).clicked();
                            }
                        });
                    });
            });
            if verify {
                let snap = s.clone();
                let home = self.path.parent().unwrap().to_owned();
                self.start_scoped(
                    "Checking every cloud block",
                    Some((i, &collection_ui::label(&snap.kind))),
                    move |v| {
                        collection::integrity::verify(&home, &v, &snap)?;
                        Ok(Task::Verified)
                    },
                );
            } else if restore {
                let snapshot = s.clone();
                self.open_version(i, &snapshot);
            }
        }
    }

    fn previous_versions(
        &mut self,
        ui: &mut Ui,
        i: usize,
        g: &Game,
        idle: bool,
        current: Option<usize>,
    ) {
        let history: Vec<_> = self
            .snapshots
            .iter()
            .enumerate()
            .filter_map(|(n, s)| {
                let Kind::Runtime(build) = &s.kind else {
                    return None;
                };
                if let Some(index) = current {
                    let selected = &self.snapshots[index];
                    if s.platform != selected.platform || s.entry != selected.entry {
                        return None;
                    }
                }
                (g.previous_engines.get(build) == Some(&s.listed_id)).then_some(n)
            })
            .collect();
        if history.is_empty() {
            return;
        }
        let heading = format!("Previous versions ({})", history.len());
        CollapsingHeader::new(heading)
            .id_salt(("engine-history", i, current))
            .default_open(current.is_some())
            .show(ui, |ui| {
                ui.colored_label(
                    MUTED,
                    "Restore uses the current build. Older builds stay in the cloud until removed.",
                );
                for n in history {
                    panel().inner_margin(12.).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        self.previous_version_row(ui, g, n, idle);
                    });
                }
            });
    }

    fn previous_version_row(&mut self, ui: &mut Ui, g: &Game, n: usize, idle: bool) {
        let s = &self.snapshots[n];
        let Kind::Runtime(build) = &s.kind else {
            return;
        };
        let short = build.chars().take(10).collect::<String>();
        let mut verify = false;
        let mut remove = false;
        let mut restore = false;
        ui.push_id(&s.listed_id, |ui| {
            ui.add(Label::new(RichText::new(&s.title).font(face("medium", 16.))).truncate())
                .on_hover_text(&s.title);
            collection_ui::version_summary(ui, s, &format!("Build {short}"), false, |ui| {
                verify = ui.add_enabled(idle, Button::new("Verify")).clicked();
                restore = ui
                    .add_enabled(idle, Button::new("Restore a separate copy…"))
                    .clicked();
                ui.menu_button("More…", |ui| {
                    if ui
                        .add_enabled(
                            idle,
                            Button::new(
                                RichText::new("Delete from cloud…").color(Color32::LIGHT_RED),
                            ),
                        )
                        .clicked()
                    {
                        remove = true;
                        ui.close_menu();
                    }
                });
            });
        });
        if verify {
            let snap = s.clone();
            self.start("Verifying previous engine", move |v| {
                snap.verify_remote(&v)?;
                Ok(Task::Verified)
            });
        } else if restore {
            if let Some(dest) = rfd::FileDialog::new()
                .set_title("Choose a folder for a separate copy")
                .pick_folder()
                && let Err(e) = self.restore_separate(s.clone(), dest)
            {
                self.notice = e.to_string();
            }
        } else if remove {
            let message = format!(
                "Remove build {short} of {} from cloud storage? LudoKeep will verify the replacement and check for other games and recovery points first. Local files and saves stay on this device.",
                s.title
            );
            let choice = rfd::MessageDialog::new()
                .set_title("Delete previous engine version?")
                .set_description(message)
                .set_buttons(rfd::MessageButtons::OkCancelCustom(
                    "Delete from cloud".into(),
                    "Cancel".into(),
                ))
                .show();
            if choice == rfd::MessageDialogResult::Custom("Delete from cloud".into()) {
                let path = self.path.clone();
                let game = g.sync_id.clone();
                let build = build.clone();
                let digest = s.listed_id.clone();
                self.start("Checking replacement and recovery points", move |v| {
                    sync_stage::versions::remove(&path, &game, &build, &digest, &v)?;
                    Ok(Task::RemovedVersion(digest))
                });
            }
        }
    }

    pub(crate) fn game_files(&mut self, ui: &mut Ui, i: usize, g: &Game) {
        let parts = self.parts(g);
        self.scan_parts(ui.ctx(), i, &parts, false);
        let idle = !self.cloud.engaged()
            && !self.importing()
            && self.pending.is_none()
            && !self.db.remote.is_empty();

        ui.spacing_mut().item_spacing.y = 4.;
        ui.spacing_mut().button_padding = vec2(10., 6.);
        ui.spacing_mut().interact_size.y = 30.;
        let checked = self.transfers.files.checked.map(|t| t.elapsed().as_secs());
        let mut refresh = false;
        let mut full = false;
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.set_width(220.);
                ui.label(RichText::new("Files & backups").font(face("display", 27.)));
                ui.horizontal(|ui| {
                    ui.spacing_mut().interact_size.y = 20.;
                    ui.spacing_mut().button_padding = vec2(3., 0.);
                    let last = match checked {
                        None if self.transfers.files.full => "Checking contents…".into(),
                        None => "Checking local files…".into(),
                        Some(0..=59) => "Checked just now".into(),
                        Some(s) => format!("Checked {} min ago", s / 60),
                    };
                    ui.colored_label(MUTED, last)
                        .on_hover_text("Last local file check. Verify reads back a cloud version.");
                    refresh = ui
                        .add_enabled(
                            checked.is_some(),
                            Button::new(RichText::new("\u{e036}").font(face("icons", 19.)))
                                .frame(false),
                        )
                        .on_hover_text("Refresh local file listing")
                        .clicked();
                });
            });
            let actionable = parts
                .iter()
                .filter(|p| p.job.is_none() && p.item.is_some())
                .count();
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_enabled(
                        idle && actionable > 0,
                        Button::new({
                            let mut job = text::LayoutJob::default();
                            job.append(
                                "\u{e1ae}",
                                0.,
                                TextFormat::simple(face("icons", 19.), LIME),
                            );
                            job.append(
                                "Back up now",
                                7.,
                                TextFormat::simple(face("medium", 14.), LIME),
                            );
                            job
                        })
                        .stroke(Stroke::new(1_f32, LIME)),
                    )
                    .clicked()
                {
                    self.confirm_backup(
                        i,
                        parts
                            .iter()
                            .filter(|p| p.job.is_none())
                            .filter_map(|p| p.item.clone())
                            .collect(),
                    );
                }
                ui.menu_button(menu_title("Tools"), |ui| {
                    ui.set_min_width(168.);
                    if ui
                        .add_enabled(checked.is_some(), Button::new("Refresh listing"))
                        .clicked()
                    {
                        ui.close_menu();
                        refresh = true;
                    }
                    if ui
                        .add_enabled(checked.is_some() && idle, Button::new("Check contents"))
                        .on_hover_text("Compare local file bytes with the linked backup.")
                        .clicked()
                    {
                        ui.close_menu();
                        full = true;
                    }
                });
            });
        });
        if refresh || full {
            self.transfers.files.key = None;
            self.scan_parts(ui.ctx(), i, &parts, full);
        }
        if let Some(worker) = self
            .transfers
            .worker
            .as_ref()
            .filter(|w| parts.iter().any(|p| p.item.as_ref() == Some(&w.item)))
        {
            let meter = worker.meter.lock().unwrap().clone();
            let frac = (meter.done as f32 / meter.total.max(1) as f32).min(1.);
            ui.add(
                ProgressBar::new(frac)
                    .text(format!(
                        "{}   ·   {} / {}",
                        meter.phase,
                        bytes(meter.done),
                        bytes(meter.total)
                    ))
                    .fill(LIME),
            );
        }

        for group in [Data, Engines, Mods, Art] {
            self.package_group(ui, i, g, group, &parts, idle);
            if group == Engines && self.linked_vault(g) {
                self.previous_versions(ui, i, g, idle, None);
            }
        }
        self.related_rows(ui, i);
        ui.add_space(18.);
        divider(ui);
        ui.add_space(10.);
        ui.horizontal_wrapped(|ui|{
            ui.spacing_mut().item_spacing.x=8.;
            ui.spacing_mut().button_padding.x=4.;
            let active=self.linked_vault(g);
            let on=active&&!self.db.pause_assets;
            let (r,res)=ui.allocate_exact_size(vec2(42.,23.),Sense::click());
            let help=if active {
                "Library-wide checks for approved game data, engines, artwork and mods while idle. Saves sync separately."
            }else{
                "Set up library sync in Storage"
            };
            let res=res.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(help);
            res.widget_info(||WidgetInfo::selected(WidgetType::Checkbox,ui.is_enabled(),on,"Automatic backup"));
            ui.painter().rect_filled(r,12.,if on{LIME}else{Color32::from_gray(70)});
            ui.painter().circle_filled(pos2(if on{r.right()-11.5}else{r.left()+11.5},r.center().y),9.,if on{BG}else{INK});
            if res.clicked(){
                if active {self.db.pause_assets=on;self.save();}else{self.storage_library();}
            }
            ui.strong("Automatic backup").on_hover_text(help);
            ui.colored_label(MUTED,if active{"·  Library-wide"}else{"·  Set up"}).on_hover_text(help);
            let n=self.db.imports.len();
            let transfers=if n==0{"Transfers".into()}else{format!("Transfers  {n}")};
            ui.with_layout(Layout::right_to_left(Align::Center),|ui|{
                if link(ui,'\u{e098}',&transfers,true).clicked(){self.transfer_open();}
                ui.separator();
                if link(ui,'\u{e1de}',"Storage",true).clicked(){self.storage_library();}
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn row_distinguishes_matching_data_from_title_only_and_local_only() -> Result<()> {
        let (_tmp, mut app, _) = super::super::tests::fixture()?;
        let game = app.db.games[0].clone();
        let row = |app: &App| app.package_row(&game, 0, &app.parts(&game)[0]);
        assert_eq!(row(&app).status, "Cloud copy");
        app.transfers.files.checks.push(Ok(Check {
            size: 3,
            matched: true,
            ..Default::default()
        }));
        assert_eq!(row(&app).status, "Matches backup");
        app.transfers.files.checks.clear();
        app.db.receipts.clear();
        assert_eq!(row(&app).action, Action::Review);
        app.snapshots.clear();
        assert_eq!(row(&app).action, Action::Backup);
        app.listed = false;
        assert_eq!(row(&app).status, "Unconfirmed");
        Ok(())
    }
}

#[cfg(test)]
mod interaction_tests {
    use super::*;

    #[test]
    fn menus_keep_store_removal_separate_from_content_checks() -> Result<()> {
        let (_dir, mut app, ctx) = super::super::tests::fixture()?;
        let g = app.db.games[0].clone();
        app.scan_parts(&ctx, 0, &app.parts(&g), false);
        super::super::tests::finish_checks(&mut app, &ctx);
        let mut render = |events| {
            app.poll_file_checks(&ctx);
            let out = ctx.run(
                RawInput {
                    events,
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(610., 740.))),
                    ..Default::default()
                },
                |ctx| {
                    CentralPanel::default().show(ctx, |ui| app.game_files(ui, 0, &g));
                },
            );
            out.shapes
                .into_iter()
                .filter_map(|s| {
                    if let Shape::Text(t) = s.shape {
                        Some((t.galley.text().to_owned(), t.pos + t.galley.size() * 0.5))
                    } else {
                        None
                    }
                })
                .collect::<Vec<_>>()
        };
        let mut click = |key: &str| {
            render(vec![]);
            let labels = render(vec![]);
            let pos = labels
                .iter()
                .find(|(t, _)| t.starts_with(key))
                .unwrap_or_else(|| panic!("Missing {key} in {labels:?}"))
                .1;
            assert!(pos.y < 720.);
            render(vec![Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                render(vec![Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::default(),
                }]);
            }
            render(vec![]);
            render(vec![])
        };
        let menu = click("Manage");
        for name in [FINDER, "Edit paths…", "Uninstall via Steam…"] {
            assert!(menu.iter().any(|(t, _)| t == name), "{menu:?}");
        }
        click("Manage");
        let tools = click("Tools");
        assert!(tools.iter().any(|(t, _)| t == "Refresh listing"));
        assert!(!tools.iter().any(|(t, _)| t.starts_with("Uninstall")));
        click("Check contents");
        assert!(app.transfers.files.full);
        assert!(app.db.imports.is_empty() && app.edit.is_none());
        assert_eq!(fs::read(g.data.join("base"))?, b"one");
        Ok(())
    }
}

impl App {
    pub(crate) fn engine_versions(
        &mut self,
        ui: &mut Ui,
        i: usize,
        g: &Game,
        e: &Engine,
        idle: bool,
    ) {
        let parts = self.parts(g);
        self.scan_parts(ui.ctx(), i, &parts, false);
        let kind = if e.shared_id.is_empty() {
            Kind::Engine(e.name.clone())
        } else {
            Kind::Runtime(e.shared_id.clone())
        };
        let Some((idx, p)) = parts
            .iter()
            .enumerate()
            .find(|(_, p)| p.kind.as_ref() == Some(&kind))
        else {
            ui.colored_label(MUTED, "No local package or linked backup.");
            if ui.button("Files & backups").clicked() {
                self.open_engine_files(i);
            }
            return;
        };
        let row = self.package_row(g, idx, p);
        let snap = p.current(&self.snapshots).is_some();
        let mut verify = false;
        let display = if e.shared_id.is_empty() {
            p.reference.as_deref()
        } else {
            Some(e.shared_id.as_str())
        };
        let platform = arch::target(&e.exe);
        ui.colored_label(MUTED, &g.title);
        cinema::section().inner_margin(16.).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new("\u{e610}")
                        .font(face("icons", 24.))
                        .color(LIME),
                );
                ui.label(RichText::new(&e.name).font(face("medium", 17.)));
                ui.colored_label(LIME, "Current");
            });
            if let Some(id) = display {
                ui.monospace(format!("Build {}", id.chars().take(12).collect::<String>()))
                    .on_hover_text(id);
            }
            ui.horizontal_wrapped(|ui| {
                ui.label(if platform == "macos-aarch64" {
                    "Apple silicon".to_string()
                } else {
                    arch::label(&platform)
                });
                ui.colored_label(MUTED, "·");
                ui.label(row.size);
                ui.colored_label(row.color, row.status);
            });
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(installed(&e.exe), Button::new(FINDER))
                    .clicked()
                {
                    self.reveal_path(if e.package_root.exists() {
                        &e.package_root
                    } else {
                        &e.exe
                    });
                }
                if snap {
                    verify = ui.add_enabled(idle, Button::new("Verify")).clicked();
                }
                if ui.button("Files & backups").clicked() {
                    self.open_engine_files(i);
                }
            });
        });
        if verify && let Some(snap) = p.current(&self.snapshots).cloned() {
            let home = self.path.parent().unwrap().to_owned();
            self.start_scoped(
                "Checking every cloud block",
                Some((i, &collection_ui::label(&snap.kind))),
                move |v| {
                    collection::integrity::verify(&home, &v, &snap)?;
                    Ok(Task::Verified)
                },
            );
        }
        ui.add_space(9.);
        if self.linked_vault(g)
            && let Some(current) = p
                .versions
                .iter()
                .copied()
                .find(|&n| Some(&self.snapshots[n].listed_id) == p.reference.as_ref())
        {
            self.previous_versions(ui, i, g, idle, Some(current));
        }
        self.asset_rows(ui, i, true);
    }
}
