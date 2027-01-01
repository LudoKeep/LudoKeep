use super::*;

pub(in crate::imports) struct Review {
    i: usize,
    owner: Id,
    action: Action,
}
enum Action {
    Backup(Vec<Entry>, mpsc::Receiver<Result<Listing, String>>),
    Remove {
        recent: bool,
        extras: Vec<cleanup::Extra>,
        managed: bool,
        store: Option<&'static str>,
    },
}
struct Entry {
    item: Item,
    selected: bool,
    result: Option<Result<Listing, String>>,
}
struct Listing {
    id: String,
    paths: Vec<String>,
    hidden: usize,
    size: u64,
    folder: bool,
}
fn inspect(item: &Item, home: &Path) -> Result<Listing> {
    if let Item::Part(s) = item {
        s.check(home)?;
    }
    let path = item.fields().1;
    let mut paths = Vec::new();
    let mut size = 0;
    let files = collection::inventory(path)?;
    let id = collection::listing_id(&files)?;
    for file in files {
        if !file.dir {
            size += file.size;
            paths.push(file.path);
        }
    }
    let hidden = |s: &String| s.split('/').any(|x| x.starts_with('.'));
    paths.sort_by_key(|s| !hidden(s));
    let hidden = paths.iter().take_while(|s| hidden(s)).count();
    Ok(Listing {
        id,
        paths,
        hidden,
        size,
        folder: path.is_dir(),
    })
}
fn location(app: &mut App, ui: &mut Ui, path: &Path) {
    let full = path.display().to_string();
    ui.add(Label::new(RichText::new(breadcrumb(path)).color(MUTED)).truncate())
        .on_hover_text(&full);
    ui.collapsing("Location", |ui| {
        ui.add(Label::new(&full).wrap());
        ui.horizontal(|ui| {
            if ui
                .button(if cfg!(target_os = "macos") {
                    "Show in Finder"
                } else {
                    "Open location"
                })
                .clicked()
            {
                app.reveal_path(path);
            }
            if ui.button("Copy path").clicked() {
                ui.ctx().copy_text(full);
            }
        });
    });
}
fn inset(ui: &mut Ui, body: impl FnOnce(&mut Ui)) {
    Frame::new()
        .fill(BG)
        .inner_margin(14.)
        .corner_radius(10.)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            body(ui);
        });
}
impl App {
    pub(in crate::imports) fn confirm_backup(&mut self, i: usize, mut selected: Vec<Item>) {
        if self.db.remote.is_empty() {
            self.notice = "Choose a library in Storage before backing up.".into();
            return;
        }
        let mut entries = Vec::new();
        for item in selected.drain(..) {
            if self.db.imports.iter().any(|j| j.item == item)
                || entries.iter().any(|e: &Entry| e.item == item)
            {
                continue;
            }
            entries.push(Entry {
                item,
                selected: true,
                result: None,
            });
        }
        if entries.is_empty() {
            self.notice = "No new files to back up.".into();
            return;
        }
        let work = entries.iter().map(|e| e.item.clone()).collect::<Vec<_>>();
        let home = self.path.parent().unwrap().to_owned();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for item in work {
                if tx
                    .send(inspect(&item, &home).map_err(|e| e.to_string()))
                    .is_err()
                {
                    break;
                }
            }
        });
        self.transfers.review = Some(Review {
            i,
            owner: self.file_owner(i),
            action: Action::Backup(entries, rx),
        });
    }
    pub(in crate::imports) fn review_removal(
        &mut self,
        i: usize,
        managed: bool,
        store: Option<&'static str>,
    ) {
        self.transfers.review = Some(Review {
            i,
            owner: self.file_owner(i),
            action: Action::Remove {
                managed,
                store,
                extras: cleanup::options(self, i),
                recent: self.recent_backup(&self.db.games[i]),
            },
        });
    }
    pub(crate) fn review_open(&self) -> bool {
        self.transfers.review.is_some()
    }
    fn queue_review(&mut self, i: usize, entries: Vec<Entry>) -> Result<()> {
        let available = items(&self.db.games[i], &self.db.remote);
        let selected = entries
            .into_iter()
            .filter(|e| e.selected)
            .collect::<Vec<_>>();
        ensure!(
            !selected.is_empty()
                && selected.iter().all(|e| matches!(e.result, Some(Ok(_)))
                    && available.contains(&e.item)
                    && !self.db.imports.iter().any(|j| j.item == e.item)),
            "Files or transfers changed. Review the backup again."
        );
        let n = self.db.imports.len();
        self.db.imports.extend(selected.into_iter().map(|e| {
            Job {
                attempt: None,
                reviewed: e
                    .result
                    .and_then(Result::ok)
                    .filter(|r| r.folder)
                    .map(|r| r.id),
                item: e.item,
                error: None,
                automatic: None,
            }
        }));
        if let Err(e) = self.db.save(&self.path) {
            self.db.imports.truncate(n);
            return Err(e);
        }
        self.live.changed();
        Ok(())
    }
    pub(crate) fn file_review(&mut self, ctx: &Context) {
        let Some(mut review) = self.transfers.review.take() else {
            return;
        };
        let i = review.i;
        if i >= self.db.games.len() || self.file_owner(i) != review.owner {
            self.notice = "Game or storage changed. Review the files again.".into();
            return;
        }
        let title = self.db.games[i].title.clone();
        let path = main_path(&self.db.games[i]).to_owned();
        let idle = !self.cloud.engaged() && !self.importing() && self.pending.is_none();
        let mut cancel = false;
        let mut accept = false;
        let modal=cinema::popup("file-review").show(ctx,|ui|{
            ui.set_width(548.);
            ui.spacing_mut().item_spacing.y=10.;
            ui.spacing_mut().button_padding=vec2(13.,8.);
            let backup=matches!(review.action,Action::Backup(..));
            ui.label(RichText::new(match &review.action{Action::Backup(..)=>"Review backup", Action::Remove{store:Some("Steam"),..}=>"Uninstall via Steam",Action::Remove{store:Some("GOG"),..}=>"Uninstall via GOG",_=>"Uninstall game"}).font(face("display",24.)));
            ui.add(Label::new(RichText::new(&title).font(face("medium",17.))).truncate()).on_hover_text(&title);
            ui.horizontal(|ui|{
                ui.label(RichText::new("\u{e1aa}").font(face("icons",21.)).color(LIME));
                ui.colored_label(MUTED,if backup{"Back up to"}else{"Cloud library"});
                ui.add(Label::new(RichText::new(&self.db.remote).color(LIME)).truncate()).on_hover_text(&self.db.remote);
            });
            let mut enabled=idle;
            let mut destructive=false;
            let mut button="Back up";
            let mut summary=String::new();
            ScrollArea::vertical().max_height((ctx.screen_rect().height()-290.).clamp(160.,430.)).show(ui,|ui|{
                match &mut review.action{
                    Action::Backup(entries,rx)=>{
                        let multi=entries.len()>1;
                        let mut count=0;
                        let mut size=0;
                        let mut folders=false;
                        let mut any=false;
                        for (idx,e) in entries.iter_mut().enumerate(){
                            if e.result.is_none(){
                                e.result=match rx.try_recv(){
                                    Ok(r)=>Some(r),
                                    Err(mpsc::TryRecvError::Empty)=>{ctx.request_repaint_after(Duration::from_millis(80));None},
                                    Err(_)=>Some(Err("File scan stopped. Try again.".into())),
                                };
                            }
                            let (_,path,_,name)=e.item.fields();
                            ui.push_id(idx,|ui|inset(ui,|ui|{
                                ui.horizontal_wrapped(|ui|{
                                    if multi{ui.checkbox(&mut e.selected,RichText::new(name).strong());}else{ui.strong(name);}
                                    match &e.result{
                                        Some(Ok(r))=>{
                                            ui.colored_label(MUTED,format!("{}  ·  {}",quantity(r.paths.len(),"file"),bytes(r.size)));
                                            if r.hidden>0 {ui.colored_label(WARN,format!("{} hidden",r.hidden));}
                                        }
                                        Some(Err(err))=>{ui.colored_label(WARN,err);}
                                        None=>{ui.spinner();ui.label("Checking files…");}
                                    }
                                });
                                location(self,ui,path);
                                if let Some(Ok(r))=&e.result && r.folder{
                                    ui.collapsing("Included files",|ui|{
                                        ScrollArea::vertical().max_height(125.).show_rows(ui,19.,r.paths.len(),|ui,range|{
                                            for n in range{let s=&r.paths[n];ui.add(Label::new(RichText::new(s).color(if n<r.hidden{WARN}else{INK})).truncate()).on_hover_text(s);}
                                        });
                                    });
                                }
                            }));
                            if e.selected{
                                any=true;
                                if let Some(Ok(r))=&e.result{count+=r.paths.len();size+=r.size;folders|=r.folder;}else{enabled=false;}
                            }
                        }
                        enabled &=any;
                        if folders{
                            ui.colored_label(WARN,"Everything in each folder is included, even hidden files, saves and mods. Remove private files before backing up.");
                        }
                        ui.colored_label(MUTED,"Cloud saves and recovery points are managed separately.");
                        summary=if !any{"Select files".into()}else if enabled{format!("{}  ·  {}",quantity(count,"file"),bytes(size))}else{"Review selection".into()};
                    }
                    Action::Remove{managed,store,recent,extras}=>{
                        let g=&self.db.games[i];let local_copy=owned::belongs(g,g.primary_path());
                        if let Some(id)=self.primary_receipt(g) && let Some(s)=self.snapshots.iter().find(|s|s.listed_id==id){
                            summary=format!("Game data  ·  {}",bytes(s.size()));
                        }
                        inset(ui,|ui|{
                            ui.horizontal(|ui|{
                                ui.strong("Game backup");
                                ui.colored_label(if *recent{LIME}else{MUTED},if *recent{"Recently verified"}else{"Full check needed"});
                            });
                            ui.colored_label(MUTED,if *recent{"We’ll check cloud availability and local changes. If needed, we’ll read back the backup."}else{"We’ll read back the cloud copy and compare the local files before removal."});
                            ui.horizontal(|ui|{
                                ui.strong("Cloud saves");
                                let (status,color)=self.sync_status(i);
                                ui.colored_label(color,if status=="Cloud saves"{"Off"}else{status});
                            });
                        });
                        inset(ui,|ui|{ui.strong("Local installation");location(self,ui,&path);ui.colored_label(MUTED,"Your cover and banner stay in the library.");});
                        if !extras.is_empty(){
                            inset(ui,|ui|{
                                ui.strong(if store.is_some(){"Move to Trash after store removal"}else{"Also move to Trash"});
                                for item in extras{
                                    let title=if matches!(item.source.kind,Kind::Runtime(_)){format!("Engine · {}",item.source.title)}else{item.source.description()};
                                    ui.horizontal(|ui|{
                                        ui.add_enabled(item.keep.is_none(),Checkbox::new(&mut item.selected,title));
                                        if let Some(reason)=item.keep{ui.colored_label(MUTED,reason);}
                                    });
                                    ui.add(Label::new(RichText::new(breadcrumb(&item.source.path)).size(12.).color(MUTED)).truncate()).on_hover_text(item.source.path.display().to_string());
                                }
                                ui.colored_label(MUTED,"Changed or unverifiable components stay on disk.");
                            });
                        }
                        if let Some(name)=store{

                            if *name=="Steam"{
                                if let Some(bottle)=crossover_bottle(&path){
                                    ui.add(Label::new(format!("Open Steam in the “{bottle}” CrossOver bottle.")).wrap());
                                }
                                ui.strong("In your Steam Library, right-click the game and choose Manage → Uninstall.");
                                button=if steam_link(&self.db.games[i]).is_some(){"Check and open Steam"}else{"Check backup"};
                            }else{
                                ui.strong("In GOG Galaxy, select the game and choose Manage installation → Uninstall.");
                                button="Check backup";
                            }
                            ui.label(format!("Keep LudoKeep open to detect when {name} removes the folder."));
                        }else if *managed{
                            ui.label("Move this installation to Trash. You can reinstall from the cloud. Empty Trash to reclaim disk space.");
                            button="Move to Trash";destructive=true;
                        }else{
                            ui.label("Move the selected game data to Trash. Removal stops if the files differ from the backup.");
                            button="Move to Trash";
                            destructive=true;
                        }
                        if destructive||store.is_some(){ui.colored_label(WARN,"Check for unsynced saves, mods and personal files first.");}
                        if local_copy{ui.colored_label(MUTED,"Only this game’s copies will be removed. Original import sources stay in place.");}
                        ui.colored_label(MUTED,"Your cloud backup and separate save history stay available.");
                    }
                }
            });
            ui.separator();
            ui.horizontal(|ui|{
                if !idle{ui.colored_label(WARN,"Waiting for idle…");}else if !summary.is_empty(){ui.strong(summary);}
                ui.with_layout(Layout::right_to_left(Align::Center),|ui|{
                    let action=if destructive{Button::new(RichText::new(button).color(BG)).fill(Color32::from_rgb(255,145,123))}else{cinema::primary(button)};
                    accept=ui.add_enabled(enabled,action).clicked();
                    cancel=ui.button("Cancel").clicked();
                });
            });
        });
        if cancel || modal.should_close() {
            return;
        }
        if !accept {
            self.transfers.review = Some(review);
            return;
        }
        let result = match review.action {
            Action::Backup(entries, _) => self.queue_review(i, entries),
            Action::Remove {
                managed,
                store,
                extras,
                ..
            } => self.uninstall_reviewed(
                i,
                !managed && store.is_none(),
                extras.into_iter().filter(|e| e.selected).collect(),
            ),
        };
        if let Err(e) = result {
            self.notice = e.to_string();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::fixture;
    use super::*;
    #[test]
    fn hidden_files_selection_and_persisted_review() -> Result<()> {
        let (_dir, mut app, _) = fixture()?;
        let g = &mut app.db.games[0];
        fs::create_dir(g.data.join(".hidden"))?;
        fs::write(g.data.join(".hidden/private"), b"two")?;
        g.cover = g.data.join("base");
        let work = items(g, &app.db.remote);
        let listing = inspect(&work[0], app.path.parent().unwrap())?;
        assert_eq!(
            (listing.hidden, listing.paths.len(), listing.size),
            (1, 2, 6)
        );
        assert!(listing.paths[0].ends_with(".hidden/private"));
        let id = listing.id.clone();
        app.confirm_backup(0, vec![work[0].clone(), work[0].clone(), work[1].clone()]);
        let Action::Backup(mut entries, rx) = app.transfers.review.take().unwrap().action else {
            unreachable!()
        };
        assert_eq!(entries.len(), 2);
        for e in &mut entries {
            e.result = Some(rx.recv_timeout(Duration::from_secs(5))?);
        }
        entries[1].selected = false;
        app.queue_review(0, entries)?;
        let db = Library::load(&app.path)?;
        assert_eq!(db.imports.len(), 1);
        assert_eq!(db.imports[0].reviewed.as_ref(), Some(&id));
        Ok(())
    }
    #[test]
    fn review_cancel_and_changed_destination_leave_files_alone() -> Result<()> {
        let (_dir, mut app, ctx) = fixture()?;
        let frame = |app: &mut App, events| {
            let _ = ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(860., 620.))),
                    events,
                    ..Default::default()
                },
                |ctx| app.file_review(ctx),
            );
        };
        for (managed, provider) in [
            (false, None),
            (true, None),
            (false, Some("Steam")),
            (false, Some("GOG")),
        ] {
            app.review_removal(0, managed, provider);
            frame(&mut app, vec![]);
            frame(&mut app, vec![]);
            assert!(app.review_open());
            frame(
                &mut app,
                vec![Event::Key {
                    key: Key::Escape,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                }],
            );
            assert!(!app.review_open());
            assert!(app.pending.is_none());
        }
        app.confirm_backup(0, items(&app.db.games[0], &app.db.remote));
        app.db.remote = "different".into();
        frame(&mut app, vec![]);
        assert!(!app.review_open() && app.db.imports.is_empty());
        assert_eq!(fs::read(app.db.games[0].data.join("base"))?, b"one");
        Ok(())
    }
}
