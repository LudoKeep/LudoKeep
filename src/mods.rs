//! Named mods and a compatible legacy external folder. Restores are
//! isolated copies; no loader, game tree, or backup enrollment is modified.
use super::*;
use collection::Kind;
mod profiles;
pub(crate) use profiles::{LibraryMods, linked};
impl Kind {
    pub(crate) fn is_mod(&self) -> bool {
        matches!(self, Kind::Mods | Kind::Mod(_))
    }
}

fn separate(path: &Path, other: &Path) -> bool {
    if !other.is_absolute() {
        return true;
    }
    let real = other.canonicalize().unwrap_or_else(|_| other.to_owned());
    !real.starts_with(path) && !path.starts_with(real)
}

pub(crate) fn check_scope(games: &[Game], path: &Path, home: &Path) -> Result<()> {
    ensure!(
        path.is_absolute() && path.symlink_metadata()?.is_dir() && path.canonicalize()? == path,
        "The mod folder moved or became a link. Choose it again."
    );
    ensure!(
        separate(path, home)
            || games.iter().any(|g| owned::belongs(g, path)
                && path.starts_with(home.join("Games").join(&g.install_id))),
        "Choose a folder outside LudoKeep storage."
    );
    for g in games {
        ensure!(
            [&g.data, &g.archive, &g.launch, &g.art, &g.cover]
                .into_iter()
                .all(|p| separate(path, p))
                && g.profiles().all(|p| separate(path, &p.folder()))
                && g.engines
                    .iter()
                    .all(|e| separate(path, &e.exe) && separate(path, &e.package_root)),
            "Use a dedicated folder separate from game data, engines, artwork and saves."
        );
    }
    Ok(())
}

pub(crate) fn approved(db: &Library, path: &Path, home: &Path) -> Result<()> {
    check_scope(&db.games, path, home)?;
    ensure!(
        db.pool
            .iter()
            .all(|e| separate(path, &e.exe) && separate(path, &e.package_root)),
        "Use a folder separate from shared engines."
    );
    Ok(())
}

impl App {
    fn choose_mods(&mut self, i: usize) -> Result<()> {
        let Some(selected) = rfd::FileDialog::new()
            .set_title("Choose a dedicated mod folder")
            .pick_folder()
        else {
            return Ok(());
        };
        ensure!(
            selected.symlink_metadata()?.is_dir(),
            "Choose a folder without links."
        );
        let path = selected.canonicalize()?;
        let remote = self.db.remote.clone();
        let home = self.path.parent().unwrap();
        approved(&self.db, &path, home)?;
        ensure!(
            self.db
                .games
                .iter()
                .enumerate()
                .all(|(n, g)| n == i || separate(&path, &g.mods)),
            "Another game already uses that mod folder."
        );
        ensure!(
            self.db.games.iter().all(|game| game
                .mod_library
                .packages
                .iter()
                .all(|m| separate(&path, &m.folder))),
            "Choose a folder separate from individual mods."
        );
        let source = collection_ui::Source {
            title: self.db.games[i].title.clone(),
            path: path.clone(),
            entry: path.clone(),
            remote: remote.clone(),
            kind: Kind::Mods,
        };
        source.check(home)?;
        let answer = rfd::MessageDialog::new()
            .set_title("Back up this mod folder automatically?")
            .set_description(format!(
                "{}\n\n{}\n\nLudoKeep will upload the entire folder to {remote}, including hidden files. Automatic checks cover changes to existing files while idle. Use Back up now after adding, removing or renaming files. Remove personal files and saves first. Existing cloud versions are kept.",
                source.title, path.display()))
            .set_buttons(rfd::MessageButtons::YesNo)
            .show();
        if answer == rfd::MessageDialogResult::Yes {
            self.db.games[i].mods = path;
            self.db.games[i].mods_remote = remote;
            self.enqueue_mods(i);
        }
        Ok(())
    }

    pub(crate) fn mods_page(&mut self, ui: &mut Ui, i: usize) {
        let g = self.db.games[i].clone();
        let linked = !g.mods.as_os_str().is_empty();
        let pending = self.mods_pending(i);
        let idle = !self.cloud.engaged() && self.pending.is_none() && !self.importing();
        let connected = !self.db.remote.is_empty();
        ui.heading("Mods");
        self.mod_profiles(ui, i, idle);
        ui.add_space(10.);
        ui.heading("Mod folder");
        Frame::new().fill(PANEL).corner_radius(12.).inner_margin(16.).show(ui, |ui| {
            ui.set_width(ui.available_width());
            if linked {
                ui.strong(if g.mods_remote.is_empty(){"Restored copy".into()}else{format!("Mod folder  ·  {}", g.mods_remote)});
                ui.label(g.mods.display().to_string());
                ui.colored_label(MUTED, "Use Back up now after adding, removing or renaming files. It includes hidden files.");
                if g.mods_remote.is_empty(){ui.colored_label(MUTED,"Backups are off for this restored copy.");}else if g.mods_remote != self.db.remote {
                    ui.colored_label(Color32::GOLD, "Switch back to this folder’s vault to resume backups.");
                } else if !g.mods.is_dir() {
                    ui.colored_label(Color32::GOLD, "Folder unavailable. Reconnect the drive or choose another folder.");
                }
            } else {
                ui.strong("Back up a mod folder");
                ui.label("Choose a separate folder for this game. Mods inside the game folder travel with its game data backup.");
            }
            if linked && (self.db.pause_assets || self.live.vault.as_ref() != Some(&g.sync_vault)) {
                ui.colored_label(MUTED, "Automatic checks need active library sync and asset backups in Storage.");
            }
            if !connected {
                ui.colored_label(MUTED, "Choose an encrypted library in Storage first.");
            }
            ui.horizontal_wrapped(|ui| {
                if ui.add_enabled(idle && connected && !pending, cinema::primary(if linked {"Change folder…"} else {"Choose folder…"})).clicked()
                    && let Err(e) = self.choose_mods(i) {
                    self.notice = e.to_string();
                }
                if pending {
                    if ui.button("View in Transfers").clicked() {
                        self.transfer_open();
                    }
                } else if linked {
                    if ui.add_enabled(idle && connected && g.mods_remote == self.db.remote && g.mods.is_dir(), Button::new("Back up now")).clicked() {
                        self.enqueue_mods(i);
                    }
                    if ui.add_enabled(idle, Button::new("Unlink folder")).on_hover_text("Keep local files and all cloud versions.").clicked() {
                        self.db.games[i].mods.clear();
                        self.db.games[i].mods_remote.clear();
                        self.save();
                    }
                }
            });
        });
        ui.add_space(8.);
        ui.strong("Cloud versions");
        ui.colored_label(
            MUTED,
            "Restore to a separate folder. Review the files before using them with a mod loader.",
        );
        let home = self.path.parent().unwrap().to_owned();
        let current = g
            .sync_assets
            .get("mods")
            .filter(|_| self.live.vault.as_ref() == Some(&g.sync_vault));
        let unique = self
            .db
            .games
            .iter()
            .filter(|other| other.title == g.title)
            .count()
            == 1;
        let mut restore = None;
        let mut count = 0;
        for s in self.snapshots.iter().filter(|s| s.kind == Kind::Mods) {
            let id = &s.listed_id;
            let synced = Some(id) == current;
            let verified = self.db.receipts.iter().any(|r| {
                r.source.remote == self.db.remote
                    && r.source.kind == Kind::Mods
                    && r.source.path == g.mods
                    && r.id == *id
            });
            if !(synced || verified || unique && s.title == g.title) {
                continue;
            }
            let Ok(path) = s.path(&home.join("Games").join(&g.install_id)) else {
                continue;
            };
            count += 1;
            let status = match (synced, verified) {
                (true, true) => "Linked · Last backup",
                (true, false) => "Synced reference",
                (false, true) => "Last backup of this folder",
                _ => "Title match",
            };
            ui.push_id(id, |ui| {
                cinema::section().inner_margin(14.).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    collection_ui::version_summary(ui, s, status, synced, |ui| {
                        if path.is_dir() {
                            if ui
                                .button("Copy path")
                                .on_hover_text(path.display().to_string())
                                .clicked()
                            {
                                ui.ctx().copy_text(path.display().to_string());
                            }
                        } else if ui.add_enabled(idle, Button::new("Restore copy")).clicked() {
                            restore = Some(s.clone());
                        }
                    });
                });
            });
        }
        if count == 0 {
            ui.label(if !connected {
                "No vault selected."
            } else if !self.listed {
                "Waiting for cloud inventory…"
            } else {
                "No matching versions in this vault."
            });
        }
        if let Some(s) = restore {
            self.restore_mod_copy(Some(i), s);
        }
    }

    pub(crate) fn restore_mod_copy(&mut self, i: Option<usize>, s: collection::Snapshot) {
        let home = self.path.parent().unwrap().to_owned();
        let owner = i.map(|i| self.db.games[i].install_id.clone());
        let vault = self.live.vault.clone();
        self.start("Restoring and verifying mods", move |v| {
            ensure!(s.kind.is_mod(), "Expected a mod backup");
            if let Some(id) = vault {
                sync_stage::require_identity(&v, &id)?;
            }
            let dest = if let Some(owner) = owner {
                owned::root(&home, &owner)?
            } else {
                home
            };
            s.install(&dest, &v)?;
            Ok(Task::Recovery(recovery_ui::Event::ModCopy))
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mod_enrollment_respects_scope_and_vault() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().canonicalize()?;
        let home = root.join("Home");
        let mods = root.join("Mods");
        let data = root.join("Data");
        for p in [&home, &mods, &data] {
            fs::create_dir(p)?;
        }
        let mut db = Library::default();
        db.games.push(Game {
            mods: mods.clone(),
            mods_remote: "a".into(),
            data: data.clone(),
            ..Game::default()
        });
        let has_mods = |vault| {
            collection_ui::sources(&db.games[0], vault)
                .iter()
                .any(|s| s.kind == Kind::Mods && s.path == mods && s.entry == mods)
        };
        assert!(has_mods("a"));
        assert!(!has_mods("b"));
        approved(&db, &mods, &home)?;
        db.remote = "a".into();
        let file = home.join("library.json");
        let mut app = App::new(&Context::default(), file.clone(), db);
        app.enqueue_mods(0);
        app.enqueue_mods(0);
        assert!(app.mods_pending(0));
        let mut db = Library::load(&file)?;
        assert_eq!(db.imports.len(), 1);
        assert_eq!(db.games[0].mods, mods);
        assert!(approved(&db, &home, &home).is_err());
        assert!(approved(&db, &data, &home).is_err());
        db.games[0].saves.folders[saves::PLATFORM] = mods.join("saves").display().to_string();
        assert!(approved(&db, &mods, &home).is_err());
        #[cfg(unix)]
        {
            let link = root.join("link");
            std::os::unix::fs::symlink(&mods, &link)?;
            assert!(approved(&Library::default(), &link, &home).is_err());
        }
        Ok(())
    }
}
