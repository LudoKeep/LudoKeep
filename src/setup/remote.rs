//! Let rclone drive its own configuration state machine. The real config is
//! untouched until the encrypted round trip and the recovery export succeed.
use super::*;
use ring::rand::{SecureRandom, SystemRandom};
use std::io::{Read, Seek, Write};
use std::process::Stdio;
use std::time::Instant;

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
pub(super) struct Provider {
    pub name: String,
    pub description: String,
    pub hide: bool,
}
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
pub(super) struct Example {
    pub value: String,
    pub help: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
pub(super) struct Field {
    pub name: String,
    pub help: String,
    pub default_str: String,
    pub required: bool,
    pub is_password: bool,
    pub exclusive: bool,
    #[serde(rename = "Type")]
    pub kind: String,
    #[serde(default)]
    pub examples: Vec<Example>,
}
impl Field {
    pub fn secret(&self) -> bool {
        self.is_password
            || [
                "secret",
                "token",
                "password",
                "private_key",
                "key_pem",
                "api_key",
                "access_key",
                "passphrase",
            ]
            .iter()
            .any(|s| self.name.contains(s))
    }
}
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
pub(super) struct Step {
    pub state: String,
    pub option: Option<Field>,
    pub error: String,
}
pub(super) fn random(n: usize) -> Result<String> {
    let mut buf = vec![0; n];
    SystemRandom::new()
        .fill(&mut buf)
        .map_err(|_| anyhow::anyhow!("Could not generate a secure key."))?;
    Ok(hex::encode(buf))
}
pub(super) struct Session {
    pub v: Vault,
    dir: tempfile::TempDir,
    pub cancel: Arc<AtomicBool>,
}
impl Session {
    pub fn new(mut v: Vault, cancel: Arc<AtomicBool>) -> Result<Self> {
        v.name = format!("ludokeep-{}", random(5)?);
        let dir = tempfile::tempdir()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
        }
        let s = Self { v, dir, cancel };
        fs::File::create_new(s.path())?;
        Ok(s)
    }
    pub fn path(&self) -> PathBuf {
        self.dir.path().join("rclone.conf")
    }
    pub fn source(&self) -> String {
        format!("{}-storage", self.v.name)
    }
    fn command(&self) -> Command {
        let mut c = self.v.cmd();
        c.env("RCLONE_CONFIG", self.path())
            .env_remove("RCLONE_STATE")
            .env_remove("RCLONE_RESULT")
            .env_remove("RCLONE_CONFIG_PASS")
            .env_remove("RCLONE_PASSWORD_COMMAND");
        c
    }
    // An unlinked file avoids pipe deadlock on large provider catalogs. Keep
    // answers and continuation tokens out of argv and diagnostic messages.
    fn run(&self, mut c: Command, args: &[&str], input: Option<&str>) -> Result<Vec<u8>> {
        let mut sink = tempfile::tempfile()?;
        c.stdout(sink.try_clone()?);
        if input.is_some() {
            c.stdin(Stdio::piped());
        }
        let mut child = c
            .args(args)
            .spawn()
            .context("Can't start rclone. Select its executable in rclone settings.")?;
        let start = Instant::now();
        if let Some(mut stdin) = child.stdin.take() {
            if stdin
                .write_all(input.unwrap_or_default().as_bytes())
                .is_err()
            {
                let _ = child.kill();
                let _ = child.wait();
                anyhow::bail!("Could not pass credentials to rclone.");
            }
        }
        loop {
            if let Some(status) = child.try_wait()? {
                if args[0] == "lsf" && status.code() == Some(3) {
                    return Ok(vec![]);
                }
                ensure!(
                    status.success(),
                    "rclone couldn’t complete this step. Check your details and connection, then try again."
                );
                break;
            }
            if self.cancel.load(Ordering::Relaxed) || start.elapsed() > Duration::from_secs(300) {
                let _ = child.kill();
                let _ = child.wait();
                anyhow::bail!("Setup stopped or timed out.");
            }
            std::thread::sleep(Duration::from_millis(35));
        }
        sink.rewind()?;
        let mut out = vec![];
        sink.take(16 * 1024 * 1024).read_to_end(&mut out)?;
        Ok(out)
    }
    pub fn providers(&self) -> Result<Vec<Provider>> {
        let mut list: Vec<Provider> =
            serde_json::from_slice(&self.run(self.command(), &["config", "providers"], None)?)?;
        list.retain(|p| {
            !p.hide && !matches!(p.name.as_str(), "crypt" | "memory" | "http" | "archive")
        });
        list.sort_by_key(|p| {
            (
                !matches!(p.name.as_str(), "local" | "webdav" | "sftp"),
                p.description.to_lowercase(),
            )
        });
        Ok(list)
    }
    pub fn resume_authorized(&self) -> Result<Step> {
        let out = self.run(
            self.command(),
            &["config", "update", &self.source(), "--non-interactive"],
            None,
        )?;
        Ok(serde_json::from_slice(&out)?)
    }
    pub fn begin(&self, kind: &str) -> Result<Step> {
        let out = self.run(
            self.command(),
            &[
                "config",
                "create",
                &self.source(),
                kind,
                "--all",
                "--non-interactive",
            ],
            None,
        )?;
        Ok(serde_json::from_slice(&out)?)
    }
    fn obscure(&self, answer: &str) -> Result<String> {
        let bytes = self.run(self.command(), &["obscure", "-"], Some(answer))?;
        Ok(String::from_utf8(bytes)?.trim().into())
    }
    pub fn answer(&self, q: &Step, answer: &str) -> Result<Step> {
        let field = q.option.as_ref().context("Missing question")?;
        ensure!(!answer.contains(['\r', '\n', '\0']), "Enter a single line.");
        let mut cmd = self.command();
        // --all stores backend option values literally, including password fields.
        let value = if field.is_password && !answer.is_empty() && q.state.starts_with("*all-set,") {
            self.obscure(answer)?
        } else {
            answer.to_owned()
        };
        cmd.env("RCLONE_STATE", &q.state)
            .env("RCLONE_RESULT", value);
        let out = self.run(
            cmd,
            &["config", "update", &self.source(), "--continue", "--all"],
            None,
        )?;
        Ok(serde_json::from_slice(&out)?)
    }

    pub fn test_folder(&self, folder: &str) -> Result<()> {
        ensure!(
            !folder.trim().is_empty()
                && !folder.contains(['\r', '\n', '\0'])
                && folder.trim() == folder,
            "Choose a new folder."
        );
        let target = format!("{}:{}", self.source(), folder);
        let files = self.run(self.command(), &["lsf", "--max-depth", "1", &target], None)?;
        ensure!(
            files.is_empty(),
            "This folder already contains files. Choose an empty folder or reconnect the existing vault."
        );
        let password = self.obscure(&random(32)?)?;
        let salt = self.obscure(&random(32)?)?;
        let mut config = fs::OpenOptions::new().append(true).open(self.path())?;
        writeln!(
            config,
            "\n[{}]\ntype = crypt\nremote = {}\npassword = {}\npassword2 = {}",
            self.v.name, target, password, salt
        )?;
        drop(config);
        let probe = format!("{}:check-{}", self.v.name, random(16)?);
        let content = random(32)?;
        self.run(self.command(), &["rcat", &probe], Some(&content))?;
        let result = self.run(self.command(), &["cat", &probe], None);
        self.run(self.command(), &["deletefile", &probe], None)
            .context("Could not remove the encrypted test file.")?;
        ensure!(
            result? == content.as_bytes(),
            "Encrypted test file didn’t match."
        );
        Ok(())
    }
    pub fn save(&self, kit: &Path, pass: String) -> Result<()> {
        let paths: serde_json::Value = serde_json::from_slice(&self.run(
            self.v.cmd(),
            &["rc", "--loopback", "config/paths"],
            None,
        )?)?;
        let path = Path::new(paths["config"].as_str().context("No config path")?);
        self.save_to(path, kit, pass)
    }
    fn save_to(&self, path: &Path, kit: &Path, pass: String) -> Result<()> {
        let parent = path.parent().context("Choose a writable config file.")?;
        ensure!(path.is_absolute(), "Choose an absolute config path.");
        fs::create_dir_all(parent)?;
        ensure!(kit != path, "Choose a separate file for your recovery kit.");
        key_kit::process(&self.path(), kit, pass, true)?;
        self.publish(path)
    }
    fn publish(&self, path: &Path) -> Result<()> {
        let staged = fs::read(self.path())?;
        let mut sections = std::str::from_utf8(&staged)?
            .lines()
            .map(str::trim)
            .filter(|s| s.starts_with('['))
            .collect::<Vec<_>>();
        sections.sort();
        ensure!(
            sections == [format!("[{}]", self.source()), format!("[{}]", self.v.name)],
            "Unexpected configuration. Original storage unchanged."
        );
        let mut next = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
        if path.try_exists()? {
            ensure!(
                path.symlink_metadata()?.is_file(),
                "Use manual setup for linked or special configuration files."
            );
            let original = fs::read(path)?;
            let text = std::str::from_utf8(&original)?;
            ensure!(
                !text.contains("RCLONE_ENCRYPT_V") && !text.to_lowercase().contains(&self.v.name),
                "Locked or conflicting config. Use manual setup. Your kit is saved."
            );
            next.write_all(&original)?;
            next.write_all(b"\n")?;
            next.write_all(&staged)?;
            next.as_file().sync_all()?;
            ensure!(
                fs::read(path)? == original,
                "Configuration changed during setup. Your kit is saved."
            );
            next.persist(path)?;
        } else {
            next.write_all(&staged)?;
            next.as_file().sync_all()?;
            next.persist_noclobber(path)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn session() -> Result<Session> {
        ensure!(
            std::env::var("LK_DISPOSABLE").as_deref() == Ok("yes"),
            "Run scripts/test-vaults.sh"
        );
        Session::new(
            Vault {
                bin: "rclone".into(),
                name: String::new(),
            },
            Arc::default(),
        )
    }
    #[test]
    #[ignore = "isolated rclone config"]
    fn new_library_roundtrip() -> Result<()> {
        let s = session()?;
        let providers = s.providers()?;
        assert!(providers.iter().any(|p| p.name == "local"));
        assert!(!providers.iter().any(|p| p.name == "memory"));
        let q = s.begin("local")?;
        assert_eq!(q.option.as_ref().unwrap().kind, "bool");
        assert!(s.answer(&q, "false")?.option.is_none());
        let dest = tempfile::tempdir()?;
        let path = dest.path().to_str().unwrap();
        fs::write(dest.path().join("existing"), "keep")?;
        assert!(s.test_folder(path).is_err());
        fs::remove_file(dest.path().join("existing"))?;
        s.test_folder(path)?;
        assert_eq!(fs::read_dir(path)?.count(), 0);
        let output = tempfile::tempdir()?;
        let config = output.path().join("existing.conf");
        fs::write(&config, "RCLONE_ENCRYPT_V0:\n")?;
        assert!(s.publish(&config).is_err());
        fs::write(&config, "[keep]\ntype = local\n")?;
        let kit = output.path().join("recovery.age");
        let pass = "fixture-only passphrase";
        s.save_to(&config, &kit, pass.into())?;
        let recovered = output.path().join("recovered.conf");
        key_kit::process(&kit, &recovered, pass.into(), false)?;
        assert!(fs::read(&recovered)? == fs::read(s.path())?);
        let text = fs::read_to_string(&config)?;
        assert!(text.starts_with("[keep]\ntype = local\n"));
        assert!(text.contains("password2 = "));
        assert!(s.publish(&config).is_err());
        let mut cmd = s.command();
        cmd.env("RCLONE_CONFIG", &config);
        s.run(cmd, &["lsf", &format!("{}:", s.v.name)], None)?;
        Ok(())
    }
    #[test]
    #[ignore = "isolated rclone config"]
    fn authentication_steps() -> Result<()> {
        let s = session()?;
        let mut step = s.begin("ftp")?;
        for value in ["localhost", "user", "21", "not-a-real-password"] {
            step = s.answer(&step, value)?;
        }
        assert!(!fs::read_to_string(s.path())?.contains("not-a-real-password"));
        for kind in ["drive", "dropbox", "onedrive"] {
            let s = session()?;
            let mut q = s.begin(kind)?;
            for _ in 0..12 {
                let f = q.option.as_ref().unwrap();
                if f.name == "config_is_local" {
                    break;
                }
                let answer = if f.name == "client_id" {
                    "example-client"
                } else {
                    &f.default_str
                };
                q = s.answer(&q, answer)?;
            }
            assert_eq!(q.option.unwrap().name, "config_is_local");
        }
        Ok(())
    }
}
