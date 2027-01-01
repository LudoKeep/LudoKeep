//! Mod profiles never overlay a store installation. A local engine opts in
//! by including a {mod} argument. Each profile selects its own ordered paths.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Default, Serialize, Deserialize)]
pub(crate) struct LibraryMods {
    pub packages: Vec<Package>,
    profiles: Vec<Profile>,
    active: usize,
}
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Package {
    pub name: String,
    pub remote: String,
    pub folder: PathBuf,
    engine: String,
}
#[derive(Clone, Default, Serialize, Deserialize)]
struct Profile {
    name: String,
    enabled: Vec<String>,
    pinned: BTreeMap<String, PathBuf>,
}

pub(crate) fn linked(g: &Game, s: &collection_ui::Source) -> bool {
    match &s.kind {
        Kind::Mods => g.mods == s.path && g.mods_remote == s.remote,
        Kind::Mod(name) => g
            .mod_library
            .packages
            .iter()
            .any(|p| p.remote == s.remote && &p.name == name && p.folder == s.path),
        _ => false,
    }
}
impl LibraryMods {
    pub fn empty(&self) -> bool {
        self.packages.is_empty() && self.profiles.is_empty()
    }
    pub fn sources<'a>(&'a self, remote: &'a str) -> impl Iterator<Item = (&'a str, &'a Path)> {
        self.packages
            .iter()
            .filter(move |p| !remote.is_empty() && p.remote == remote && p.folder.is_dir())
            .map(|p| (p.name.as_str(), p.folder.as_path()))
    }
    pub fn strip_local(&mut self) {
        for p in &mut self.packages {
            p.remote.clear();
            p.folder.clear();
        }
        for profile in &mut self.profiles {
            profile.pinned.clear();
        }
    }
    pub fn restored(mut self) -> Self {
        if !self.empty() {
            self.strip_local();
            self.profiles
                .retain(|p| p.name != "Disabled" || !p.enabled.is_empty());
            self.profiles.insert(
                0,
                Profile {
                    name: "Disabled".into(),
                    ..Default::default()
                },
            );
            self.active = 0;
        }
        self
    }
    fn current(&mut self) -> &mut Profile {
        if self.profiles.is_empty() {
            self.profiles.push(Profile {
                name: "Default".into(),
                ..Default::default()
            });
        }
        self.active = self.active.min(self.profiles.len() - 1);
        &mut self.profiles[self.active]
    }
    pub(crate) fn add(&mut self, name: String, folder: PathBuf, remote: String) -> Result<()> {
        ludokeep::journal::Asset::Mod(name.clone()).validate()?;
        ensure!(
            name.trim() == name && name.len() <= 100,
            "Choose a shorter mod name without leading or trailing spaces"
        );
        if let Some(p) = self
            .packages
            .iter_mut()
            .find(|p| p.name.eq_ignore_ascii_case(&name))
        {
            ensure!(
                p.name == name && p.folder.as_os_str().is_empty(),
                "This mod name is already linked"
            );
            p.folder = folder;
            p.remote = remote;
        } else {
            self.packages.push(Package {
                name,
                folder,
                remote,
                engine: String::new(),
            });
        }
        self.current();
        Ok(())
    }
    pub fn expand(&self, engine: &str, template: &str) -> Result<String> {
        let mut folders = vec![];
        let mut seen = BTreeSet::new();
        if let Some(profile) = self.profiles.get(self.active) {
            for name in &profile.enabled {
                ensure!(seen.insert(name), "Duplicate mod in profile");
                let p = self
                    .packages
                    .iter()
                    .find(|p| p.name == *name)
                    .context("Missing mod in profile")?;
                ensure!(
                    p.engine.is_empty() || p.engine == engine,
                    "{name} requires {}. Select another mod profile or engine.",
                    p.engine
                );
                let path = profile.pinned.get(name).unwrap_or(&p.folder);
                ensure!(
                    path.is_absolute() && path.is_dir() && path.canonicalize()? == *path,
                    "{name} is unavailable. Check the Mods page."
                );
                let value = path.to_str().context("Mod paths must be UTF-8")?;
                ensure!(
                    !value.contains(['\r', '\n', '{', '}']),
                    "Invalid characters in mod path"
                );
                folders.push(value);
            }
        }
        let mut args = Vec::new();
        for arg in template.lines() {
            if arg.contains("{mod}") {
                for folder in &folders {
                    args.push(arg.replace("{mod}", folder));
                }
            } else {
                args.push(arg.to_owned());
            }
        }
        Ok(args.join("\n"))
    }
}

impl App {
    fn attach_mod(&mut self, i: usize) -> Result<()> {
        let Some(raw) = rfd::FileDialog::new()
            .set_title("Choose one mod folder")
            .pick_folder()
        else {
            return Ok(());
        };
        ensure!(raw.symlink_metadata()?.is_dir(), "Choose a real folder");
        let path = raw.canonicalize()?;
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .context("Invalid folder name")?
            .to_string();
        let home = self.path.parent().unwrap();
        approved(&self.db, &path, home)?;
        for g in &self.db.games {
            ensure!(
                separate(&path, &g.mods)
                    && g.mod_library
                        .packages
                        .iter()
                        .all(|p| separate(&path, &p.folder)),
                "This folder overlaps another mod"
            );
        }
        let remote = self.db.remote.clone();
        let source = collection_ui::Source {
            title: self.db.games[i].title.clone(),
            kind: Kind::Mod(name.clone()),
            path: path.clone(),
            entry: path.clone(),
            remote: remote.clone(),
        };
        source.check(home)?;
        self.db.games[i]
            .mod_library
            .add(name.clone(), path, remote)?;
        self.save();
        self.review_mod(i, &name);
        Ok(())
    }

    pub(super) fn mod_profiles(&mut self, ui: &mut Ui, i: usize, idle: bool) {
        let g = &self.db.games[i];
        let mut library = g.mod_library.clone();
        library.current();
        let mut dirty = false;
        let mut add = false;
        let mut backup = None;
        let mut download = None;
        let mut remove = None;
        let mut invalid_copy = false;
        let mut versions = BTreeMap::<String, Vec<usize>>::new();
        let mut names = BTreeSet::new();
        for (index, snap) in self.snapshots.iter().enumerate() {
            let Kind::Mod(name) = &snap.kind else {
                continue;
            };
            if snap.title == g.title
                || g.sync_assets.get(&format!("mod:{name}")) == Some(&snap.listed_id)
            {
                versions.entry(name.clone()).or_default().push(index);
                names.insert(name.clone());
            }
        }
        names.extend(library.packages.iter().map(|p| p.name.clone()));
        let engine = g.selected_engine();
        let supports = engine.is_some_and(|e| {
            e.arguments.contains("{mod}") && !matches!(e.mode, engines::Mode::External)
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Profile");
            ComboBox::from_id_salt("active-mod-profile")
                .selected_text(&library.profiles[library.active].name)
                .show_ui(ui, |ui| {
                    for (n, p) in library.profiles.iter().enumerate() {
                        dirty |= ui
                            .selectable_value(&mut library.active, n, &p.name)
                            .changed();
                    }
                });
            if ui.button("Duplicate").clicked() {
                let mut new = library.current().clone();
                new.name = format!("Profile {}", library.profiles.len() + 1);
                library.active = library.profiles.len();
                library.profiles.push(new);
                dirty = true;
            }
            if ui
                .add_enabled(
                    idle && !self.db.remote.is_empty(),
                    cinema::primary("Add mod…"),
                )
                .clicked()
            {
                add = true;
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Profile name");
            dirty |= ui
                .add(
                    TextEdit::singleline(&mut library.current().name)
                        .char_limit(48)
                        .desired_width(180.),
                )
                .changed();
            if ui.button("Disable all").clicked() {
                library.current().enabled.clear();
                dirty = true;
            }
        });
        if supports {
            ui.colored_label(
                LIME,
                "The selected engine receives enabled folders from top to bottom.",
            );
        } else {
            ui.colored_label(MUTED,"To use this order, configure a compatible engine with a repeated argument such as --mod={mod}. Original files stay untouched.");
        }
        ui.colored_label(
            MUTED,
            "Only enable trusted mods. A mod may run code when loaded by your engine.",
        );
        ui.add_space(5.);
        let mut order = library.current().enabled.clone();
        for name in names {
            if !order.contains(&name) {
                order.push(name);
            }
        }
        if order.is_empty() {
            ui.label("Add a dedicated folder for each mod to manage its versions independently.");
        }
        for name in order {
            let package = library.packages.iter().position(|p| p.name == name);
            let local = package
                .and_then(|n| library.packages.get(n))
                .filter(|p| p.folder.is_dir() && p.remote == self.db.remote);
            let pin = library.profiles[library.active].pinned.get(&name).cloned();
            let compatible = package.is_none_or(|n| {
                library.packages[n].engine.is_empty()
                    || engine.is_some_and(|e| e.name == library.packages[n].engine)
            });
            let attached = local.is_some();
            let ready = pin.as_ref().map_or(attached, |p| p.is_dir());
            let pending = self
                .db
                .imports
                .iter()
                .any(|j| j.for_mod(g, &name, &self.db.remote));
            let checked = library.current().enabled.iter().position(|n| n == &name);
            ui.push_id(&name,|ui|{
                cinema::section().show(ui,|ui|{
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui|{
                        let mut enabled=checked.is_some();
                        if ui.add_enabled(enabled||(ready&&compatible),Checkbox::new(&mut enabled,&name)).changed(){
                            let profile=library.current();
                            if enabled{profile.enabled.push(name.clone());}else{profile.enabled.retain(|n|n!=&name);}
                            dirty=true;
                        }
                        if let Some(n)=checked{
                            let list=&mut library.current().enabled;
                            ui.colored_label(LIME,format!("#{}",n+1));
                            if ui.add_enabled(n>0,Button::new("↑")).clicked(){list.swap(n,n-1);dirty=true;}
                            if ui.add_enabled(n+1<list.len(),Button::new("↓")).clicked(){list.swap(n,n+1);dirty=true;}
                        }
                        if !compatible{ui.colored_label(Color32::GOLD,"Different engine");}
                        if pin.is_some(){ui.label("Pinned copy");}
                        else if !attached{ui.label("No local folder");}
                        if pending{ui.label("In transfers");}
                        else if attached && ui.add_enabled(idle,Button::new("Back up…")).clicked(){backup=Some(name.clone());}
                    });
                    ui.collapsing("Compatibility & versions",|ui|{
                        if let Some(n)=package{
                            let p=&mut library.packages[n];
                            ui.horizontal_wrapped(|ui|{
                                ui.label("Requires");
                                let label=if p.engine.is_empty(){"Any engine"}else{&p.engine};
                                ComboBox::from_id_salt("engine").selected_text(label).show_ui(ui,|ui|{
                                    dirty|=ui.selectable_value(&mut p.engine,String::new(),"Any engine").changed();
                                    for e in &g.engines{dirty|=ui.selectable_value(&mut p.engine,e.name.clone(),&e.name).changed();}
                                });
                                if ui.add_enabled(idle && !pending,Button::new("Unlink")).on_hover_text("Remove from local profiles. Keep original files and cloud versions.").clicked(){remove=Some(name.clone());}
                            });
                            if attached{
                                ui.add(Label::new(RichText::new(p.folder.display().to_string()).color(MUTED)).truncate()).on_hover_text(p.folder.display().to_string());
                                if pin.is_some() && ui.button("Use original folder").clicked(){library.current().pinned.remove(&name);dirty=true;}
                            }
                        }
                        if let Some(indices)=versions.get(&name){
                            for &idx in indices{
                                let snap=&self.snapshots[idx];
                                let Ok(path)=snap.path(&self.path.parent().unwrap().join("Games").join(&g.install_id)) else{continue};
                                let linked=g.sync_assets.get(&format!("mod:{name}"))==Some(&snap.listed_id);
                                ui.separator();
                                collection_ui::version_summary(ui,snap,if linked{"Linked version"}else{"Cloud version"},linked,|ui|{
                                    if path.is_dir(){
                                        if pin.as_ref()==Some(&path){ui.label("Selected");}
                                        else if ui.add_enabled(idle,Button::new("Use this version")).clicked(){
                                            if !path.parent().is_some_and(|dir|snap.unchanged(dir).is_ok()){invalid_copy=true;return;}
                                            if package.is_none(){library.packages.push(Package{name:name.clone(),engine:String::new(),folder:PathBuf::new(),remote:String::new()});}
                                            library.current().pinned.insert(name.clone(),path);dirty=true;
                                        }
                                    }else if ui.add_enabled(idle,Button::new("Restore copy")).clicked(){download=Some(snap.clone());}
                                });
                            }
                        }else{ui.colored_label(MUTED,"No cloud versions found.");}
                    });
                });
            });
        }
        if invalid_copy {
            self.notice="The local mod copy differs from its backup. Review the files before switching versions.".into();
        }
        if let Some(name) = remove {
            library.packages.retain(|p| p.name != name);
            for p in &mut library.profiles {
                p.enabled.retain(|n| n != &name);
                p.pinned.remove(&name);
            }
            dirty = true;
        }
        if dirty {
            self.db.games[i].mod_library = library;
            self.save();
        }
        if add && let Err(e) = self.attach_mod(i) {
            self.notice = e.to_string();
        }
        if let Some(name) = backup {
            self.review_mod(i, &name);
        }
        if let Some(s) = download {
            self.restore_mod_copy(Some(i), s);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ordered_profiles_are_local_and_engine_specific() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let home = tmp.path().canonicalize()?;
        let mut lib = LibraryMods::default();
        for name in ["Music", "Bright skies"] {
            let dir = home.join(name);
            fs::create_dir(&dir)?;
            lib.add(name.into(), dir, "test".into())?;
            lib.current().enabled.push(name.into());
        }
        let args = "--start\n--dir={mod}\n--end";
        let text = lib.expand("engine", args)?;
        assert!(text.find("Music") < text.find("Bright skies"));
        let mut next = lib.current().clone();
        next.enabled.reverse();
        lib.profiles.push(next);
        lib.active = 1;
        let mut lib: LibraryMods = serde_json::from_slice(&serde_json::to_vec(&lib)?)?;
        let text = lib.expand("engine", args)?;
        assert!(text.find("Music") > text.find("Bright skies"));
        lib.packages[0].engine = "Other".into();
        assert!(lib.expand("engine", args).is_err());
        lib.current().enabled.pop();
        assert!(!lib.expand("engine", args)?.contains("Music"));
        let recovered = lib.clone().restored();
        assert_eq!(recovered.expand("engine", args)?, "--start\n--end");
        assert_eq!(recovered.profiles[1].enabled, lib.profiles[0].enabled);
        assert_eq!(recovered.sources("test").count(), 0);
        lib.strip_local();
        assert!(lib.expand("engine", args).is_err());
        assert_eq!(lib.sources("test").count(), 0);
        Ok(())
    }
    #[test]
    #[ignore = "disposable mod library"]
    fn two_independent_backups_and_rollback() -> Result<()> {
        ensure!(
            std::env::var("LK_DISPOSABLE").as_deref() == Ok("yes"),
            "Fixture required"
        );
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let home = root.join("Profile");
        fs::create_dir(&home)?;
        let mut db = Library {
            remote: "modfixture".into(),
            bin: "rclone".into(),
            ..Default::default()
        };
        let v = db.vault();
        let mut game = Game {
            title: "Game".into(),
            ..Default::default()
        };
        let mut snaps = vec![];
        for name in ["Terrain", "Vehicles"] {
            let path = root.join(name);
            fs::create_dir(&path)?;
            fs::write(path.join("content"), "old")?;
            game.mod_library
                .add(name.into(), path.clone(), db.remote.clone())?;
            game.mod_library.current().enabled.push(name.into());
            snaps.push(collection::Snapshot::backup(
                &path,
                game.title.clone(),
                Kind::Mod(name.into()),
                &path,
                &v,
            )?);
        }
        let path = root.join("Terrain");
        fs::write(path.join("content"), "new")?;
        snaps.push(collection::Snapshot::backup(
            &path,
            game.title.clone(),
            Kind::Mod("Terrain".into()),
            &path,
            &v,
        )?);
        let old = &snaps[0];
        old.install(&home, &v)?;
        let pin = old.path(&home)?;
        game.mod_library
            .current()
            .pinned
            .insert("Terrain".into(), pin.clone());
        let args = game.mod_library.expand("test", "--dir={mod}")?;
        assert!(args.contains(pin.to_str().unwrap()));
        assert!(args.contains(root.join("Vehicles").to_str().unwrap()));
        assert_eq!(fs::read(pin.join("content"))?, b"old");
        assert_eq!(fs::read(path.join("content"))?, b"new");
        for snap in &snaps {
            snap.verify_remote(&v)?;
            game.sync_assets
                .insert(sync_stage::asset_key(&snap.kind).unwrap(), snap.id()?);
        }
        assert_eq!(game.sync_assets.len(), 2);
        assert_eq!(collection::list(&v)?.len(), 3);
        db.games.push(game);
        let path = home.join("library.json");
        db.save(&path)?;
        assert_eq!(
            Library::load(&path)?.games[0]
                .mod_library
                .expand("test", "--dir={mod}")?,
            args
        );
        Ok(())
    }
}
