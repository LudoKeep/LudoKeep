//! Review a provider response before linking it to an existing library entry.
use super::*;

pub(super) struct Picker {
    index: usize,
    target: (String, String, PathBuf),
    install: String,
    query: String,
    hits: Option<Vec<matching::Proposal>>,
    pending: Option<mpsc::Receiver<Result<Found>>>,
    preview: Option<Found>,
    error: String,
}
impl Info {
    pub(crate) fn metadata_steam(&self) -> &str {
        if self.alternate {
            ""
        } else if !self.steam_match.is_empty() {
            &self.steam_match
        } else {
            &self.steam_id
        }
    }
}
impl Game {
    fn candidate(&self, query: &str, id: Option<u32>, alternate: bool) -> Game {
        let mut g = self.clone();
        g.title = query.trim().into();
        g.info = Info {
            steam_id: id.map(|n| n.to_string()).unwrap_or_default(),
            alternate,
            cleared: self.info.cleared.clone(),
            ..Default::default()
        };
        g
    }
    pub(super) fn link_preview(&mut self, mut data: Found) {
        // A metadata correction must never redirect a Steam launch or uninstall.
        data.info.steam_match = data.info.steam_id.clone();
        data.info.steam_id = self.info.steam_id.clone();
        if self.info.wikidata != data.info.wikidata
            || self.info.metadata_steam() != data.info.steam_match
        {
            self.info.screenshots.clear();
        }
        self.apply_info(data);
    }
}
impl App {
    pub(crate) fn find_match(&mut self, index: usize) {
        let g = &self.db.games[index];
        self.meta.picker = Some(Picker {
            index,
            target: identity(g),
            install: g.install_id.clone(),
            query: g.title.clone(),
            hits: None,
            pending: None,
            preview: None,
            error: String::new(),
        });
    }
    pub(crate) fn match_dialog(&mut self, ctx: &Context) {
        let Some(mut p) = self.meta.picker.take() else {
            return;
        };
        let i = p.index;
        let Some(g) = self.db.games.get(i) else {
            return;
        };
        if identity(g) != p.target || g.install_id != p.install || !self.visible_in_library(i) {
            self.notice = "Game changed. Reopen Find or change match.".into();
            return;
        }
        if let Some(rx) = &p.pending {
            ctx.request_repaint_after(Duration::from_millis(100));
            match rx.try_recv() {
                Ok(Ok(found)) => {
                    p.preview = Some(found);
                    p.pending = None;
                }
                Ok(Err(e)) => {
                    p.error = e.to_string();
                    p.pending = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    p.error = "Search interrupted".into();
                    p.pending = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        let mut close = false;
        let mut link = false;
        let modal=cinema::popup("rematch-game").show(ctx,|ui|{
            ui.set_width(485.);
            ui.heading("Find or change match");
            ui.label(RichText::new(&g.title).strong());
            if !g.info.matched.is_empty(){ui.colored_label(MUTED,format!("Linked to {}  ·  {}",g.info.provider(),g.info.matched));}
            ui.separator();
            if let Some(found)=&p.preview {
                let m=&found.info;
                ui.heading(&m.matched);
                let id=if m.wikidata.is_empty(){&m.steam_id}else{&m.wikidata};
                ui.colored_label(LIME,format!("{}  ·  {id}",m.provider()));
                ui.label([&m.developer,&m.release,&m.genres].into_iter().filter(|x|!x.is_empty()).map(String::as_str).collect::<Vec<_>>().join("  ·  "));
                ui.label(m.description.chars().take(220).collect::<String>());
                ui.separator();
                ui.label("Fills missing details and artwork. Keeps your title, existing fields, images and local-only preference.");
                ui.horizontal(|ui|{
                    if ui.button("Back").clicked(){p.preview=None;}
                    ui.with_layout(Layout::right_to_left(Align::Center),|ui|{
                        link=ui.add_enabled(!self.cloud.engaged()&&self.pending.is_none(),cinema::primary("Link match")).clicked();
                    });
                });
            }else if p.pending.is_some(){
                ui.horizontal(|ui|{ui.spinner();ui.label("Fetching game details and available artwork…");});
            }else{
                if ui.add(TextEdit::singleline(&mut p.query).hint_text("Game title or Steam app ID").desired_width(f32::INFINITY).char_limit(240)).changed(){p.error.clear();p.hits=None;}
                let q=p.query.trim();
                let mut request=None;
                if !q.is_empty(){
                    let id=q.parse::<u32>().ok().filter(|n|*n>0);
                    let alt=g.candidate(q,None,true);
                    let console=alternate::suggestion(&alt);
                    ui.colored_label(MUTED,"Choose a result to preview it online.");
                    ScrollArea::vertical().max_height(220.).show(ui,|ui|{
                        if id.is_none() && let Some(name)=&console && ui.button(format!("{name}  ·  Libretro")).clicked(){request=Some(alt.clone());}
                        for h in p.hits.get_or_insert_with(||matching::proposals(&self.rules.book,if id.is_some(){""}else{q},id)).iter(){
                            if ui.button(format!("{}  ·  Steam {}",h.title,h.id)).clicked(){request=Some(g.candidate(q,Some(h.id),false));}
                        }
                        if id.is_none() && console.is_none(){
                            if ui.button("Search Steam by exact title").clicked(){request=Some(g.candidate(q,None,false));}
                            if ui.button("Search Wikipedia by title").clicked(){request=Some(alt);}
                        }
                    });
                }
                if let Some(candidate)=request{
                    let cache=self.path.parent().unwrap().join("Artwork");
                    let (tx,rx)=mpsc::channel();
                    p.error.clear();p.pending=Some(rx);
                    std::thread::spawn(move||{let _=tx.send(lookup(&candidate,&cache,true));});
                }
                if !p.error.is_empty(){ui.colored_label(Color32::LIGHT_RED,&p.error);}
            }
            if ui.button("Cancel").clicked(){close=true}
        });
        if close || modal.should_close() {
            return;
        }
        if link && let Some(found) = p.preview.take() {
            let g = &mut self.db.games[i];
            let old = (g.art.clone(), g.cover.clone());
            g.link_preview(found);
            self.meta.attempted.insert(identity(g));
            self.meta.message = format!("Linked {} · {}", g.info.matched, g.info.provider());
            self.meta.recent = Some(i);
            self.meta.show_message = true;
            let game = g.clone();
            if old != (game.art.clone(), game.cover.clone()) {
                self.enqueue_art(&game);
            }
            self.tiles.remove(&i);
            self.covers.remove(&i);
            self.save();
        } else {
            self.meta.picker = Some(p)
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cancelling_preview_keeps_library_unchanged() -> Result<()> {
        let root = tempfile::tempdir()?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, root.path().join("library.json"), Library::default());
        app.db.games.push(Game {
            title: "My game".into(),
            ..Default::default()
        });
        let before = serde_json::to_vec(&app.db)?;
        app.find_match(0);
        let picker = app.meta.picker.as_mut().unwrap();
        picker.query = "GTA Vice City Stories".into();
        picker.preview = Some(Found {
            info: Info {
                matched: "Vice City Stories".into(),
                wikidata: "Q94640".into(),
                ..Default::default()
            },
            art: None,
            cover: None,
        });
        let _ = ctx.run(Default::default(), |ctx| app.match_dialog(ctx));
        assert!(app.meta.picker.is_some());
        let mut input = RawInput::default();
        input.events.push(Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        });
        let _ = ctx.run(input, |ctx| app.match_dialog(ctx));
        assert!(app.meta.picker.is_none());
        assert_eq!(serde_json::to_vec(&app.db)?, before);
        Ok(())
    }
    #[test]
    fn relink_preserves_store_identity_edits_and_preference() -> Result<()> {
        let mut g = Game {
            title: "My game".into(),
            ..Default::default()
        };
        g.info.steam_id = "12".into();
        g.info.skip_match = true;
        g.info.description = "Mine".into();
        g.info.cleared.insert("publisher".into());
        let candidate = g.candidate("Another game", Some(34), false);
        assert_eq!(candidate.info.steam_id, "34");
        assert_eq!(g.info.metadata_steam(), "12");
        g.link_preview(Found {
            info: Info {
                matched: "Another game".into(),
                steam_id: "34".into(),
                description: "Online".into(),
                developer: "Studio".into(),
                publisher: "Publisher".into(),
                ..Default::default()
            },
            art: None,
            cover: None,
        });
        let g: Game = serde_json::from_slice(&serde_json::to_vec(&g)?)?;
        assert_eq!(g.info.metadata_steam(), "34");
        assert_eq!(g.info.steam_id, "12");
        assert!(g.info.skip_match && g.info.publisher.is_empty());
        assert_eq!(g.info.description, "Mine");
        assert_eq!(g.info.developer, "Studio");
        assert_eq!(g.title, "My game");
        Ok(())
    }
}
