//! Local executable inspection. Import never starts a candidate.
use super::*;
use std::env::consts::{ARCH, OS};
use std::io::{Read, Seek, SeekFrom};

pub(crate) fn app_path(path: &Path) -> bool {
    path.extension().is_some_and(|e| e == "app")
}
// Only a unique direct child can be the default. Never descend into helper apps.
pub(crate) fn folder_app(dir: &Path) -> Option<PathBuf> {
    if !cfg!(target_os = "macos") || !dir.is_absolute() || app_path(dir) {
        return None;
    }
    let mut found = None;
    for entry in fs::read_dir(dir).ok()? {
        let entry = entry.ok()?;
        let path = entry.path();
        if !app_path(&path)
            || entry.file_name().to_string_lossy().starts_with('.')
            || !entry.file_type().ok()?.is_dir()
        {
            continue;
        }
        if found.is_some() {
            return None;
        }
        found = Some(path);
    }
    found.filter(|p| native(&target(p)))
}
pub fn host() -> String {
    format!("{OS}-{ARCH}")
}
pub fn native(t: &str) -> bool {
    t == host() || (t == "macos-universal" && OS == "macos" && matches!(ARCH, "x86_64" | "aarch64"))
}
pub fn label(t: &str) -> String {
    t.replace("macos-", "macOS · ")
        .replace("windows-", "Windows · ")
        .replace("linux-", "Linux · ")
        .replace("aarch64", "ARM64")
        .replace("x86_64", "x64")
        .replace("universal", "Universal")
}
#[cfg(target_os = "macos")]
pub fn app_field(p: &Path, key: &str) -> Option<String> {
    let meta = p.join("Contents/Info.plist");
    let info = meta.symlink_metadata().ok()?;
    if !info.is_file()
        || info.len() > 2_000_000
        || !meta
            .canonicalize()
            .ok()?
            .starts_with(p.canonicalize().ok()?)
    {
        return None;
    }
    let pl = plist::Value::from_file(meta).ok()?;
    Some(pl.as_dictionary()?.get(key)?.as_string()?.to_owned())
}
pub fn executable(path: &Path) -> Result<PathBuf> {
    #[cfg(target_os = "macos")]
    if path.is_dir() {
        let name =
            app_field(path, "CFBundleExecutable").context("Missing application executable name")?;
        ensure!(
            ludokeep::relative(&name) && !name.contains('/'),
            "Invalid bundle executable"
        );
        let file = path.join("Contents/MacOS").join(&name);
        ensure!(
            file.canonicalize()?.starts_with(path.canonicalize()?) && file.is_file(),
            "Executable outside application"
        );
        return Ok(file);
    }
    ensure!(path.is_file(), "Missing executable");
    Ok(path.into())
}
fn machine(cpu: u32) -> Option<&'static str> {
    match cpu {
        0x0100000c => Some("aarch64"),
        0x01000007 => Some("x86_64"),
        7 => Some("x86"),
        _ => None,
    }
}
fn inspect(mut file: impl Read + Seek) -> Option<String> {
    let mut head = [0u8; 64];
    let n = file.read(&mut head).ok()?;
    if n < 16 {
        return None;
    }
    if &head[..4] == b"\x7fELF"
        && head[5] == 1
        && n >= 52
        && matches!(u16::from_le_bytes([head[16], head[17]]), 2 | 3)
    {
        let cpu = match (head[4], u16::from_le_bytes([head[18], head[19]])) {
            (2, 183) => "aarch64",
            (2, 62) => "x86_64",
            (1, 3) => "x86",
            _ => return None,
        };
        return Some(format!("linux-{cpu}"));
    }
    if head.starts_with(b"MZ") && n == 64 {
        let off = u32::from_le_bytes(head[60..64].try_into().ok()?);
        if !(64..=16_777_216).contains(&off) {
            return None;
        }
        file.seek(SeekFrom::Start(off.into())).ok()?;
        file.read_exact(&mut head[..24]).ok()?;
        if &head[..4] != b"PE\0\0" || head[23] & 0x20 != 0 || head[22] & 2 == 0 {
            return None;
        }
        let cpu = match u16::from_le_bytes([head[4], head[5]]) {
            0x8664 => "x86_64",
            0xaa64 => "aarch64",
            0x14c => "x86",
            _ => return None,
        };
        return Some(format!("windows-{cpu}"));
    }
    let magic = u32::from_be_bytes(head[..4].try_into().ok()?);
    if matches!(magic, 0xcffaedfe | 0xcefaedfe) && n >= 28 && head[12..16] == [2, 0, 0, 0] {
        return Some(format!(
            "macos-{}",
            machine(u32::from_le_bytes(head[4..8].try_into().ok()?))?
        ));
    }
    if matches!(magic, 0xcafebabe | 0xcafebabf) {
        let count = u32::from_be_bytes(head[4..8].try_into().ok()?);
        if !(1..=32).contains(&count) {
            return None;
        }
        let mut cpus = std::collections::BTreeSet::new();
        for j in 0..count {
            let wide = magic == 0xcafebabf;
            file.seek(SeekFrom::Start(8 + j as u64 * if wide { 32 } else { 20 }))
                .ok()?;
            file.read_exact(&mut head[..20]).ok()?;
            let cpu = u32::from_be_bytes(head[..4].try_into().ok()?);
            let offset = if wide {
                u64::from_be_bytes(head[8..16].try_into().ok()?)
            } else {
                u32::from_be_bytes(head[8..12].try_into().ok()?) as u64
            };
            let Some(arch) = machine(cpu) else { continue };
            file.seek(SeekFrom::Start(offset)).ok()?;
            file.read_exact(&mut head[..32]).ok()?;
            if head[..4] != [0xcf, 0xfa, 0xed, 0xfe]
                || head[4..8] != cpu.to_le_bytes()
                || head[12..16] != [2, 0, 0, 0]
            {
                continue;
            }
            cpus.insert(arch);
        }
        return Some(if cpus.len() > 1 {
            "macos-universal".into()
        } else {
            format!("macos-{}", cpus.first()?)
        });
    }
    // Legacy shell launchers are portable only when the specified local interpreter is native.
    #[cfg(unix)]
    if head.starts_with(b"#!/bin/sh\n") {
        return Some(host());
    }
    None
}
pub fn probe(p: &Path) -> Result<String> {
    let file = executable(p)?;
    inspect(fs::File::open(file)?).context(
        "Unrecognized executable. Choose an app or an executable for macOS, Windows or Linux.",
    )
}
pub fn target(p: &Path) -> String {
    if p.as_os_str().is_empty() || !p.exists() {
        return String::new();
    }
    probe(p).unwrap_or_default()
}
#[derive(Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Runner {
    pub method: String,
    pub path: PathBuf,
    pub bottle: String,
    pub prefix: PathBuf,
}
pub fn methods(target: &str) -> Vec<&'static str> {
    if native(target) {
        return vec![];
    }
    match (OS, ARCH, target) {
        ("macos", "aarch64", "macos-x86_64") => vec!["Rosetta"],
        ("macos", _, "windows-x86" | "windows-x86_64") => vec!["CrossOver", "Wine"],
        ("linux", _, "windows-x86" | "windows-x86_64") => vec!["Wine", "Proton"],
        ("windows", "x86_64", "windows-x86")
        | ("windows", "aarch64", "windows-x86" | "windows-x86_64") => vec!["Windows compatibility"],
        _ => vec![],
    }
}
impl Runner {
    pub fn valid(&self, target: &str) -> bool {
        if !methods(target).contains(&self.method.as_str()) {
            return false;
        }
        match self.method.as_str() {
            "Rosetta" | "Windows compatibility" => true,
            "Proton" => {
                self.path.is_absolute()
                    && self.path.is_file()
                    && self.prefix.is_absolute()
                    && self.prefix.is_dir()
            }
            "CrossOver" => {
                self.path.is_absolute() && self.path.is_file() && !self.bottle.trim().is_empty()
            }
            "Wine" => self.path.is_absolute() && self.path.is_file(),
            _ => false,
        }
    }
    pub fn command(&self, exe: &Path, target: &str) -> Result<Command> {
        ensure!(
            self.valid(target),
            "Select a compatibility tool explicitly for this engine."
        );
        let mut cmd = match self.method.as_str() {
            "Windows compatibility" => return Ok(Command::new(exe)),
            "Rosetta" => {
                let mut c = Command::new("/usr/bin/arch");
                c.arg("-x86_64");
                c
            }
            "CrossOver" => {
                let mut c = Command::new(&self.path);
                c.arg("--bottle").arg(&self.bottle);
                c
            }
            "Proton" => {
                let mut c = Command::new(&self.path);
                c.env("STEAM_COMPAT_DATA_PATH", &self.prefix).arg("run");
                c
            }
            _ => {
                let mut c = Command::new(&self.path);
                if self.prefix.is_absolute() {
                    c.env("WINEPREFIX", &self.prefix);
                }
                c
            }
        };
        cmd.arg(exe);
        Ok(cmd)
    }
}

#[cfg(all(test, target_os = "macos"))]
pub(crate) fn fixture_app(root: &Path) -> Result<PathBuf> {
    let app = root.join("Night Sky.app");
    let bin = app.join("Contents/MacOS");
    fs::create_dir_all(&bin)?;
    fs::write(
        app.join("Contents/Info.plist"),
        r#"<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict><key>CFBundleExecutable</key><string>Night</string></dict></plist>"#,
    )?;
    fs::copy("/usr/bin/true", bin.join("Night"))?;
    Ok(app)
}
