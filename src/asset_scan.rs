//! Background backups only read an enrolled local scope. The queue stores a
//! fingerprint of the reviewed names, entry and block bytes, never credentials.
use super::*;
use collection::{BLOCK, FileInfo, Kind, Snapshot};
use collection_ui::Source;
use sha2::{Digest, Sha256};
use std::io::Read;

const QUIET: Duration = Duration::from_secs(10);

pub(crate) fn check_root(path: &Path) -> Result<()> {
    ensure!(
        path.is_absolute()
            && !path
                .components()
                .any(|part| matches!(part, std::path::Component::ParentDir)),
        "Invalid asset path"
    );
    for part in path.ancestors() {
        #[cfg(target_os = "macos")]
        if part == Path::new("/var") || part == Path::new("/tmp") {
            // macOS system aliases used by native pickers and temporary storage.
            continue;
        }
        ensure!(
            !part.symlink_metadata()?.is_symlink(),
            "Review linked asset path"
        );
    }
    Ok(())
}

pub(crate) fn matches(s: &Source, previous: &Snapshot) -> Result<bool> {
    check_root(&s.path)?;
    ensure!(previous.kind == s.kind, "Backup type changed");
    previous.source_matches(&s.path, &s.entry)
}

fn restricted(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.starts_with('.')
        || name.ends_with('~')
        || matches!(
            name.as_str(),
            "cache"
                | "caches"
                | "shadercache"
                | "logs"
                | "temp"
                | "tmp"
                | "rclone.conf"
                | "id_rsa"
                | "id_ed25519"
                | "id_dsa"
                | "id_ecdsa"
                | "cookies"
                | "login data"
        )
        || name.split(['.', '_', '-', ' ']).any(|p| {
            matches!(
                p,
                "secret"
                    | "secrets"
                    | "credential"
                    | "credentials"
                    | "password"
                    | "passwords"
                    | "token"
                    | "tokens"
                    | "apikey"
                    | "keyring"
                    | "cookies"
            )
        })
        || name.rsplit_once('.').is_some_and(|(_, ext)| {
            matches!(
                ext,
                "key"
                    | "pem"
                    | "p12"
                    | "pfx"
                    | "pk8"
                    | "keychain"
                    | "keychain-db"
                    | "kdbx"
                    | "env"
                    | "tmp"
                    | "temp"
                    | "log"
                    | "cache"
                    | "part"
                    | "crdownload"
                    | "dmp"
                    | "swp"
            )
        })
}

fn review(parent: &Path, files: &[FileInfo]) -> Result<()> {
    for f in files {
        // Inventory visits every directory separately, including the root.
        let name = f.path.rsplit('/').next().unwrap();
        ensure!(
            !restricted(name),
            "Review hidden, private or temporary item · {}",
            f.path
        );
        let meta = parent.join(&f.path).symlink_metadata()?;
        #[cfg(target_os = "macos")]
        {
            use std::os::macos::fs::MetadataExt;
            const UF_HIDDEN: u32 = 0x8000;
            ensure!(
                meta.st_flags() & UF_HIDDEN == 0,
                "Review hidden item · {}",
                f.path
            );
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            const HIDDEN_OR_SYSTEM: u32 = 0x06;
            ensure!(
                meta.file_attributes() & HIDDEN_OR_SYSTEM == 0,
                "Review hidden item · {}",
                f.path
            );
        }
        if f.dir || f.link.is_some() {
            continue;
        }
        ensure!(meta.is_file() && meta.len() == f.size, "Source changed");
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            ensure!(meta.nlink() == 1, "Review linked file · {}", f.path);
        }
        ensure!(
            meta.modified()?.elapsed().is_ok_and(|age| age >= QUIET),
            "Waiting for files to settle"
        );
    }
    Ok(())
}

pub(crate) fn inspect(s: &Source, home: &Path, previous: Option<&Snapshot>) -> Result<String> {
    check_root(&s.path)?;
    s.check(home)?;
    let parent = s.path.parent().context("Missing source parent")?;
    let files = collection::inventory(&s.path)?;
    ensure!(
        files
            .iter()
            .any(|f| parent.join(&f.path) == s.entry && f.link.is_none()),
        "Entry outside backup scope"
    );
    if let Some(prior) = previous {
        prior.validate()?;
        ensure!(prior.kind == s.kind, "Backup type changed");
        // Deletions can also mean an incomplete update or a disconnected subfolder.
        ensure!(
            files.len() == prior.files().len()
                && files
                    .iter()
                    .zip(prior.files())
                    .all(|(a, b)| a.path == b.path && a.dir == b.dir && a.link == b.link),
            "Files added, removed or renamed. Review the folder and back it up manually."
        );
    } else {
        ensure!(
            matches!(
                s.kind,
                Kind::Art
                    | Kind::Cover
                    | Kind::Engine(_)
                    | Kind::Runtime(_)
                    | Kind::Mods
                    | Kind::Mod(_)
            ),
            "First backup needs approval"
        );
    }
    review(parent, &files)?;
    if s.primary() {
        ensure!(
            (files[0].dir
                || (s.kind == Kind::Data
                    && crate::engines::disc(&s.path)
                    && files.len() == 1
                    && files[0].size > 0))
                && s.entry == s.path,
            "Choose the original folder or disc image"
        );
        for f in &files {
            let name = f.path.rsplit('/').next().unwrap().to_ascii_lowercase();
            ensure!(
                f.link.is_none()
                    && !matches!(
                        name.as_str(),
                        "save"
                            | "saves"
                            | "savegames"
                            | "userdata"
                            | "profiles"
                            | "screenshots"
                            | "saved games"
                    )
                    && !name.starts_with("gtavcsf")
                    && !name.starts_with("gtasasf")
                    && !name.ends_with(".sav")
                    && !name.ends_with(".save"),
                "Review possible personal files or links · {}",
                f.path
            );
        }
    }
    if matches!(s.kind, Kind::Art | Kind::Cover) {
        ensure!(
            files.len() == 1 && !files[0].dir && files[0].size <= 64 * 1024 * 1024,
            "Choose one artwork file up to 64 MiB"
        );
        let mut header = Vec::new();
        fs::File::open(&s.path)?.take(32).read_to_end(&mut header)?;
        ensure!(
            matches!(
                image::guess_format(&header),
                Ok(image::ImageFormat::Png | image::ImageFormat::Jpeg | image::ImageFormat::WebP)
            ),
            "Unsupported artwork format"
        );
    }
    ensure!(!s.kind.is_mod() || files[0].dir, "Select a mods folder");
    let (id, _) = fingerprint(&s.path, &s.entry, &files, BLOCK)?;
    ensure!(
        collection::inventory(&s.path)? == files,
        "Source changed during scan"
    );
    review(parent, &files)?;
    Ok(id)
}

// Match the packer's cross-file block boundaries. Keep only digests in RAM.
pub(crate) fn fingerprint(
    source: &Path,
    entry: &Path,
    files: &[FileInfo],
    block_size: usize,
) -> Result<(String, Vec<String>)> {
    ensure!((1..=BLOCK).contains(&block_size), "Invalid block size");
    check_root(source)?;
    let parent = source.parent().context("Missing source parent")?;
    let mut blocks = Vec::new();
    let mut hash = Sha256::new();
    let mut used = 0;
    for f in files.iter().filter(|f| !f.dir && f.link.is_none()) {
        let path = parent.join(&f.path);
        ensure!(path.symlink_metadata()?.is_file(), "Source changed");
        let mut file = fs::File::open(path)?;
        let mut remaining = f.size;
        while remaining > 0 {
            let n = remaining.min((block_size - used) as u64);
            ensure!(
                std::io::copy(&mut file.by_ref().take(n), &mut hash)? == n,
                "Source changed during scan"
            );
            remaining -= n;
            used += n as usize;
            if used == block_size {
                blocks.push(hex::encode(hash.finalize_reset()));
                used = 0;
            }
        }
    }
    if used != 0 {
        blocks.push(hex::encode(hash.finalize()));
    }
    ensure!(!blocks.is_empty(), "No files to back up");
    let bytes = serde_json::to_vec(&(entry.strip_prefix(parent)?, files, &blocks))?;
    Ok((vault::digest(bytes.as_slice())?, blocks))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(path: &Path, kind: Kind) -> Source {
        Source {
            title: "Example".into(),
            remote: "scanfixture".into(),
            kind,
            path: path.to_owned(),
            entry: path.to_owned(),
        }
    }

    fn settled(path: &Path, bytes: &[u8]) -> Result<()> {
        fs::write(path, bytes)?;
        fs::File::options()
            .write(true)
            .open(path)?
            .set_modified(std::time::SystemTime::now() - QUIET * 2)?;
        Ok(())
    }

    #[test]
    fn extensionless_artwork_and_unstable_writes() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let home = tmp.path().join("profile");
        fs::create_dir(&home)?;
        let s = source(&tmp.path().join("image"), Kind::Cover);
        fs::write(&s.path, include_bytes!("../mark.png"))?;
        assert!(inspect(&s, &home, None).is_err());
        settled(&s.path, include_bytes!("../mark.png"))?;
        let first = inspect(&s, &home, None)?;
        assert_eq!(first, inspect(&s, &home, None)?);
        settled(&s.path, b"unrelated contents")?;
        assert!(inspect(&s, &home, None).is_err());
        Ok(())
    }

    #[test]
    fn unsafe_or_unapproved_sources_are_not_scanned_for_backup() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let home = tmp.path().join("profile");
        fs::create_dir(&home)?;
        let s = source(&tmp.path().join("mods"), Kind::Mods);
        fs::create_dir(&s.path)?;
        settled(&s.path.join("skin"), b"texture")?;
        assert!(inspect(&s, &home, None).is_ok());
        assert!(inspect(&source(&s.path, Kind::Data), &home, None).is_err());
        for name in [
            ".hidden",
            "Cache",
            "Credentials.json",
            "id_rsa",
            "key.PEM",
            "trace.log",
            "save.tmp",
        ] {
            let file = s.path.join(name);
            settled(&file, b"do not upload")?;
            assert!(inspect(&s, &home, None).is_err(), "{name}");
            fs::remove_file(file)?;
        }
        #[cfg(unix)]
        {
            let link = s.path.join("link");
            fs::hard_link(s.path.join("skin"), &link)?;
            assert!(inspect(&s, &home, None).is_err());
            fs::remove_file(&link)?;
            std::os::unix::fs::symlink(&home, &link)?;
            assert!(inspect(&s, &home, None).is_err());
        }
        Ok(())
    }

    #[test]
    fn block_boundaries_span_files_and_keep_the_tail() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("example");
        fs::create_dir(&path)?;
        fs::write(path.join("a"), b"abc")?;
        fs::write(path.join("b"), b"defghijkl")?;
        let (_, blocks) = fingerprint(&path, &path, &collection::inventory(&path)?, 5)?;
        assert_eq!(
            blocks,
            b"abcdefghijkl"
                .chunks(5)
                .map(vault::digest)
                .collect::<Result<Vec<_>>>()?
        );
        Ok(())
    }

    #[test]
    #[ignore = "requires disposable scanfixture vault"]
    fn approvals_bind_uploaded_bytes_and_unchanged_scope() -> Result<()> {
        ensure!(
            std::env::var("LK_DISPOSABLE").as_deref() == Ok("yes"),
            "Fixture required"
        );
        let tmp = tempfile::tempdir()?;
        let home = tmp.path().join("profile");
        fs::create_dir(&home)?;
        let s = source(&tmp.path().canonicalize()?.join("mods"), Kind::Mods);
        let v = Vault {
            bin: "rclone".into(),
            name: s.remote.clone(),
        };
        fs::create_dir(&s.path)?;
        let first = s.path.join("skin");
        settled(&first, b"one")?;
        settled(&s.path.join("texture"), b"two")?;
        let id = inspect(&s, &home, None)?;
        let pack = |approval: &str, change: bool| {
            Snapshot::pack_checked(
                &s.path,
                s.title.clone(),
                s.kind.clone(),
                &s.entry,
                &v,
                BLOCK,
                |phase, _, _| {
                    if change && phase == "Checking vault" {
                        settled(&first, b"bad")?;
                    }
                    Ok(())
                },
                crate::collection::Approval::Contents(approval),
            )
        };
        let prior = pack(&id, false)?;
        assert!(matches(&s, &prior)?);
        assert_eq!(inspect(&s, &home, Some(&prior))?, id);
        settled(&first, b"new")?;
        assert!(!matches(&s, &prior)?);
        assert!(pack(&id, false).is_err());
        let next = inspect(&s, &home, Some(&prior))?;
        assert_ne!(id, next);
        assert!(pack(&next, true).is_err());
        let root = v.root()?;
        let blocks = v.run(&["lsf", "--files-only", &format!("{root}/collection/blocks")])?;
        assert_eq!(blocks.lines().count(), 1);
        settled(&s.path.join("unapproved"), b"extra")?;
        assert!(inspect(&s, &home, Some(&prior)).is_err());
        fs::remove_dir_all(&s.path)?;
        assert!(matches(&s, &prior).is_err());
        Ok(())
    }
}
