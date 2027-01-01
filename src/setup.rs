//! One worker owns the disposable config through every rclone follow-up.
use super::*;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
mod remote;
use remote::{Provider, Session, Step};
mod oauth;
mod providers;

enum Page {
    Loading(&'static str),
    Providers(Vec<Provider>),
    Question(Arc<Step>),
    Folder,
    Kit,
    Retry(String),
    Failure(String),
    Saved(String),
}
enum Reply {
    Choose(String, bool),
    Answer(String),
    Export(PathBuf, String),
}
pub(crate) struct Wizard {
    page: Page,
    provider: String,
    filter: String,
    value: String,
    repeat: String,
    custom: bool,
    rx: mpsc::Receiver<Page>,
    tx: mpsc::Sender<Reply>,
    cancel: Arc<AtomicBool>,
}
impl Drop for Wizard {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}
struct Worker {
    s: Session,
    tx: mpsc::Sender<Page>,
    rx: mpsc::Receiver<Reply>,
}
impl Worker {
    fn ask(&self, page: Page) -> Result<Reply> {
        self.tx.send(page).map_err(|_| anyhow::anyhow!("Closed"))?;
        Ok(self.rx.recv()?)
    }
    fn run(&self) -> Result<()> {
        let s = &self.s;
        let Reply::Choose(kind, custom) = self.ask(Page::Providers(s.providers()?))? else {
            anyhow::bail!("Select storage")
        };
        let client = oauth::client(&kind).filter(|_| !custom);
        let mut step = if let Some(id) = client {
            oauth::start(s, &kind, id)?
        } else {
            s.begin(&kind)?
        };
        while let Some(field) = &step.option {
            let auto = if client.is_some() && field.name == "config_refresh_token" {
                Some("false")
            } else if !custom
                && kind == "local"
                && field.name == "config_fs_advanced"
                && step.error.is_empty()
            {
                Some("false")
            } else if !custom
                && matches!(kind.as_str(), "dropbox" | "onedrive")
                && matches!(
                    field.name.as_str(),
                    "client_id" | "client_secret" | "region" | "tenant" | "config_fs_advanced"
                )
                && step.error.is_empty()
            {
                Some(field.default_str.as_str())
            } else {
                None
            };
            if let Some(value) = auto {
                step = s.answer(&step, value)?;
                continue;
            }
            let current = Arc::new(step);
            self.tx
                .send(Page::Question(current.clone()))
                .map_err(|_| anyhow::anyhow!("Closed"))?;
            let Reply::Answer(value) = self.rx.recv()? else {
                anyhow::bail!("Missing answer")
            };
            step = s.answer(&current, &value)?;
        }
        ensure!(
            step.state.is_empty() && step.error.is_empty(),
            "Provider setup incomplete. Please reconnect."
        );
        let config = fs::read(s.path())?;
        loop {
            let Reply::Answer(folder) = self.ask(Page::Folder)? else {
                anyhow::bail!("Choose a folder")
            };
            if let Err(e) = s.test_folder(&folder) {
                fs::write(s.path(), &config)?;
                self.tx
                    .send(Page::Retry(e.to_string()))
                    .map_err(|_| anyhow::anyhow!("Closed"))?;
                let _ = self.rx.recv()?;
            } else {
                break;
            }
        }
        let Reply::Export(kit, pass) = self.ask(Page::Kit)? else {
            anyhow::bail!("Choose a recovery file")
        };
        s.save(&kit, pass)?;
        self.tx
            .send(Page::Saved(s.v.name.clone()))
            .map_err(|_| anyhow::anyhow!("Closed"))?;
        Ok(())
    }
}
impl Wizard {
    fn new(v: Vault) -> Self {
        let (tx, rx) = mpsc::channel();
        let (send, receive) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        std::thread::spawn(move || {
            let result = Session::new(v, flag).and_then(|s| {
                Worker {
                    s,
                    tx: send.clone(),
                    rx,
                }
                .run()
            });
            if let Err(e) = result {
                let _ = send.send(Page::Failure(e.to_string()));
            }
        });
        Self {
            page: Page::Loading("Finding providers…"),
            provider: String::new(),
            filter: String::new(),
            value: String::new(),
            repeat: String::new(),
            custom: false,
            rx: receive,
            tx,
            cancel,
        }
    }
    fn show(&mut self, ui: &mut Ui, busy: bool) -> Action {
        if let Ok(page) = self.rx.try_recv() {
            self.value = match &page {
                Page::Question(q)
                    if self.provider == "drive" && q.option.as_ref().unwrap().name == "scope" =>
                {
                    "drive.file".into()
                }
                Page::Question(q) => q.option.as_ref().unwrap().default_str.clone(),
                Page::Folder if self.provider != "local" => "LudoKeep".into(),
                _ => String::new(),
            };
            self.page = page;
        }
        let mut action = Action::None;
        let mut next = None;
        let mut wait = "Connecting…";
        let saving = matches!(self.page, Page::Loading("Saving your library…"));
        ui.set_width((ui.ctx().screen_rect().width() - 88.).clamp(280., 506.));
        let height = (ui.ctx().screen_rect().height() - 180.).clamp(140., 550.);
        ui.set_max_height(height + 65.);
        ui.horizontal(|ui| {
            let label = match self.provider.as_str() {
                "drive" => "Google Drive",
                "local" => "Local folder",
                "onedrive" => "OneDrive",
                "dropbox" => "Dropbox",
                "s3" => "S3",
                "" => "Storage",
                v => v,
            };
            ui.label(
                RichText::new(format!("LudoKeep   /   {label}"))
                    .color(LIME)
                    .strong(),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if !saving && !matches!(self.page, Page::Saved(_)) && ui.button("Cancel").clicked()
                {
                    action = Action::Close;
                }
            });
        });
        ui.add_space(6.);
        let key = match &self.page {
            Page::Question(q) => q.state.as_str(),
            _ => "",
        };
        let scroll = ScrollArea::vertical()
            .id_salt(("setup", &self.provider, key))
            .max_height(height)
            .auto_shrink([false, !matches!(self.page, Page::Providers(_))]);
        let mut body = |ui: &mut Ui| match &self.page {
            Page::Loading(msg) => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(*msg);
                });
                ui.ctx().request_repaint_after(Duration::from_millis(80));
            }
            Page::Providers(list) => {
                if let Some(kind) = providers::picker(ui, list, &mut self.filter, &mut self.custom)
                {
                    self.provider = kind.clone();
                    if !self.custom && oauth::client(&kind).is_some() {
                        wait = "Finish signing in through your browser…";
                    }
                    next = Some(Reply::Choose(kind, self.custom));
                }
            }
            Page::Question(q) => {
                let field = q.option.as_ref().unwrap();
                let browser = field.name == "config_is_local";
                let require = field.required
                    || (!self.custom
                        && self.provider == "drive"
                        && matches!(field.name.as_str(), "client_id" | "client_secret" | "scope"));
                let title = match field.name.as_str() {
                    "config_is_local" => "Sign in".to_string(),
                    "config_fs_advanced" => "Change advanced settings?".to_string(),
                    "client_id" => "Client ID".to_string(),
                    "client_secret" => "Client secret".to_string(),
                    "pass" => "Password".to_string(),
                    _ => {
                        let mut title = field.name.trim_start_matches("config_").replace('_', " ");
                        if let Some(first) = title.get_mut(..1) {
                            first.make_ascii_uppercase();
                        }
                        title
                    }
                };
                ui.heading(title);
                if !q.error.is_empty() {
                    ui.colored_label(Color32::LIGHT_RED, &q.error);
                }
                if self.provider == "drive" && field.name == "client_id" {
                    ui.label("Create a Desktop OAuth client in Google Cloud and paste its ID here. Keep the secret for the next step.");
                    ui.hyperlink_to(
                        "Google Drive setup guide ↗",
                        "https://github.com/LudoKeep/LudoKeep/blob/main/GOOGLE-DRIVE.md",
                    );
                } else if self.provider == "drive" && field.name == "scope" {
                    ui.label("For a new library, keep drive.file so LudoKeep only has access to files created or shared with this app.");
                } else if browser {
                    ui.label(
                        "Open your browser to authorize access. Return here when you’re done.",
                    );
                } else {
                    ui.label(field.help.trim());
                }
                if field.kind == "bool" {
                    ui.horizontal(|ui| {
                        ui.selectable_value(
                            &mut self.value,
                            "true".into(),
                            if browser { "This computer" } else { "Yes" },
                        );
                        ui.selectable_value(
                            &mut self.value,
                            "false".into(),
                            if browser { "Another device" } else { "No" },
                        );
                    });
                } else {
                    if !field.examples.is_empty() {
                        ComboBox::from_id_salt(&field.name)
                            .width(ui.available_width() - 12.)
                            .selected_text(if self.value.is_empty() {
                                "Choose an option"
                            } else {
                                &self.value
                            })
                            .show_ui(ui, |ui| {
                                for ex in &field.examples {
                                    ui.selectable_value(
                                        &mut self.value,
                                        ex.value.clone(),
                                        format!(
                                            "{}   {}",
                                            ex.value,
                                            ex.help.lines().next().unwrap_or_default()
                                        ),
                                    );
                                }
                            });
                    }
                    if !field.exclusive {
                        ui.add(
                            TextEdit::singleline(&mut self.value)
                                .id_salt(&field.name)
                                .password(field.secret())
                                .desired_width(f32::INFINITY)
                                .hint_text(if require { "Required" } else { "Optional" }),
                        );
                    }
                }
                let login = browser && self.value == "true";
                let valid = (!require || !self.value.trim().is_empty())
                    && (!field.exclusive
                        || field.examples.iter().any(|x| x.value == self.value)
                        || self.value == field.default_str);
                if ui
                    .add_enabled(
                        valid,
                        cinema::primary(if login { "Open browser" } else { "Continue" }),
                    )
                    .clicked()
                {
                    if login {
                        wait = "Finish signing in through your browser…";
                    }
                    next = Some(Reply::Answer(std::mem::take(&mut self.value)));
                }
            }
            Page::Folder => {
                ui.heading("Choose an empty folder");
                ui.label("LudoKeep encrypts files and names before upload. We’ll write, read and remove a small encrypted test file.");
                let local = self.provider == "local";
                if local
                    && ui.button("Choose folder…").clicked()
                    && let Some(p) = rfd::FileDialog::new().pick_folder()
                {
                    self.value = p.display().to_string();
                }
                if self.provider == "s3" {
                    ui.label("Include your bucket name, e.g. my-bucket/LudoKeep.");
                }
                ui.add(
                    TextEdit::singleline(&mut self.value)
                        .desired_width(f32::INFINITY)
                        .hint_text("Folder path"),
                );
                if ui
                    .add_enabled(
                        !self.value.trim().is_empty()
                            && (!local || Path::new(&self.value).is_absolute()),
                        cinema::primary("Test encrypted storage"),
                    )
                    .clicked()
                {
                    next = Some(Reply::Answer(self.value.clone()));
                    wait = "Testing encrypted storage…";
                }
            }
            Page::Kit => {
                ui.heading("Save your recovery kit");
                ui.label("Storage test passed. This encrypted file holds the new connection and encryption keys. Keep it offline and store its passphrase separately.");
                for (value, label) in [
                    (&mut self.value, "Unique passphrase · 14+ characters"),
                    (&mut self.repeat, "Repeat passphrase"),
                ] {
                    ui.add(
                        TextEdit::singleline(value)
                            .password(true)
                            .hint_text(label)
                            .desired_width(f32::INFINITY),
                    );
                }
                if ui
                    .add_enabled(
                        !busy && self.value.chars().count() >= 14 && self.value == self.repeat,
                        cinema::primary("Save kit and connect…"),
                    )
                    .clicked()
                    && let Some(p) = rfd::FileDialog::new()
                        .set_file_name("LudoKeep-recovery.age")
                        .save_file()
                {
                    next = Some(Reply::Export(p, std::mem::take(&mut self.value)));
                    self.repeat.clear();
                    wait = "Saving your library…";
                }
            }
            Page::Retry(msg) => {
                ui.label(msg);
                if ui.button("Try another folder").clicked() {
                    next = Some(Reply::Answer(String::new()));
                }
            }
            Page::Failure(msg) => {
                ui.heading("Couldn’t finish setup");
                ui.label(msg);
                if ui.button("Start over").clicked() {
                    action = Action::Restart;
                }
            }
            Page::Saved(name) => {
                ui.label("Connecting your encrypted library…");
                if !busy {
                    action = Action::Done(name.clone());
                }
            }
        };
        scroll.show(ui, &mut body);
        if matches!(self.page, Page::Question(_) | Page::Folder)
            && ui.small_button("Choose another provider").clicked()
        {
            action = Action::Restart;
        }
        if let Some(r) = next {
            if self.tx.send(r).is_ok() {
                self.page = Page::Loading(wait);
            } else {
                action = Action::Restart;
            }
            ui.ctx().request_repaint();
        }
        action
    }
}
enum Action {
    None,
    Close,
    Restart,
    Done(String),
}
impl App {
    pub(crate) fn setup_button(&mut self, ui: &mut Ui) {
        if ui
            .add_enabled(
                self.pending.is_none() && !self.importing(),
                cinema::primary("Connect new storage"),
            )
            .clicked()
        {
            self.setup = Some(Wizard::new(self.db.vault()));
        }
    }
    pub(crate) fn setup_dialog(&mut self, ctx: &Context) {
        let busy = self.pending.is_some() || self.importing();
        let Some(w) = self.setup.as_mut() else { return };
        match cinema::popup("connect-storage")
            .show(ctx, |ui| w.show(ui, busy))
            .inner
        {
            Action::Close => self.setup = None,
            Action::Restart => self.setup = Some(Wizard::new(self.db.vault())),
            Action::Done(name) => {
                self.setup = None;
                self.remotes.push(vault::Remote {
                    name: name.clone(),
                    kind: "crypt".into(),
                });
                self.connect_library(name);
            }
            Action::None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "isolated rclone config"]
    fn cancel_after_encrypted_test_preserves_config() -> Result<()> {
        ensure!(
            std::env::var("LK_DISPOSABLE").as_deref() == Ok("yes"),
            "Disposable config required"
        );
        let dest = tempfile::tempdir()?;
        let live = PathBuf::from(std::env::var("RCLONE_CONFIG")?);
        let original = fs::read(&live)?;
        let wizard = Wizard::new(Vault {
            bin: "rclone".into(),
            name: String::new(),
        });
        let receive = || wizard.rx.recv_timeout(Duration::from_secs(20));
        assert!(matches!(receive()?, Page::Providers(_)));
        assert!(wizard.tx.send(Reply::Choose("local".into(), false)).is_ok());
        assert!(matches!(receive()?, Page::Folder));
        assert!(
            wizard
                .tx
                .send(Reply::Answer(dest.path().display().to_string()))
                .is_ok()
        );
        assert!(matches!(receive()?, Page::Kit));
        drop(wizard);
        assert!(fs::read(&live)? == original);
        assert_eq!(fs::read_dir(dest.path())?.count(), 0);
        Ok(())
    }
}
