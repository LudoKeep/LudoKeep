//! Incremental v2 metadata replay. This database holds durable outgoing edits separately
//! from the launcher's local installation paths and save synchronization.
mod checkpoint;
pub use checkpoint::CHECKPOINT_LIMIT;
mod discovery;
mod outbox;
use anyhow::{Context, Result, ensure};
pub use discovery::{Discovery, range_path};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::Path;

pub const LIMIT: usize = 64 * 1024;

/// Asset slots identify components within one stable game. Engine packages
/// are independent so edits to different builds cannot replace one another.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub enum Asset {
    Cover,
    Art,
    Mods,
    Mod(String),
    Engine(String),
    Runtime(String),
}

impl Asset {
    pub fn key(&self) -> String {
        match self {
            Self::Cover => "cover".into(),
            Self::Art => "art".into(),
            Self::Mod(name) => format!("mod:{name}"),
            Self::Mods => "mods".into(),
            Self::Engine(name) => format!("engine:{name}"),
            Self::Runtime(id) => format!("runtime:{id}"),
        }
    }
    pub fn validate(&self) -> Result<()> {
        if let Self::Mod(name) | Self::Engine(name) | Self::Runtime(name) = self {
            ensure!(
                !name.trim().is_empty()
                    && name.len() <= 512
                    && !name.chars().any(char::is_control)
                    && !name.contains(['/', char::from(92)]),
                "Invalid asset slot"
            );
        }
        Ok(())
    }
}

#[derive(Default, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Debug)]
pub enum LaunchMode {
    #[default]
    Data,
    Executable,
    Modern,
    #[serde(alias = "Resamp")]
    External,
}

/// Portable preferences only. No local path, vault approval or executable.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SaveSettings {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub custom: bool,
    pub enabled: bool,
    pub key: String,
    pub group: String,
    pub minutes: u32,
    pub slots: bool,
    pub include: Vec<String>,
    pub exclude: Vec<String>,
}
impl SaveSettings {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            (!self.key.is_empty() || !self.enabled)
                && self.key.len() <= 64
                && self
                    .key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b)),
            "Invalid save ID"
        );
        ensure!(
            self.group.is_empty() || crate::identifier(&self.group),
            "Invalid save group"
        );
        ensure!(
            self.minutes <= 60 && (!self.enabled || self.minutes > 0),
            "Invalid save interval"
        );
        ensure!(
            self.include.len() + self.exclude.len() <= 64,
            "Too many save patterns"
        );
        for pattern in self.include.iter().chain(&self.exclude) {
            ensure!(
                !pattern.chars().any(char::is_control) && !pattern.starts_with('~'),
                "Invalid save pattern"
            );
            crate::pattern(pattern)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EngineConfig {
    pub mode: LaunchMode,
    pub rule: String,
    pub saves: SaveSettings,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct LaunchSettings {
    // Omit absent extensions to preserve the original journal bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<EngineConfig>,
    pub arguments: String,
    pub environment: String,
    pub beside_engine: bool,
}

impl LaunchSettings {
    pub fn mode(&self) -> LaunchMode {
        self.config.as_ref().map_or_else(
            || {
                if self.beside_engine {
                    LaunchMode::Executable
                } else {
                    LaunchMode::Data
                }
            },
            |c| c.mode,
        )
    }
    // Synced values can affect execution. Only accept portable game options.
    pub fn validate(&self) -> Result<()> {
        if let Some(c) = &self.config {
            ensure!(
                self.beside_engine == (c.mode == LaunchMode::Executable),
                "Inconsistent launch mode"
            );
            ensure!(
                c.rule.is_empty() || crate::identifier(&c.rule),
                "Invalid compatibility rule"
            );
            ensure!(
                c.mode != LaunchMode::External || !self.arguments.contains("{mod}"),
                "Standalone launchers manage mods"
            );
            c.saves.validate()?;
        }
        ensure!(
            self.arguments.len() <= 4096 && self.environment.len() <= 4096,
            "Launch options too long"
        );
        for arg in self.arguments.lines().filter(|a| !a.is_empty()) {
            ensure!(
                matches!(
                    arg,
                    "{data}"
                        | "{saves}"
                        | "{mod}"
                        | "--data"
                        | "--rct2-data-path"
                        | "--locomotion_path"
                        | "--image"
                        | "--iso"
                        | "--saves"
                        | "--save-dir"
                        | "--mod"
                        | "--fullscreen"
                        | "-fullscreen"
                        | "--windowed"
                        | "-windowed"
                        | "--borderless"
                        | "--width"
                        | "--height"
                        | "-width"
                        | "-height"
                        | "--vsync"
                        | "--no-vsync"
                        | "--skip-intro"
                        | "--fps"
                        | "--resolution"
                ) || arg.parse::<u16>().is_ok()
                    || arg
                        .split_once('x')
                        .is_some_and(|(x, y)| x.parse::<u16>().is_ok() && y.parse::<u16>().is_ok()),
                "Local-only launch option"
            );
        }
        let mut seen = std::collections::BTreeSet::new();
        for line in self.environment.lines().filter(|s| !s.is_empty()) {
            let (key, value) = line.split_once('=').context("Use NAME=value")?;
            ensure!(seen.insert(key), "Duplicate environment variable");
            let ok = match key {
                "GLUE5_GAME_DIR" | "LUDOKEEP_GAME_DATA" => value == "{data}",
                "GLUE5_SAVE_DIR" | "REVC_SAVE_DIR" => value == "{saves}",
                "SDL_VIDEO_FULLSCREEN_SPACES"
                | "SDL_RENDER_VSYNC"
                | "SDL_JOYSTICK_HIDAPI"
                | "SDL_MOUSE_RELATIVE_MODE_WARP"
                | "SDL_VIDEO_HIGHDPI_DISABLED" => matches!(value, "0" | "1"),
                "SDL_RENDER_DRIVER" => matches!(
                    value,
                    "metal" | "software" | "opengl" | "vulkan" | "direct3d11" | "direct3d12"
                ),
                _ => false,
            };
            ensure!(ok, "Unsupported portable environment variable or value");
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub enum Update {
    RetiredRuntime {
        build: String,
        digest: String,
        replacement: String,
    },
    Launch {
        slot: Asset,
        settings: LaunchSettings,
    },
    Title(String),
    Favorite(bool),
    GameData(String),
    Asset {
        slot: Asset,
        digest: String,
    },
}

impl Update {
    fn field(&self) -> String {
        match self {
            Self::Launch { slot, .. } => format!("launch:{}", slot.key()),
            Self::Title(_) => "title".into(),
            Self::Favorite(_) => "favorite".into(),
            Self::GameData(_) => "game_data".into(),
            Self::RetiredRuntime { build, .. } => Asset::Runtime(build.clone()).key(),
            Self::Asset { slot, .. } => slot.key(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    pub schema: u32,
    pub vault: String,
    pub device: String,
    pub sequence: i64,
    pub previous: Option<String>,
    pub game: String,
    /// Only supersede edits actually seen by the author for this field.
    pub parents: Vec<String>,
    pub update: Update,
}

fn hex_id(s: &str, size: usize) -> bool {
    s.len() == size
        && s.bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

impl Change {
    fn validate(&self) -> Result<()> {
        ensure!(self.schema == 1, "Unsupported journal schema");
        ensure!(
            [&self.device, &self.game, &self.vault]
                .iter()
                .all(|s| hex_id(s, 32)),
            "Invalid identity"
        );
        ensure!(
            self.sequence > 0 && (self.sequence == 1) == self.previous.is_none(),
            "Invalid sequence"
        );
        ensure!(
            self.parents.len() <= 128
                && self.parents.windows(2).all(|p| p[0] < p[1])
                && self
                    .parents
                    .iter()
                    .chain(&self.previous)
                    .all(|p| hex_id(p, 64)),
            "Invalid references"
        );
        match &self.update {
            Update::Title(t) => ensure!(
                !t.trim().is_empty() && t.len() <= 512 && !t.chars().any(char::is_control),
                "Invalid title"
            ),
            Update::GameData(id) => ensure!(hex_id(id, 64), "Invalid component reference"),
            Update::RetiredRuntime {
                build,
                digest,
                replacement,
            } => ensure!(
                build != replacement
                    && [build, digest, replacement].iter().all(|id| hex_id(id, 64)),
                "Invalid engine replacement"
            ),
            Update::Asset { slot, digest } => {
                slot.validate()?;
                ensure!(hex_id(digest, 64), "Invalid asset reference");
            }
            Update::Launch { slot, settings } => {
                ensure!(
                    matches!(slot, Asset::Engine(_) | Asset::Runtime(_)),
                    "Expected engine slot"
                );
                slot.validate()?;
                settings.validate()?;
            }
            Update::Favorite(_) => {}
        }
        Ok(())
    }

    pub fn encode(&self) -> Result<(String, Vec<u8>)> {
        self.validate()?;
        let bytes = serde_json::to_vec(self)?;
        let key = Key {
            device: self.device.clone(),
            sequence: self.sequence,
            digest: hex::encode(Sha256::digest(&bytes)),
        };
        Ok((key.path(), bytes))
    }
}

#[derive(Debug, PartialOrd, Ord, PartialEq, Eq)]
struct Key {
    device: String,
    sequence: i64,
    digest: String,
}
impl Key {
    fn path(&self) -> String {
        format!("{}/{:019}-{}.json", self.device, self.sequence, self.digest)
    }
    fn parse(path: &str) -> Result<Self> {
        let (device, name) = path.split_once('/').context("Missing device")?;
        let (seq, digest) = name
            .strip_suffix(".json")
            .and_then(|n| n.split_once('-'))
            .context("Invalid change name")?;
        let k = Self {
            device: device.into(),
            sequence: seq.parse()?,
            digest: digest.into(),
        };
        ensure!(
            hex_id(device, 32) && hex_id(digest, 64) && k.sequence > 0 && k.path() == path,
            "Invalid change path"
        );
        Ok(k)
    }
}

pub struct Journal {
    db: Connection,
    vault: String,
}

impl Journal {
    pub fn open(path: &Path, vault: &str) -> Result<Self> {
        ensure!(hex_id(vault, 32), "Invalid vault ID");
        let mut db = Connection::open(path)?;
        let tx = db.transaction()?;
        let version: i64 = tx.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        ensure!(
            version == 0 || version == 1,
            "Unsupported local journal version"
        );
        if version == 0 {
            tx.execute_batch(
                "CREATE TABLE events (
                vault TEXT NOT NULL, device TEXT NOT NULL, seq INTEGER NOT NULL,
                digest TEXT NOT NULL, game TEXT NOT NULL, field TEXT NOT NULL,
                value BLOB NOT NULL, current INTEGER NOT NULL DEFAULT 1,
                PRIMARY KEY(vault,device,seq), UNIQUE(vault,digest));
                CREATE INDEX tips ON events(vault,game,current,field);
                PRAGMA user_version=1;",
            )?;
        }
        outbox::init(&tx)?;
        tx.commit()?;
        Ok(Self {
            db,
            vault: vault.into(),
        })
    }

    /// Accept a listing relative to changes/. Fetch only new bodies, never
    /// holding the SQLite write lock over network I/O. Missing entries in a
    /// partial listing are not deletions. Recheck all invariants at commit.
    pub fn pull<'a>(
        &mut self,
        paths: impl IntoIterator<Item = &'a str>,
        mut fetch: impl FnMut(&str) -> Result<Vec<u8>>,
    ) -> Result<usize> {
        let mut keys = paths
            .into_iter()
            .map(Key::parse)
            .collect::<Result<Vec<_>>>()?;
        keys.sort_unstable();
        keys.dedup();
        let mut batch = vec![];
        let mut total = 0;
        for k in keys {
            if known(&self.db, &self.vault, &k)? {
                continue;
            }
            let bytes = fetch(&k.path())?;
            ensure!(bytes.len() <= LIMIT, "Oversized change");
            total += bytes.len();
            ensure!(
                total <= 16 * 1024 * 1024 && batch.len() < 10000,
                "Pull in smaller batches"
            );
            ensure!(
                hex::encode(Sha256::digest(&bytes)) == k.digest,
                "Change checksum mismatch"
            );
            let c: Change = serde_json::from_slice(&bytes)?;
            c.validate()?;
            ensure!(
                c.vault == self.vault && c.device == k.device && c.sequence == k.sequence,
                "Change identity mismatch"
            );
            batch.push((k, c));
        }
        if batch.is_empty() {
            return Ok(0);
        }
        let tx = self.db.transaction()?;
        let mut count = 0;
        for (k, c) in &batch {
            if known(&tx, &self.vault, k)? {
                continue;
            }
            if let Some(prev) = &c.previous {
                let ok: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM events
                     WHERE vault=? AND device=? AND seq=? AND digest=?)",
                    params![self.vault, c.device, c.sequence - 1, prev],
                    |r| r.get(0),
                )?;
                ensure!(ok, "Missing or mismatched previous change");
            }
            count += tx.execute(
                "INSERT INTO events(vault,device,seq,digest,game,field,value)
                 VALUES(?,?,?,?,?,?,?)",
                params![
                    self.vault,
                    c.device,
                    c.sequence,
                    k.digest,
                    c.game,
                    c.update.field(),
                    serde_json::to_vec(&c.update)?
                ],
            )?;
        }
        // The parent may belong to a device sorted after its child. Apply
        // edges only after every device chain has passed validation.
        for (_, c) in &batch {
            for parent in &c.parents {
                let n = tx.execute(
                    "UPDATE events SET current=0 WHERE vault=? AND game=? AND field=? AND digest=?",
                    params![self.vault, c.game, c.update.field(), parent],
                )?;
                ensure!(n == 1, "Missing or unrelated field parent");
            }
        }
        tx.commit()?;
        Ok(count)
    }

    /// A writer advances only when its entire accepted chain commits.
    pub fn position(&self, device: &str) -> Result<Option<(i64, String)>> {
        Ok(self.db.query_row(
            "SELECT seq,digest FROM events WHERE vault=? AND device=? ORDER BY seq DESC LIMIT 1",
            params![self.vault, device], |row| Ok((row.get(0)?,row.get(1)?))
        ).optional()?)
    }

    /// Multiple results for the same field are concurrent edits. The caller
    /// resolves them by writing a new change referencing both digests.
    pub fn heads(&self, game: &str) -> Result<Vec<(String, Update)>> {
        let mut stmt = self.db.prepare(
            "SELECT digest,value FROM events
             WHERE vault=? AND game=? AND current=1 ORDER BY field,digest",
        )?;
        let mut rows = stmt.query(params![self.vault, game])?;
        let mut out = vec![];
        while let Some(row) = rows.next()? {
            out.push((
                row.get(0)?,
                serde_json::from_slice(&row.get::<_, Vec<u8>>(1)?)?,
            ));
        }
        Ok(out)
    }
}

fn known(db: &Connection, vault: &str, k: &Key) -> Result<bool> {
    let old: Option<String> = db
        .query_row(
            "SELECT digest FROM events WHERE vault=? AND device=? AND seq=?",
            params![vault, k.device, k.sequence],
            |r| r.get(0),
        )
        .optional()?;
    ensure!(
        old.as_ref().is_none_or(|d| d == &k.digest),
        "Device history fork"
    );
    Ok(old.is_some())
}

#[cfg(test)]
mod tests;
