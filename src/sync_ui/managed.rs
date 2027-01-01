//! Save storage belongs to the library, outside every removable installation.
//! The save ID and compatibility group survive title changes and engine upgrades.
use super::*;

pub(super) fn supports(e: &Engine) -> bool {
    e.mode == engines::Mode::Modern || (e.mode != engines::Mode::External && e.uses_save_path())
}

pub(super) fn location(home: &Path, p: &Profile) -> Result<PathBuf> {
    p.portable_settings().validate()?;
    ensure!(!p.key.is_empty(), "Choose a save ID first.");
    let slot = if p.group.is_empty() {
        "default".to_owned()
    } else {
        format!("group-{}", p.group)
    };
    Ok(home
        .join("Managed Saves")
        .join(format!("game-{}", p.key))
        .join(slot))
}

pub(super) fn managed(home: &Path, p: &Profile) -> bool {
    p.folder()
        .strip_prefix(home.join("Managed Saves"))
        .is_ok_and(|r| {
            r.components().count() == 2
                && r.components()
                    .all(|c| matches!(c, std::path::Component::Normal(_)))
        })
}

fn create(home: &Path, p: &Profile) -> Result<PathBuf> {
    let dst = location(home, p)?;
    let mut path = home.to_owned();
    fs::create_dir_all(home)?;
    for part in dst.strip_prefix(home)? {
        path.push(part);
        if let Err(e) = fs::create_dir(&path)
            && e.kind() != std::io::ErrorKind::AlreadyExists
        {
            return Err(e.into());
        }
        ensure!(
            path.symlink_metadata()?.is_dir(),
            "A managed save directory is linked or unavailable."
        );
    }
    Ok(dst)
}

impl App {
    pub(super) fn engine_rules(&self, g: &Game, e: &Engine, p: &mut Profile) -> Result<()> {
        if e.mode == engines::Mode::Modern {
            p.group = "gtasa-pc-v1".into();
            p.slots = true;
            p.include = vec!["GTASAsf*.b".into()];
            p.exclude = vec!["*.tmp".into(), "*.log".into()];
        } else if !e.rule.is_empty()
            && let Some(rule) = self.rules.book.rules.engine.iter().find(|r| r.id == e.rule)
        {
            p.group = rule.saves.group();
            p.slots = rule.saves.slots;
            p.include = rule.saves.include.clone();
            p.exclude = rule.saves.exclude.clone();
        } else if g
            .profiles()
            .any(|other| other.key == p.key && other.group.is_empty())
        {
            let id = vault::digest(e.launch_slot().key().as_bytes())?;
            p.group = format!("engine-{}", &id[..16]);
        }
        Ok(())
    }
    pub(super) fn check_folder(&self, i: usize, original: &Profile, d: &mut Dialog) -> Result<()> {
        d.draft.custom = !d.managed_folder;
        d.draft.portable_settings().validate()?;
        if d.managed_folder
            && managed(self.path.parent().unwrap(), original)
            && original.key == d.draft.key
            && original.group == d.draft.group
        {
            d.draft.folders[PLATFORM].clone_from(&original.folders[PLATFORM]);
            return self.validate_sync(i, original, &d.draft);
        }
        if d.managed_folder {
            self.bind_managed(i, original, &mut d.draft, false)
        } else {
            self.validate_sync(i, original, &d.draft)
        }
    }
    pub(super) fn bind_managed(
        &self,
        i: usize,
        original: &Profile,
        draft: &mut Profile,
        automatic: bool,
    ) -> Result<()> {
        let home = self.path.parent().context("Missing library folder")?;
        let dst = location(home, draft)?;
        for (j, g) in self.db.games.iter().enumerate() {
            for existing in g.profiles() {
                if std::ptr::eq(existing, original) {
                    continue;
                }
                let same = existing.key.eq_ignore_ascii_case(&draft.key);
                ensure!(!(j != i && same), "Another game uses this save ID.");
                ensure!(
                    existing.folder() != dst || (j == i && same && existing.group == draft.group),
                    "This folder belongs to another save profile."
                );
            }
        }
        let dst = create(home, draft)?;
        draft.folders[PLATFORM] = dst.to_str().context("Invalid library folder")?.into();
        // A previously populated card may contain progress from another install.
        // Never grant new file transfer permissions for it without review.
        if automatic && fs::read_dir(&dst)?.next().is_some() {
            draft.approved_remote.clear();
        }
        self.validate_sync(i, original, draft)
    }

    pub(crate) fn managed_default(&mut self, i: usize) -> Result<bool> {
        let g = &self.db.games[i];
        let Some(e) = g.selected_engine() else {
            return Ok(false);
        };
        if !supports(e)
            || self.server_saves(i)
            || e.saves.custom
            || !e.saves.folders[PLATFORM].is_empty()
            || !self.live.owns_game(&self.db.remote, g)
            || !g.ready()
        {
            return Ok(false);
        }
        let mut p = e.saves.clone();
        let fresh = p == Profile::default();
        if fresh {
            p.key = save_key(g);
            if p.key.is_empty() {
                p.key = format!("game-{}", owned::new_id()?);
            }
            p.minutes = 5;
            p.enabled = !self.db.remote.is_empty();
            self.engine_rules(g, e, &mut p)?;
        }
        if p.enabled
            && p.approved_remote.is_empty()
            && (fresh
                || (!g.sync_vault.is_empty()
                    && g.sync_launch.get(&e.launch_slot().key()).is_some_and(|s| {
                        s.config
                            .as_ref()
                            .is_some_and(|c| c.saves == p.portable_settings())
                    })))
        {
            p.approved_remote = self.db.remote.clone();
        }
        self.bind_managed(i, &e.saves, &mut p, true)?;
        self.db.games[i].profile_mut().clone_from(&p);
        self.cloud.records.remove(&i);
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(home: &Path) -> Result<App> {
        let mut app = App::new(
            &Context::default(),
            home.join("library.json"),
            Library::default(),
        );
        let iso = home.join("sample.iso");
        fs::write(&iso, b"disc")?;
        let mut g = Game::from_disc(iso);
        g.link_disc_engine(std::env::current_exe()?);
        app.db.games.push(g);
        Ok(app)
    }
    #[test]
    fn fresh_managed_sync_and_warning_states() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut app = fixture(tmp.path())?;
        app.db.remote = "fixture".into();
        assert_eq!(app.save_warning(0), Some("Local saves only"));
        app.db.games[0].engines[0].arguments = "{saves}".into();
        assert!(app.default_saves());
        let p = app.db.games[0].profile();
        assert!(p.enabled && p.folder().is_dir() && p.approved_remote == "fixture");
        assert_eq!(app.save_warning(0), None);
        app.db.remote = "another".into();
        assert_eq!(app.save_warning(0), Some("Sync paused"));
        app.db.games[0].profile_mut().enabled = false;
        assert!(!app.default_saves());
        assert_eq!(app.save_warning(0), Some("Local saves only"));
        app.db.games[0].engines[0].mode = engines::Mode::External;
        assert_eq!(app.save_warning(0), None);
        Ok(())
    }

    #[test]
    fn manual_folder_needs_confirmation_and_stays_local() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut app = fixture(tmp.path())?;
        app.db.remote = "fixture".into();
        let folder = tmp.path().join("saves");
        fs::create_dir(&folder)?;
        fs::write(folder.join("slot.sav"), b"progress")?;
        assert!(!app.default_saves());
        app.open_saves(0);
        let mut d = app.cloud.dialog.take().unwrap();
        assert!(!d.managed_folder);
        d.draft.enabled = true;
        d.draft.folders[PLATFORM] = tmp.path().display().to_string();
        assert!(
            app.check_folder(0, app.db.games[0].profile(), &mut d)
                .is_err()
        );
        d.draft.folders[PLATFORM] = folder.display().to_string();
        app.check_folder(0, app.db.games[0].profile(), &mut d)?;
        assert!(!app.db.games[0].profile().enabled && app.cloud.job.is_none());
        let bytes = serde_json::to_string(&d.draft.portable_settings())?;
        assert!(!bytes.contains(&folder.display().to_string()));
        let e = &mut app.db.games[0].engines[0];
        e.arguments = "{saves}".into();
        e.saves.apply_settings(&serde_json::from_str(&bytes)?, true);
        assert!(e.saves.custom && e.saves.unbound());
        assert!(!app.default_saves());
        assert_eq!(app.save_warning(0), Some("Review save folder"));
        assert_eq!(fs::read(folder.join("slot.sav"))?, b"progress");
        Ok(())
    }

    #[test]
    #[ignore = "isolated crypt vault"]
    fn manual_save_folder_encrypted_round_trip() -> Result<()> {
        ensure!(
            std::env::var("LK_DISPOSABLE").as_deref() == Ok("yes"),
            "Use test-vaults.sh"
        );
        let tmp = tempfile::tempdir()?;
        let mut app = fixture(tmp.path())?;
        app.db.remote = "scanfixture".into();
        app.db.bin = "rclone".into();
        app.open_saves(0);
        let mut d = app.cloud.dialog.take().unwrap();
        d.draft.enabled = true;
        d.draft.approved_remote = app.db.remote.clone();
        d.draft.include = vec!["*.sav".into()];
        for name in ["source", "restored"] {
            let folder = tmp.path().join(name);
            fs::create_dir(&folder)?;
            d.draft.folders[PLATFORM] = folder.display().to_string();
            app.check_folder(0, app.db.games[0].profile(), &mut d)?;
            if name == "source" {
                fs::write(folder.join("slot.sav"), b"progress")?;
                fs::write(folder.join("settings.ini"), b"local")?;
            }
            let result = saves::sync(&d.draft, &app.db.vault(), tmp.path(), Op::Sync)?;
            assert!(!result.conflict);
            if name == "restored" {
                assert_eq!(fs::read(folder.join("slot.sav"))?, b"progress");
                assert!(!folder.join("settings.ini").exists());
            }
        }
        Ok(())
    }

    #[test]
    fn environment_save_binding() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut app = fixture(tmp.path())?;
        app.db.games[0].engines[0].environment = "GLUE5_SAVE_DIR={saves}".into();
        assert!(app.managed_default(0)?);
        assert!(managed(tmp.path(), app.db.games[0].profile()));
        Ok(())
    }
    #[test]
    fn explicit_paths_and_opt_out_survive() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut app = fixture(tmp.path())?;
        assert!(!app.managed_default(0)?);
        let e = &mut app.db.games[0].engines[0];
        e.arguments = "--save-dir\n{saves}".into();
        e.saves.folders[PLATFORM] = tmp.path().join("custom").display().to_string();
        assert!(!app.managed_default(0)?);
        app.db.games[0].engines[0].saves = Profile::default();
        assert!(app.managed_default(0)?);
        let p = app.db.games[0].profile().clone();
        assert!(!p.enabled && p.folder().is_dir() && managed(tmp.path(), &p));
        app.db.remote = "fixture".into();
        app.db.games[0].title = "New title".into();
        assert!(!app.managed_default(0)?);
        assert!(p == *app.db.games[0].profile());
        Ok(())
    }
    #[test]
    fn never_auto_approve_populated_or_ambiguous_locations() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut app = fixture(tmp.path())?;
        app.db.remote = "fixture".into();
        app.db.games[0].engines[0].arguments = "{saves}".into();
        let mut p = Profile {
            key: save_key(&app.db.games[0]),
            ..Default::default()
        };
        let folder = create(tmp.path(), &p)?;
        fs::write(folder.join("progress"), "saved")?;
        assert!(app.managed_default(0)?);
        assert!(app.db.games[0].profile().approved_remote.is_empty());
        assert_eq!(fs::read(folder.join("progress"))?, b"saved");
        let mut other = app.db.games[0].clone();
        other.engines[0].saves = Profile::default();
        app.db.games.push(other);
        assert!(app.managed_default(1).is_err());
        p.key = "../out".into();
        assert!(create(tmp.path(), &p).is_err());
        Ok(())
    }
    #[cfg(unix)]
    #[test]
    fn rejects_redirected_parent() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        std::os::unix::fs::symlink(tmp.path(), tmp.path().join("Managed Saves"))?;
        let p = Profile {
            key: "test".into(),
            ..Default::default()
        };
        assert!(create(tmp.path(), &p).is_err());
        assert!(!tmp.path().join("game-test").exists());
        Ok(())
    }
}
