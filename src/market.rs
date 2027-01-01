//! Reviewed package metadata is either compiled in or covered by the signed catalog.
use super::*;
use anyhow::bail;
use ludokeep::{Release, Rule};
use semver::Version;
use std::{
    collections::BTreeSet,
    io::{Read, Seek},
    time::Duration,
};
use vault::digest;

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Receipt {
    pub release: Option<Release>,
    pub rating: u8,
    pub scanned: bool,
    pub mac_verified: bool,
    pub auto: bool,
    pub pre_upgrade: PathBuf,
}
pub struct Ready {
    pub game: usize,
    pub engine: Engine,
    pub old: Option<usize>,
}
pub fn matches(root: &Path, rule: &Rule) -> bool {
    !rule.markers.is_empty()
        && root.is_dir()
        && rule.markers.iter().all(|name| {
            let mut p = root.to_owned();
            for part in name.split('/') {
                let exact = p.join(part);
                if exact.exists() {
                    p = exact
                } else {
                    let Some(path) = fs::read_dir(&p)
                        .ok()
                        .into_iter()
                        .flatten()
                        .flatten()
                        .find(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case(part))
                        .map(|e| e.path())
                    else {
                        return false;
                    };
                    p = path;
                }
                if p.symlink_metadata().is_err() || p.is_symlink() {
                    return false;
                }
            }
            p.is_file()
        })
}
pub fn detect(folder: &Path, rules: &[Rule]) -> Result<Vec<Game>> {
    ensure!(
        folder.is_absolute() && folder.is_dir(),
        "Choose a local games directory"
    );
    let mut pending = vec![(folder.canonicalize()?, 0)];
    let mut games = vec![];
    let mut count = 0usize;
    while let Some((p, depth)) = pending.pop() {
        if cfg!(target_os = "macos") && arch::app_path(&p) {
            if arch::native(&arch::target(&p)) {
                games.push(Game {
                    title: p
                        .file_stem()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned(),
                    data: p,
                    ..Default::default()
                });
            }
            continue;
        }
        if let Some(rule) = rules.iter().find(|r| matches(&p, r)) {
            games.push(Game {
                title: rule.game.clone(),
                data: p,
                ..Default::default()
            });
            continue;
        }
        if depth >= 3 {
            continue;
        }
        let Ok(entries) = fs::read_dir(&p) else {
            continue;
        };
        for entry in entries.flatten() {
            count += 1;
            ensure!(count <= 20000, "Select a smaller games folder");
            if entry.file_type().is_ok_and(|f| f.is_dir())
                && !entry.file_name().to_string_lossy().starts_with('.')
            {
                pending.push((entry.path(), depth + 1))
            }
        }
    }
    games.sort_by(|a, b| a.data.cmp(&b.data));
    Ok(games)
}
pub fn candidates<'a>(book: &'a ludokeep::Catalog, id: &str) -> Vec<&'a Release> {
    let mut releases: Vec<_> = book
        .rules
        .release
        .iter()
        .filter(|p| p.engine == id && p.native())
        .collect();
    releases.sort_by_key(|p| std::cmp::Reverse(Version::parse(&p.version).ok()));
    releases
}
fn download(r: &Release) -> Result<fs::File> {
    r.validate()?;
    let agent = ureq::AgentBuilder::new()
        .redirects(0)
        .timeout(Duration::from_secs(600))
        .build();
    let mut url = r.url.clone();
    for _ in 0..3 {
        let response = agent
            .get(&url)
            .set("Accept-Encoding", "identity")
            .call()
            .map_err(|_| anyhow::anyhow!("Release download failed. Check your connection."))?;
        if (300..400).contains(&response.status()) {
            let next = url::Url::parse(
                response
                    .header("Location")
                    .context("Missing download location")?,
            )?;
            ensure!(
                next.scheme() == "https"
                    && matches!(
                        next.host_str(),
                        Some(
                            "release-assets.githubusercontent.com"
                                | "objects.githubusercontent.com"
                                | "github.com"
                        )
                    )
                    && next.port().is_none()
                    && next.username().is_empty()
                    && next.password().is_none(),
                "Unexpected release redirect"
            );
            url = next.into();
            continue;
        }
        ensure!(response.status() == 200, "Unexpected download status");
        let mut file = tempfile::tempfile()?;
        crate::traffic::progress("Downloading engine", 0, r.size);
        let size = std::io::copy(
            &mut crate::traffic::Download(response.into_reader().take(r.size + 1)),
            &mut file,
        )?;
        ensure!(size == r.size, "Release size mismatch");
        file.rewind()?;
        return Ok(file);
    }
    bail!("Too many package redirects")
}
fn verify(file: &mut fs::File, r: &Release) -> Result<()> {
    r.validate()?;
    file.rewind()?;
    ensure!(
        file.metadata()?.len() == r.size && digest(&mut *file)? == r.sha256,
        "Package checksum mismatch. Install cancelled."
    );
    file.rewind()?;
    Ok(())
}
fn unpack(mut file: fs::File, r: &Release, root: &Path) -> Result<()> {
    verify(&mut file, r)?;
    ensure!(saves::portable(&r.entry), "Invalid launcher path");
    if r.url.ends_with(".AppImage") {
        let mut dest = fs::File::create_new(root.join(&r.entry))?;
        std::io::copy(&mut file, &mut dest)?;
    } else {
        let mut zip = zip::ZipArchive::new(file)?;
        ensure!(zip.len() <= 20000, "Too many files");
        let mut total = 0u64;
        let mut seen = BTreeSet::new();
        for i in 0..zip.len() {
            let item = zip.by_index(i)?;
            let name = item.name().trim_end_matches('/');
            let mode = item.unix_mode().unwrap_or(0);
            ensure!(
                matches!(mode & 0o170000, 0 | 0o040000 | 0o100000)
                    && !item.is_symlink()
                    && item.enclosed_name().is_some()
                    && saves::portable(name)
                    && seen.insert(name.to_lowercase()),
                "Unsafe package entry: {name}"
            );
            let path = root.join(name);
            if item.is_dir() {
                fs::create_dir_all(path)?;
                continue;
            }
            let n = item.size();
            total = total.saturating_add(n);
            ensure!(
                total <= 2 * 1024 * 1024 * 1024,
                "Package exceeds expanded limit"
            );
            fs::create_dir_all(path.parent().context("Invalid path")?)?;
            let mut out = fs::File::create_new(&path)?;
            ensure!(
                std::io::copy(&mut item.take(n + 1), &mut out)? == n,
                "Corrupt package"
            );
            #[cfg(unix)]
            if mode & 0o111 != 0 {
                use std::os::unix::fs::PermissionsExt;
                out.set_permissions(fs::Permissions::from_mode(0o755))?
            }
        }
    }
    let entry = root.join(&r.entry);
    ensure!(
        entry.is_file() && entry.metadata()?.len() > 0,
        "Launch executable missing"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(entry, fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}
pub(crate) fn snapshot(home: &Path, p: &saves::Profile) -> Result<PathBuf> {
    if p.folder().as_os_str().is_empty() {
        return Ok(PathBuf::new());
    }
    let before = saves::scan(p)?;
    if before.is_empty() {
        return Ok(PathBuf::new());
    }
    let base = home.join("BeforeUpgrade");
    fs::create_dir_all(&base)?;
    let tmp = tempfile::Builder::new()
        .prefix("saves-")
        .tempdir_in(&base)?;
    for (name, hash) in &before {
        let path = tmp.path().join(name);
        fs::create_dir_all(path.parent().unwrap())?;
        fs::copy(p.folder().join(name), &path)?;
        ensure!(
            &digest(fs::File::open(path)?)? == hash,
            "Save changed during snapshot"
        );
    }
    ensure!(
        before == saves::scan(p)?,
        "Save set changed during snapshot"
    );
    Ok(tmp.keep())
}
pub fn scan(package: &Path, scanner: &Path) -> Result<bool> {
    if scanner.as_os_str().is_empty() {
        return Ok(false);
    }
    ensure!(
        scanner.is_absolute() && scanner.is_file(),
        "Configured ClamAV scanner unavailable"
    );
    let status = Command::new(scanner)
        .args([
            "--recursive",
            "--infected",
            "--no-summary",
            "--alert-exceeds-max=yes",
            "--",
        ])
        .arg(package)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()?;
    ensure!(
        status.success(),
        "Scanner flagged the package or failed. Installation cancelled."
    );
    Ok(true)
}
#[cfg(target_os = "macos")]
pub fn quarantine(entry: &Path) -> Result<bool> {
    let app = entry
        .ancestors()
        .find(|p| p.extension().is_some_and(|s| s == "app"))
        .context("Marketplace builds for macOS must contain an app bundle")?;
    let stamp = format!("0083;{:x};LudoKeep;", recovery::now());
    ensure!(
        Command::new("/usr/bin/xattr")
            .args(["-w", "com.apple.quarantine", &stamp])
            .arg(app)
            .status()?
            .success(),
        "Could not apply macOS quarantine."
    );
    let valid = Command::new("/usr/bin/codesign")
        .args(["--verify", "--strict", "--deep"])
        .arg(app)
        .output()?
        .status
        .success();
    Ok(valid
        && Command::new("/usr/sbin/spctl")
            .args(["--assess", "--type", "execute"])
            .arg(app)
            .output()?
            .status
            .success())
}
pub fn install(
    home: &Path,
    i: usize,
    g: &Game,
    r: &Release,
    rule: &Rule,
    scanner: &Path,
    automatic: bool,
) -> Result<Ready> {
    ensure!(
        r.native() && r.engine == rule.id && matches(&g.data, rule),
        "Game data or platform mismatch"
    );
    let file = download(r)?;
    prepare(home, i, g, r, rule, file, (scanner, automatic))
}
fn prepare(
    home: &Path,
    i: usize,
    g: &Game,
    r: &Release,
    rule: &Rule,
    file: fs::File,
    policy: (&Path, bool),
) -> Result<Ready> {
    ensure!(
        r.native() && r.engine == rule.id && matches(&g.data, rule),
        "Game data or platform mismatch"
    );
    let name = format!("{}  ·  {}", rule.name, r.version);
    ensure!(
        !g.engines.iter().any(|e| e.name == name
            || e.receipt
                .release
                .as_ref()
                .is_some_and(|p| p.engine == r.engine && p.version == r.version)),
        "Version already linked"
    );
    let base = home.join("Engines");
    fs::create_dir_all(&base)?;
    ensure!(base.symlink_metadata()?.is_dir(), "Linked engine root");
    let tmp = tempfile::Builder::new()
        .prefix("engine-")
        .tempdir_in(&base)?;
    let package = tmp.path().join(&r.engine);
    fs::create_dir(&package)?;
    unpack(file, r, &package)?;
    ensure!(
        arch::native(&arch::probe(&package.join(&r.entry))?),
        "Package executable does not match this device"
    );
    let scanned = scan(&package, policy.0)?;
    #[cfg(target_os = "macos")]
    let mac_verified = quarantine(&package.join(&r.entry))?;
    #[cfg(not(target_os = "macos"))]
    let mac_verified = false;
    ensure!(
        !policy.1 || !cfg!(target_os = "macos") || mac_verified,
        "Automatic update stopped. macOS could not verify this build."
    );
    let old = g.active.checked_sub(1).filter(|j| {
        g.engines.get(*j).is_some_and(|e| {
            e.receipt
                .release
                .as_ref()
                .is_some_and(|p| p.engine == r.engine)
        })
    });
    let mut engine = Engine {
        name,
        exe: package.join(&r.entry),
        package_root: package,
        rule: r.engine.clone(),
        arguments: match r.engine.as_str() {
            "openrct2" => "--rct2-data-path\n{data}",
            "openloco" => "--locomotion_path\n{data}",
            _ => "",
        }
        .into(),
        receipt: Receipt {
            release: Some(r.clone()),
            scanned,
            mac_verified,
            ..Default::default()
        },
        ..Default::default()
    };
    if let Some(j) = old {
        let prev = &g.engines[j];
        engine.receipt.pre_upgrade = snapshot(home, &prev.saves)?;
        if prev.saves.group == rule.saves.group() {
            engine.saves = prev.saves.clone()
        }
        engine.arguments = prev.arguments.clone();
        engine.receipt.auto = prev.receipt.auto && (!cfg!(target_os = "macos") || mac_verified);
    }
    let _ = tmp.keep();
    Ok(Ready {
        game: i,
        engine,
        old,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions;
    fn archive(r: &mut Release, bad: &str) -> Result<fs::File> {
        let mut zip = zip::ZipWriter::new(tempfile::tempfile()?);
        let opt = SimpleFileOptions::default();
        zip.start_file(&r.entry, opt)?;
        zip.write_all(&fs::read(std::env::current_exe()?)?[..4096])?;
        zip.write_all(r.version.as_bytes())?;
        if bad == "link" {
            zip.add_symlink("link", "../../x", opt)?;
        } else if !bad.is_empty() {
            zip.start_file(bad, opt)?;
            zip.write_all(b"rejected")?;
        }
        let mut f = zip.finish()?;
        f.rewind()?;
        r.sha256 = digest(&f)?;
        r.size = f.metadata()?.len();
        Ok(f)
    }
    fn package() -> Result<Release> {
        let mut r = ludokeep::Catalog::bundled()?.rules.release.remove(0);
        r.os = std::env::consts::OS.into();
        r.arch = std::env::consts::ARCH.into();
        r.entry = "engine".into();
        r.url = format!("{}/fixture.zip", r.source.replace("/tag/", "/download/"));
        Ok(r)
    }
    #[test]
    fn unsafe_archives_rejected() -> Result<()> {
        let mut r = package()?;
        for path in [
            "link",
            "../outside",
            "/absolute",
            "bad\\entry",
            "ENGINE",
            "NUL.txt",
        ] {
            let tmp = tempfile::tempdir()?;
            let package = archive(&mut r, path)?;
            ensure!(unpack(package, &r, tmp.path()).is_err(), "Accepted {path}");
        }
        let tmp = tempfile::tempdir()?;
        let f = archive(&mut r, "")?;
        r.sha256 = "0".repeat(64);
        assert!(unpack(f, &r, tmp.path()).is_err());
        assert!(!tmp.path().join("engine").exists());
        Ok(())
    }
    #[test]
    #[ignore = "set LK_MARKET_FIXTURES to a directory of release archives"]
    fn upstream_archive_validation() -> Result<()> {
        let Some(root) = std::env::var_os("LK_MARKET_FIXTURES") else {
            return Ok(());
        };
        let mut seen = BTreeSet::new();
        for r in ludokeep::Catalog::bundled()?.rules.release {
            if !seen.insert(r.sha256.clone()) {
                continue;
            }
            let path = Path::new(&root).join(r.url.rsplit('/').next().unwrap());
            let dir = tempfile::tempdir()?;
            unpack(fs::File::open(&path)?, &r, dir.path())
                .with_context(|| format!("Failed {}", path.display()))?;
        }
        assert_eq!(seen.len(), 12);
        Ok(())
    }
    #[test]
    #[ignore = "set LK_MARKET_HTTP for a real release download"]
    fn real_https_transport() -> Result<()> {
        if std::env::var_os("LK_MARKET_HTTP").is_none() {
            return Ok(());
        }
        let book = ludokeep::Catalog::bundled()?;
        let release = candidates(&book, "openloco")[0];
        let mut f = download(release)?;
        verify(&mut f, release)
    }

    #[test]
    fn detect_update_and_rollback() -> Result<()> {
        let book = ludokeep::Catalog::bundled()?;
        let rule = book
            .rules
            .engine
            .iter()
            .find(|r| r.id == "openloco")
            .unwrap();
        let tmp = tempfile::tempdir()?;
        let home = tmp.path().join("Library");
        let games = tmp.path().join("Games");
        let data = games.join("Test/data");
        fs::create_dir_all(&data)?;
        fs::write(data.join("G1.DAT"), b"synthetic")?;
        assert!(detect(&games, &book.rules.engine)?.is_empty());
        fs::write(data.join("20S1.DAT"), b"synthetic")?;
        let detected = detect(&games, &book.rules.engine)?;
        assert_eq!(detected.len(), 1);
        assert_eq!(detected[0].title, rule.game);
        let db = Library {
            games: detected,
            per_engine: true,
            ..Default::default()
        };
        let ctx = Context::default();
        let path = home.join("library.json");
        let mut app = App::new(&ctx, path.clone(), db);
        let mut release = package()?;
        release.version = "1.0.0".into();
        release.entry = "Fixture.app/Contents/MacOS/Fixture".into();
        let mut bad = release.clone();
        bad.arch = if std::env::consts::ARCH == "aarch64" {
            "x86_64"
        } else {
            "aarch64"
        }
        .into();
        let bad_file = archive(&mut bad, "")?;
        assert!(
            prepare(
                &home,
                0,
                &app.db.games[0],
                &bad,
                rule,
                bad_file,
                (Path::new(""), false)
            )
            .is_err()
        );
        let first = archive(&mut release, "")?;
        let ready = prepare(
            &home,
            0,
            &app.db.games[0],
            &release,
            rule,
            first,
            (Path::new(""), false),
        )?;
        app.market_received(ready)?;
        let saves_dir = tmp.path().join("Progress");
        fs::create_dir(&saves_dir)?;
        fs::write(saves_dir.join("one.sv5"), b"first")?;
        fs::write(saves_dir.join("log.txt"), b"exclude")?;
        let profile = app.db.games[0].profile_mut();
        profile.group = rule.saves.group();
        profile.key = "loco".into();
        profile.include = vec!["*.sv5".into()];
        profile.folders[saves::PLATFORM] = saves_dir.display().to_string();
        let before = app.db.games[0].engines[0].exe.clone();
        release.version = "2.0.0".into();
        let file = archive(&mut release, "")?;
        let ready = prepare(
            &home,
            0,
            &app.db.games[0],
            &release,
            rule,
            file,
            (Path::new(""), false),
        )?;
        let saved = &ready.engine.receipt.pre_upgrade;
        assert_eq!(fs::read(saved.join("one.sv5"))?, b"first");
        assert!(!saved.join("log.txt").exists());
        app.market_received(ready)?;
        assert_eq!(app.db.games[0].active, 2);
        assert_eq!(app.db.games[0].profile().folder(), saves_dir);
        assert!(before.is_file());
        app.switch_version(0, 0)?;
        let db = Library::load(&path)?;
        assert_eq!(db.games[0].active, 1);
        assert_eq!(db.games[0].engines.len(), 2);
        assert_eq!(db.games[0].engines[0].exe, before);
        assert!(scan(&home, &tmp.path().join("missing-scanner")).is_err());
        #[cfg(unix)]
        assert!(scan(&home, Path::new("/usr/bin/false")).is_err());
        Ok(())
    }
    #[test]
    #[cfg(target_os = "macos")]
    #[ignore = "set LK_MARKET_FIXTURES to check macOS bundles"]
    fn upstream_macos_gate() -> Result<()> {
        let Some(root) = std::env::var_os("LK_MARKET_FIXTURES") else {
            return Ok(());
        };
        let book = ludokeep::Catalog::bundled()?;
        for r in book.rules.release.iter().filter(|r| r.native()) {
            let path = Path::new(&root).join(r.url.rsplit('/').next().unwrap());
            let dir = tempfile::tempdir()?;
            unpack(fs::File::open(&path)?, r, dir.path())?;
            let entry = dir.path().join(&r.entry);
            assert!(!quarantine(&entry)?);
            let app = entry
                .ancestors()
                .find(|p| p.extension().is_some_and(|s| s == "app"))
                .unwrap();
            assert!(
                Command::new("/usr/bin/xattr")
                    .args(["-p", "com.apple.quarantine"])
                    .arg(app)
                    .output()?
                    .status
                    .success()
            );
        }
        Ok(())
    }
}
