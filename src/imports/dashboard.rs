use super::*;
use crate::{
    cinema::{BORDER, face},
    traffic::Stats,
};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    time::Instant,
};
const BLUE: Color32 = Color32::from_rgb(110, 216, 252);
const WARN: Color32 = Color32::from_rgb(255, 170, 118);
#[derive(Clone)]
struct GameTask {
    index: usize,
    title: String,
    component: String,
    remote: String,
    badge: String,
}
#[derive(Clone)]
struct Action {
    game: Option<GameTask>,
    finished: Option<Instant>,
    name: String,
    meter: Meter,
    error: Option<String>,
}
#[derive(Default)]
pub struct Dash {
    live: [Option<Action>; 3],
    recent: VecDeque<Action>,
    samples: VecDeque<(Instant, [u64; 2])>,
    pace: Option<Pace>,
    graph: VecDeque<[f32; 2]>,
    sizes: HashMap<PathBuf, Option<u64>>,
    scan: Option<mpsc::Receiver<(PathBuf, Option<u64>)>>,
    folded: HashSet<(String, String)>,
    filter: usize,
    query: String,
}
struct Pace {
    meter: Meter,
    phase: &'static str,
    start: Instant,
    initial: u64,
    progress: u64,
    changed: Instant,
}
impl Pace {
    fn update(current: &mut Option<Self>, meter: &Meter, now: Instant) {
        let s = meter.lock().unwrap();
        if let Some(p) = current
            && std::sync::Arc::ptr_eq(&p.meter, meter)
            && p.phase == s.phase
            && p.progress <= s.done
        {
            if s.done != p.progress {
                p.progress = s.done;
                p.changed = now;
            }
        } else {
            *current = Some(Self {
                meter: meter.clone(),
                phase: s.phase,
                start: now,
                initial: s.done,
                progress: s.done,
                changed: now,
            });
        }
    }
    fn estimate(&self, s: &Stats, now: Instant) -> Option<String> {
        if s.stop || s.phase != self.phase || s.total <= s.done || s.done <= self.initial {
            return None;
        }
        let elapsed = now.duration_since(self.start).as_secs_f64();
        if elapsed < 3. || now.duration_since(self.changed) > Duration::from_secs(20) {
            return None;
        }
        let seconds =
            ((s.total - s.done) as f64 * elapsed / (s.done - self.initial) as f64).ceil() as u64;
        Some(if seconds >= 3600 {
            format!(
                "About {} h {} min left in this step",
                seconds / 3600,
                (seconds % 3600) / 60
            )
        } else if seconds >= 60 {
            format!("About {} min left in this step", seconds.div_ceil(60))
        } else {
            format!("About {seconds} s left in this step")
        })
    }
}

impl Dash {
    pub(crate) fn describe(
        &mut self,
        meter: &Meter,
        index: usize,
        db: &Library,
        component: &str,
        badge: &str,
    ) {
        if let Some(a) = self
            .live
            .iter_mut()
            .flatten()
            .find(|a| std::sync::Arc::ptr_eq(meter, &a.meter))
        {
            a.game = Some(GameTask {
                index,
                title: db.games[index].title.clone(),
                component: component.to_string(),
                remote: db.remote.clone(),
                badge: badge.to_string(),
            });
        }
    }
    pub(crate) fn active_stats(&self) -> Option<Stats> {
        self.live[0]
            .as_ref()
            .map(|a| a.meter.lock().unwrap().clone())
    }

    pub(crate) fn reset_filter(&mut self) {
        self.filter = 0;
        self.query.clear();
    }
    pub(crate) fn begin_download(&mut self, title: &str) -> Meter {
        let meter = Meter::default();
        self.live[2] = Some(Action {
            game: None,
            finished: None,
            name: format!("Restoring {title}"),
            meter: meter.clone(),
            error: None,
        });
        meter
    }
    pub(crate) fn finish_download(&mut self, error: Option<String>) {
        if let Some(mut a) = self.live[2].take()
            && error.is_none()
        {
            a.finished = Some(Instant::now());
            self.recent.push_front(a);
            self.recent.truncate(30);
        }
    }
    pub fn begin(&mut self, sync: bool, name: &str) -> Meter {
        let meter = Meter::default();
        self.live[usize::from(sync)] = Some(Action {
            game: None,
            finished: None,
            name: name.into(),
            meter: meter.clone(),
            error: None,
        });
        meter
    }
    pub fn finish(&mut self, sync: bool, error: Option<String>) {
        if let Some(mut a) = self.live[usize::from(sync)].take() {
            a.error = error;
            a.finished = Some(Instant::now());
            self.recent.push_front(a);
            self.recent.truncate(30)
        }
    }
    fn sample(&mut self, now: Instant, bytes: [u64; 2]) {
        if let Some((prev, _)) = self.samples.back() {
            let dt = now.duration_since(*prev).as_secs_f32();
            if dt < 0.5 {
                return;
            }
            if dt > 2. {
                self.samples.clear();
                self.graph.clear();
            }
        }
        self.samples.push_back((now, bytes));
        while self.samples.len() > 9 {
            self.samples.pop_front();
        }
        let (start, base) = self.samples[0];
        let elapsed = now.duration_since(start).as_secs_f32().max(0.5);
        self.graph
            .push_back([0, 1].map(|j| bytes[j].saturating_sub(base[j]) as f32 / elapsed));
        while self.graph.len() > 120 {
            self.graph.pop_front();
        }
    }
}
fn size(n: u64) -> String {
    if n >= 1_000_000_000 {
        format!("{:.2} GB", n as f64 / 1e9)
    } else if n >= 1_000_000 {
        format!("{:.0} MB", n as f64 / 1e6)
    } else if n >= 1000 {
        format!("{} KB", n / 1000)
    } else {
        format!("{n} B")
    }
}
fn ratio(n: u64, t: u64) -> f32 {
    (n as f64 / t.max(1) as f64).min(1.) as f32
}
fn text(ui: &Ui, p: Pos2, s: impl ToString, n: f32, c: Color32) {
    ui.painter().text(
        p,
        Align2::LEFT_CENTER,
        s.to_string(),
        face(if n >= 17. { "display" } else { "medium" }, n),
        c,
    );
}
fn clip(ui: &mut Ui, r: Rect, s: &str, n: f32, c: Color32) {
    let font = face(if n >= 17. { "display" } else { "medium" }, n);
    let galley = ui.painter().layout_job(text::LayoutJob {
        wrap: text::TextWrapping {
            max_width: r.width().max(1.),
            max_rows: 1,
            break_anywhere: true,
            ..Default::default()
        },
        ..text::LayoutJob::simple_singleline(s.to_owned(), font, c)
    });
    ui.painter().galley(
        pos2(r.left(), r.center().y - galley.size().y / 2.),
        galley,
        c,
    );
}
fn line(p: &Painter, r: Rect, progress: f32) {
    p.rect_filled(r, 3., Color32::from_gray(59));
    if progress > 0. {
        p.rect_filled(
            Rect::from_min_size(r.min, vec2(r.width() * progress, r.height())),
            3.,
            LIME,
        );
    }
}
fn metric(ui: &Ui, r: Rect, j: usize, graph: &VecDeque<[f32; 2]>) {
    let p = ui.painter();
    let col = [LIME, BLUE][j];
    p.rect(
        r,
        16.,
        PANEL,
        Stroke::new(1_f32, BORDER),
        StrokeKind::Inside,
    );
    text(
        ui,
        r.min + vec2(22., 30.),
        ["↑  Upload", "↓  Download"][j],
        14.,
        col,
    );
    let rate = graph.back().map_or(0., |v| v[j]);
    let (value, unit) = if rate >= 1e6 || rate == 0. {
        (rate / 1e6, "MB/s")
    } else {
        (rate / 1e3, "KB/s")
    };
    let pos = r.min + vec2(22., 70.);
    let end = p.text(
        pos,
        Align2::LEFT_CENTER,
        format!("{value:.1}"),
        face("display", if r.width() < 365. { 24. } else { 32. }),
        INK,
    );
    text(ui, pos2(end.right() + 6., pos.y + 5.), unit, 13., MUTED);
    let plot = Rect::from_min_max(
        pos2(
            (r.left() + r.width() * 0.43).max(end.right() + 58.),
            r.top() + 21.,
        ),
        r.max - vec2(20., 20.),
    );
    for i in 0..4 {
        p.hline(
            plot.x_range(),
            plot.top() + plot.height() * i as f32 / 3.,
            Stroke::new(1_f32, BORDER),
        );
    }
    let peak = graph.iter().map(|v| v[j]).fold(1f32, f32::max) * 1.1;
    let mut last = None;
    for (i, v) in graph.iter().enumerate() {
        let pt = pos2(
            plot.right() - plot.width() * (graph.len() - 1 - i) as f32 / 119.,
            plot.bottom() - plot.height() * v[j] / peak,
        );
        if let Some(a) = last {
            let a: Pos2 = a;
            p.add(Shape::convex_polygon(
                vec![a, pt, pos2(pt.x, plot.bottom()), pos2(a.x, plot.bottom())],
                col.gamma_multiply(0.11),
                Stroke::NONE,
            ));
            p.line_segment([a, pt], Stroke::new(1.6_f32, col));
        }
        last = Some(pt);
    }
}
#[derive(Clone)]
struct Asset {
    index: usize,
    name: String,
    kind: usize,
    bytes: Option<u64>,
    state: usize,
    stats: Stats,
    error: Option<String>,
}
impl Asset {
    fn verified(&self) -> u64 {
        match self.state {
            1 if self.stats.phase != "Uploading archive" => self.stats.done,
            _ => 0,
        }
    }
}
enum Command {
    Retry(usize),
    Remove(usize),
}
struct Group {
    key: (String, String),
    assets: Vec<Asset>,
}
const KINDS: [&str; 7] = [
    "Game data",
    "Artwork",
    "Engines",
    "Launcher",
    "Save files",
    "Archive",
    "Mods",
];
const ICONS: [char; 7] = [
    '\u{e256}', '\u{e2ca}', '\u{e32e}', '\u{e32e}', '\u{e256}', '\u{e00c}', '\u{e32e}',
];
// Persist only the upload category, opaque lookup keys, timestamp and size.
// Filenames, local paths, errors and credentials never enter this history.
#[derive(Serialize, Deserialize)]
pub(crate) struct Completed {
    game: String,
    library: String,
    category: usize,
    bytes: u64,
    at: u64,
}
fn token(value: &str) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(value.as_bytes()))
}

impl Item {
    fn category(&self) -> usize {
        match self {
            Item::Archive { .. } => 5,
            Item::Part(s) => match &s.kind {
                Kind::Data => 0,
                Kind::Art | Kind::Cover => 1,
                Kind::Engine(_) | Kind::Runtime(_) => 2,
                Kind::Launcher => 3,
                Kind::Profile(_) => 4,
                Kind::Mods | Kind::Mod(_) => 6,
            },
        }
    }
}
impl App {
    pub(super) fn record_completed(&mut self, item: &Item, bytes: u64) {
        let (title, _, remote, _) = item.fields();
        self.db.transfer_history.insert(
            0,
            Completed {
                game: token(title),
                library: token(remote),
                category: item.category(),
                bytes,
                at: recovery::now(),
            },
        );
        self.db.transfer_history.truncate(30);
    }
    fn completed_rows(&mut self, ui: &mut Ui, query: &str, key: &str) -> bool {
        if self.db.transfer_history.is_empty() {
            return false;
        }
        let mut shown = false;
        let names = self
            .db
            .games
            .iter()
            .map(|g| (token(&g.title), g.title.as_str()))
            .collect::<HashMap<_, _>>();
        let mut clear = false;
        for c in self.db.transfer_history.iter().filter(|c| c.library == key) {
            let kind = KINDS.get(c.category).copied().unwrap_or("Asset");
            let title = names.get(&c.game).copied().unwrap_or(if c.category == 2 {
                "Shared engine"
            } else {
                "Previous game"
            });
            if !title.to_lowercase().contains(query) && !kind.to_lowercase().contains(query) {
                continue;
            }
            if !shown {
                ui.add_space(8.);
                ui.horizontal(|ui|{
                    ui.label(RichText::new("Verified backups").font(face("medium",17.)));
                    ui.colored_label(MUTED,&self.db.remote);
                    ui.with_layout(Layout::right_to_left(Align::Center),|ui|{
                        clear=ui.add(Button::new("Clear history").frame(false))
                            .on_hover_text("Clear this library’s local transfer history only. Backups and receipts stay in place.")
                            .clicked();
                    });
                });
            }
            shown = true;
            let when = chrono::DateTime::from_timestamp(c.at as i64, 0)
                .map(|t| {
                    t.with_timezone(&chrono::Local)
                        .format("%b %-d, %Y   %H:%M")
                        .to_string()
                })
                .unwrap_or_default();
            ui.separator();
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 38.), Sense::hover());
            let p = ui.painter();
            p.text(
                r.left_center() + vec2(12., 0.),
                Align2::CENTER_CENTER,
                "\u{e184}",
                face("icons", 20.),
                LIME,
            );
            let col = |left, right| Rect::from_x_y_ranges(left..=right, r.y_range());
            clip(ui, col(r.left() + 34., r.right() - 460.), title, 14., INK);
            clip(
                ui,
                col(r.right() - 446., r.right() - 312.),
                kind,
                13.,
                MUTED,
            );
            clip(
                ui,
                col(r.right() - 303., r.right() - 200.),
                &size(c.bytes),
                13.,
                MUTED,
            );
            ui.painter().text(
                r.right_center(),
                Align2::RIGHT_CENTER,
                when,
                face("medium", 13.),
                MUTED,
            );
        }
        if clear {
            self.db.transfer_history.retain(|c| c.library != key);
            self.save();
        }
        shown
    }
}
impl App {
    pub fn transfer_count(&self) -> usize {
        self.db.imports.len()
            + self.db.restores.len()
            + self.transfers.dash.live[..2].iter().flatten().count()
    }
    pub fn transfer_tick(&mut self, ctx: &Context) {
        let d = &mut self.transfers.dash;
        let now = Instant::now();
        d.sample(now, traffic::totals());
        if let Some(w) = &self.transfers.worker {
            Pace::update(&mut d.pace, &w.meter, now);
        } else {
            d.pace = None;
        }
        if self.tab != 5 {
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(500));
        if let Some(rx) = &d.scan {
            loop {
                match rx.try_recv() {
                    Ok((p, n)) => {
                        d.sizes.insert(p, n);
                    }
                    Err(mpsc::TryRecvError::Empty) => return,
                    Err(_) => {
                        d.scan = None;
                        break;
                    }
                }
            }
        }
        d.sizes
            .retain(|path, _| self.db.imports.iter().any(|j| j.item.fields().1 == path));
        let paths: Vec<_> = self
            .db
            .imports
            .iter()
            .map(|j| j.item.fields().1.to_owned())
            .filter(|p| !d.sizes.contains_key(p))
            .collect();
        if !paths.is_empty() {
            let (tx, rx) = mpsc::channel();
            d.scan = Some(rx);
            std::thread::spawn(move || {
                for path in paths {
                    let n = collection::source_size(&path).ok();
                    if tx.send((path, n)).is_err() {
                        break;
                    }
                }
            });
        }
    }
    fn groups(&self) -> Vec<Group> {
        let mut groups: Vec<Group> = vec![];
        for (index, job) in self.db.imports.iter().enumerate() {
            let item = &job.item;
            let error = job.error.clone();
            let (title, path, remote, _) = item.fields();
            let mut owner = title.to_string();
            let kind = item.category();
            if let Item::Part(Source {
                kind: Kind::Runtime(id),
                ..
            }) = item
            {
                let names: Vec<_> = self
                    .db
                    .games
                    .iter()
                    .filter(|g| g.engines.iter().any(|e| &e.shared_id == id))
                    .map(|g| g.title.as_str())
                    .collect();
                owner = if names.is_empty() {
                    "Shared engines".into()
                } else {
                    names.join(" + ")
                };
            }
            let key = (owner, remote.to_string());
            let live = self.transfers.worker.as_ref().filter(|w| w.item == *item);
            let state = if live.is_some() {
                1
            } else if error.is_some() {
                4
            } else {
                2
            };
            let stats = live
                .map(|w| w.meter.lock().unwrap().clone())
                .unwrap_or_default();
            let bytes = if stats.total > 0 {
                Some(stats.total)
            } else {
                self.transfers.dash.sizes.get(path).copied().flatten()
            };
            let asset = Asset {
                index,
                kind,
                name: path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
                state,
                stats,
                error,
                bytes,
            };
            if let Some(g) = groups.iter_mut().find(|g| g.key == key) {
                g.assets.push(asset)
            } else {
                groups.push(Group {
                    key,
                    assets: vec![asset],
                })
            }
        }
        groups.sort_by_key(|g| g.assets.iter().map(|a| a.state).min());
        groups
    }
    pub fn transfers_page(&mut self, ui: &mut Ui) {
        let groups = self.groups();
        let d = &mut self.transfers.dash;
        let mut counts = [0usize; 5];
        for a in groups.iter().flat_map(|g| &g.assets) {
            counts[a.state] += 1;
        }
        for (j, t) in self.db.restores.iter().enumerate() {
            if self.download.as_ref().is_none_or(|w| w.index != j) {
                counts[if t.error.is_some() { 4 } else { 2 }] += 1;
            }
        }
        counts[1] += d.live.iter().flatten().count();
        for a in &d.recent {
            counts[if a.error.is_some() { 4 } else { 3 }] += 1;
        }
        let key = token(&self.db.remote);
        counts[3] += self
            .db
            .transfer_history
            .iter()
            .filter(|c| c.library == key)
            .count();
        counts[0] = counts.iter().sum();
        let pad = if ui.available_width() > 800. { 36 } else { 16 };
        Frame::NONE
            .inner_margin(Margin::symmetric(pad, 24))
            .show(ui, |ui| {
                let d = &mut self.transfers.dash;
                let width = ui.available_width();
                let (r, _) = ui.allocate_exact_size(vec2(width, 57.), Sense::hover());
                text(ui, r.min + vec2(0., 20.), "Transfers", 35., INK);
                let status = format!("{} active   ·   {} queued   ·   {} need attention", counts[1], counts[2], counts[4]);
                let st = ui.painter().text(
                    r.right_center() - vec2(0., 6.),
                    Align2::RIGHT_CENTER,
                    status,
                    face("medium", 14.),
                    MUTED,
                );
                ui.painter().circle_filled(
                    st.left_center() - vec2(12., 0.),
                    4.,
                    if counts[1] > 0 { LIME } else { MUTED },
                );
                let (r, _) = ui.allocate_exact_size(vec2(width, 104.), Sense::hover());
                let w = (width - 18.) / 2.;
                for j in 0..2 {
                    metric(
                        ui,
                        Rect::from_min_size(
                            r.min + vec2((w + 18.) * j as f32, 0.),
                            vec2(w, r.height()),
                        ),
                        j,
                        &d.graph,
                    )
                }
                ui.add_space(5.);
                ui.horizontal(|ui| {
                    let names=["All transfers","Active","Queued","Completed","Needs attention"];
                    ui.spacing_mut().interact_size.y=36.;
                    ComboBox::from_id_salt("transfer-state").width(180.).selected_text(format!("{} ({})",names[d.filter],counts[d.filter])).show_ui(ui,|ui|{
                        for (i,name) in names.iter().enumerate(){ui.selectable_value(&mut d.filter,i,format!("{name} ({})",counts[i]));}
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center),|ui|{
                        ui.add(TextEdit::singleline(&mut d.query).desired_width((ui.available_width()-26.).min(238.)).margin(Margin::symmetric(11,9)).hint_text("Search games or tasks"));
                    });
                });
                ui.add_space(6.);
                let query = d.query.trim().to_lowercase();
                let filter = d.filter;
                let can_retry=self.db.imports.iter().any(|j|{
                    j.error.is_some() && j.item.fields().2==self.db.remote && !j.stopped()
                        && !j.review_needed() && !(self.db.pause_assets && j.automatic.is_some())
                });
                if (filter==0 || filter==4) && can_retry
                    && ui.button("Retry failed backups")
                        .on_hover_text("Retry eligible failures for this library. Stopped jobs and files needing review stay untouched.")
                        .clicked(){

                    self.retry_failed();
                }
                let mut command = None;
                ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let w = ui.available_width();
                        let mut shown = false;
                        let dash=&self.transfers.dash;
                        let actions=dash.live.iter().flatten().chain(&dash.recent).filter(|a|a.matches(filter,&query)).cloned().collect::<Vec<_>>();
                        for action in actions {
                            shown=true;
                            let stats=action.meter.lock().unwrap().clone();
                            let live=action.finished.is_none();
                            let texture=action.game.as_ref().map(|task|{
                                if self.db.games.get(task.index).is_some_and(|g|g.title==task.title){
                                    self.artwork(ui.ctx(),task.index,true)
                                }else{self.default.clone()}
                            });
                            ui.push_id(std::sync::Arc::as_ptr(&action.meter),|ui|{
                                card().show(ui,|ui|{
                                    ui.set_width((w-38.).max(0.));
                                    if let (Some(game),Some(tex))=(&action.game,texture){
                                        action.draw_game(ui,game,&tex,&stats);
                                    }else{
                                        ui.strong(&action.name);
                                        if let Some(e)=&action.error{ui.colored_label(WARN,e);}
                                        else if live{progress(ui,&stats)}
                                        else{ui.colored_label(LIME,"Completed");}
                                    }
                                });
                            });
                            ui.add_space(5.);
                        }
                        let mut edit=None;
                        for (j,ticket) in self.db.restores.iter().enumerate(){
                            if self.download.as_ref().is_some_and(|d|d.index==j){continue}
                            let state=if ticket.error.is_some(){4}else{2};
                            if (filter!=0 && filter!=state)||!format!("Restore {} {}",ticket.title,ticket.remote).to_lowercase().contains(&query){continue}
                            shown=true;
                            card().show(ui,|ui|{
                                ui.set_width((w-38.).max(0.));
                                ui.horizontal_wrapped(|ui|{
                                    ui.strong(format!("Restore · {}",ticket.title));
                                    if let Some(e)=&ticket.error{
                                        ui.colored_label(WARN,e);
                                        if ui.button("Retry").clicked(){edit=Some((j,true));}
                                    }else{
                                        let status=if ticket.remote!=self.db.remote {"Waiting for original library"}
                                            else if !self.listed || self.transfers.unavailable {"Waiting for cloud inventory"}
                                            else {"Queued"};
                                        ui.colored_label(MUTED,status);
                                    }
                                    if ui.button("Remove from queue").clicked(){edit=Some((j,false));}
                                });
                            });
                        }
                        if let Some((j,retry))=edit{
                            if retry{self.db.restores[j].error=None;}else{
                                self.db.restores.remove(j);
                                if let Some(d)=&mut self.download && d.index>j{d.index-=1;}
                            }
                            self.save();
                        }
                        for g in &groups {
                            let matches = |a: &Asset| {
                                (filter == 0 || a.state == filter)
                                    && (g.key.0.to_lowercase().contains(&query)
                                        || a.name.to_lowercase().contains(&query)
                                        || KINDS[a.kind].to_lowercase().contains(&query))
                            };
                            if !g.assets.iter().any(matches) {
                                continue;
                            }
                            shown = true;
                            self.group_card(ui, g, w, &matches, &mut command);
                        }
                        if filter==0 || filter==3 {
                            shown |= self.completed_rows(ui,&query,&key);
                        }
                        if !shown {
                            ui.add_space(45.);
                            ui.vertical_centered(|ui| {
                                ui.heading(if counts[0] == 0 {
                                    "No transfers yet"
                                } else {
                                    "No matching transfers"
                                });
                                ui.colored_label(
                                    MUTED,
                                    if counts[0] == 0 {
                                        "Backups and installs will appear here."
                                    } else {
                                        "Try another filter or search."
                                    },
                                );
                            });
                        }
                    });
                if let Some(command) = command {
                    match command{
                        Command::Retry(i)=>{self.db.imports[i].retry(&self.db.remote,true);}
                        Command::Remove(i)=>{self.db.imports.remove(i);}
                    }
                    self.save();
                }
            });
    }
    fn group_card(
        &mut self,
        ui: &mut Ui,
        g: &Group,
        w: f32,
        matches: &impl Fn(&Asset) -> bool,
        command: &mut Option<Command>,
    ) {
        ui.push_id(&g.key, |ui| {
            let expand = !self.transfers.dash.folded.contains(&g.key);
            card().show(ui, |ui| {
                ui.set_width((w - 38.).max(0.));
                let (r, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 50.), Sense::hover());
                let response = ui.interact(
                    Rect::from_min_max(r.min, r.max - vec2(45., 0.)),
                    ui.id().with("toggle"),
                    Sense::click(),
                );
                if response.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    if expand {
                        self.transfers.dash.folded.insert(g.key.clone());
                    } else {
                        self.transfers.dash.folded.remove(&g.key);
                    }
                }
                let c = r.left_center() + vec2(8., 0.);
                let points = if expand {
                    [vec2(-5., -2.), vec2(0., 3.), vec2(5., -2.)]
                } else {
                    [vec2(-2., -5.), vec2(3., 0.), vec2(-2., 5.)]
                };
                ui.painter().add(Shape::line(
                    points.map(|v| c + v).to_vec(),
                    Stroke::new(2_f32, MUTED),
                ));
                let thumb = Rect::from_min_size(r.min + vec2(31., 0.), vec2(75., 49.));
                let texture = if let Some((i, game)) = self
                    .db
                    .games
                    .iter()
                    .enumerate()
                    .find(|(_, game)| game.title == g.key.0)
                {
                    self.tiles
                        .entry(i)
                        .or_insert_with(|| {
                            load_art(ui.ctx(), game).unwrap_or_else(|| self.default.clone())
                        })
                        .clone()
                } else {
                    self.default.clone()
                };
                let k = texture.aspect_ratio() / thumb.aspect_ratio();
                Image::new(&texture)
                    .uv(Rect::from_center_size(
                        pos2(0.5, 0.5),
                        vec2((1. / k).min(1.), k.min(1.)),
                    ))
                    .corner_radius(7.)
                    .paint_at(ui, thumb);
                let x = r.left() + 121.;
                let end = r.right() - 43.;
                let start = end - if w > 740. { 220. } else { 166. };
                let area =
                    |y, h| Rect::from_min_size(pos2(x, r.top() + y), vec2(start - x - 10., h));
                clip(ui, area(0., 25.), &g.key.0, 17., INK);
                let n = g.assets.len();
                clip(
                    ui,
                    area(26., 21.),
                    &format!(
                        "{n} asset{}   ·   Upload to {}",
                        if n == 1 { "" } else { "s" },
                        g.key.1
                    ),
                    13.,
                    MUTED,
                );
                let total: Option<u64> = g.assets.iter().map(|a| a.bytes).sum();
                let done = g.assets.iter().map(Asset::verified).sum::<u64>();
                let failed = g.assets.iter().any(|a| a.state == 4);
                if failed || g.assets.iter().all(|a| a.state == 2) {
                    let status = if failed {
                        "Needs attention".to_owned()
                    } else {
                        format!("{}    Queued", total.map(size).unwrap_or_default())
                    };
                    ui.painter().text(
                        pos2(end, r.center().y),
                        Align2::RIGHT_CENTER,
                        status,
                        face("medium", 13.),
                        if failed { WARN } else { MUTED },
                    );
                } else if let Some(t) = total {
                    let pct = ratio(done, t);
                    text(
                        ui,
                        pos2(start, r.top() + 14.),
                        format!("{} / {}", size(done), size(t)),
                        12.,
                        MUTED,
                    );
                    ui.painter().text(
                        pos2(end, r.top() + 14.),
                        Align2::RIGHT_CENTER,
                        format!("{:.0}%", pct * 100.),
                        face("medium", 13.),
                        LIME,
                    );
                    line(
                        ui.painter(),
                        Rect::from_min_size(pos2(start, r.top() + 33.), vec2(end - start, 5.)),
                        pct,
                    );
                } else {
                    text(ui, pos2(start, r.center().y), "Checking sizes…", 13., MUTED);
                }
                ui.scope_builder(
                    UiBuilder::new().max_rect(Rect::from_center_size(
                        r.right_center() - vec2(18., 0.),
                        vec2(44., 32.),
                    )),
                    |ui| {
                        ui.menu_button("…", |ui| {
                            if ui
                                .button(if expand { "Collapse" } else { "Expand" })
                                .clicked()
                            {
                                if expand {
                                    self.transfers.dash.folded.insert(g.key.clone());
                                } else {
                                    self.transfers.dash.folded.remove(&g.key);
                                }
                                ui.close_menu();
                            }
                            if failed
                                && g.key.1 == self.db.remote
                                && g.assets.iter().any(|a| {
                                    let j = &self.db.imports[a.index];
                                    a.state == 4 && !j.stopped() && !j.review_needed()
                                })
                                && ui.button("Retry failed assets").clicked()
                            {
                                for a in &g.assets {
                                    self.db.imports[a.index].retry(&self.db.remote, false);
                                }
                                self.save();
                                ui.close_menu();
                            }
                            if let Some(i) = self.db.games.iter().position(|it| it.title == g.key.0)
                                && self.visible_in_library(i)
                                && ui.button("Files & backups").clicked()
                            {
                                self.tab = 0;
                                self.open_game(i, cinema::Page::Files);
                                ui.close_menu();
                            }
                        });
                    },
                );
                if expand {
                    for a in g.assets.iter().filter(|a| matches(a)) {
                        ui.separator();
                        ui.push_id(a.index, |ui| {
                            self.transfer_row(ui, a, command);
                        });
                    }
                }
            });
            ui.add_space(4.);
        });
    }

    fn transfer_row(&mut self, ui: &mut Ui, a: &Asset, command: &mut Option<Command>) {
        let i = a.index;
        let job = &self.db.imports[i];
        let foreign = job.item.fields().2 != self.db.remote;
        let paused = job.automatic.is_some() && self.db.pause_assets;
        let countdown = job.waiting().map(|at| at.saturating_sub(recovery::now()));
        let status =
            if foreign && (a.error.is_some() || job.attempt.is_some() || job.automatic.is_some()) {
                "Switch library".into()
            } else if job.stopped() {
                "Stopped".into()
            } else if job.review_needed() {
                "Review files".into()
            } else if a.error.is_some() {
                "Failed".into()
            } else if paused {
                "Auto backup paused".into()
            } else if let Some(delay) = countdown {
                format!("Retry in {delay}s")
            } else if self.cloud.engaged() {
                "Waiting for game or saves".into()
            } else {
                "Queued".into()
            };
        let reason =
            if foreign && (a.error.is_some() || job.attempt.is_some() || job.automatic.is_some()) {
                Some("Switch to this transfer’s original library to retry.")
            } else if job.review_needed() {
                Some("Remove this job and review the source again in Files & backups.")
            } else if countdown.is_some() {
                Some("Connection interrupted. The next attempt reuses verified blocks.")
            } else {
                None
            };
        let can_retry = !foreign
            && !paused
            && !job.review_needed()
            && (a.error.is_some() || countdown.is_some());
        let retry_title = if job.stopped() {
            "Resume"
        } else if countdown.is_some() {
            "Retry now"
        } else {
            "Retry"
        };
        let muted = if a.state == 4 { WARN } else { MUTED };
        let mut stop = false;
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(134., 34.), Sense::hover());
            ui.painter().text(
                r.left_center() + vec2(13., 0.),
                Align2::CENTER_CENTER,
                ICONS[a.kind],
                face("icons", 20.),
                if a.state == 1 { LIME } else { MUTED },
            );
            clip(
                ui,
                Rect::from_min_max(r.min + vec2(34., 0.), r.max),
                KINDS[a.kind],
                13.,
                INK,
            );
            if a.state == 1 {
                let width = ui.available_width();
                ui.vertical(|ui| {
                    ui.set_width(width - 96.);
                    ui.add(Label::new(&a.name).truncate())
                        .on_hover_text(&a.name);
                    progress(ui, &a.stats);
                    if let Some(eta) = self
                        .transfers
                        .dash
                        .pace
                        .as_ref()
                        .and_then(|p| p.estimate(&a.stats, Instant::now()))
                    {
                        ui.colored_label(MUTED, eta);
                    }
                });
                stop = ui
                    .add_enabled(!a.stats.stop, Button::new("Stop"))
                    .on_hover_text(
                        "Wait for in-flight operations, then stop. Resume reuses verified blocks.",
                    )
                    .clicked();
            } else {
                let w = ui.available_width();
                let (r, _) = ui.allocate_exact_size(vec2((w - 342.).max(88.), 44.), Sense::hover());
                let mid = r.center().y;
                clip(
                    ui,
                    Rect::from_min_max(r.min, pos2(r.right(), mid)),
                    &a.name,
                    14.,
                    INK,
                );
                clip(
                    ui,
                    Rect::from_min_max(pos2(r.left(), mid), r.max),
                    &status,
                    13.,
                    muted,
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.menu_button("…", |ui| {
                        if ui
                            .button("Remove from queue")
                            .on_hover_text("Leave local and cloud files intact.")
                            .clicked()
                        {
                            *command = Some(Command::Remove(i));
                            ui.close_menu();
                        }
                    });
                    if can_retry && ui.button(retry_title).clicked() {
                        *command = Some(Command::Retry(i));
                    }
                    if let Some(bytes) = a.bytes {
                        ui.colored_label(MUTED, size(bytes));
                    }
                });
            }
        });
        if let Some(reason) = reason
            && a.state != 1
        {
            ui.colored_label(muted, reason);
        }
        if let Some(message) = a.error.as_ref().filter(|_| !job.stopped()) {
            ui.add(Label::new(RichText::new(message).size(13.).color(WARN)).wrap());
        }
        if stop {
            self.stop_transfer();
        }
    }
}
impl Action {
    fn stage(phase: &str) -> &str {
        match phase {
            "Reading back cloud backup" => "Verifying cloud backup",
            "" => "Preparing…",
            name => name,
        }
    }
    fn matches(&self, filter: usize, query: &str) -> bool {
        let state = if self.finished.is_none() {
            1
        } else if self.error.is_some() {
            4
        } else {
            3
        };
        (filter == 0 || filter == state)
            && (query.is_empty()
                || self.name.to_lowercase().contains(query)
                || self.game.as_ref().is_some_and(|g| {
                    [&g.title, &g.component, &g.remote, &g.badge]
                        .iter()
                        .any(|s| s.to_lowercase().contains(query))
                })
                || Self::stage(self.meter.lock().unwrap().phase)
                    .to_lowercase()
                    .contains(query))
    }
    fn draw_game(&self, ui: &mut Ui, game: &GameTask, tex: &TextureHandle, s: &Stats) {
        let live = self.finished.is_none();
        let error = self.error.is_some();
        let compact = !live;
        let narrow = ui.available_width() < 620.;
        let cover = if compact {
            vec2(44., 65.)
        } else if narrow {
            vec2(70., 105.)
        } else {
            vec2(92., 136.)
        };
        ui.horizontal_top(|ui| {
            let (thumb, _) = ui.allocate_exact_size(cover, Sense::hover());
            cinema::picture(ui.painter(), thumb, tex, 7);
            ui.add_space(if compact { 6. } else { 12. });
            ui.vertical(|ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 5.;
                let (r, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 31.), Sense::hover());
                let badge = if live {
                    &game.badge
                } else if error {
                    "Needs attention"
                } else {
                    "Completed"
                };
                let tone = if error { WARN } else { LIME };
                let gal = ui.painter().layout_no_wrap(
                    badge.to_string(),
                    face("medium", if live { 13. } else { 15. }),
                    tone,
                );
                let right = r.right() - if live { 10. } else { 0. };
                let left = right - gal.size().x;
                if live {
                    ui.painter().rect_filled(
                        Rect::from_min_max(pos2(left - 10., r.top() + 2.), r.max - vec2(0., 2.)),
                        7.,
                        Color32::from_rgb(39, 50, 24),
                    );
                } else if !error {
                    ui.painter().text(
                        pos2(left - 15., r.center().y),
                        Align2::CENTER_CENTER,
                        "\u{e184}",
                        face("icons", 18.),
                        tone,
                    );
                }
                ui.painter()
                    .galley(pos2(left, r.center().y - gal.size().y / 2.), gal, tone);
                let title = Rect::from_min_max(r.min, pos2(left - 34., r.bottom()));
                clip(
                    ui,
                    title,
                    &game.title,
                    if narrow || compact { 17. } else { 20. },
                    INK,
                );
                ui.interact(title, ui.id().with("title"), Sense::hover())
                    .on_hover_text(&game.title);
                let summary = if let Some(at) = self.finished {
                    let minutes = at.elapsed().as_secs() / 60;
                    let when = match minutes {
                        0 => "just now".into(),
                        1..=59 => format!("{minutes} min ago"),
                        _ => format!("{} h ago", minutes / 60),
                    };
                    let task = match game.badge.as_str() {
                        "Checking saves" => "Cloud saves   ·   Checked",
                        "Syncing saves" => "Cloud saves   ·   Synced",
                        "Restoring game" => "Game restored",
                        "Checking uninstall safety" => "Uninstall safety check",
                        _ => &game.badge,
                    };
                    let task = if error { &game.badge } else { task };
                    if !error && game.component == "Cloud saves" {
                        format!("{task} {when}")
                    } else {
                        format!("{task}   ·   {when}")
                    }
                } else {
                    format!("{}   ·   {}", game.component, game.remote)
                };
                ui.add(Label::new(RichText::new(&summary).color(MUTED).size(14.)).truncate())
                    .on_hover_text(summary.as_str());
                if let Some(err) = &self.error {
                    ui.colored_label(WARN, err);
                }
                if !live {
                    return;
                }
                ui.add_space(5.);
                let phase = Self::stage(s.phase);
                let determinate = s.total > 0
                    && !matches!(
                        s.phase,
                        "Checking local files"
                            | "Saving verification receipt"
                            | "Checking vault and cloud blocks"
                    );
                let pct = ratio(s.done, s.total);
                let (r, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 23.), Sense::hover());
                clip(
                    ui,
                    Rect::from_min_max(r.min, r.max - vec2(62., 0.)),
                    phase,
                    14.,
                    INK,
                );
                if determinate {
                    ui.painter().text(
                        r.right_center(),
                        Align2::RIGHT_CENTER,
                        format!("{:.0}%", pct * 100.),
                        face("medium", 14.),
                        LIME,
                    );
                    let (bar, _) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 6.), Sense::hover());
                    line(ui.painter(), bar, pct);
                } else {
                    Spinner::new().color(LIME).paint_at(
                        ui,
                        Rect::from_center_size(r.right_center() - vec2(10., 0.), Vec2::splat(17.)),
                    );
                }
                let key = ui.make_persistent_id("details");
                let mut open = ui.data(|d| d.get_temp::<bool>(key).unwrap_or(false));
                let mut amount = if !determinate {
                    "In progress".into()
                } else {
                    match s.phase {
                        "Reading back cloud backup" => {
                            format!("{} of {} blocks verified", s.done, s.total)
                        }
                        "Checking install plan" => format!("{} of {} components", s.done, s.total),
                        _ => format!("{} of {}", size(s.done), size(s.total)),
                    }
                };
                if s.reused > 0 {
                    amount.push_str(&format!("   ·   {} reused", s.reused));
                }
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add(
                                Button::new(if open { "Hide details" } else { "Details  ›" })
                                    .frame(false),
                            )
                            .clicked()
                        {
                            open = !open;
                            ui.data_mut(|d| d.insert_temp(key, open));
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.add(
                                Label::new(RichText::new(&amount).color(MUTED).size(13.))
                                    .truncate(),
                            )
                            .on_hover_text(&amount);
                        });
                    });
                });
                if open {
                    ui.separator();
                    ui.label(format!("Task   ·   {}", self.name));
                    ui.label(format!("Library   ·   {}", game.remote));
                    if !s.phase.is_empty() {
                        ui.label(format!("Stage   ·   {}", s.phase));
                    }
                    if s.reused > 0 {
                        ui.colored_label(
                            MUTED,
                            "Reused blocks passed an earlier check and count toward progress.",
                        );
                    }
                }
            });
        });
    }
}

fn card() -> Frame {
    Frame::NONE
        .fill(PANEL)
        .inner_margin(Margin::symmetric(18, 13))
        .stroke(Stroke::new(1_f32, BORDER))
        .corner_radius(16.)
}
fn progress(ui: &mut Ui, s: &Stats) {
    let phase = if s.stop {
        "Stopping…"
    } else if s.phase.is_empty() {
        "Preparing…"
    } else {
        s.phase
    };
    let finalizing = matches!(
        s.phase,
        "Uploading backup index"
            | "Verifying backup index"
            | "Checking vault and cloud blocks"
            | "Saving verification receipt"
            | "Checking local files"
    );
    if s.total > 0 && !finalizing {
        let pct = ratio(s.done, s.total);
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 36.), Sense::hover());
        let end = ui.painter().text(
            r.right_top(),
            Align2::RIGHT_TOP,
            format!("{:.0}%", pct * 100.),
            face("medium", 13.),
            LIME,
        );
        let nums = ui.painter().text(
            end.left_top() - vec2(10., 0.),
            Align2::RIGHT_TOP,
            match s.phase {
                "Checking install plan" => format!("{} / {} components", s.done, s.total),
                "Reading back cloud backup" => format!("{} / {} blocks", s.done, s.total),
                _ => format!("{} / {}", size(s.done), size(s.total)),
            },
            face("medium", 12.),
            MUTED,
        );
        clip(
            ui,
            Rect::from_min_max(r.min, pos2(nums.left() - 5., r.top() + 18.)),
            phase,
            13.,
            LIME,
        );
        line(
            ui.painter(),
            Rect::from_min_size(r.left_bottom() - vec2(0., 7.), vec2(r.width(), 6.)),
            pct,
        );
    } else {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.colored_label(LIME, phase);
            if s.done > 0 && !finalizing {
                ui.label(size(s.done));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn speed_is_windowed_and_expires() {
        let mut d = Dash::default();
        let t = Instant::now();
        d.sample(t, [0, 0]);
        d.sample(t + Duration::from_millis(500), [500_000, 1_000_000]);
        assert_eq!(d.graph.back(), Some(&[1e6, 2e6]));
        for i in 2..=130 {
            d.sample(t + Duration::from_millis(500 * i), [500_000, 1_000_000]);
        }
        assert_eq!(d.graph.len(), 120);
        assert_eq!(d.graph.back(), Some(&[0., 0.]));
    }
    #[test]
    fn engine_and_data_are_grouped_by_game_and_destination() {
        let tmp = tempfile::tempdir().unwrap();
        let mut app = App::new(
            &Context::default(),
            tmp.path().join("library.json"),
            Library::default(),
        );
        for (title, remote, kind) in [
            ("Game", "vault", Kind::Data),
            ("Game", "vault", Kind::Engine("Engine".into())),
            ("Game", "other", Kind::Data),
            ("Next", "vault", Kind::Art),
        ] {
            let s = Source {
                title: title.into(),
                remote: remote.into(),
                kind,
                path: "asset".into(),
                entry: "asset".into(),
            };
            app.db.imports.push(Job {
                attempt: None,
                reviewed: None,
                automatic: None,
                item: Item::Part(s),
                error: None,
            });
        }
        let groups = app.groups();
        assert_eq!(groups.len(), 3);
        assert_eq!(groups[0].assets.len(), 2);
        assert_eq!(groups[0].assets[1].kind, 2);
    }

    #[test]
    fn scoped_history_is_bounded_and_contains_no_job_paths() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("library.json");
        let ctx = Context::default();
        let mut app = App::new(&ctx, path.clone(), Library::default());
        let item = Item::Part(Source {
            title: "/Private/Title".into(),
            remote: "private-remote".into(),
            path: "/Private/Asset".into(),
            entry: "/Private/File".into(),
            kind: Kind::Mod("secret-pack".into()),
        });
        for n in 0..35 {
            app.record_completed(&item, n);
        }
        app.db.save(&path)?;
        let loaded = Library::load(&path)?;
        assert_eq!(loaded.transfer_history.len(), 30);
        assert_eq!(loaded.transfer_history[0].bytes, 34);
        assert_eq!(loaded.transfer_history[0].category, 6);
        let raw = serde_json::to_string(&loaded.transfer_history)?;
        assert!(
            !raw.contains("Private")
                && !raw.contains("private-remote")
                && !raw.contains("secret-pack")
        );
        Ok(())
    }
    #[test]
    fn phase_estimates_reset_and_ignore_stalls() {
        let m = Meter::default();
        let t = Instant::now();
        let mut pace = None;
        let mut stats = Stats {
            phase: "Uploading & verifying",
            total: 1000,
            ..Default::default()
        };
        *m.lock().unwrap() = stats.clone();
        Pace::update(&mut pace, &m, t);
        stats.done = 500;
        *m.lock().unwrap() = stats.clone();
        let now = t + Duration::from_secs(5);
        Pace::update(&mut pace, &m, now);
        let p = pace.as_ref().unwrap();
        assert_eq!(
            p.estimate(&stats, now).as_deref(),
            Some("About 5 s left in this step")
        );
        assert!(p.estimate(&stats, now + Duration::from_secs(21)).is_none());
        stats.phase = "Verifying backup index";
        assert!(p.estimate(&stats, now).is_none());
    }

    #[test]
    fn transfer_cards_follow_their_game_and_verified_progress() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, tmp.path().join("library.json"), Library::default());
        app.db.remote = "test-drive".into();
        for name in ["Example Stories", "Other game"] {
            app.db.games.push(Game {
                title: name.into(),
                ..Default::default()
            });
        }
        app.selected = 1;
        let dash = &mut app.transfers.dash;
        let saves = dash.begin(true, "Cloud saves");
        dash.describe(&saves, 1, &app.db, "Cloud saves", "Syncing saves");
        dash.finish(true, None);
        let task = dash.begin(false, "Checking uninstall safety");
        dash.describe(
            &task,
            0,
            &app.db,
            "Original game data   ·   Disc image",
            "Checking uninstall safety",
        );
        traffic::enter(Some(task));
        traffic::progress_with_reuse("Reading back cloud backup", 33, 53, 11);
        traffic::enter(None);
        let a = dash.live[0].as_ref().unwrap();
        assert!(a.matches(1, "stories") && a.matches(0, "disc image") && !a.matches(3, ""));
        for width in [630., 860., 1040., 1220.] {
            let mut labels = Vec::new();
            for _ in 0..2 {
                let out = ctx.run(
                    RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 800.))),
                        ..Default::default()
                    },
                    |ctx| {
                        CentralPanel::default().show(ctx, |ui| {
                            app.transfers_page(ui);
                            assert!(ui.min_rect().right() <= width);
                        });
                    },
                );
                labels = out
                    .shapes
                    .into_iter()
                    .filter_map(|s| {
                        if let Shape::Text(t) = s.shape {
                            Some(t.galley.text().to_owned())
                        } else {
                            None
                        }
                    })
                    .collect();
            }
            for key in [
                "Example Stories",
                "Other game",
                "Checking uninstall safety",
                "Verifying cloud backup",
                "62%",
                "33 of 53 blocks verified   ·   11 reused",
                "Details  ›",
                "Completed",
                "Cloud saves   ·   Synced just now",
                "Search games or tasks",
            ] {
                assert!(
                    labels.iter().any(|s| s == key),
                    "Missing {key} at {width}: {labels:?}"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn dashboard_fits_supported_widths_with_retry_and_history() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, tmp.path().join("library.json"), Library::default());
        app.db.remote = "fixture".into();
        let item = Item::Part(Source {
            title: "Example".into(),
            remote: "fixture".into(),
            path: tmp.path().join("Data folder"),
            entry: tmp.path().join("Data folder"),
            kind: Kind::Data,
        });
        app.record_completed(&item, 100);
        app.db.imports.push(Job {
            attempt: None,
            automatic: None,
            reviewed: Some("approved".into()),
            item,
            error: Some("test failure".into()),
        });
        for width in [860., 1220.] {
            let mut labels = Vec::new();
            for _ in 0..2 {
                let out = ctx.run(
                    RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 800.))),
                        ..Default::default()
                    },
                    |ctx| {
                        CentralPanel::default().show(ctx, |ui| {
                            app.transfers_page(ui);
                            assert!(ui.min_rect().right() <= width);
                        });
                    },
                );
                labels = out
                    .shapes
                    .into_iter()
                    .filter_map(|s| {
                        if let Shape::Text(t) = s.shape {
                            Some(t.galley.text().to_owned())
                        } else {
                            None
                        }
                    })
                    .collect();
            }
            for name in [
                "Retry failed backups",
                "Retry",
                "Verified backups",
                "test failure",
            ] {
                assert!(
                    labels.iter().any(|t| t == name),
                    "{name} missing at {width} ({labels:?})"
                );
            }
        }
        Ok(())
    }
}
