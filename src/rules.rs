use super::*;
use ludokeep::{Catalog, MAX};
use std::io::{Read, Write};

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Feed {
    url: String,
    pub(crate) key: String,
    auto: bool,
    last: u64,
}
pub struct Service {
    pub book: Catalog,
    draft: Feed,
    msg: String,
    rx: Option<mpsc::Receiver<Result<Vec<u8>>>>,
    attempt: u64,
}
fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn cache(home: &Path, key: &str) -> Result<PathBuf> {
    ensure!(
        key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit()),
        "Enter a 64-character Ed25519 public key"
    );
    Ok(home
        .join("Catalog")
        .join(format!("{}.lk", key.to_ascii_lowercase())))
}
fn read(mut r: impl Read) -> Result<Vec<u8>> {
    let mut b = vec![];
    r.by_ref().take(MAX + 1).read_to_end(&mut b)?;
    ensure!(b.len() as u64 <= MAX, "Catalog too large");
    Ok(b)
}
fn fetch(url: &str) -> Result<Vec<u8>> {
    ensure!(
        url.starts_with("https://") && !url.contains('@'),
        "Use a public HTTPS catalog URL"
    );
    let response = ureq::AgentBuilder::new()
        .redirects(0)
        .timeout(Duration::from_secs(20))
        .build()
        .get(url)
        .call()
        .map_err(|_| anyhow::anyhow!("Catalog unavailable"))?;
    ensure!(response.status() == 200, "Expected a direct catalog URL");
    read(response.into_reader())
}
impl Service {
    pub(crate) fn fetching(&self) -> bool {
        self.rx.is_some()
    }
}
impl Service {
    pub fn new(home: &Path, f: &Feed) -> Self {
        let mut book = Catalog::bundled().expect("bundled catalog");
        let mut msg = String::new();
        if let Ok(path) = cache(home, &f.key)
            && path.exists()
        {
            match fs::File::open(path)
                .map_err(Into::into)
                .and_then(read)
                .and_then(|b| Catalog::verify(&b, &f.key))
            {
                Ok(c) if c.revision > book.revision => book = c,
                Ok(_) => (),
                Err(_) => msg = "Invalid cache. Using bundled rules.".into(),
            }
        }
        Self {
            book,
            draft: f.clone(),
            msg,
            rx: None,
            attempt: 0,
        }
    }
    fn apply(&mut self, home: &Path, key: &str, bytes: &[u8]) -> Result<()> {
        let path = cache(home, key)?;
        let next = Catalog::verify(bytes, key)?;
        ensure!(
            next.revision >= self.book.revision,
            "Outdated catalog rejected"
        );
        if next.revision == self.book.revision {
            return Ok(());
        }
        let parent = path.parent().unwrap();
        fs::create_dir_all(parent)?;
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        file.write_all(bytes)?;
        file.as_file().sync_all()?;
        file.persist(path)?;
        self.book = next;
        Ok(())
    }
    fn start(&mut self, url: String) {
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.attempt = now();
        self.msg = "Checking signature and revision…".into();
        std::thread::spawn(move || {
            let _ = tx.send(fetch(&url));
        });
    }
}
impl App {
    pub fn feed_poll(&mut self, ctx: &Context) {
        let f = &mut self.db.feed;
        let s = &mut self.rules;
        if let Some(rx) = &s.rx {
            ctx.request_repaint_after(Duration::from_millis(200));
            let result = match rx.try_recv() {
                Ok(r) => r,
                Err(mpsc::TryRecvError::Empty) => return,
                Err(_) => Err(anyhow::anyhow!("Check interrupted")),
            };
            s.rx = None;
            match result.and_then(|b| s.apply(self.path.parent().unwrap(), &f.key, &b)) {
                Ok(()) => {
                    s.msg = "Up to date. Approved profiles are unchanged.".into();
                    f.last = now();
                    self.save()
                }
                Err(e) => s.msg = format!("{e}. Keeping current rules."),
            }
        } else if f.auto {
            let remaining = 86400u64.saturating_sub(now().saturating_sub(f.last.max(s.attempt)));
            if remaining == 0 {
                s.start(f.url.clone());
                ctx.request_repaint();
            } else {
                ctx.request_repaint_after(Duration::from_secs(remaining));
            }
        }
    }
    pub fn catalog_ui(&mut self, ui: &mut Ui) {
        let s = &mut self.rules;
        let mut save = false;
        let title = format!(
            "Engine & save rules   ·   Revision {}   ·   {} titles",
            s.book.revision,
            s.book.games.len()
        );
        ui.collapsing(title, |ui| {
            ui.label(
                "Signed updates provide engine compatibility rules. Existing save folders stay unchanged.",
            );
            ui.add_enabled_ui(s.rx.is_none(), |ui| {
                ui.label("Catalog URL");
                ui.add(
                    TextEdit::singleline(&mut s.draft.url)
                        .desired_width(f32::INFINITY)
                        .hint_text("https://…/catalog.lk"),
                );
                ui.label("Trusted Ed25519 public key");
                ui.add(
                    TextEdit::singleline(&mut s.draft.key)
                        .desired_width(f32::INFINITY)
                        .hint_text("64 hex digits from the publisher"),
                );
                ui.checkbox(&mut s.draft.auto, "Check daily while LudoKeep is open");
                ui.horizontal(|ui| {
                    if ui.add(cinema::primary("Save & check now")).clicked() {
                        s.draft.url = s.draft.url.trim().into();
                        s.draft.key = s.draft.key.trim().into();
                        if cache(Path::new(""), &s.draft.key).is_err()
                            || !s.draft.url.starts_with("https://")
                            || s.draft.url.contains('@')
                        {
                            s.msg = "Enter an HTTPS URL and 64-digit hex public key.".into()
                        } else {
                            let changed = !self.db.feed.key.eq_ignore_ascii_case(&s.draft.key);
                            self.db.feed = s.draft.clone();
                            if changed {
                                *s = Service::new(self.path.parent().unwrap(), &self.db.feed);
                            }
                            s.start(s.draft.url.clone());
                            save = true;
                        }
                    }
                    if ui.button("Use bundled rules").clicked() {
                        self.db.feed = Feed::default();
                        *s = Service::new(Path::new(""), &self.db.feed);
                        save = true;
                    }
                });
            });
            if !s.msg.is_empty() {
                ui.label(&s.msg);
            }
        });
        if save {
            self.save();
            ui.ctx().request_repaint()
        }
    }
}
impl Game {
    pub(crate) fn selected_engine(&self) -> Option<&Engine> {
        self.engines.get(self.active.wrapping_sub(1))
    }
    pub fn profile(&self) -> &saves::Profile {
        self.selected_engine().map_or(&self.saves, |e| &e.saves)
    }
    pub fn profile_mut(&mut self) -> &mut saves::Profile {
        self.engines
            .get_mut(self.active.wrapping_sub(1))
            .map_or(&mut self.saves, |e| &mut e.saves)
    }
    pub fn profiles(&self) -> impl Iterator<Item = &saves::Profile> {
        std::iter::once(&self.saves).chain(self.engines.iter().map(|e| &e.saves))
    }
    pub fn server(&self) -> bool {
        self.selected_engine()
            .is_some_and(|e| e.mode == engines::Mode::External)
    }
}
fn explicit_binding<'a>(g: &Game, c: &'a Catalog) -> (bool, Option<&'a ludokeep::Rule>) {
    let e = g.selected_engine();
    let id = match e {
        Some(x) if x.mode == engines::Mode::Modern => "sa-modern",
        Some(x) => &x.rule,
        None if g
            .title
            .eq_ignore_ascii_case("Grand Theft Auto: San Andreas") =>
        {
            "gta-sa-original"
        }
        None if g
            .title
            .eq_ignore_ascii_case("The Elder Scrolls III: Morrowind") =>
        {
            "morrowind"
        }
        _ => "",
    };
    (!id.is_empty(), c.rules.engine.iter().find(|r| r.id == id))
}
pub fn managed(g: &Game, c: &Catalog) -> bool {
    // Inferred manifests cannot be server-managed. Keep this UI query free of filesystem work.
    g.server()
        || explicit_binding(g, c)
            .1
            .is_some_and(|r| r.saves.server_managed)
}
#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{Ed25519KeyPair, KeyPair};
    #[test]
    fn signed_updates_and_offline_recovery() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let home = tmp.path();
        let pair = Ed25519KeyPair::from_seed_unchecked(&[42; 32]).unwrap();
        let key = hex::encode(pair.public_key().as_ref());
        let feed = Feed {
            key: key.clone(),
            ..Default::default()
        };
        let mut service = Service::new(home, &feed);
        let mut book = Catalog::bundled()?;
        book.games
            .retain(|k, _| k == "Grand Theft Auto: San Andreas");
        let packet = |revision| -> Result<Vec<u8>> {
            let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
            let mut data = serde_json::to_value(&book)?;
            data["revision"] = serde_json::json!(revision);
            serde_json::to_writer(&mut gz, &data)?;
            let bytes = gz.finish()?;
            let mut payload = pair.sign(&bytes).as_ref().to_vec();
            payload.extend(bytes);
            Ok(payload)
        };
        let mut bytes = packet(3)?;
        service.apply(home, &key, &bytes)?;
        assert_eq!(service.book.revision, 3);
        assert!(service.apply(home, &key, &packet(2)?).is_err());
        assert!(service.apply(home, &"00".repeat(32), &bytes).is_err());
        bytes[68] ^= 1;
        assert!(service.apply(home, &key, &bytes).is_err());
        assert_eq!(Service::new(home, &feed).book.revision, 3);
        fs::write(cache(home, &key)?, bytes)?;
        assert_eq!(Service::new(home, &feed).book.revision, 1);
        assert!(fetch("http://invalid.invalid/").is_err());
        Ok(())
    }
    #[test]
    fn executable_manifest_requires_a_precise_binding() -> Result<()> {
        let mut c = Catalog::bundled()?;
        let idx = c.rules.engine.iter().position(|r| r.id == "revc").unwrap();
        c.rules.engine[idx].executables = vec!["*/reVC".into()];
        assert!(c.validate().is_err());
        c.rules.engine[idx].executables = vec!["reVC".into()];
        c.rules.engine[idx].markers.clear();
        assert!(c.validate().is_err());
        c.rules.engine[idx].executables.clear();
        c.validate()
    }
    #[test]
    fn migrate_legacy_once() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("db");
        fs::write(
            &path,
            r#"{"games":[{"active":2,"engines":[{"mode":"Modern"},{"mode":"Resamp"}],"saves":{"key":"old","enabled":true}}]}"#,
        )?;
        let db = Library::load(&path)?;
        db.save(&path)?;
        let db = Library::load(&path)?;
        let g = &db.games[0];
        assert!(g.server() && !g.profile().enabled);
        assert_eq!(g.engines[0].saves.key, "old");
        assert!(g.engines[0].saves.group.is_empty());
        Ok(())
    }
}
