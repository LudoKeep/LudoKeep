use super::*;

pub(super) struct Proposal {
    pub(super) title: String,
    pub(super) id: u32,
    reason: &'static str,
    score: u8,
}

pub(crate) fn search_key(s: &str) -> String {
    let key = normalize(s);
    if let Some(tail) = key.strip_prefix("gta") {
        format!("grandtheftauto{tail}")
    } else {
        key
    }
}

pub(super) fn proposals(book: &ludokeep::Catalog, title: &str, id: Option<u32>) -> Vec<Proposal> {
    let wanted = search_key(title);
    let mut hits = vec![];
    if wanted.is_empty() && id.is_none() {
        return hits;
    }
    for (name, &app) in &book.steam {
        if app == 0 {
            continue;
        }
        let (score, reason) = if Some(app) == id {
            (100, "Steam ID")
        } else if name.eq_ignore_ascii_case(title.trim()) {
            (95, "Exact title")
        } else if wanted.len() < 3 {
            continue;
        } else {
            let key = search_key(name);
            if key == wanted {
                (90, "Title match")
            } else if key.ends_with(&wanted) {
                (80, "Partial title")
            } else if key.starts_with(&wanted) {
                (75, "Starts with")
            } else if key.contains(&wanted) {
                (70, "Similar title")
            } else if wanted.len() > 5 && key.len() >= 5 && wanted.contains(&key) {
                (55, "Related title")
            } else {
                continue;
            }
        };
        hits.push(Proposal {
            title: name.clone(),
            id: app,
            score,
            reason,
        });
    }
    if let Some(app) = id
        && !hits.iter().any(|h| h.id == app)
    {
        hits.push(Proposal {
            title: format!("Steam app {app}"),
            id: app,
            score: 100,
            reason: "Steam ID",
        });
    }
    hits.sort_by_key(|p| {
        (
            std::cmp::Reverse(p.score),
            if p.score == 55 {
                usize::MAX - p.title.len()
            } else {
                p.title.len()
            },
        )
    });
    let mut seen = HashSet::new();
    hits.retain(|p| seen.insert(p.id));
    hits.truncate(5);
    hits
}

#[derive(Default)]
pub(crate) struct Matches {
    source: Option<(String, String, PathBuf)>,
    hits: Vec<Proposal>,
    selected: Option<u32>,
    offline: bool,
    declined: bool,
    alternate: bool,
    pinned: bool,
}
impl Matches {
    pub(crate) fn refresh(&mut self, g: &Game, book: &ludokeep::Catalog) {
        let source = identity(g);
        if self.source.as_ref() == Some(&source) {
            return;
        }
        if self.pinned
            && self
                .source
                .as_ref()
                .is_some_and(|(_, id, path)| *id == source.1 && *path == source.2)
        {
            self.source = Some(source);
            return;
        }
        self.pinned = false;
        self.source = Some(source);
        self.declined = false;
        let id = if g.info.steam_id.is_empty() {
            local_id(&g.data)
        } else {
            g.info.steam_id.parse().ok()
        }
        .filter(|&n| n > 0);
        self.hits = proposals(book, &g.title, id);
        self.selected = self
            .hits
            .first()
            .filter(|p| p.score >= 90 && self.hits.get(1).is_none_or(|q| q.score < p.score))
            .map(|p| p.id);
        self.alternate = id.is_none() && g.console_match();
        if self.alternate {
            self.selected = None;
        }
    }
    pub(crate) fn clear_selection(&mut self) {
        *self = Self {
            offline: self.offline,
            ..Default::default()
        };
    }
    pub(crate) fn preview_id(&self) -> Option<u32> {
        self.selected.filter(|_| !self.offline)
    }
    pub fn show(&mut self, ui: &mut Ui, g: &Game, book: &ludokeep::Catalog) {
        self.refresh(g, book);
        ui.label(RichText::new("Game match").color(MUTED));
        let selected = self.hits.iter().find(|h| Some(h.id) == self.selected);
        let alt = alternate::suggestion(g).unwrap_or_else(|| "Search Wikipedia by title".into());
        let text = selected.map_or_else(
            || {
                if self.alternate {
                    alt.clone()
                } else if self.declined || self.hits.is_empty() {
                    "Import without a match".into()
                } else if self.hits.len() == 1 {
                    "Review suggested match".into()
                } else {
                    format!("Choose from {} suggestions", self.hits.len())
                }
            },
            |h| h.title.clone(),
        );
        ComboBox::from_id_salt("game-match")
            .width(ui.available_width())
            .truncate()
            .selected_text(text)
            .show_ui(ui, |ui| {
                ui.set_width(430.);
                for h in &self.hits {
                    let mut row = epaint::text::LayoutJob::default();
                    row.append(
                        &h.title,
                        0.,
                        TextFormat::simple(cinema::face("medium", 14.), INK),
                    );
                    row.append(
                        &format!("\n{}  ·  Steam {}", h.reason, h.id),
                        0.,
                        TextFormat::simple(cinema::face("body", 12.), MUTED),
                    );
                    if ui
                        .selectable_value(&mut self.selected, Some(h.id), row)
                        .clicked()
                    {
                        self.alternate = false;
                        self.pinned = true;
                        self.declined = false;
                        ui.close_menu();
                    }
                }
                ui.separator();
                if g.info.steam_id.is_empty() && ui.selectable_label(self.alternate, alt).clicked()
                {
                    self.selected = None;
                    self.declined = false;
                    self.alternate = true;
                    self.pinned = true;
                    ui.close_menu();
                }
                if ui
                    .selectable_label(
                        self.selected.is_none() && !self.alternate,
                        "Import without a match",
                    )
                    .clicked()
                {
                    self.selected = None;
                    self.alternate = false;
                    self.declined = true;
                    ui.close_menu();
                }
            });
        let detail;
        let hint = if self.offline || self.declined {
            "Local details and artwork only."
        } else if let Some(id) = self.selected {
            detail = format!("Steam app ID {id}   ·   Automatic artwork");
            &detail
        } else if self.alternate {
            if g.console_match() {
                "Console match   ·   Libretro cover and screenshots"
            } else {
                "Send title to Wikipedia for a description and cover after import."
            }
        } else if self.hits.is_empty() {
            "Try the full game title or enter a Steam app ID under Advanced."
        } else {
            "Select a match for automatic artwork, or import without one."
        };
        ui.label(RichText::new(hint).size(13.).color(MUTED));
    }
    pub fn advanced(&mut self, ui: &mut Ui) {
        ui.checkbox(&mut self.offline, "Use local details and artwork only");
    }
    pub fn apply(&mut self, g: &mut Game, book: &ludokeep::Catalog) {
        self.refresh(g, book);
        g.info.alternate = self.alternate && !self.offline && !self.declined;
        g.info.skip_match = (self.selected.is_none() && !g.info.alternate) || self.offline;
        g.info.steam_id = self.selected.map(|id| id.to_string()).unwrap_or_default();
        g.info.auto_art = self.selected.is_some() && !self.offline;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn console_import_respects_local_choice() -> Result<()> {
        let book = ludokeep::Catalog::bundled()?;
        for offline in [false, true] {
            let mut m = Matches {
                offline,
                ..Default::default()
            };
            let mut g = Game {
                title: "GTA Liberty City Stories".into(),
                ..Default::default()
            };
            m.apply(&mut g, &book);
            assert_eq!(g.info.skip_match, offline);
            assert_eq!(g.info.alternate, !offline);
            assert!(g.info.steam_id.is_empty());
        }
        Ok(())
    }
    #[test]
    fn vice_city_editions_and_override() -> Result<()> {
        let book = ludokeep::Catalog::bundled()?;
        let mut m = Matches::default();
        let mut g = Game {
            title: "Vice City".into(),
            ..Default::default()
        };
        m.refresh(&g, &book);
        assert_eq!(
            m.hits.iter().map(|p| p.id).collect::<Vec<_>>(),
            [12110, 1546990]
        );
        assert_eq!(m.selected, None);
        m.selected = Some(1546990);
        m.apply(&mut g, &book);
        assert_eq!(g.info.steam_id, "1546990");
        assert!(g.info.auto_art);
        g.info = Info::default();
        g.title = "GTA Vice City".into();
        m.refresh(&g, &book);
        assert_eq!(m.selected, Some(12110));
        let mut local = g.clone();
        m.offline = true;
        m.apply(&mut local, &book);
        assert!(local.info.skip_match && !local.info.auto_art);
        assert_eq!(local.info.steam_id, "12110");
        m.offline = false;
        g.info.steam_id = "1546990".into();
        m.refresh(&g, &book);
        assert_eq!(m.selected, Some(1546990));
        m.selected = None;
        m.apply(&mut g, &book);
        assert!(g.info.skip_match && !g.info.auto_art && g.info.steam_id.is_empty());
        Ok(())
    }
}

#[cfg(test)]
#[test]
#[ignore = "opt-in public Steam artwork test"]
fn imported_vice_city_artwork() -> Result<()> {
    if std::env::var_os("LK_STEAM_HTTP").is_none() {
        return Ok(());
    }
    let tmp = tempfile::tempdir()?;
    let ctx = Context::default();
    let mut app = App::new(&ctx, tmp.path().join("library.json"), Library::default());
    let mut g = Game {
        title: "Vice City".into(),
        ..Default::default()
    };
    let mut m = Matches::default();
    m.refresh(&g, &app.rules.book);
    m.selected = Some(m.hits[0].id);
    m.apply(&mut g, &app.rules.book);
    app.db.games.push(g);
    assert!(!app.db.manual_details);
    let start = Instant::now();
    app.metadata_poll(&ctx);
    while app.looking_up() {
        ensure!(
            start.elapsed() < Duration::from_secs(80),
            "Artwork lookup timed out"
        );
        std::thread::sleep(Duration::from_millis(50));
        app.metadata_poll(&ctx);
    }
    let g = &app.db.games[0];
    ensure!(g.cover.is_file() && g.art.is_file(), "{}", app.meta.message);
    let (cw, ch) = image::image_dimensions(&g.cover)?;
    let (bw, bh) = image::image_dimensions(&g.art)?;
    ensure!(cw < ch && bw > bh, "Unexpected cover or banner shape");
    assert!(!g.info.description.is_empty());
    assert_eq!(g.info.steam_id, "12110");
    Ok(())
}
