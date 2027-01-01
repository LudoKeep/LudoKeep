//! Shared data-only catalog codec for the launcher and offline publisher.
pub mod journal;
use anyhow::{Context, Result, ensure};
use ring::signature::{ED25519, UnparsedPublicKey};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
};

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Release {
    pub engine: String,
    pub version: String,
    pub os: String,
    pub arch: String,
    pub url: String,
    pub source: String,
    pub entry: String,
    pub size: u64,
    pub sha256: String,
}
pub fn relative(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 512
        && s.split('/').all(|c| {
            !c.is_empty()
                && !matches!(c, "." | "..")
                && !c.contains([':', '\\'])
                && !c.chars().any(char::is_control)
        })
}
impl Release {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            identifier(&self.engine)
                && matches!(self.os.as_str(), "macos" | "linux" | "windows")
                && matches!(self.arch.as_str(), "aarch64" | "x86_64"),
            "Unsupported platform or engine ID"
        );
        ensure!(
            self.sha256.len() == 64
                && self
                    .sha256
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                && (1..=536870912).contains(&self.size),
            "Invalid package size or digest"
        );
        ensure!(
            relative(&self.entry)
                && self.version.len() < 48
                && semver::Version::parse(&self.version).is_ok(),
            "Invalid entry or version"
        );
        for endpoint in [&self.source, &self.url] {
            let u = url::Url::parse(endpoint)?;
            ensure!(
                u.scheme() == "https"
                    && u.host_str() == Some("github.com")
                    && u.username().is_empty()
                    && u.password().is_none()
                    && u.port().is_none()
                    && u.query().is_none()
                    && u.fragment().is_none(),
                "Only public GitHub Releases are supported"
            );
        }
        let (repo, tag) = self
            .source
            .split_once("/releases/tag/")
            .context("Expected a release page")?;
        ensure!(
            !tag.is_empty()
                && !tag.contains('/')
                && self
                    .url
                    .starts_with(&format!("{repo}/releases/download/{tag}/"))
                && (self.url.ends_with(".zip")
                    || (self.os == "linux"
                        && self.url.ends_with(".AppImage")
                        && !self.entry.contains('/'))),
            "Release asset does not match its source"
        );
        Ok(())
    }
    pub fn native(&self) -> bool {
        self.os == std::env::consts::OS && self.arch == std::env::consts::ARCH
    }
}
pub type Index = BTreeMap<String, Vec<(u8, String)>>;
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct Rules {
    pub schema: u32,
    pub engine: Vec<Rule>,
    #[serde(default)]
    pub release: Vec<Release>,
}
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub id: String,
    pub name: String,
    pub game: String,
    pub saves: Spec,
    #[serde(default)]
    pub markers: Vec<String>,
    /// Exact executable basenames for unbound, native imports.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub executables: Vec<String>,
}
#[derive(Serialize, Deserialize, Debug, Default, Clone)]
#[serde(default, deny_unknown_fields)]
pub struct Spec {
    pub format: String,
    pub version: u32,
    pub slots: bool,
    pub server_managed: bool,
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    pub paths: BTreeMap<String, String>,
}
#[derive(Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Catalog {
    pub revision: u64,
    pub rules: Rules,
    pub games: Index,
    #[serde(default)]
    pub steam: BTreeMap<String, u32>,
}
pub const MAX: u64 = 8 * 1024 * 1024;
pub fn identifier(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 60
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_".contains(&b))
}
pub fn pattern(s: &str) -> Result<glob::Pattern> {
    ensure!(
        !s.is_empty()
            && s.len() <= 256
            && !s.starts_with('/')
            && !s.contains("..")
            && !s.contains([':', '\\']),
        "Invalid save pattern"
    );
    Ok(glob::Pattern::new(s)?)
}
impl Spec {
    pub fn group(&self) -> String {
        if self.server_managed {
            "server".into()
        } else {
            format!("{}-v{}", self.format, self.version)
        }
    }
}
impl Catalog {
    pub fn bundled() -> Result<Self> {
        Self::load(
            1,
            include_str!("../catalog/engines.toml"),
            include_bytes!("../catalog/ludusavi.json"),
            include_bytes!("../catalog/steam.json"),
        )
    }
    pub fn load(revision: u64, toml: &str, index: &[u8], steam: &[u8]) -> Result<Self> {
        let data = Self {
            revision,
            rules: toml::from_str(toml)?,
            games: serde_json::from_slice(index)?,
            steam: serde_json::from_slice(steam)?,
        };
        data.validate()?;
        Ok(data)
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.rules.schema == 1
                && self.revision > 0
                && !self.rules.engine.is_empty()
                && !self.games.is_empty(),
            "Unknown or empty catalog"
        );
        ensure!(self.steam.values().all(|v| *v > 0), "Invalid Steam ID");
        let mut ids = BTreeSet::new();
        for r in &self.rules.engine {
            ensure!(
                identifier(&r.id)
                    && ids.insert(&r.id)
                    && !r.name.is_empty()
                    && r.name.len() < 120
                    && !r.game.is_empty(),
                "Invalid or duplicate engine ID"
            );
            ensure!(
                r.markers.len() <= 10 && r.markers.iter().all(|s| relative(s)),
                "Invalid game markers"
            );
            let s = &r.saves;
            ensure!(
                r.executables.is_empty()
                    || (!r.markers.is_empty()
                        && !s.server_managed
                        && !s.paths.is_empty()
                        && r.executables.len() <= 16
                        && r.executables.iter().all(|name| relative(name)
                            && !name.contains(['/', '*', '?', '[', ']'])
                            && name.trim() == name)),
                "Executable discovery requires exact names, game markers and local save rules"
            );
            ensure!(
                s.server_managed
                    || (identifier(&s.format)
                        && identifier(&s.group())
                        && s.version > 0
                        && !s.include.is_empty()),
                "Invalid format or missing include rules"
            );
            for p in s.include.iter().chain(&s.exclude) {
                pattern(p)?;
            }
            for (os, p) in &s.paths {
                ensure!(
                    matches!(os.as_str(), "macos" | "linux" | "windows")
                        && p.starts_with('{')
                        && p.contains("}/")
                        && !p.contains("..")
                        && !p.contains(['\\', ':', '*', '?']),
                    "Invalid engine path"
                );
            }
        }
        let mut versions = BTreeSet::new();
        for pkg in &self.rules.release {
            pkg.validate()?;
            ensure!(
                self.rules.engine.iter().any(|r| r.id == pkg.engine
                    && !r.markers.is_empty()
                    && !r.saves.server_managed)
                    && versions.insert((&pkg.engine, &pkg.os, &pkg.arch, &pkg.version)),
                "Missing detection rules or duplicate package"
            );
        }
        Ok(())
    }
    pub fn verify(packet: &[u8], public: &str) -> Result<Self> {
        let key = hex::decode(public.trim()).context("Expected a hex public key")?;
        ensure!(
            key.len() == 32 && packet.len() > 64 && packet.len() as u64 <= MAX,
            "Invalid catalog or key size"
        );
        let (sig, data) = packet.split_at(64);
        UnparsedPublicKey::new(&ED25519, key)
            .verify(data, sig)
            .map_err(|_| anyhow::anyhow!("Invalid catalog signature"))?;
        let mut raw = vec![];
        flate2::read::GzDecoder::new(data)
            .take(MAX + 1)
            .read_to_end(&mut raw)?;
        ensure!(raw.len() as u64 <= MAX, "Catalog too large");
        let c: Self = serde_json::from_slice(&raw)?;
        c.validate()?;
        Ok(c)
    }
}
