use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

#[derive(Clone, Debug, PartialEq)]
pub struct Backup {
    pub title: String,
    pub hash: String,
    pub kind: String,
}
impl Backup {
    pub fn parse(key: &str) -> Option<Self> {
        let (title, file) = key.split_once('/')?;
        let (hash, kind) = file.split_once('.')?;
        if title.is_empty()
            || title.len() > 80
            || !title
                .chars()
                .all(|c| c.is_alphanumeric() || " -_()".contains(c))
            || hash.len() != 64
            || !hash.bytes().all(|b| b.is_ascii_hexdigit())
            || !["zip", "dmg", "7z", "tar", "gz", "zst", "iso"].contains(&kind)
        {
            return None;
        }
        Some(Self {
            title: title.into(),
            hash: hash.into(),
            kind: kind.into(),
        })
    }
    fn key(&self) -> String {
        format!("{}/{}.{}", self.title, self.hash, self.kind)
    }
}
pub(crate) fn digest(mut reader: impl Read) -> Result<String> {
    let mut hasher = Sha256::new();
    io::copy(&mut reader, &mut hasher)?;
    Ok(format!("{:x}", hasher.finalize()))
}
#[derive(Clone)]
pub struct Vault {
    pub bin: PathBuf,
    pub name: String,
}
#[derive(Clone, serde::Deserialize, Debug)]
pub struct Remote {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
}
impl Remote {
    pub fn allowed(&self) -> bool {
        self.kind == "crypt"
            && !self.name.is_empty()
            && !self.name.starts_with('-')
            && self
                .name
                .chars()
                .all(|c| c.is_alphanumeric() || " _-.".contains(c))
            && !(cfg!(windows) && self.name.len() == 1)
    }
}
impl Vault {
    pub fn discover(&self) -> Result<Vec<Remote>> {
        let mut remotes: Vec<Remote> = serde_json::from_str(&self.run(&["listremotes", "--json"])?)
            .context("Cannot read the rclone remote list.")?;
        remotes.sort_by_key(|r| (!r.allowed(), r.name.to_lowercase()));
        Ok(remotes)
    }

    pub(crate) fn cmd(&self) -> Command {
        let mut c = Command::new(&self.bin);
        c.stdin(Stdio::null()).stderr(Stdio::null()).args([
            "--ask-password=false",
            "--contimeout",
            "10s",
            "--timeout",
            "45s",
            "--retries",
            "2",
        ]);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            c.creation_flags(0x08000000);
        }
        c
    }
    pub(crate) fn run(&self, args: &[&str]) -> Result<String> {
        let out = crate::traffic::output(&mut self.cmd(), args)
            .context("Cannot start rclone. Choose its executable under Storage.")?;
        if args.first() == Some(&"lsf") && out.status.code() == Some(3) {
            return Ok(String::new());
        }
        ensure!(
            out.status.success(),
            "rclone failed. Check the remote, connection and rclone configuration."
        );
        Ok(String::from_utf8(out.stdout)?)
    }
    pub(crate) fn root(&self) -> Result<String> {
        ensure!(
            self.discover()?
                .iter()
                .any(|r| r.name == self.name && r.allowed()),
            "Choose an existing crypt remote. Unencrypted destinations are disabled."
        );
        Ok(format!("{}:LudoKeep/v1", self.name))
    }
    pub fn list(&self) -> Result<Vec<Backup>> {
        let root = self.root()?;
        let files = self.run(&[
            "lsf",
            "--recursive",
            "--files-only",
            "--max-depth",
            "2",
            &root,
        ])?;
        Ok(files.lines().filter_map(Backup::parse).collect())
    }
    pub fn upload(&self, title: &str, path: &Path) -> Result<Backup> {
        self.upload_progress(title, path, |_| Ok(()))
    }
    pub fn upload_progress(
        &self,
        title: &str,
        path: &Path,
        mut report: impl FnMut(&'static str) -> Result<()>,
    ) -> Result<Backup> {
        let root = self.root()?;
        report("Hashing archive")?;
        ensure!(
            path.is_absolute() && path.is_file(),
            "Choose a local archive."
        );
        let title: String = title
            .chars()
            .map(|c| {
                if c.is_alphanumeric() || " -_()".contains(c) {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let hash = digest(File::open(path)?)?;
        let b = Backup::parse(&format!("{}/{}.{}", title.trim(), hash, ext))
            .context("Use a shorter title and a ZIP, DMG, 7z, tar, gz, zst or ISO file.")?;
        let dest = format!("{}/{}", root, b.key());
        report("Uploading archive")?;
        crate::traffic::progress("Uploading archive", 0, path.metadata()?.len());
        self.run(&[
            "copyto",
            "--immutable",
            "--drive-chunk-size",
            "64M",
            path.to_str().context("Path must be UTF-8")?,
            &dest,
        ])?;
        report("Verifying archive")?;
        crate::traffic::progress("Verifying archive", 0, path.metadata()?.len());
        // Read the encrypted copy back through crypt, without creating another disk copy.
        let mut p = self
            .cmd()
            .args(["cat", &dest])
            .stdout(Stdio::piped())
            .spawn()?;
        let result = digest(crate::traffic::Download(p.stdout.take().unwrap()));
        ensure!(
            p.wait()?.success() && result? == hash,
            "Backup verification failed. Keep the original."
        );
        Ok(b)
    }
    pub fn restore(&self, b: &Backup, path: &Path) -> Result<()> {
        let root = self.root()?;
        ensure!(
            Backup::parse(&b.key()).as_ref() == Some(b),
            "Invalid archive"
        );
        ensure!(
            path.is_absolute() && !path.exists(),
            "Choose a new file. Existing files are protected."
        );
        let temp = tempfile::NamedTempFile::new_in(path.parent().context("Invalid destination")?)?;
        crate::traffic::progress("Downloading archive", 0, 0);
        let mut child = self
            .cmd()
            .args(["cat", &format!("{}/{}", root, b.key())])
            .stdout(Stdio::piped())
            .spawn()?;
        let result = std::io::copy(
            &mut crate::traffic::Download(child.stdout.take().unwrap()),
            &mut temp.reopen()?,
        );
        let status = child.wait()?;
        result?;
        ensure!(
            status.success() && digest(temp.reopen()?)? == b.hash,
            "Could not verify the restored file."
        );
        temp.as_file().sync_all()?;
        temp.persist_noclobber(path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn paths() {
        let h = "a".repeat(64);
        for k in [
            format!("../{h}.zip"),
            format!("demo/{h}.exe"),
            format!("A/B/{h}.zip"),
            "name/123.gz".into(),
        ] {
            assert!(Backup::parse(&k).is_none())
        }
        assert!(Backup::parse(&format!("Café/{h}.zip")).is_some());
    }
    #[test]
    #[ignore = "requires isolated rclone fixture"]
    fn roundtrip() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let from = tmp.path().join("a.zip");
        let out = tmp.path().join("b.zip");
        std::fs::write(&from, b"private fixture")?;
        let mut v = Vault {
            bin: "rclone".into(),
            name: "plain".into(),
        };
        let remotes = v.discover()?;
        assert_eq!(
            remotes
                .iter()
                .map(|r| (r.name.as_str(), r.allowed()))
                .collect::<Vec<_>>(),
            vec![
                ("assetfixture", true),
                ("compressedfixture", true),
                ("configfixture", true),
                ("datafixture", true),
                ("healthfixture", true),
                ("installfixture", true),
                ("integrityfixture", true),
                ("inventoryfixture", true),
                ("isofixture", true),
                ("journalfixture", true),
                ("livefixture", true),
                ("migrationfixture", true),
                ("modfixture", true),
                ("nativefixture", true),
                ("primaryfixture", true),
                ("rangefixture", true),
                ("replicafixture", true),
                ("scanfixture", true),
                ("secondcrypt", true),
                ("separatefixture", true),
                ("testcrypt", true),
                ("versionfixture", true),
                ("wirefixture", true),
                ("plain", false)
            ]
        );
        assert!(v.upload("Fixture", &from).is_err());
        v.name = "testcrypt".into();
        let b = v.upload("Fixture", &from)?;
        assert!(v.list()?.contains(&b));
        v.restore(&b, &out)?;
        assert_eq!(std::fs::read(&out)?, b"private fixture");
        assert!(v.restore(&b, &out).is_err());
        Ok(())
    }
}
