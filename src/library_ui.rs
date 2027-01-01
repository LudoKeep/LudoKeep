use super::*;
use metadata::{duration, names};
use std::collections::BTreeSet;

#[derive(Default)]
pub struct View {
    pub game: Option<(usize, cinema::Page)>,
    pub favorites: bool,
    pub collections_open: bool,
    pub home_transfers: bool,
    pub recent_index: usize,
    pub availability: usize,
    pub groups: Option<GroupEditor>,
    pub filter: bool,
    pub details: Option<usize>,
    pub sort: usize,
    pub collection: String,
    pub tag: String,
}
impl View {
    pub fn reset(&mut self) {
        self.favorites = false;
        self.availability = 0;
        self.tag.clear();
        self.collection.clear();
    }
    pub fn active(&self) -> bool {
        !self.tag.is_empty() || self.availability != 0
    }
    pub fn ids(&self, games: &[Game], tab: usize, search: &str) -> Vec<usize> {
        let query = search.trim().to_lowercase();
        let mut ids: Vec<usize> = games
            .iter()
            .enumerate()
            .filter(|(_, g)| tab != 6 || g.history.last != 0)
            .filter(|(_, g)| !self.favorites || g.favorite)
            .filter(|(_, g)| {
                let m = &g.info;
                let has = |s: &str, n: &str| {
                    n.is_empty() || names(s).any(|label| label.eq_ignore_ascii_case(n))
                };
                has(&m.collections, &self.collection)
                    && has(&m.tags, &self.tag)
                    && (query.is_empty()
                        || [
                            &g.title,
                            &m.genres,
                            &m.developer,
                            &m.publisher,
                            &m.tags,
                            &m.collections,
                            &m.release,
                            &m.matched,
                        ]
                        .iter()
                        .any(|s| s.to_lowercase().contains(&query)))
            })
            .map(|(i, _)| i)
            .collect();
        match if tab == 6 { 2 } else { self.sort } {
            1 => ids.sort_by_cached_key(|&i| games[i].title.to_lowercase()),
            2 => ids.sort_by_key(|&i| std::cmp::Reverse(games[i].history.last)),
            3 => ids.sort_by_key(|&i| std::cmp::Reverse(games[i].history.millis)),
            _ => (),
        }
        ids
    }
}
pub fn date(time: u64) -> String {
    chrono::DateTime::from_timestamp(time as i64, 0)
        .map(|d| d.format("%d %b %Y").to_string())
        .unwrap_or_default()
}
fn edit(ui: &mut Ui, title: &str, text: &mut String, hint: &str) {
    ui.label(RichText::new(title).color(MUTED));
    ui.add(
        TextEdit::singleline(text)
            .desired_width(442.)
            .margin(7.)
            .hint_text(hint)
            .char_limit(300),
    );
}
pub fn fields(ui: &mut Ui, g: &mut Game) {
    ui.push_id("cover", |ui| {
        field(
            ui,
            "Cover · optional",
            &mut g.cover,
            &["png", "jpg", "jpeg"],
        )
    });
    edit(
        ui,
        "Collections",
        &mut g.info.collections,
        "Classics, Weekend games",
    );
    edit(ui, "Tags", &mut g.info.tags, "Driving, Co-op, Strategy");
    ui.collapsing("Game details", |ui| {
        edit(
            ui,
            "Steam app ID",
            &mut g.info.steam_id,
            "Optional · for an exact match",
        );
        edit(ui, "Developer", &mut g.info.developer, "Studio");
        edit(ui, "Publisher", &mut g.info.publisher, "Publisher");
        edit(ui, "Release date", &mut g.info.release, "Date or year");
        edit(ui, "Genres", &mut g.info.genres, "Action, Simulation");
        ui.label("Description");
        ui.add(
            TextEdit::multiline(&mut g.info.description)
                .desired_rows(3)
                .desired_width(442.)
                .char_limit(3000),
        );
    });
}
fn choices(ui: &mut Ui, label: &str, items: BTreeSet<String>, selected: &mut String) {
    ui.add_space(9.);
    ui.strong(label);
    ui.horizontal_wrapped(|ui| {
        ui.selectable_value(selected, String::new(), "All");
        let mut visited = BTreeSet::new();
        for item in items {
            if visited.insert(item.to_lowercase()) {
                ui.selectable_value(selected, item.clone(), item);
            }
        }
    });
}
impl App {
    fn filters(&mut self, ui: &mut Ui) {
        ui.strong("Availability");
        ui.horizontal(|ui| {
            for (id, name) in [(0, "All"), (2, "Installed"), (3, "Cloud only")] {
                ui.selectable_value(&mut self.view.availability, id, name);
            }
        });
        let games = &self.db.games;
        let collections = games
            .iter()
            .flat_map(|g| names(&g.info.collections).map(str::to_owned))
            .collect();
        let tags = games
            .iter()
            .flat_map(|g| names(&g.info.tags).map(str::to_owned))
            .collect();
        choices(ui, "Collections", collections, &mut self.view.collection);
        choices(ui, "Tags", tags, &mut self.view.tag);
        ui.label(
            RichText::new("Edit a game to add tags or collections, separated by commas.")
                .color(MUTED),
        );
        ui.separator();
        if self.metadata_toggle(ui) {
            self.save();
        }
        ui.label(RichText::new("Steam receives titles or app IDs. Console matches use Libretro. Wikipedia receives titles only when selected. Custom text and artwork are kept.").color(MUTED));
        if !self.meta.message.is_empty() {
            ui.label(&self.meta.message);
        }
    }
    fn filter_ui(&mut self, ctx: &Context) {
        let mut close = false;
        let modal = cinema::popup("library-filters").show(ctx, |ui| {
            ui.set_width(474.);
            ui.heading("Sort & filter");
            ui.add_space(8.);
            ui.horizontal_wrapped(|ui| {
                for (j, name) in ["Library order", "Title", "Recent", "Playtime"]
                    .iter()
                    .enumerate()
                {
                    ui.selectable_value(&mut self.view.sort, j, *name);
                }
            });
            ui.add_space(12.);
            ScrollArea::vertical()
                .max_height(ctx.screen_rect().height() - 205.)
                .show(ui, |ui| self.filters(ui));
            ui.separator();
            ui.horizontal(|ui| {
                if ui.add(cinema::primary("Done")).clicked() {
                    close = true
                }
                if ui.button("Clear filters").clicked() {
                    self.view.reset();
                    self.view.sort = 0;
                    self.query.clear();
                }
            });
        });
        if close || modal.should_close() {
            self.view.filter = false
        }
    }
    pub(crate) fn details_body(&mut self, ui: &mut Ui, i: usize, g: &Game) {
        #[cfg(target_os = "macos")]
        self.export_button(ui, g);
        let m = &g.info;
        let details = [&m.developer, &m.release, &m.genres]
            .into_iter()
            .filter(|v| !v.is_empty())
            .map(String::as_str)
            .collect::<Vec<_>>();
        if !details.is_empty() {
            ui.label(RichText::new(details.join("   ·   ")).color(MUTED));
        }
        if !m.description.is_empty() {
            ui.add_space(6.);
            ui.label(&m.description);
        }
        if !m.collections.is_empty() {
            ui.label(format!("Collections   {}", m.collections));
        }
        ui.horizontal_wrapped(|ui| {
            for n in names(&m.tags) {
                ui.colored_label(LIME, format!("#{n}"));
            }
        });
        ui.separator();
        ui.heading(format!("{} played", duration(g.history.millis)));
        if g.history.sessions > 0 {
            let noun = if g.history.sessions == 1 {
                "session"
            } else {
                "sessions"
            };
            ui.label(format!(
                "{} {noun}   ·   Last played {} UTC",
                g.history.sessions,
                date(g.history.last)
            ));
            ui.collapsing("Session history", |ui| {
                for s in &g.history.recent {
                    ui.label(format!(
                        "{}   ·   {}   ·   {}",
                        date(s.time),
                        s.engine,
                        duration(s.millis)
                    ));
                }
            });
        } else {
            ui.label("Launch from LudoKeep to track playtime.");
        }
        ui.separator();
        if let Ok(id) = m.metadata_steam().parse::<u32>()
            && !m.matched.is_empty()
        {
            ui.hyperlink_to(
                format!("Steam   ·   {}", m.matched),
                format!("https://store.steampowered.com/app/{id}/"),
            );
        }
        ui.label(
            RichText::new(
                "Look up missing details and artwork using the game's title or Steam app ID.",
            )
            .color(MUTED),
        );
        if ui
            .add_enabled(!self.looking_up(), Button::new("Look up game details"))
            .clicked()
        {
            self.start_lookup(i, true)
        }
        if self.meta.recent == Some(i) {
            ui.label(&self.meta.message);
        }
    }
    pub fn library_dialogs(&mut self, ctx: &Context) {
        if self.view.groups.is_some() {
            self.collections_dialog(ctx);
            return;
        }
        if self.view.filter {
            self.filter_ui(ctx);
            return;
        }
        let Some(i) = self.view.details else { return };
        let Some(g) = self.db.games.get(i).cloned() else {
            self.view.details = None;
            return;
        };
        let mut close = false;
        let modal = cinema::popup("game-details").show(ctx, |ui| {
            ui.set_width(520.);
            ui.label(RichText::new("GAME DETAILS").strong().color(LIME));
            ui.heading(&g.title);
            ScrollArea::vertical()
                .max_height(ctx.screen_rect().height() - 235.)
                .show(ui, |ui| self.details_body(ui, i, &g));
            ui.separator();
            ui.horizontal(|ui| {
                if ui.button("Close").clicked() {
                    close = true
                }
                if ui
                    .add_enabled(!self.cloud.engaged(), cinema::primary("Edit game"))
                    .clicked()
                {
                    close = true;
                    self.edit = Some((i, g.clone()));
                }
                close |= self.removal_ui(ui, i, &g);
            });
        });
        if close || modal.should_close() {
            self.view.details = None
        }
    }
}
#[derive(Default)]
pub struct GroupEditor {
    original: String,
    name: String,
    members: Vec<bool>,
    editing: bool,
}
impl GroupEditor {
    fn open(games: &[Game], name: &str) -> Self {
        Self {
            original: name.into(),
            name: name.into(),
            editing: true,
            members: games
                .iter()
                .map(|g| names(&g.info.collections).any(|v| v.eq_ignore_ascii_case(name)))
                .collect(),
        }
    }
    fn valid(&self, games: &[Game]) -> bool {
        let name = self.name.trim();
        !name.is_empty()
            && !name.contains(',')
            && self.members.len() == games.len()
            && self.members.iter().any(|b| *b)
            && (name.eq_ignore_ascii_case(&self.original)
                || !games
                    .iter()
                    .any(|g| names(&g.info.collections).any(|v| v.eq_ignore_ascii_case(name))))
    }
    fn apply(&self, games: &mut [Game], remove: bool) {
        for (g, &inside) in games.iter_mut().zip(&self.members) {
            let mut values: Vec<_> = names(&g.info.collections)
                .filter(|v| !v.eq_ignore_ascii_case(&self.original))
                .collect();
            if inside && !remove {
                values.push(self.name.trim())
            }
            g.info.collections = values.join(", ");
        }
    }
}
impl App {
    fn collections_dialog(&mut self, ctx: &Context) {
        let mut group = self.view.groups.take().unwrap_or_default();
        let mut close = false;
        let modal = cinema::popup("collections").show(ctx, |ui| {
            ui.set_width(480.);
            if group.editing {
                ui.heading(if group.original.is_empty() {
                    "New collection"
                } else {
                    "Edit collection"
                });
                ui.add(
                    TextEdit::singleline(&mut group.name)
                        .hint_text("Collection name")
                        .desired_width(440.)
                        .margin(8.)
                        .char_limit(48),
                );
                ui.label(
                    RichText::new(
                        "Choose a unique name without commas and select the games to include.",
                    )
                    .color(MUTED),
                );
                ScrollArea::vertical()
                    .max_height(ctx.screen_rect().height() - 320.)
                    .show(ui, |ui| {
                        for (i, (member, g)) in
                            group.members.iter_mut().zip(&self.db.games).enumerate()
                        {
                            ui.push_id(i, |ui| {
                                ui.checkbox(member, &g.title);
                            });
                        }
                    });
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(
                            group.valid(&self.db.games),
                            cinema::primary("Save collection"),
                        )
                        .clicked()
                    {
                        group.apply(&mut self.db.games, false);
                        self.view.reset();
                        self.view.collection = group.name.trim().into();
                        self.tab = 0;
                        self.query.clear();
                        self.save();
                        close = true;
                    }
                    if ui.button("Back").clicked() {
                        group.editing = false
                    }
                    if !group.original.is_empty()
                        && ui
                            .button("Remove collection")
                            .on_hover_text("Keeps every game and all files")
                            .clicked()
                    {
                        group.apply(&mut self.db.games, true);
                        self.view.reset();
                        self.save();
                        group.editing = false;
                    }
                });
            } else {
                ui.heading("Collections");
                ui.label(RichText::new("A game can belong to several collections.").color(MUTED));
                let mut labels = std::collections::BTreeMap::new();
                for g in &self.db.games {
                    for label in names(&g.info.collections) {
                        let item = labels
                            .entry(label.to_lowercase())
                            .or_insert((label.to_owned(), 0));
                        item.1 += 1;
                    }
                }
                if labels.is_empty() {
                    ui.label("Create a collection to group your games.");
                }
                ScrollArea::vertical()
                    .max_height(ctx.screen_rect().height() - 245.)
                    .show(ui, |ui| {
                        for (_, (label, count)) in labels {
                            ui.horizontal_wrapped(|ui| {
                                if ui.button(&label).clicked() {
                                    self.tab = 0;
                                    self.query.clear();
                                    self.view.reset();
                                    self.view.collection = label.clone();
                                    close = true
                                }
                                let noun = if count == 1 { "game" } else { "games" };
                                ui.label(RichText::new(format!("{count} {noun}")).color(MUTED));
                                if ui.small_button("Edit").clicked() {
                                    group = GroupEditor::open(&self.db.games, &label)
                                }
                            });
                        }
                    });
                ui.separator();
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(!self.db.games.is_empty(), cinema::primary("New collection"))
                        .clicked()
                    {
                        group = GroupEditor::open(&self.db.games, "")
                    }
                    if ui.button("Close").clicked() {
                        close = true
                    }
                });
            }
        });
        if !close && !modal.should_close() {
            self.view.groups = Some(group)
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bulk_membership() {
        let mut games = vec![Game::default(); 3];
        games[1].info.collections = "Other".into();
        let mut group = GroupEditor::open(&games, "");
        group.name = "Classic".into();
        assert!(!group.valid(&games));
        group.members[0] = true;
        group.members[1] = true;
        assert!(group.valid(&games));
        group.apply(&mut games, false);
        assert_eq!(games[1].info.collections, "Other, Classic");
        let mut change = GroupEditor::open(&games, "classic");
        change.name = "OTHER".into();
        assert!(!change.valid(&games));
        change.name = "Favorites 2".into();
        change.members[2] = true;
        change.members[0] = false;
        change.apply(&mut games, false);
        assert_eq!(games[2].info.collections, "Favorites 2");
        assert!(games[0].info.collections.is_empty());
        GroupEditor::open(&games, "Favorites 2").apply(&mut games, true);
        assert_eq!(games[1].info.collections, "Other");
    }
}
