//! Local discovery and optional, read-only Steam Store lookup.
mod alternate;
pub mod matching;
mod rematch;
use super::*;
use serde_json::Value;
use std::{
    collections::HashSet,
    io::{Read, Write},
    time::Instant,
};

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Info {
    // Only cache keys travel with metadata. Never accept remote filesystem paths.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub screenshots: Vec<String>,
    pub developer: String,
    pub publisher: String,
    #[serde(skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub(crate) cleared: std::collections::BTreeSet<String>,
    pub genres: String,
    pub release: String,
    pub description: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub wikidata: String,
    #[serde(skip_serializing_if = "zero_page")]
    pub wiki_page: u64,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub alternate: bool,
    pub steam_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub steam_match: String,
    pub auto_art: bool,
    pub skip_match: bool,
    pub matched: String,
    pub tags: String,
    pub collections: String,
}
#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct History {
    pub millis: u64,
    pub sessions: u64,
    pub last: u64,
    pub recent: Vec<Session>,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Session {
    pub time: u64,
    pub millis: u64,
    pub engine: String,
}
impl History {
    pub fn start(&mut self, time: u64, engine: String) {
        self.last = time;
        self.sessions = self.sessions.saturating_add(1);
        self.recent.insert(
            0,
            Session {
                time,
                millis: 0,
                engine,
            },
        );
        self.recent.truncate(30);
    }
    pub fn update(&mut self, elapsed: Duration) {
        let Some(current) = self.recent.first_mut() else {
            return;
        };
        let ms = elapsed.as_millis().min(u64::MAX as u128) as u64;
        self.millis = self
            .millis
            .saturating_add(ms.saturating_sub(current.millis));
        current.millis = current.millis.max(ms);
    }
}
fn zero_page(v: &u64) -> bool {
    *v == 0
}
pub fn duration(ms: u64) -> String {
    let sec = ms / 1000;
    if sec >= 3600 {
        format!("{} h {} min", sec / 3600, sec / 60 % 60)
    } else if sec >= 60 {
        format!("{} min", sec / 60)
    } else if ms > 0 && sec == 0 {
        "<1 s".into()
    } else {
        format!("{sec} s")
    }
}
pub fn names(s: &str) -> impl Iterator<Item = &str> {
    s.split(',').map(str::trim).filter(|v| !v.is_empty())
}
fn tidy(s: &str) -> String {
    let mut seen = HashSet::new();
    names(s)
        .filter(|n| seen.insert(n.to_lowercase()))
        .collect::<Vec<_>>()
        .join(", ")
}
pub fn normalize(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect()
}
fn canonical(title: &str) -> &str {
    if normalize(title) == "gtasanandreas" {
        "Grand Theft Auto: San Andreas"
    } else {
        title
    }
}
fn match_id(title: &str, response: &Value) -> Result<u32> {
    let wanted = normalize(canonical(title));
    ensure!(!wanted.is_empty(), "Enter a game title.");
    let hits: HashSet<u32> = response["items"]
        .as_array()
        .context("Missing search results")?
        .iter()
        .filter(|v| {
            v["type"] == "app" && v["name"].as_str().is_some_and(|n| normalize(n) == wanted)
        })
        .filter_map(|v| u32::try_from(v["id"].as_u64()?).ok())
        .collect();
    ensure!(
        hits.len() == 1,
        "No unique title match. Enter the Steam app ID in Edit game."
    );
    Ok(*hits.iter().next().unwrap())
}
fn http(url: &str, limit: u64) -> Result<Vec<u8>> {
    let url = url::Url::parse(url)?;
    ensure!(
        url.scheme() == "https"
            && url.host_str().is_some_and(|h| (h == "en.wikipedia.org"
                && url.path().starts_with("/api/rest_v1/page/summary/"))
                || (h == "upload.wikimedia.org" && url.path().starts_with("/wikipedia/"))
                || (h == "thumbnails.libretro.com"
                    && url.path().starts_with("/Sony%20-%20PlayStation%202/"))
                || h == "store.steampowered.com"
                || h.ends_with(".steamstatic.com"))
            && url.port().is_none()
            && url.username().is_empty()
            && url.password().is_none(),
        "Unexpected metadata host"
    );
    let res = ureq::AgentBuilder::new()
        .user_agent("LudoKeep/1.0 (desktop game library; metadata lookup)")
        .redirects(0)
        .timeout(Duration::from_secs(14))
        .build()
        .get(url.as_str())
        .call()
        .map_err(|_| anyhow::anyhow!("Metadata lookup unavailable"))?;
    ensure!(res.status() == 200, "Unexpected metadata response");
    let mut bytes = vec![];
    res.into_reader().take(limit + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= limit, "Metadata response too large");
    Ok(bytes)
}
fn image_file(cache: &Path, url: &str) -> Result<PathBuf> {
    let bytes = http(url, 12 << 20)?;
    let (ext, _) = decode_art(&bytes)?;
    fs::create_dir_all(cache)?;
    let dest = cache.join(format!("{}.{ext}", vault::digest(&bytes[..])?));
    if !dest.try_exists()? {
        let mut tmp = tempfile::NamedTempFile::new_in(cache)?;
        tmp.write_all(&bytes)?;
        tmp.persist_noclobber(&dest)?;
    }
    Ok(dest)
}
pub(crate) fn decode_art(bytes: &[u8]) -> Result<(&'static str, image::DynamicImage)> {
    let mut decoder = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()?;
    let ext = match decoder.format() {
        Some(image::ImageFormat::Jpeg) => "jpg",
        Some(image::ImageFormat::Png) => "png",
        _ => anyhow::bail!("Unsupported image"),
    };
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(6000);
    limits.max_image_height = Some(6000);
    limits.max_alloc = Some(100 << 20);
    decoder.limits(limits);
    Ok((ext, decoder.decode()?))
}
pub(crate) fn preview_thumbnail(id: u32) -> Option<image::DynamicImage> {
    for file in ["header.jpg", "capsule_231x87.jpg"] {
        let url = format!(
            "https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/{id}/{file}"
        );
        if let Ok(bytes) = http(&url, 2 << 20)
            && let Ok((_, img)) = decode_art(&bytes)
        {
            return Some(img.thumbnail(288, 144));
        }
    }
    None
}

pub(crate) fn preview_banner(id: u32) -> Option<image::DynamicImage> {
    let bytes=http(&format!("https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/{id}/library_hero.jpg"),12<<20).ok()?;
    Some(decode_art(&bytes).ok()?.1.thumbnail(1024, 460))
}
fn clean(v: &Value) -> String {
    let mut text = String::new();
    let mut skip = false;
    for ch in v.as_str().unwrap_or_default().chars().take(3000) {
        match ch {
            '<' => skip = true,
            '>' => skip = false,
            _ if !skip => text.push(ch),
            _ => {}
        }
    }
    text.replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}
struct Found {
    info: Info,
    art: Option<PathBuf>,
    cover: Option<PathBuf>,
}
fn lookup(g: &Game, cache: &Path, details: bool) -> Result<Found> {
    if g.info.steam_id.is_empty()
        && (g.info.alternate || !g.info.wikidata.is_empty() || alternate::suggestion(g).is_some())
    {
        return alternate::lookup(g, cache);
    }
    let id = if !g.info.steam_id.is_empty() {
        g.info
            .steam_id
            .parse::<u32>()
            .context("Enter a numeric Steam app ID")?
    } else if canonical(&g.title) == "Grand Theft Auto: San Andreas" {
        12120
    } else {
        let mut url = url::Url::parse("https://store.steampowered.com/api/storesearch/")?;
        url.query_pairs_mut()
            .append_pair("term", &g.title)
            .append_pair("l", "english")
            .append_pair("cc", "us");
        match_id(
            &g.title,
            &serde_json::from_slice(&http(url.as_str(), 1024 * 1024)?)?,
        )?
    };
    let raw = http(
        &format!("https://store.steampowered.com/api/appdetails?appids={id}&l=english&cc=us"),
        4 << 20,
    )?;
    let json: Value = serde_json::from_slice(&raw)?;
    let d = &json[id.to_string()]["data"];
    ensure!(
        d["steam_appid"] == id && d["type"] == "game",
        "Steam game details unavailable"
    );
    let mut info = store_info(d, id);
    let base = format!("https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/{id}");
    let fetch = |name: &str, alt: &str| {
        image_file(cache, &format!("{base}/{name}.jpg"))
            .or_else(|_| image_file(cache, d[alt].as_str().context("Missing art")?))
            .ok()
    };
    let art = g
        .needs_art("art")
        .then(|| fetch("library_hero", "background_raw"))
        .flatten();
    let cover = g
        .needs_art("cover")
        .then(|| fetch("library_600x900", "header_image"))
        .flatten();
    if details && let Some(shots) = d["screenshots"].as_array() {
        for shot in shots.iter().take(2) {
            if let Some(url) = shot["path_thumbnail"].as_str()
                && let Ok(path) = image_file(cache, url)
                && let Some(key) = path.file_name().and_then(|n| n.to_str())
            {
                info.screenshots.push(key.into());
            }
        }
    }
    Ok(Found { info, art, cover })
}

fn store_info(d: &Value, id: u32) -> Info {
    let tags = d["categories"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|v| clean(&v["description"]))
        .filter(|v| {
            matches!(
                v.as_str(),
                "Single-player"
                    | "Multi-player"
                    | "Co-op"
                    | "Online Co-op"
                    | "Local Co-op"
                    | "Online PvP"
                    | "Shared/Split Screen"
                    | "VR Supported"
                    | "VR Only"
                    | "Cross-Platform Multiplayer"
            )
        })
        .take(5)
        .collect::<Vec<_>>()
        .join(", ");
    let short = clean(&d["short_description"]);
    Info {
        tags,
        publisher: d["publishers"]
            .as_array()
            .into_iter()
            .flatten()
            .map(clean)
            .collect::<Vec<_>>()
            .join(", "),
        matched: clean(&d["name"]),
        steam_id: id.to_string(),
        developer: d["developers"]
            .as_array()
            .into_iter()
            .flatten()
            .map(clean)
            .collect::<Vec<_>>()
            .join(", "),
        genres: d["genres"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|a| clean(&a["description"]))
            .collect::<Vec<_>>()
            .join(", "),
        release: clean(&d["release_date"]["date"]),
        description: if short.is_empty() {
            clean(&d["about_the_game"])
        } else {
            short
        },
        ..Default::default()
    }
}
fn merge(target: &mut String, source: String) {
    if target.trim().is_empty() {
        *target = source
    }
}
fn local_id(data: &Path) -> Option<u32> {
    if !data.is_absolute() {
        return None;
    }
    let file = data.join("steam_appid.txt");
    let meta = file.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() >= 32 {
        return None;
    }
    fs::read_to_string(file).ok()?.trim().parse().ok()
}
impl Game {
    // A deliberately emptied field is different from missing store data.
    pub(crate) fn track_cleared(&mut self, old: &Game) {
        for (key, was, now) in [
            ("description", &old.info.description, &self.info.description),
            ("developer", &old.info.developer, &self.info.developer),
            ("publisher", &old.info.publisher, &self.info.publisher),
            ("release", &old.info.release, &self.info.release),
            ("genres", &old.info.genres, &self.info.genres),
            ("tags", &old.info.tags, &self.info.tags),
        ] {
            if was != now {
                if now.trim().is_empty() {
                    self.info.cleared.insert(key.into());
                } else {
                    self.info.cleared.remove(key);
                }
            }
        }
        for (key, was, now) in [
            ("art", &old.art, &self.art),
            ("cover", &old.cover, &self.cover),
        ] {
            if was != now {
                if now.as_os_str().is_empty() {
                    self.info.cleared.insert(key.into());
                } else {
                    self.info.cleared.remove(key);
                }
            }
        }
    }
    pub fn local_info(&mut self) {
        self.info.tags = tidy(&self.info.tags);
        self.info.collections = tidy(&self.info.collections);
        if !self.data.is_absolute() || !self.data.is_dir() {
            return;
        }
        for (slot, path, stems) in [
            ("cover", &mut self.cover, ["cover", "poster", "boxart"]),
            ("art", &mut self.art, ["hero", "banner", "background"]),
        ] {
            if self.info.cleared.contains(slot) || !path.as_os_str().is_empty() {
                continue;
            }
            if let Some(p) = stems
                .into_iter()
                .flat_map(|n| {
                    ["jpg", "png", "jpeg"].map(|ext| self.data.join(format!("{n}.{ext}")))
                })
                .find(|p| {
                    p.symlink_metadata()
                        .is_ok_and(|m| m.is_file() && m.len() <= 12 << 20)
                })
            {
                *path = p
            }
        }
        if !self.info.skip_match
            && !self.info.alternate
            && self.info.wikidata.is_empty()
            && self.info.steam_id.is_empty()
            && let Some(n) = local_id(&self.data)
        {
            self.info.steam_id = n.to_string()
        }
    }
    pub fn steam_art(&mut self, book: &ludokeep::Catalog) {
        if self.info.alternate
            || !self.info.wikidata.is_empty()
            || !self.data.is_absolute()
            || (self.info.skip_match && self.info.metadata_steam().is_empty())
        {
            return;
        }
        let Some(id) = self
            .info
            .metadata_steam()
            .parse::<u32>()
            .ok()
            .or_else(|| book.steam.get(canonical(self.title.trim())).copied())
        else {
            return;
        };
        let Some(root) = self
            .data
            .ancestors()
            .find(|p| {
                p.file_name()
                    .is_some_and(|f| f.eq_ignore_ascii_case("steamapps"))
            })
            .and_then(Path::parent)
        else {
            return;
        };
        let cache = root.join("appcache/librarycache");
        for (slot, target, name) in [
            ("art", &mut self.art, "library_hero"),
            ("cover", &mut self.cover, "library_600x900"),
        ] {
            if self.info.cleared.contains(slot) || !target.as_os_str().is_empty() {
                continue;
            }
            for file in [
                cache.join(format!("{id}_{name}.jpg")),
                cache.join(format!("{id}/{name}.jpg")),
            ] {
                if file
                    .symlink_metadata()
                    .is_ok_and(|m| m.is_file() && m.len() <= 12 << 20)
                {
                    *target = file;
                    break;
                }
            }
        }
    }
    fn needs_art(&self, slot: &str) -> bool {
        let path = if slot == "art" {
            &self.art
        } else {
            &self.cover
        };
        path.as_os_str().is_empty()
            && !self.info.cleared.contains(slot)
            && !self.sync_assets.contains_key(slot)
    }
    fn needs_details(&self) -> bool {
        let m = &self.info;
        if !m.wikidata.is_empty() {
            return self.needs_art("cover")
                || (alternate::suggestion(self).is_some() && self.needs_art("art"))
                || (m.description.is_empty() && !m.cleared.contains("description"));
        }
        m.matched.is_empty()
            || [
                ("developer", &m.developer),
                ("publisher", &m.publisher),
                ("genres", &m.genres),
                ("tags", &m.tags),
                ("release", &m.release),
                ("description", &m.description),
            ]
            .into_iter()
            .any(|(key, v)| v.trim().is_empty() && !m.cleared.contains(key))
            || m.screenshots.is_empty()
            || self.needs_art("art")
            || self.needs_art("cover")
    }
    fn apply_art(&mut self, art: Option<PathBuf>, cover: Option<PathBuf>) {
        if self.needs_art("art")
            && let Some(p) = art
        {
            self.art = p;
        }
        if self.needs_art("cover")
            && let Some(p) = cover
        {
            self.cover = p;
        }
    }
    fn apply_info(&mut self, data: Found) {
        let info = &mut self.info;
        for (key, to, from) in [
            ("developer", &mut info.developer, data.info.developer),
            ("publisher", &mut info.publisher, data.info.publisher),
            ("genres", &mut info.genres, data.info.genres),
            ("tags", &mut info.tags, data.info.tags),
            ("release", &mut info.release, data.info.release),
            ("description", &mut info.description, data.info.description),
        ] {
            if !info.cleared.contains(key) {
                merge(to, from);
            }
        }
        if (!data.info.screenshots.is_empty()
            && (info.screenshots.is_empty() || data.info.wikidata.is_empty()))
            || info.steam_id != data.info.steam_id
        {
            info.screenshots = data.info.screenshots;
        }
        info.alternate = !data.info.wikidata.is_empty();
        info.wikidata = data.info.wikidata;
        info.wiki_page = data.info.wiki_page;
        info.steam_match = data.info.steam_match;
        info.steam_id = data.info.steam_id;
        info.matched = data.info.matched;
        self.apply_art(data.art, data.cover);
    }
}
#[derive(Default)]
pub struct Service {
    picker: Option<rematch::Picker>,
    job: Option<Job>,
    attempted: HashSet<(String, String, PathBuf)>,
    next: Option<Instant>,
    pub message: String,
    pub show_message: bool,
    pub recent: Option<usize>,
}
struct Job {
    i: usize,
    target: (String, String, PathBuf),
    manual: bool,
    artwork: bool,
    rx: mpsc::Receiver<Result<Found>>,
}
fn identity(g: &Game) -> (String, String, PathBuf) {
    (
        g.title.clone(),
        format!(
            "{}|{}|{}|{}",
            g.info.steam_id, g.info.steam_match, g.info.wikidata, g.info.alternate
        ),
        g.primary_path().to_owned(),
    )
}
impl Service {
    pub(crate) fn working(&self) -> bool {
        self.picker.is_some() || self.job.is_some()
    }
}
impl App {
    pub(crate) fn metadata_toggle(&mut self, ui: &mut Ui) -> bool {
        let mut enabled = !self.db.manual_details;
        if ui
            .checkbox(
                &mut enabled,
                "Automatically fill missing details from the selected source",
            )
            .changed()
        {
            self.db.manual_details = !enabled;
            self.meta.attempted.clear();
            return true;
        }
        false
    }
    pub(crate) fn metadata_queued(&self, i: usize) -> bool {
        let g = &self.db.games[i];
        !self.db.manual_details
            && !g.info.skip_match
            && !g.title.trim().is_empty()
            && self.visible_in_library(i)
            && g.needs_details()
            && !self.meta.attempted.contains(&identity(g))
    }
    fn next_metadata(&self) -> Option<usize> {
        if let Some((i, _)) = self.view.game
            && i < self.db.games.len()
            && self.metadata_queued(i)
        {
            return Some(i);
        }
        self.db.games.iter().enumerate().position(|(i, g)| {
            self.metadata_queued(i)
                || (self.db.manual_details
                    && !g.info.skip_match
                    && g.info.auto_art
                    && g.info
                        .metadata_steam()
                        .parse::<u32>()
                        .is_ok_and(|id| id > 0)
                    && (g.needs_art("art") || g.needs_art("cover"))
                    && self.visible_in_library(i)
                    && !self.meta.attempted.contains(&identity(g)))
        })
    }
    pub fn start_lookup(&mut self, i: usize, manual: bool) {
        self.lookup_source(i, manual, false)
    }
    pub(crate) fn lookup_source(&mut self, i: usize, manual: bool, alternate: bool) {
        if self.meta.job.is_some() {
            return;
        }
        let mut g = self.db.games[i].clone();
        let target = identity(&g);
        g.info.steam_id = g.info.metadata_steam().to_owned();
        let artwork = !manual && self.db.manual_details;
        self.meta.show_message = manual;
        if alternate {
            g.info.alternate = true
        }
        if g.info.steam_id.is_empty()
            && !g.info.alternate
            && g.info.wikidata.is_empty()
            && alternate::suggestion(&g).is_none()
            && let Some(id) = self.rules.book.steam.get(canonical(g.title.trim()))
        {
            g.info.steam_id = id.to_string()
        }
        let cache = self.path.parent().unwrap().join("Artwork");
        let (tx, rx) = mpsc::channel();
        self.meta.attempted.insert(target.clone());
        self.meta.recent = Some(i);
        self.meta.message = format!("Looking up {}…", g.title);
        self.meta.job = Some(Job {
            i,
            target,
            manual,
            artwork,
            rx,
        });
        std::thread::spawn(move || {
            let _ = tx.send(lookup(&g, &cache, !artwork));
        });
    }
    pub fn looking_up(&self) -> bool {
        self.meta.job.is_some()
    }
    pub fn metadata_poll(&mut self, ctx: &Context) {
        if self.meta.picker.is_some()
            || self.edit.is_some()
            || self.cloud.engaged()
            || self.pending.is_some()
        {
            return;
        }
        if let Some(job) = &self.meta.job {
            ctx.request_repaint_after(Duration::from_millis(200));
            let result = match job.rx.try_recv() {
                Ok(r) => r,
                Err(mpsc::TryRecvError::Empty) => return,
                Err(_) => Err(anyhow::anyhow!("Lookup interrupted")),
            };
            let manual = job.manual;
            let artwork = job.artwork;
            let i = job.i;
            if (job.manual || !self.db.manual_details || job.artwork)
                && i < self.db.games.len()
                && self.visible_in_library(i)
                && let Some(g) = self.db.games.get_mut(i)
                && identity(g) == job.target
                && (job.manual || !g.info.skip_match)
            {
                match result {
                    Ok(found) => {
                        let old = (g.art.clone(), g.cover.clone());
                        if job.artwork {
                            g.apply_art(found.art, found.cover);
                            self.meta.message = if g.art.is_file() && g.cover.is_file() {
                                "Artwork loaded from Steam".into()
                            } else {
                                "Some artwork is unavailable on Steam.".into()
                            };
                        } else {
                            if !g.info.steam_match.is_empty()
                                || !g.info.wikidata.is_empty()
                                || g.info.alternate
                            {
                                g.link_preview(found);
                            } else {
                                g.apply_info(found);
                            }
                            self.meta.message =
                                format!("Matched {} · {}", g.info.matched, g.info.provider());
                        }
                        self.meta.attempted.insert(identity(g));
                        let game = g.clone();
                        if old != (game.art.clone(), game.cover.clone()) {
                            self.enqueue_art(&game);
                        }
                        self.tiles.remove(&i);
                        self.covers.remove(&i);
                        self.save()
                    }
                    Err(e) => {
                        self.meta.show_message = manual || g.info.description.is_empty();
                        self.meta.message = format!("{} · {e}", g.title);
                    }
                }
            }
            if !manual && !artwork && self.db.manual_details {
                self.meta.message.clear();
                self.meta.recent = None;
            }
            self.meta.job = None;
            self.meta.next = Some(Instant::now() + Duration::from_secs(3));
            ctx.request_repaint_after(Duration::from_secs(3));
        } else {
            if let Some(next) = self.meta.next
                && next > Instant::now()
            {
                ctx.request_repaint_after(next.saturating_duration_since(Instant::now()));
                return;
            }
            if let Some(i) = self.next_metadata() {
                self.start_lookup(i, false);
                ctx.request_repaint();
            }
        }
    }
}

impl Info {
    pub(crate) fn provider(&self) -> &'static str {
        if self.wiki_page > 0 {
            "Wikipedia"
        } else if !self.wikidata.is_empty() {
            "Libretro"
        } else {
            "Steam"
        }
    }
}
impl Game {
    pub(crate) fn console_match(&self) -> bool {
        alternate::suggestion(self).is_some()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn discovery_matching_and_custom_art() -> Result<()> {
        let dir = tempfile::tempdir()?;
        fs::write(dir.path().join("steam_appid.txt"), b"1536610\n")?;
        fs::write(dir.path().join("poster.png"), b"fixture")?;
        fs::write(dir.path().join("banner.jpg"), b"fixture")?;
        let mut g = Game {
            data: dir.path().into(),
            ..Default::default()
        };
        g.info.developer = "Custom".into();
        g.info.tags = "  Puzzle, puzzle, Retro , ".into();
        g.local_info();
        assert_eq!(g.info.steam_id, "1536610");
        assert_eq!(g.info.tags, "Puzzle, Retro");
        g.apply_info(Found {
            info: Info {
                developer: "Online".into(),
                release: "2011".into(),
                ..Default::default()
            },
            art: Some("Replacement".into()),
            cover: Some("Other".into()),
        });
        assert_eq!(g.info.developer, "Custom");
        assert_eq!(g.info.release, "2011");
        assert_eq!(g.cover, dir.path().join("poster.png"));
        assert_eq!(g.art, dir.path().join("banner.jpg"));
        let response = serde_json::json!({"items":[{"type":"app","name":"Test: Game","id":42},{"type":"app","name":"Test Game","id":43}]});
        assert!(match_id("test game", &response).is_err());
        assert!(match_id("test", &response).is_err());
        assert_eq!(
            match_id(
                "GTA San Andreas",
                &serde_json::json!({"items":[{"type":"app","name":"Grand Theft Auto: San Andreas","id":12120}]})
            )?,
            12120
        );
        assert!(http("https://steamstatic.com.invalid/example", 1).is_err());
        Ok(())
    }
    #[test]
    fn title_ids_and_offline_cache() -> Result<()> {
        let book = ludokeep::Catalog::bundled()?;
        assert_eq!(book.steam.get("OpenTTD"), Some(&1536610));
        let dir = tempfile::tempdir()?;
        let data = dir.path().join("steamapps/common/game");
        let cache = dir.path().join("appcache/librarycache");
        fs::create_dir_all(&data)?;
        fs::create_dir_all(&cache)?;
        let cover = cache.join("1536610_library_600x900.jpg");
        fs::write(&cover, b"fixture")?;
        let mut game = Game {
            title: "OpenTTD".into(),
            data,
            ..Default::default()
        };
        game.steam_art(&book);
        assert_eq!(game.cover, cover);
        game.cover.clear();
        game.info.steam_id = "42".into();
        game.info.steam_match = "1536610".into();
        game.steam_art(&book);
        assert_eq!(game.cover, cover);
        assert_eq!(game.info.steam_id, "42");
        Ok(())
    }
    #[test]
    fn session_timing_sort_and_search() {
        let mut a = Game {
            title: "A".into(),
            ..Default::default()
        };
        a.info.collections = "Old, Played".into();
        a.info.tags = "Classic, Racing".into();
        let mut b = Game {
            title: "B".into(),
            ..Default::default()
        };
        b.info.developer = "Studio".into();
        a.history.start(100, "one".into());
        a.history.update(Duration::from_secs(65));
        a.history.update(Duration::from_secs(70));
        assert_eq!(a.history.millis, 70000);
        a.history.start(110, "two".into());
        a.history.update(Duration::from_secs(5));
        assert_eq!(a.history.millis, 75000);
        assert_eq!(a.history.sessions, 2);
        b.history.start(200, "three".into());
        let games = [a, b, Game::default()];
        let mut v = library_ui::View::default();
        assert_eq!(v.ids(&games, 6, ""), [1, 0]);
        assert_eq!(v.ids(&games, 0, "STUDIO"), [1]);
        assert_eq!(v.ids(&games, 0, "racing"), [0]);
        v.tag = "classic".into();
        v.collection = "played".into();
        assert_eq!(v.ids(&games, 0, ""), [0]);
        v.reset();
        v.sort = 3;
        assert_eq!(v.ids(&games, 0, "")[0], 0);
    }
    #[test]
    #[ignore = "opt-in public Steam Store test"]
    fn steam_public_lookup() -> Result<()> {
        if std::env::var_os("LK_STEAM_HTTP").is_none() {
            return Ok(());
        }
        let dir = tempfile::tempdir()?;
        let g = Game {
            title: "OpenTTD".into(),
            ..Default::default()
        };
        for id in [1536610, 12110] {
            assert!(preview_thumbnail(id).is_some_and(|t| t.width() <= 288 && t.height() <= 144));
        }
        let result = lookup(&g, dir.path(), true)?;
        assert_eq!(result.info.steam_id, "1536610");
        ensure!(
            !result.info.description.is_empty()
                && !result.info.developer.is_empty()
                && !result.info.release.is_empty()
                && !result.info.genres.is_empty(),
            "Missing text fields"
        );
        assert!(result.cover.is_some_and(|p| p.is_file()));
        assert!(result.art.is_some_and(|p| p.is_file()));
        Ok(())
    }
    #[test]
    fn deliberate_clears_survive_reload() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut old = Game {
            data: dir.path().into(),
            ..Default::default()
        };
        old.info.description = "Prior description".into();
        old.cover = dir.path().join("cover.jpg");
        fs::write(&old.cover, b"cached")?;
        let mut game = old.clone();
        game.cover.clear();
        game.info.description.clear();
        game.track_cleared(&old);
        let mut game: Game = serde_json::from_slice(&serde_json::to_vec(&game)?)?;
        game.local_info();
        game.apply_info(Found {
            info: Info {
                description: "From Steam".into(),
                ..Default::default()
            },
            art: None,
            cover: Some("Online.jpg".into()),
        });
        assert!(game.info.description.is_empty() && game.cover.as_os_str().is_empty());
        Ok(())
    }

    #[test]
    fn backfill_preserves_edits_and_uses_the_open_game() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let ctx = Context::default();
        let mut db: Library =
            serde_json::from_value(serde_json::json!({"online_info":false,"per_engine":true}))?;
        for title in ["First", "Second"] {
            db.games.push(Game {
                title: title.into(),
                ..Default::default()
            });
        }
        let mut app = App::new(&ctx, tmp.path().join("library.json"), db);
        let g = &mut app.db.games[1];
        g.info.matched = "Second".into();
        g.info.steam_id = "42".into();
        g.info.screenshots = vec!["cached.jpg".into()];
        g.sync_assets.insert("art".into(), "a".repeat(64));
        app.open_game(1, cinema::Page::Overview);
        assert_eq!(app.next_metadata(), Some(1));
        let (tx, rx) = mpsc::channel();
        let g = &mut app.db.games[1];
        app.meta.job = Some(Job {
            i: 1,
            target: identity(g),
            manual: false,
            artwork: false,
            rx,
        });
        g.info.description = "Written during lookup".into();
        g.info.developer = "Custom studio".into();
        g.info.tags = "Favorite puzzle".into();
        g.cover = "Custom.png".into();
        let d = serde_json::json!({"name":"Second","publishers":["Example &amp; Co."],"developers":["Online"],"short_description":"Description","categories":[{"description":"Single-player"},{"description":"Steam Cloud"}],"genres":[{"description":"Strategy"}],"release_date":{"date":"2004"}});
        let info = store_info(&d, 42);
        assert_eq!(info.tags, "Single-player");
        tx.send(Ok(Found {
            info,
            art: Some("Banner.jpg".into()),
            cover: Some("Cover.jpg".into()),
        }))
        .unwrap();
        app.metadata_poll(&ctx);
        let saved = Library::load(&app.path)?;
        let game = &saved.games[1];
        assert_eq!(game.info.description, "Written during lookup");
        assert_eq!(game.info.developer, "Custom studio");
        assert_eq!(game.info.tags, "Favorite puzzle");
        assert_eq!(game.info.genres, "Strategy");
        assert_eq!(game.info.publisher, "Example & Co.");
        assert_eq!(game.info.release, "2004");
        assert_eq!(game.cover, Path::new("Custom.png"));
        assert!(game.art.as_os_str().is_empty());
        assert_eq!(app.next_metadata(), Some(0));
        app.db.games[0].info.skip_match = true;
        assert_eq!(app.next_metadata(), None);
        app.db.games[0].info.skip_match = false;
        app.db.manual_details = true;
        app.save();
        assert!(Library::load(&app.path)?.manual_details);
        assert_eq!(app.next_metadata(), None);
        Ok(())
    }

    #[test]
    #[ignore = "opt-in Steam lookup with an isolated library"]
    fn backfill_san_andreas() -> Result<()> {
        if std::env::var_os("LK_STEAM_HTTP").is_none() {
            return Ok(());
        }
        let tmp = tempfile::tempdir()?;
        let ctx = Context::default();
        let mut db = Library::default();
        db.games.push(Game {
            title: "GTA San Andreas".into(),
            ..Default::default()
        });
        let mut app = App::new(&ctx, tmp.path().join("library.json"), db);
        app.metadata_poll(&ctx);
        assert!(app.looking_up());
        let start = Instant::now();
        while app.looking_up() {
            ensure!(start.elapsed() < Duration::from_secs(110), "Steam timeout");
            std::thread::sleep(Duration::from_millis(80));
            app.metadata_poll(&ctx);
        }
        let m = &app.db.games[0].info;
        ensure!(
            m.steam_id == "12120"
                && !m.description.is_empty()
                && !m.publisher.is_empty()
                && !m.tags.is_empty()
                && !m.screenshots.is_empty(),
            "{}",
            app.meta.message
        );
        assert!(app.next_metadata().is_none());
        Ok(())
    }
}
