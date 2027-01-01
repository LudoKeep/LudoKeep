//! Game-scoped inventory. A published version is evidence of a cloud copy,
//! never proof that today's local tree still matches it.
mod art;
pub(super) mod health;
pub(super) mod review;
mod rows;
use super::*;
use cinema::{BORDER, Page, face};
use std::{collections::BTreeMap, time::Instant};

const WARN: Color32 = Color32::from_rgb(255, 184, 85);
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Group {
    Data,
    Engines,
    Mods,
    Art,
}
use Group::*;

struct Part {
    group: Group,
    kind: Option<Kind>,
    path: PathBuf,
    item: Option<Item>,
    reference: Option<String>,
    versions: Vec<usize>,
    job: Option<usize>,
}

#[derive(Default)]
struct Check {
    size: u64,
    differences: Vec<String>,
    matched: bool,
}
type Checks = Vec<Result<Check, String>>;
#[derive(Default)]
pub(super) struct State {
    game: Option<usize>,
    refresh: bool,
    full: bool,
    key: Option<Id>,
    owner: Option<Id>,
    worker: Option<mpsc::Receiver<Checks>>,
    checks: Checks,
    checked: Option<Instant>,
    open: Option<Group>,
    expanded: Option<Id>,
    focus: bool,
}

pub(crate) fn bytes(n: u64) -> String {
    if n >= 1_000_000_000 {
        format!("{:.2} GB", n as f64 / 1e9)
    } else if n >= 1_000_000 {
        format!("{:.1} MB", n as f64 / 1e6)
    } else if n >= 1000 {
        format!("{} KB", n / 1000)
    } else {
        format!("{n} B")
    }
}
fn breadcrumb(path: &Path) -> String {
    if path.as_os_str().is_empty() {
        return "Choose a location".into();
    }
    path.components()
        .rev()
        .take(3)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .map(|c| {
            let name = c.as_os_str().to_string_lossy();
            if collection::hash(&name) {
                format!("{}…", &name[..10])
            } else {
                name.into_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("  /  ")
}
fn main_path(g: &Game) -> &Path {
    if g.data.as_os_str().is_empty() {
        &g.launch
    } else {
        &g.data
    }
}
fn quantity(n: usize, unit: &str) -> String {
    format!("{n} {unit}{}", if n == 1 { "" } else { "s" })
}
fn caption(ui: &Ui, r: Rect, text: &str, color: Color32, medium: bool) {
    let font = if medium {
        face("medium", 14.)
    } else {
        FontId::proportional(14.)
    };
    let galley = ui.painter().layout_job(text::LayoutJob {
        wrap: text::TextWrapping {
            max_width: r.width().max(1.),
            max_rows: 1,
            break_anywhere: true,
            ..Default::default()
        },
        ..text::LayoutJob::simple_singleline(text.into(), font, color)
    });
    ui.painter().galley(
        pos2(r.left(), r.center().y - galley.size().y / 2.),
        galley,
        color,
    );
}
fn check(item: &Item, home: &Path, version: Option<&Snapshot>, full: bool) -> Result<Check> {
    let mut out = Check::default();
    let Item::Part(s) = item else {
        out.size = item.fields().1.symlink_metadata()?.len();
        return Ok(out);
    };
    s.check(home)?;
    let local = collection::inventory(&s.path)?;
    out.size = local.iter().map(|f| f.size).sum();
    let Some(version) = version else {
        return Ok(out);
    };
    let mut prior = version
        .files()
        .iter()
        .map(|file| (&file.path, file))
        .collect::<BTreeMap<_, _>>();
    for f in &local {
        let status = match prior.remove(&f.path) {
            None => "Added",
            Some(old) if old != f => "Changed",
            _ => continue,
        };
        out.differences.push(format!("{status}   ·   {}", f.path));
    }
    out.differences
        .extend(prior.keys().map(|path| format!("Missing   ·   {path}")));
    if full && out.differences.is_empty() {
        out.matched = version.source_matches(&s.path, &s.entry)?;
        if !out.matched {
            out.differences
                .push("Contents or launch entry differ from the selected version.".into());
        }
    }
    Ok(out)
}

impl State {
    pub(super) fn running(&self) -> bool {
        self.worker.is_some()
    }
}
impl App {
    pub(crate) fn installation_source(&self, g: &Game) -> &'static str {
        let p = main_path(g);
        if p.as_os_str().is_empty() {
            return "Unlinked";
        }
        if owned::belongs(g, p) || recovery::managed_id(self.path.parent().unwrap(), p).is_some() {
            return if p.exists() { "LudoKeep" } else { "Cloud only" };
        }
        if crate::engines::disc(p) {
            return if crate::engines::available(p) {
                "Disc image"
            } else {
                "Unavailable"
            };
        }
        if p.ancestors().any(|p| p.ends_with("steamapps/common")) {
            return if p.components().any(|c| c.as_os_str() == "CrossOver") {
                "Steam via CrossOver"
            } else {
                "Steam"
            };
        }
        if !p.exists() {
            return "Unavailable";
        }
        if g.data.as_os_str().is_empty() {
            return if g.mac_game() {
                "Mac app"
            } else {
                "Application"
            };
        }
        if fs::read_dir(p).is_ok_and(|mut entries| {
            entries.by_ref().take(1000).flatten().any(|e| {
                let name = e.file_name();
                let n = name.to_string_lossy();
                n.starts_with("goggame-") && n.ends_with(".info")
            })
        }) {
            return "GOG";
        }
        "Local folder"
    }
    fn file_owner(&self, i: usize) -> Id {
        let g = &self.db.games[i];
        Id::new((
            i,
            &g.title,
            &self.db.remote,
            &g.sync_vault,
            &g.sync_data,
            &g.sync_assets,
            main_path(g),
        ))
    }
    fn linked_vault(&self, g: &Game) -> bool {
        !g.sync_vault.is_empty() && self.live.vault.as_ref() == Some(&g.sync_vault)
    }
    fn game_job(&self, g: &Game, j: &Job) -> bool {
        let (title, _, remote, _) = j.item.fields();
        remote == self.db.remote
            && (title == g.title
                || matches!(&j.item,Item::Part(s) if matches!(&s.kind,Kind::Runtime(id) if g.engines.iter().any(|e|&e.shared_id==id))))
    }
    pub(crate) fn backup_summary(&self, i: usize) -> (String, Color32) {
        let g = &self.db.games[i];
        if self.db.remote.is_empty() {
            return ("No storage".into(), MUTED);
        }
        let mut n = 0;
        for j in self.db.imports.iter().filter(|j| self.game_job(g, j)) {
            if j.error.is_some() {
                return ("Backup needs review".into(), WARN);
            }
            n += 1;
        }
        if n > 0 {
            return (format!("{} pending", quantity(n, "change")), WARN);
        }
        if self.transfers.unavailable {
            return ("Backup offline".into(), WARN);
        }
        if !g.sync_vault.is_empty() && !self.linked_vault(g) {
            return ("Other library".into(), WARN);
        }
        let f = &self.transfers.files;
        if f.owner == Some(self.file_owner(i))
            && f.checked
                .is_some_and(|t| t.elapsed() < Duration::from_secs(300))
        {
            if f.checks.iter().any(Result::is_err) {
                return ("Check files".into(), WARN);
            }
            let n = f.checks.iter().flatten().map(|c| c.differences.len()).sum();
            if n > 0 {
                return (quantity(n, "change"), WARN);
            }
        }
        if self.audit_warning(i) {
            return ("Check files".into(), WARN);
        }
        let path = main_path(g);
        let kind = if g.data.as_os_str().is_empty() {
            Kind::Launcher
        } else {
            Kind::Data
        };
        let id = self
            .db
            .primary_link(g)
            .map(|r| r.id.as_str())
            .or_else(|| recovery::managed_id(self.path.parent().unwrap(), path))
            .or_else(|| {
                (self.linked_vault(g) && !g.sync_data.is_empty()).then_some(g.sync_data.as_str())
            });
        if let Some(id) = id {
            if self
                .snapshots
                .iter()
                .any(|s| s.kind == kind && s.listed_id == id)
            {
                return ("Cloud copy".into(), LIME);
            }
            if self.listed {
                return ("Check backup".into(), WARN);
            }
        }
        if !self.listed {
            return ("Checking backups".into(), MUTED);
        }
        ("No linked backup".into(), WARN)
    }

    fn parts(&self, g: &Game) -> Vec<Part> {
        let remote = &self.db.remote;
        let local = items(g, remote);
        let active = self.linked_vault(g);
        let home = self.path.parent().unwrap();
        let mut parts = Vec::new();
        let mut add = |kind: Option<Kind>, path: &Path| {
            if parts
                .iter()
                .any(|p: &Part| p.kind == kind && (p.path == path || path.as_os_str().is_empty()))
            {
                return;
            }
            let group = match &kind {
                Some(Kind::Art | Kind::Cover) => Art,
                Some(Kind::Mods | Kind::Mod(_)) => Mods,
                Some(Kind::Runtime(_) | Kind::Engine(_)) => Engines,
                _ => Data,
            };
            let item = local
                .iter()
                .find(|it| match it {
                    Item::Part(s) => {
                        Some(&s.kind) == kind.as_ref()
                            && (s.entry == path
                                || s.path == path
                                || matches!(s.kind, Kind::Runtime(_)))
                    }
                    Item::Archive { .. } => kind.is_none(),
                })
                .cloned();
            let receipt = self.db.receipts.iter().find(|r| {
                r.source.remote == *remote
                    && Some(&r.source.kind) == kind.as_ref()
                    && match &item {
                        Some(Item::Part(s)) => assets::same(s, &r.source),
                        _ => r.source.entry == path,
                    }
            });
            let target = if active {
                match &kind {
                    Some(Kind::Launcher) if g.standalone_app() => {
                        Some(&g.sync_data).filter(|d| !d.is_empty())
                    }
                    Some(Kind::Data) => Some(&g.sync_data).filter(|d| !d.is_empty()),
                    Some(k) => sync_stage::asset_key(k).and_then(|key| g.sync_assets.get(&key)),
                    None => None,
                }
            } else {
                None
            };
            // Only a verified upload for this exact source and active vault can
            // supersede a still-pending journal reference. Restore uses the journal.
            let recent = receipt.filter(|r| {
                active
                    && item.is_some()
                    && self.transfers.fresh.iter().any(|(vault, src, id)| {
                        vault == &g.sync_vault && assets::same(src, &r.source) && id == &r.id
                    })
            });
            let reference = recent
                .map(|r| &r.id)
                .or(target)
                .cloned()
                .or_else(|| receipt.map(|r| r.id.clone()))
                .or_else(|| recovery::managed_id(home, path).map(String::from));
            let mut versions = Vec::new();
            for (idx, s) in self
                .snapshots
                .iter()
                .enumerate()
                .filter(|(_, s)| Some(&s.kind) == kind.as_ref())
            {
                let current = Some(&s.listed_id) == reference.as_ref();
                if current
                    || s.title == g.title
                    || matches!(s.kind, Kind::Runtime(_))
                    || receipt.is_some_and(|r| r.id == s.listed_id)
                {
                    if current {
                        versions.insert(0, idx)
                    } else {
                        versions.push(idx)
                    }
                }
            }
            let job = item
                .as_ref()
                .and_then(|it| self.db.imports.iter().position(|j| j.item == *it));
            let path = item.as_ref().map_or(path, |it| it.fields().1).to_owned();
            parts.push(Part {
                group,
                kind,
                path,
                item,
                reference,
                versions,
                job,
            });
        };
        if !g.data.as_os_str().is_empty()
            || active && !g.sync_data.is_empty() && !g.standalone_app()
        {
            add(Some(Kind::Data), &g.data)
        }
        if !g.launch.as_os_str().is_empty()
            && (g.data.as_os_str().is_empty() || !g.launch.starts_with(&g.data))
        {
            add(Some(Kind::Launcher), &g.launch)
        }
        if !g.archive.as_os_str().is_empty() || self.backups.iter().any(|b| b.title == g.title) {
            add(None, &g.archive)
        }
        for e in &g.engines {
            add(
                Some(if e.shared_id.is_empty() {
                    Kind::Engine(e.name.clone())
                } else {
                    Kind::Runtime(e.shared_id.clone())
                }),
                &e.exe,
            )
        }
        for (k, p) in [
            (Kind::Cover, &g.cover),
            (Kind::Art, &g.art),
            (Kind::Mods, &g.mods),
        ] {
            if !p.as_os_str().is_empty() {
                add(Some(k), p)
            }
        }
        for m in &g.mod_library.packages {
            if m.remote == *remote {
                add(Some(Kind::Mod(m.name.clone())), &m.folder);
            }
        }
        if active {
            for key in g.sync_assets.keys() {
                let k = match key.as_str() {
                    "cover" => Kind::Cover,
                    "art" => Kind::Art,
                    "mods" => Kind::Mods,
                    name if name.starts_with("mod:") => Kind::Mod(name[4..].into()),
                    name if name.starts_with("engine:") => Kind::Engine(name[7..].into()),
                    name if name.starts_with("runtime:") => Kind::Runtime(name[8..].into()),
                    _ => continue,
                };
                add(Some(k), Path::new(""));
            }
        }
        // A legacy title match permits inspection, never automatic attachment.
        for snap in self.snapshots.iter().filter(|s| {
            s.title == g.title
                && matches!(
                    s.kind,
                    Kind::Cover | Kind::Art | Kind::Engine(_) | Kind::Mods | Kind::Mod(_)
                )
        }) {
            add(Some(snap.kind.clone()), Path::new(""));
        }
        parts
    }
    pub(crate) fn backup_arrived(&mut self, source: &Source, id: &str) {
        // A manual review or automatic transfer may have resolved an issue
        // shown in Library health. Refresh it after the next projection.
        self.live.request_asset_check();
        if let Some(vault) = &self.live.vault {
            self.transfers
                .fresh
                .retain(|(_, src, _)| !assets::same(src, source));
            self.transfers
                .fresh
                .push((vault.clone(), source.clone(), id.to_owned()));
        }
        let Some(i) = self.transfers.files.game else {
            return;
        };
        let Some(g) = self.db.games.get(i) else {
            return;
        };
        if !items(g, &self.db.remote)
            .iter()
            .any(|item| matches!(item,Item::Part(s) if assets::same(s,source)))
        {
            return;
        }
        // Drop the receiver, too. An old scan finishing after upload must not
        // republish differences for the previous version, even for the same ID.
        let state = &mut self.transfers.files;
        state.worker = None;
        state.key = None;
        state.checked = None;
        state.checks.clear();
        state.refresh = true;
    }
    pub(crate) fn file_projection_changed(&mut self) {
        self.transfers.fresh.clear();
        self.transfers.files.refresh = true;
    }
    // Run before the header is painted, including while Files & backups is closed.
    pub(crate) fn poll_file_checks(&mut self, ctx: &Context) {
        self.transfers.health.poll(ctx);
        let state = &mut self.transfers.files;
        if std::mem::take(&mut state.refresh)
            && let Some(i) = state.game
            && let Some(g) = self.db.games.get(i)
        {
            let full = state.full && state.key.is_none();
            let parts = self.parts(g);
            self.scan_parts(ctx, i, &parts, full);
        }
        let state = &mut self.transfers.files;
        if let Some(rx) = &state.worker {
            match rx.try_recv() {
                Ok(checks) => {
                    state.checks = checks;
                    state.checked = Some(Instant::now());
                    state.worker = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    state.key = None;
                    state.worker = None;
                }
                _ => (),
            }
        }
    }
    fn scan_parts(&mut self, ctx: &Context, i: usize, parts: &[Part], full: bool) {
        let g = &self.db.games[i];
        let key = Id::new((
            i,
            &g.title,
            &self.db.remote,
            &g.sync_vault,
            parts
                .iter()
                .map(|p| {
                    (
                        &p.path,
                        p.item.is_some(),
                        &p.reference,
                        p.versions.first().map(|j| &self.snapshots[*j].listed_id),
                    )
                })
                .collect::<Vec<_>>(),
        ));
        let owner = self.file_owner(i);
        let state = &mut self.transfers.files;
        if !full
            && state.key == Some(key)
            && state
                .checked
                .is_none_or(|t| t.elapsed() < Duration::from_secs(300))
        {
            state.owner = Some(owner);
            return;
        }
        let same = state.owner == Some(owner);
        let open = if same { state.open } else { Some(Data) };
        let (tx, rx) = mpsc::channel();
        *state = State {
            game: Some(i),
            full,
            key: Some(key),
            owner: Some(owner),
            focus: state.focus && open.is_some(),
            expanded: state.expanded.filter(|_| same),
            worker: Some(rx),
            open,
            ..Default::default()
        };
        let work = parts
            .iter()
            .map(|p| (p.item.clone(), p.current(&self.snapshots).cloned()))
            .collect::<Vec<_>>();
        let wake = ctx.clone();
        let home = self.path.parent().unwrap().to_owned();
        std::thread::spawn(move || {
            let result = work
                .into_iter()
                .map(|(item, s)| match item {
                    Some(it) => check(&it, &home, s.as_ref(), full).map_err(|e| e.to_string()),
                    None => Ok(Check::default()),
                })
                .collect();
            let _ = tx.send(result);
            wake.request_repaint();
        });
    }
}

impl Part {
    fn current<'a>(&self, snaps: &'a [Snapshot]) -> Option<&'a Snapshot> {
        let idx = *self.versions.first()?;
        let s = &snaps[idx];
        (Some(&s.listed_id) == self.reference.as_ref()).then_some(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    pub(super) fn fixture() -> Result<(tempfile::TempDir, App, Context)> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("Profile");
        fs::create_dir(&root)?;
        let data = tmp.path().join("steamapps/common/Fixture");
        fs::create_dir_all(&data)?;
        fs::write(data.join("base"), b"one")?;
        let g = Game {
            title: "Fixture".into(),
            data,
            ..Default::default()
        };
        let ctx = Context::default();
        let mut app = App::new(
            &ctx,
            root.join("library.json"),
            Library {
                remote: "example-crypt".into(),
                games: vec![g],
                per_engine: true,
                ..Default::default()
            },
        );
        let mut s: Snapshot = serde_json::from_value(serde_json::json!({
            "schema":1,"title":"Fixture","kind":"Data","platform":"","entry":"Fixture",
            "files":[
                {"path":"Fixture","size":0,"dir":true,"executable":false},
                {"path":"Fixture/base","size":3,"dir":false,"executable":false}
            ],"blocks":[vault::digest(b"one".as_slice())?],"block_size":1024
        }))?;
        s.listed_id = s.id()?;
        let source = sources(&app.db.games[0], &app.db.remote).remove(0);
        app.db.receipts.push(Receipt {
            game_id: String::new(),
            source,
            id: s.listed_id.clone(),
        });
        app.snapshots.push(s);
        app.listed = true;
        Ok((tmp, app, ctx))
    }
    #[test]
    fn receipts_are_bound_to_current_remote_and_local_content() -> Result<()> {
        let (_tmp, mut app, _) = fixture()?;
        let g = &app.db.games[0];
        assert_eq!(app.installation_source(g), "Steam");
        assert_eq!(app.backup_summary(0).0, "Cloud copy");
        let parts = app.parts(g);
        assert_eq!(
            breadcrumb(Path::new(&format!("Installed/{}/folder", "a".repeat(64)))),
            "Installed  /  aaaaaaaaaa…  /  folder"
        );
        let data = &parts[0];
        let compare = || {
            check(
                data.item.as_ref().unwrap(),
                app.path.parent().unwrap(),
                data.current(&app.snapshots),
                true,
            )
        };
        assert!(compare()?.matched);
        fs::write(g.data.join("base"), b"two")?;
        assert_eq!(compare()?.differences.len(), 1);
        fs::remove_file(g.data.join("base"))?;
        fs::write(g.data.join("new"), b"two")?;
        assert_eq!(compare()?.differences.len(), 2);
        app.db.remote = "different".into();
        assert_eq!(app.backup_summary(0).0, "No linked backup");
        assert!(app.parts(g)[0].current(&app.snapshots).is_none());
        app.enqueue_import(&g.clone());
        assert_eq!(app.backup_summary(0).0, "1 change pending");
        app.db.imports[0].error = Some("failed".into());
        assert_eq!(app.backup_summary(0).0, "Backup needs review");
        Ok(())
    }
    pub(super) fn finish_checks(app: &mut App, ctx: &Context) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            app.poll_file_checks(ctx);
            if app.transfers.files.worker.is_none() {
                break;
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    #[test]
    fn upload_updates_cached_header_without_reopening_files() -> Result<()> {
        let (_tmp, mut app, ctx) = fixture()?;
        let old = app.snapshots[0].listed_id.clone();
        app.live.vault = Some("fixture".into());
        app.db.games[0].sync_vault = "fixture".into();
        app.db.games[0].sync_data = old.clone();
        let base = app.db.games[0].data.join("base");
        fs::write(&base, b"two")?;
        let parts = app.parts(&app.db.games[0]);
        app.scan_parts(&ctx, 0, &parts, true);
        finish_checks(&mut app, &ctx);
        assert_eq!(app.backup_summary(0).0, "1 change");
        let mut next = app.snapshots[0].clone();
        next.blocks = vec![vault::digest(b"two".as_slice())?];
        next.listed_id = next.id()?;
        let item = parts[0].item.clone().unwrap();
        let (tx, rx) = mpsc::channel();
        tx.send(Ok(Output::Part(next.clone()))).unwrap();
        app.transfers.worker = Some(Worker {
            started: std::time::Instant::now(),
            item: item.clone(),
            rx,
            meter: Meter::default(),
        });
        app.db.imports.push(Job {
            attempt: None,
            item,
            error: None,
            automatic: None,
            reviewed: None,
        });
        app.notice = "Earlier warning".into();
        app.import_poll(&ctx);
        finish_checks(&mut app, &ctx);
        assert_eq!(app.notice, "Earlier warning");
        assert_eq!(app.db.transfer_history.len(), 1);
        assert_eq!(app.backup_summary(0), ("Cloud copy".into(), LIME));
        assert!(app.transfers.files.checks[0].as_ref().unwrap().matched);
        assert_eq!(app.db.games[0].sync_data, old);
        app.db.games[0].sync_data = next.listed_id;
        app.file_projection_changed();
        finish_checks(&mut app, &ctx);
        assert_eq!(app.transfers.files.owner, Some(app.file_owner(0)));
        assert_eq!(app.backup_summary(0).0, "Cloud copy");
        Ok(())
    }
    #[test]
    fn same_version_upload_rechecks_files_and_discards_stale_worker() -> Result<()> {
        let (_tmp, mut app, ctx) = fixture()?;
        let parts = app.parts(&app.db.games[0]);
        app.scan_parts(&ctx, 0, &parts, false);
        let (tx, rx) = mpsc::channel();
        app.transfers.files.worker = Some(rx);
        let source = app.db.receipts[0].source.clone();
        app.received(source.clone(), app.snapshots[0].clone());
        assert!(tx.send(vec![Err("stale".into())]).is_err());
        fs::write(source.path.join("later"), b"new")?;
        finish_checks(&mut app, &ctx);
        assert_eq!(app.backup_summary(0).0, "1 change");
        fs::remove_file(source.path.join("later"))?;
        app.received(source, app.snapshots[0].clone());
        finish_checks(&mut app, &ctx);
        assert_eq!(app.backup_summary(0).0, "Cloud copy");
        Ok(())
    }
    #[test]
    fn narrow_and_wide_component_table() -> Result<()> {
        let (tmp, mut app, ctx) = fixture()?;
        let exe = tmp.path().join("engine");
        fs::write(&exe, b"engine")?;
        app.db.games[0].engines.push(crate::engines::Engine {
            name: "Example".into(),
            exe,
            ..Default::default()
        });
        app.db.games[0].mods = tmp.path().join("mods");
        fs::create_dir(&app.db.games[0].mods)?;
        app.db.games[0].mods_remote = app.db.remote.clone();
        app.transfers.files.owner = Some(app.file_owner(0));
        app.db.games[0].cover = fs::canonicalize("mark.png")?;
        app.db.games[0].art = fs::canonicalize("keep.png")?;
        let g = app.db.games[0].clone();
        for w in [545., 760., 1200.] {
            for group in [None, Some(Data), Some(Engines), Some(Mods), Some(Art)] {
                app.transfers.files.open = group;
                let _ = ctx.run(
                    RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(w, 700.))),
                        ..Default::default()
                    },
                    |ctx| {
                        CentralPanel::default().show(ctx, |ui| {
                            let width = ui.available_width();
                            app.game_files(ui, 0, &g);
                            assert!(
                                ui.min_rect().width() <= width + 1.,
                                "Width overflow {} / {width}",
                                ui.min_rect().width()
                            );
                        });
                    },
                );
            }
        }
        assert!(app.db.imports.is_empty());
        Ok(())
    }
}
