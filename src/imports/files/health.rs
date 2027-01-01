//! Coverage is scoped to the selected inventory. A reference, a matching
//! local file, a verified remote block and a synced save are different facts.
use super::*;

#[derive(Default)]
pub(crate) struct Health {
    filter: Filter,
    search: String,
    size: Option<(String, Result<u64, String>)>,
    measure: Option<(String, mpsc::Receiver<Result<u64, String>>)>,
    checking: Option<mpsc::Receiver<(Id, bool)>>,
    checks: BTreeMap<u64, (Instant, bool)>,
    rows: Option<(Instant, Id, std::sync::Arc<Vec<Entry>>)>,
    total: usize,
    done: usize,
}

#[derive(Default, Clone, Copy, PartialEq)]
enum Filter {
    #[default]
    All,
    Covered,
    Pending,
    Review,
    Saves,
}
struct Entry {
    index: usize,
    files: String,
    saves: &'static str,
    review: Option<String>,
    pending: bool,
    linked: bool,
    copies: usize,
    total: usize,
    conflict: bool,
    transfer_error: bool,
    save_issue: bool,
}

impl Entry {
    fn matches(&self, f: Filter) -> bool {
        match f {
            Filter::All => true,
            Filter::Covered => self.linked && !self.pending && self.review.is_none(),
            Filter::Review => self.review.is_some(),
            Filter::Pending => self.pending,
            Filter::Saves => self.save_issue,
        }
    }
}

fn usage(v: &Vault) -> Result<u64> {
    let root = v.root()?;
    let library = root
        .strip_suffix("/v1")
        .context("Unexpected storage root")?;
    let out = v.run(&["size", library, "--json"])?;
    let obj: serde_json::Value = serde_json::from_str(&out)?;
    ensure!(
        obj["sizeless"].as_u64().unwrap_or(0) == 0,
        "Some sizes unavailable"
    );
    obj["bytes"].as_u64().context("Storage size unavailable")
}

impl Health {
    pub(in crate::imports) fn running(&self) -> bool {
        self.measure.is_some() || self.checking.is_some()
    }
    pub(super) fn poll(&mut self, ctx: &Context) {
        if let Some((remote, rx)) = &self.measure {
            match rx.try_recv() {
                Ok(value) => {
                    self.size = Some((remote.clone(), value));
                    self.measure = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => self.measure = None,
                Err(_) => {}
            }
        }
        if let Some(rx) = &self.checking {
            loop {
                match rx.try_recv() {
                    Ok((key, ok)) => {
                        self.checks.insert(key.value(), (Instant::now(), ok));
                        self.done += 1;
                    }
                    Err(mpsc::TryRecvError::Disconnected) => {
                        self.checking = None;
                        break;
                    }
                    Err(_) => break,
                }
            }
        }
        self.checks
            .retain(|_, (time, _)| time.elapsed() < Duration::from_secs(300));
        if self.measure.is_some() || self.checking.is_some() {
            ctx.request_repaint_after(Duration::from_millis(200));
        }
    }
}

impl App {
    fn health_key(&self, i: usize, parts: &[Part]) -> Id {
        Id::new((
            self.file_owner(i),
            &self.db.games[i].sync_id,
            parts
                .iter()
                .map(|p| (&p.path, &p.reference, p.item.is_some()))
                .collect::<Vec<_>>(),
        ))
    }

    pub(super) fn audit_warning(&self, i: usize) -> bool {
        let h = &self.transfers.health;
        if !h.checks.values().any(|(_, ok)| !*ok) {
            return false;
        }
        h.checks
            .get(&self.health_key(i, &self.parts(&self.db.games[i])).value())
            .is_some_and(|(at, ok)| !*ok && at.elapsed() < Duration::from_secs(300))
    }

    fn audit_local(&mut self) {
        let mut work = Vec::new();
        for (i, g) in self
            .db
            .games
            .iter()
            .enumerate()
            .filter(|(i, _)| self.visible_in_library(*i))
        {
            let parts = self.parts(g);
            let key = self.health_key(i, &parts);
            let local = parts
                .iter()
                .filter_map(|p| Some((p.item.clone()?, p.current(&self.snapshots)?.clone())))
                .collect::<Vec<_>>();
            if !local.is_empty() {
                work.push((key, local));
            }
        }
        let home = self.path.parent().unwrap().to_owned();
        let (tx, rx) = mpsc::channel();
        let h = &mut self.transfers.health;
        h.total = work.len();
        h.done = 0;
        h.rows = None;
        h.checks.clear();
        h.checking = Some(rx);
        std::thread::spawn(move || {
            for (key, local) in work {
                let ok = local
                    .iter()
                    .all(|(item, s)| check(item, &home, Some(s), true).is_ok_and(|c| c.matched));
                if tx.send((key, ok)).is_err() {
                    break;
                }
            }
        });
    }

    fn health_entry(&self, i: usize) -> Entry {
        let g = &self.db.games[i];
        let parts = self.parts(g);
        let mut review = None;
        let mut pending = false;
        let mut transfer_error = false;
        let mut linked = 0;
        let mut count = 0;
        let mut original = false;
        let mut local = false;
        let conflict =
            !g.sync_id.is_empty() && self.linked_vault(g) && self.live.has_conflict(&g.sync_id);
        if conflict {
            review = Some("Sync conflict · resolve in Storage".to_string());
        }
        if self.transfers.unavailable || (!g.sync_vault.is_empty() && !self.linked_vault(g)) {
            review.get_or_insert("Storage unavailable or different library".into());
        }
        if self.linked_vault(g)
            && let Some(reason) = self
                .live
                .report
                .as_ref()
                .and_then(|r| r.game_review(&g.sync_id))
        {
            review.get_or_insert_with(|| reason.to_string());
        }
        for j in self.db.imports.iter().filter(|j| self.game_job(g, j)) {
            if let Some(error) = &j.error {
                transfer_error = true;
                review.get_or_insert_with(|| format!("Transfer · {error}"));
            } else {
                pending = true;
            }
        }
        for p in &parts {
            // Unlinked legacy title matches alone do not establish ownership.
            if p.path.as_os_str().is_empty() && p.reference.is_none() {
                continue;
            }
            count += 1;
            original |= p.group == Data && p.kind.is_some();
            local |= p.item.is_some();
            if p.current(&self.snapshots).is_some() {
                linked += 1;
            } else if p.job.is_none() && self.listed {
                review.get_or_insert_with(|| {
                    format!(
                        "{} · no linked backup",
                        p.kind
                            .as_ref()
                            .map(label)
                            .unwrap_or_else(|| "Archive".into())
                    )
                });
            }
            if !p.path.as_os_str().is_empty()
                && p.item.is_none()
                && recovery::managed_id(self.path.parent().unwrap(), &p.path).is_none()
            {
                review.get_or_insert("Local path unavailable".into());
            }
        }
        if !original && self.listed {
            review.get_or_insert("No original game data linked".into());
        }
        let compared = self
            .transfers
            .health
            .checks
            .get(&self.health_key(i, &parts).value())
            .filter(|(at, _)| at.elapsed() < Duration::from_secs(300))
            .map(|(_, ok)| *ok);
        let f = &self.transfers.files;
        if compared == Some(false)
            || (f.owner == Some(self.file_owner(i))
                && f.checked
                    .is_some_and(|at| at.elapsed() < Duration::from_secs(300))
                && f.checks
                    .iter()
                    .any(|c| !c.as_ref().is_ok_and(|r| r.differences.is_empty())))
        {
            review.get_or_insert("Local differences or unreadable files".into());
        }
        let covered = self.listed && original && count == linked;
        let files = if !self.listed {
            "Inventory pending".into()
        } else if covered && !local {
            "Cloud only".into()
        } else if covered && compared == Some(true) {
            "Local files match".into()
        } else {
            format!("{linked} of {count} linked")
        };
        let status = self.sync_status(i).0;
        let saves = if status == "Cloud saves" {
            "Sync off"
        } else {
            status
        };
        let save_issue = !matches!(
            status,
            "Synced" | "Sync enabled" | "Server saves" | "Waiting for first save" | "Syncing…"
        );
        Entry {
            index: i,
            files,
            saves,
            review,
            pending,
            linked: covered,
            copies: linked,
            total: count,
            conflict,
            transfer_error,
            save_issue,
        }
    }

    // Reuse filesystem results while the user scrolls. Never reuse row
    // indices across a library switch, reordering or a new audit result.
    fn health_rows(&mut self, ctx: &Context) -> std::sync::Arc<Vec<Entry>> {
        let indices = (0..self.db.games.len())
            .filter(|i| self.visible_in_library(*i))
            .collect::<Vec<_>>();
        let h = &self.transfers.health;
        let key = Id::new((
            &self.db.remote,
            self.listed,
            self.transfers.unavailable,
            self.snapshots.len(),
            self.db.imports.len(),
            h.done,
            h.checks.len(),
            indices
                .iter()
                .map(|&i| (self.file_owner(i), &self.db.games[i].sync_id))
                .collect::<Vec<_>>(),
        ));
        let ttl = Duration::from_secs(2);
        if let Some((time, old, rows)) = &h.rows
            && key == *old
            && time.elapsed() < ttl
        {
            ctx.request_repaint_after(ttl.saturating_sub(time.elapsed()));
            return rows.clone();
        }
        let rows = std::sync::Arc::new(
            indices
                .into_iter()
                .map(|i| self.health_entry(i))
                .collect::<Vec<_>>(),
        );
        self.transfers.health.rows = Some((Instant::now(), key, rows.clone()));
        ctx.request_repaint_after(ttl);
        rows
    }

    pub(crate) fn version_key(&self, i: usize) -> cinema::VersionKey {
        (
            self.db.remote.clone(),
            Some((i, self.file_owner(i))),
            self.db.games[i].title.clone(),
        )
    }
    pub(crate) fn version_rows(&self, key: &cinema::VersionKey) -> Option<Vec<(usize, bool)>> {
        let (remote, index, title) = key;
        if remote != &self.db.remote {
            return None;
        }
        let mut found = BTreeMap::new();
        if let Some((i, owner)) = *index {
            if i >= self.db.games.len()
                || !self.visible_in_library(i)
                || self.file_owner(i) != owner
            {
                return None;
            }
            for p in self.parts(&self.db.games[i]) {
                for n in p.versions {
                    let linked = p.reference.as_ref() == Some(&self.snapshots[n].listed_id);
                    *found.entry(n).or_insert(false) |= linked;
                }
            }
        }
        for (n, s) in self.snapshots.iter().enumerate() {
            if s.title == *title {
                found.entry(n).or_insert(false);
            }
        }
        let mut rows = found.into_iter().collect::<Vec<_>>();
        rows.sort_by_key(|&(n, linked)| (!linked, !self.snapshots[n].primary()));
        Some(rows)
    }
    pub(crate) fn library_health(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui|{
            ui.label(RichText::new("Game backups").font(face("display",27.)));
            ui.with_layout(Layout::right_to_left(Align::Center),|ui|{
                if ui.add_enabled(!self.install_inventory_pending(),Button::new("Refresh")).on_hover_text("Refresh cloud inventory").clicked(){self.refresh_install_inventory();}
                    let h=&self.transfers.health;
                    let busy=h.checking.is_some();
                    let title=if busy{format!("Checking {} / {}",h.done,h.total)}else{"Check local contents".into()};
                    if ui.add_enabled(!busy && self.listed && !self.cloud.engaged(),Button::new(title)).on_hover_text("Read local packages and compare their contents with linked cloud versions. No upload.").clicked(){
                        self.audit_local();
                    }
                    if ui.add_enabled(self.transfers.health.measure.is_none()&&!self.db.remote.is_empty(),Button::new("Measure storage")).on_hover_text("Count files under LudoKeep in the selected encrypted library. This can take time.").clicked(){
                        let v=self.db.vault();
                        let (tx,rx)=mpsc::channel();
                        self.transfers.health.measure=Some((self.db.remote.clone(),rx));
                        std::thread::spawn(move||{let _=tx.send(usage(&v).map_err(|e|e.to_string()));});
                    }
                });
            });
        let h = &self.transfers.health;
        let size = match &h.size {
            _ if h.measure.is_some() => "Measuring…".into(),
            Some((name, Ok(n))) if name == &self.db.remote => format!("{} in LudoKeep", bytes(*n)),
            Some((name, Err(_))) if name == &self.db.remote => "Size unavailable · retry".into(),
            _ => "Size not measured".into(),
        };
        ui.colored_label(
            MUTED,
            format!("Game data, engines, mods and artwork   ·   {size}"),
        );
        let entries = self.health_rows(ui.ctx());
        let reviews = entries.iter().filter(|r| r.review.is_some()).count();
        if reviews > 0 {
            ui.add_space(10.);
            cinema::section().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let msg = if reviews == 1 {
                        "1 game needs review".to_string()
                    } else {
                        format!("{reviews} games need review")
                    };
                    ui.colored_label(WARN, RichText::new(msg).strong());
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add(cinema::primary("Review changes")).clicked() {
                            self.transfers.health.filter = Filter::Review;
                            self.transfers.health.search.clear();
                        }
                    });
                });
            });
        }
        if self.live.vault.is_none()
            || entries.iter().any(|e| e.conflict)
            || self.live.requires_attention()
        {
            self.library_sync_status(ui);
        } else {
            ui.collapsing("Library sync & automatic backups", |ui| {
                self.library_sync_status(ui)
            });
        }
        ui.add_space(10.);
        let h = &mut self.transfers.health;
        ui.horizontal(|ui| {
            let filters = [
                (Filter::All, "All games"),
                (Filter::Covered, "Files linked"),
                (Filter::Pending, "Pending"),
                (Filter::Review, "Needs review"),
                (Filter::Saves, "Check saves"),
            ];
            let selected = filters.iter().find(|(f, _)| h.filter == *f).unwrap().1;
            ComboBox::from_id_salt("coverage")
                .width(170.)
                .selected_text(selected)
                .show_ui(ui, |ui| {
                    for (filter, label) in filters {
                        let count = entries.iter().filter(|r| r.matches(filter)).count();
                        ui.selectable_value(&mut h.filter, filter, format!("{label}   {count}"));
                    }
                });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add(
                    TextEdit::singleline(&mut h.search)
                        .hint_text("Search games")
                        .desired_width(200.),
                );
            });
        });
        ui.add_space(10.);
        let query = h.search.trim().to_lowercase();
        let filter = h.filter;
        let mut rows = entries
            .iter()
            .filter(|r| {
                r.matches(filter) && self.db.games[r.index].title.to_lowercase().contains(&query)
            })
            .collect::<Vec<_>>();
        rows.sort_by_key(|r| {
            (
                r.review.is_none(),
                !r.pending,
                self.db.games[r.index].title.to_lowercase(),
            )
        });
        let wide = ui.available_width() >= 790.;
        if !rows.is_empty() {
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.), Sense::hover());
            for (dx, name) in [
                (14., "GAME"),
                (r.width() - if wide { 494. } else { 300. }, "LINKED COPIES"),
                (r.width() - 340., "STATUS"),
            ] {
                if !wide && name == "STATUS" {
                    continue;
                }
                ui.painter().text(
                    r.min + vec2(dx, 1.),
                    Align2::LEFT_TOP,
                    name,
                    face("medium", 12.),
                    MUTED,
                );
            }
        }
        let mut show_sync = false;
        for e in &rows {
            let i = e.index;
            ui.push_id(i, |ui| {
                let (r, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 82.), Sense::hover());
                if !ui.is_rect_visible(r) {
                    return;
                }
                ui.painter().rect_filled(r, 10., PANEL);
                let cover = Rect::from_min_size(r.min + vec2(13., 10.), vec2(43., 62.));
                let tex = self.artwork(ui.ctx(), i, true);
                paint_image(ui.painter(), cover, &tex);
                let x = r.right() - if wide { 494. } else { 300. };
                let title =
                    Rect::from_min_max(r.min + vec2(68., 14.), pos2(x - 10., r.top() + 39.));
                caption(ui, title, &self.db.games[i].title, INK, true);
                let title_hit = ui
                    .interact(title, ui.id().with("title"), Sense::click())
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .on_hover_text(format!("{} · Files & backups", self.db.games[i].title));
                let reason = e.review.as_deref().unwrap_or(if e.pending {
                    "Backup queued"
                } else if e.files.ends_with(" linked") {
                    "Cloud copies linked"
                } else {
                    &e.files
                });
                let status = if wide {
                    Rect::from_min_size(r.min + vec2(r.width() - 340., 29.), vec2(210., 24.))
                } else {
                    title.translate(vec2(0., 28.))
                };
                let color = if e.review.is_some() {
                    WARN
                } else if e.pending || !e.linked {
                    MUTED
                } else {
                    LIME
                };
                caption(ui, status, reason, color, false);
                ui.interact(status, ui.id().with("reason"), Sense::hover())
                    .on_hover_text(reason);
                let mut files = title_hit.clicked();
                if wide {
                    let save = title.translate(vec2(0., 28.));
                    caption(
                        ui,
                        save,
                        &format!("Saves · {}", e.saves),
                        if e.save_issue { WARN } else { MUTED },
                        false,
                    );
                    if ui
                        .interact(save, ui.id().with("save"), Sense::click())
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .on_hover_text("Open Cloud saves")
                        .clicked()
                    {
                        self.tab = 0;
                        self.open_game(i, Page::Saves);
                    }
                }
                let pos = pos2(x, r.top() + 20.);
                if self.listed && !self.transfers.unavailable && e.total > 0 {
                    ui.painter().text(
                        pos,
                        Align2::LEFT_TOP,
                        format!("{} of {}", e.copies, e.total),
                        face("medium", 14.),
                        INK,
                    );
                    let bar = Rect::from_min_size(
                        pos + vec2(0., 29.),
                        vec2(if wide { 120. } else { 94. }, 5.),
                    );
                    ui.painter().rect_filled(bar, 3., BORDER);
                    if e.copies > 0 {
                        ui.painter().rect_filled(
                            Rect::from_min_size(
                                bar.min,
                                vec2(bar.width() * e.copies as f32 / e.total as f32, 5.),
                            ),
                            3.,
                            if e.review.is_some() { WARN } else { LIME },
                        );
                    }
                } else {
                    ui.painter()
                        .text(pos, Align2::LEFT_TOP, "Unknown", face("medium", 14.), MUTED);
                }
                let action = if e.conflict {
                    "Resolve"
                } else if e.pending || e.transfer_error {
                    "Transfers"
                } else if self.needs_install(i) {
                    "Install…"
                } else if e.review.is_some() {
                    "Review files"
                } else {
                    "Files & backups"
                };
                let x = r.right() - if wide { 123. } else { 189. };
                let w = r.right() - x - 10.;
                let btn = |y| Rect::from_min_size(pos2(x, r.top() + y), vec2(w, 30.));
                if ui.put(btn(8.), Button::new("Versions  ›")).clicked() {
                    self.storage_view.versions = Some(self.version_key(i));
                    self.storage_view.component.clear();
                }
                if ui
                    .put(
                        btn(44.),
                        Button::new(RichText::new(action).size(12.)).frame(false),
                    )
                    .clicked()
                {
                    if e.conflict {
                        show_sync = true;
                    } else if e.pending || e.transfer_error {
                        self.transfer_open();
                    } else if self.needs_install(i) {
                        self.open_restore(i);
                    } else {
                        files = true;
                    }
                }
                if files {
                    self.tab = 0;
                    self.open_game(i, Page::Files);
                }
            });
        }
        if show_sync {
            ui.scroll_to_rect(
                Rect::from_min_size(ui.min_rect().min, vec2(1., 1.)),
                Some(Align::TOP),
            );
        }
        let mut extra = BTreeMap::new();
        if filter == Filter::All {
            let mut titles = std::collections::BTreeSet::new();
            let mut mapped = std::collections::BTreeSet::new();
            for e in entries.iter() {
                let g = &self.db.games[e.index];
                titles.insert(&g.title);
                mapped.insert(&g.sync_data);
                mapped.extend(g.sync_assets.values());
            }
            for (index, s) in self.snapshots.iter().enumerate() {
                if titles.contains(&s.title)
                    || mapped.contains(&s.listed_id)
                    || !s.title.to_lowercase().contains(&query)
                {
                    continue;
                }
                let candidate = extra.entry(s.title.clone()).or_insert(None);
                if s.primary() || s.kind == Kind::Launcher {
                    *candidate = Some(index);
                }
            }
            let mut install = None;
            for (title, primary) in &extra {
                cinema::section().show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.strong(title);
                        ui.colored_label(MUTED, "Cloud only");
                        if ui.button("Versions  ›").clicked() {
                            self.storage_view.versions =
                                Some((self.db.remote.clone(), None, title.clone()));
                            self.storage_view.component.clear();
                        }
                        if let Some(n) = primary
                            && ui
                                .add_enabled(
                                    self.inventory_ready()
                                        && self.pending.is_none()
                                        && !self.cloud.engaged(),
                                    Button::new("Install…"),
                                )
                                .clicked()
                        {
                            install = Some(*n);
                        }
                    });
                });
            }
            if let Some(n) = install {
                let s = &self.snapshots[n];
                match s.path(self.path.parent().unwrap()) {
                    Ok(path) => {
                        let mut g = Game {
                            title: s.title.clone(),
                            ..Default::default()
                        };
                        if s.kind == Kind::Data {
                            g.data = path;
                        } else {
                            g.launch = path;
                        }
                        self.db.games.push(g);
                        self.save();
                        self.open_restore(self.db.games.len() - 1);
                    }
                    Err(err) => self.notice = err.to_string(),
                }
            }
        }
        if rows.is_empty() && extra.is_empty() {
            ui.colored_label(MUTED, "No games match this view.");
        }
        ui.add_space(8.);
        ui.colored_label(MUTED,"Linked copies are recorded in the cloud. Check local contents to compare files. Saves are tracked separately.");
        if ui
            .add_enabled(
                self.pending.is_none() && !self.cloud.engaged(),
                Button::new("Import game"),
            )
            .clicked()
        {
            self.add();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn complete(app: &mut App, ctx: &Context) {
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            app.transfers.health.poll(ctx);
            if app.transfers.health.checking.is_none() {
                break;
            }
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    #[test]
    fn unchecked_auto_saves_are_not_sync_problems() -> Result<()> {
        let (_tmp, mut app, _ctx) = super::super::tests::fixture()?;
        let remote = app.db.remote.clone();
        let profile = app.db.games[0].profile_mut();
        profile.enabled = true;
        profile.approved_remote = remote;
        profile.folders[saves::PLATFORM] = "saves".into();
        let row = app.health_entry(0);
        assert_eq!(row.saves, "Sync enabled");
        assert!(!row.matches(Filter::Saves));
        app.db.games[0].profile_mut().approved_remote = "other".into();
        assert!(app.health_entry(0).matches(Filter::Saves));
        Ok(())
    }

    #[test]
    fn coverage_requires_bound_packages_and_separates_saves() -> Result<()> {
        let (_tmp, mut app, ctx) = super::super::tests::fixture()?;
        let rows = app.health_rows(&ctx);
        assert!(std::sync::Arc::ptr_eq(&rows, &app.health_rows(&ctx)));
        assert!(app.health_entry(0).matches(Filter::Covered));
        assert!(app.health_entry(0).matches(Filter::Saves));
        app.audit_local();
        complete(&mut app, &ctx);
        assert_eq!(app.health_entry(0).files, "Local files match");
        fs::write(app.db.games[0].data.join("base"), b"two")?;
        app.audit_local();
        complete(&mut app, &ctx);
        assert!(app.health_entry(0).matches(Filter::Review));
        assert!(!app.health_entry(0).matches(Filter::Covered));
        assert_eq!(app.backup_summary(0).0, "Check files");
        assert!(app.health_rows(&ctx)[0].matches(Filter::Review));
        app.db.receipts.clear();
        assert!(app.health_entry(0).matches(Filter::Review));
        app.enqueue_import(&app.db.games[0].clone());
        assert!(app.health_entry(0).matches(Filter::Pending));
        app.db.imports[0].error = Some("Retry failed".into());
        assert!(app.health_entry(0).matches(Filter::Review));
        assert!(!app.health_entry(0).matches(Filter::Pending));
        assert!(app.health_entry(0).transfer_error);
        app.db.games.clear();
        assert!(app.health_rows(&ctx).is_empty());
        Ok(())
    }

    #[test]
    fn version_browser_scopes_links_and_rejects_stale_selections() -> Result<()> {
        let (_tmp, mut app, ctx) = super::super::tests::fixture()?;
        let key = app.version_key(0);
        let mut alternative = app.snapshots[0].clone();
        alternative.platform = "other".into();
        alternative.listed_id = alternative.id()?;
        app.snapshots.insert(0, alternative);
        assert_eq!(app.version_rows(&key), Some(vec![(1, true), (0, false)]));
        let before = serde_json::to_vec(&app.db)?;
        app.storage_library();
        app.storage_view.versions = Some(key.clone());
        for width in [860., 1220.] {
            let result = ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 620.))),
                    ..Default::default()
                },
                |ctx| {
                    CentralPanel::default().show(ctx, |ui| app.utility_page(ui));
                },
            );
            let mut labels = Vec::new();
            for shape in result.shapes {
                if let Shape::Text(t) = shape.shape {
                    labels.push(t.galley.text().to_owned());
                }
            }
            for label in [
                "Cloud versions",
                "Linked copy",
                "Title match",
                "Choose folder…",
                "Files & backups",
            ] {
                assert!(
                    labels.iter().any(|s| s == label),
                    "{label} missing at {width}"
                );
            }
            assert!(!labels.iter().any(|s| s == "Install"));
        }
        assert_eq!(before, serde_json::to_vec(&app.db)?);
        assert!(app.pending.is_none());
        app.db.remote = "different".into();
        assert!(app.version_rows(&key).is_none());
        app.db.remote = key.0.clone();
        app.db.games[0].title = "Replacement".into();
        assert!(app.version_rows(&key).is_none());
        Ok(())
    }
    #[test]
    fn health_dimensions_and_missing_asset() -> Result<()> {
        let (tmp, mut app, ctx) = super::super::tests::fixture()?;
        app.db.games[0].cover = tmp.path().join("missing.png");
        assert!(!app.health_entry(0).linked);
        for width in [860., 1220.] {
            let _ = ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 620.))),
                    ..Default::default()
                },
                |ctx| {
                    CentralPanel::default().show(ctx, |ui| {
                        app.tab = 6;
                        app.utility_page(ui);
                        assert!(ui.min_rect().right() <= width);
                    });
                },
            );
        }
        Ok(())
    }

    #[test]
    #[ignore = "isolated encrypted storage"]
    fn measure_only_selected_library() -> Result<()> {
        ensure!(
            std::env::var("LK_DISPOSABLE").as_deref() == Ok("yes"),
            "Isolated vault required"
        );
        let db = Library {
            remote: "healthfixture".into(),
            bin: "rclone".into(),
            ..Default::default()
        };
        let v = db.vault();
        let tmp = tempfile::tempdir()?;
        let file = tmp.path().join("test");
        fs::write(&file, b"123456")?;
        for name in ["LudoKeep/v1/example", "LudoKeep/v2/example", "unrelated"] {
            v.run(&[
                "copyto",
                file.to_str().unwrap(),
                &format!("healthfixture:{name}"),
            ])?;
        }
        assert_eq!(usage(&v)?, 12);
        Ok(())
    }
}
