use super::*;

#[cfg(target_os = "macos")]
#[cfg(not(test))]
pub fn pick() -> Option<PathBuf> {
    use objc2_app_kit::NSOpenPanel;
    use objc2_foundation::NSString;
    let panel = NSOpenPanel::openPanel(objc2::MainThreadMarker::new()?);
    panel.setCanChooseDirectories(true);
    panel.setCanChooseFiles(true);
    panel.setAllowsMultipleSelection(false);
    panel.setTreatsFilePackagesAsDirectories(false);
    panel.setPrompt(Some(&NSString::from_str("Import")));
    panel.setMessage(Some(&NSString::from_str("Choose an engine app, disk image, executable or dedicated folder. Folders include all files, including hidden files.")));
    if panel.runModal() != 1 {
        return None;
    } // NSModalResponseOK
    panel.URL()?.to_file_path()
}

pub struct Choices {
    pub root: PathBuf,
    pub entries: Vec<PathBuf>,
}

fn candidate(p: &Path, foreign: bool) -> bool {
    use std::io::Read;
    let Ok(exe) = arch::executable(p) else {
        return false;
    };
    let Ok(target) = arch::probe(&exe) else {
        return false;
    };
    if !foreign && !arch::native(&target) {
        return false;
    }
    #[cfg(unix)]
    if !target.starts_with("windows-") {
        use std::os::unix::fs::PermissionsExt;
        if !exe
            .metadata()
            .is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
        {
            return false;
        }
    }
    let mut magic = [0; 2];
    fs::File::open(exe)
        .and_then(|mut f| f.read_exact(&mut magic))
        .is_ok()
        && &magic != b"#!"
}

pub fn entries(root: &Path, foreign: bool) -> Result<Vec<PathBuf>> {
    let is_app = |p: &Path| {
        p.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
    };
    if root.is_file() || is_app(root) {
        return Ok(vec![root.into()]);
    }
    ensure!(root.is_dir(), "Select an engine file or folder.");
    let mut result = Vec::new();
    let mut dirs = vec![(root.to_owned(), 0)];
    let mut count = 0;
    while let Some((dir, depth)) = dirs.pop() {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            count += 1;
            ensure!(count <= 20000, "Select a smaller, dedicated engine folder.");
            let ty = entry.file_type()?;
            let p = entry.path();
            if ty.is_dir() && !is_app(&p) {
                if depth < 5 {
                    dirs.push((p, depth + 1));
                }
            } else if (ty.is_dir() || ty.is_file()) && candidate(&p, foreign) {
                result.push(p);
            }
        }
    }
    ensure!(
        !result.is_empty(),
        "No supported executable found. Choose the engine folder or check Show non-native engines under Advanced."
    );
    result.sort();
    Ok(result)
}

// Some system file pickers cannot select both files and directories in one view.
#[cfg(not(target_os = "macos"))]
#[derive(Default)]
pub struct Browser {
    folder: PathBuf,
    items: Vec<PathBuf>,
    error: String,
}
#[cfg(not(target_os = "macos"))]
impl Browser {
    pub fn open(&mut self, path: PathBuf) {
        self.folder = path;
        self.items.clear();
        self.error.clear();
        match fs::read_dir(&self.folder) {
            Ok(files) => {
                self.items = files.flatten().map(|f| f.path()).collect();
                self.items.sort();
            }
            Err(e) => self.error = e.to_string(),
        }
    }
    pub fn show(&mut self, ui: &mut Ui) -> Option<PathBuf> {
        let mut next = None;
        let mut selected = None;
        ui.horizontal_wrapped(|ui| {
            if ui.button("Up").clicked() {
                next = self.folder.parent().map(Path::to_path_buf);
            }
            if ui.button("Browse…").clicked() {
                next = rfd::FileDialog::new().pick_folder();
            }
            if ui.button("Use this folder").clicked() {
                selected = Some(self.folder.clone());
            }
        });
        ui.label(self.folder.display().to_string());
        ui.label("Folders include all files, including hidden files.");
        if !self.error.is_empty() {
            ui.label(&self.error);
        }
        ScrollArea::vertical()
            .id_salt("package-files")
            .max_height(215.)
            .show(ui, |ui| {
                for p in &self.items {
                    let name = p.file_name().unwrap_or_default().to_string_lossy();
                    if p.is_dir() {
                        if ui.selectable_label(false, format!("▸  {name}")).clicked() {
                            next = Some(p.clone());
                        }
                    } else if ui.selectable_label(false, name).clicked() {
                        selected = Some(p.clone());
                    }
                }
            });
        if let Some(dir) = next {
            self.open(dir);
        }
        selected
    }
}

#[cfg(all(test, target_os = "macos"))]
thread_local! {
    pub(crate) static PICK_RESULT: std::cell::Cell<Option<Option<PathBuf>>> = const {std::cell::Cell::new(None)};
}

#[cfg(all(test, target_os = "macos"))]
pub fn pick() -> Option<PathBuf> {
    PICK_RESULT.take().expect("unexpected engine picker")
}
