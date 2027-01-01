//! Rebuild the original signed R5 package from a shared library. The
//! browser carries only the signed shell, resource seal and ReSAMP.
use super::*;
use engines::Mode;
pub struct Package {
    data: PathBuf,
    single: PathBuf,
    browser: PathBuf,
}
pub fn browser(app: &Path) -> bool {
    app.join("Contents/Helpers/ReSAMP.app/Contents/MacOS/gta_sa")
        .is_file()
        && app.join("Contents/MacOS/SA-MP").is_file()
}
impl Package {
    pub fn from_game(g: &Game) -> Option<Self> {
        let browser = g
            .engines
            .iter()
            .find(|e| e.mode == Mode::External && browser(&e.exe))?
            .exe
            .clone();
        let single = g
            .engines
            .iter()
            .filter(|e| e.mode == Mode::Modern)
            .find_map(|e| {
                e.exe
                    .ancestors()
                    .find(|p| p.extension().is_some_and(|s| s == "app"))
            })?
            .to_owned();
        (g.data.join("models/gta3.img").is_file()
            && browser
                .join("Contents/Resources/Portable/CodeResources")
                .is_file())
        .then(|| Self {
            data: g.data.clone(),
            single,
            browser,
        })
    }
    pub fn export(&self, parent: &Path) -> Result<PathBuf> {
        let parent = parent.canonicalize()?;
        let dest = parent.join("San Andreas R5.app");
        ensure!(
            dest.symlink_metadata().is_err(),
            "Choose a folder without an existing San Andreas R5.app."
        );
        for source in [&self.single, &self.data, &self.browser] {
            ensure!(
                !parent.starts_with(source.canonicalize()?),
                "Choose a destination outside the game and its engines."
            );
            collection::source_size(source)?;
        }
        let stage = tempfile::tempdir_in(&parent)?;
        let app = stage.path().join("San Andreas R5.app");
        let contents = app.join("Contents");
        let shell = self.browser.join("Contents/Resources/Portable");
        for path in [
            "Info.plist",
            "Resources/Icon.icns",
            "MacOS/San Andreas",
            "_CodeSignature/CodeResources",
        ] {
            let target = contents.join(path);
            fs::create_dir_all(target.parent().unwrap())?;
            fs::copy(shell.join(target.file_name().unwrap()), &target)?;
        }
        for (source, relative) in [
            (&self.single, "Helpers/Engine.app"),
            (
                &self.browser.join("Contents/Helpers/ReSAMP.app"),
                "Helpers/ReSAMP.app",
            ),
            (&self.data, "Resources/Game"),
        ] {
            ensure!(
                Command::new("/usr/bin/ditto")
                    .arg(source)
                    .arg(contents.join(relative))
                    .status()?
                    .success(),
                "Cannot copy {relative}."
            );
        }
        ensure!(
            Command::new("/usr/bin/codesign")
                .args(["--verify", "--strict", "--deep"])
                .arg(&app)
                .status()?
                .success(),
            "Export did not match the original signed release. Check your engine versions and game files."
        );
        ensure!(!dest.try_exists()?, "Destination already exists.");
        fs::rename(app, &dest)?;
        Ok(dest)
    }
}
impl App {
    pub fn export_button(&mut self, ui: &mut Ui, g: &Game) {
        if let Some(package)=Package::from_game(g)
 && ui.add_enabled(self.pending.is_none(),Button::new("Export portable game…")).on_hover_text("Create one Mac app with both engines and the original game files. Personal saves remain separate.").clicked()
 && let Some(folder)=rfd::FileDialog::new().set_title("Choose an empty destination for San Andreas R5.app").pick_folder(){
 self.start("Exporting portable game",move |_|{
 let path=package.export(&folder)?;
 Ok(Task::Recovery(recovery_ui::Event::Done(format!("Portable game verified · {}",path.display()))))
 });
 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn detected_install_keeps_portable_copies_out_of_library() -> Result<()> {
        let root = tempfile::tempdir()?;
        for path in [
            "LudoKeep Library/Games/San Andreas/models/gta3.img",
            "LudoKeep Library/Engines/sa_modern.app/Contents/MacOS/gtasa-pc",
            "SA-MP.app/Contents/MacOS/SA-MP",
            "SA-MP.app/Contents/Resources/Portable/CodeResources",
            "SA-MP.app/Contents/Helpers/ReSAMP.app/Contents/MacOS/gta_sa",
            "San Andreas R5.app/Contents/Resources/Game/models/gta3.img",
            "San Andreas R5.dmg",
        ] {
            let file = root.path().join(path);
            fs::create_dir_all(file.parent().unwrap())?;
            fs::write(file, b"fixture")?;
        }
        let game = engines::detected(root.path()).unwrap();
        assert!(game.archive.as_os_str().is_empty() && game.launch.as_os_str().is_empty());
        let package = Package::from_game(&game).unwrap();
        assert!(package.export(root.path()).is_err());
        assert!(package.export(&game.data).is_err());
        let mut db = Library {
            remote: "fixture".into(),
            ..Default::default()
        };
        db.games.push(game.clone());
        let mut app = App::new(&Context::default(), root.path().join("library.json"), db);
        app.enqueue_import(&game);
        assert_eq!(app.db.imports.len(), 3);
        Ok(())
    }
}
