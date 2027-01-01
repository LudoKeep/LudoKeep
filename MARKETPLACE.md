# Engine marketplace

Open **Add game → Scan library folder** and pick a game folder or a parent containing your collection. LudoKeep searches up to three levels deep, stops at 20,000 entries and skips linked directories. Review each detected title before choosing **Import game**. Detection checks file names. It cannot establish ownership, game edition or complete data integrity.

Select a game in the library and open **Launch with → Manage** to see engines whose required files are present. The card lists the native build for this computer. Expand **Versions & compatibility** for other versions, supported systems, save groups and required files. The rating is your own local score per linked version.

## Initial catalog

| Engine | Release pages | Builds |
| --- | --- | --- |
| OpenLoco | [26.12](https://github.com/OpenLoco/OpenLoco/releases/tag/v26.12), [26.11](https://github.com/OpenLoco/OpenLoco/releases/tag/v26.11) | macOS ARM64, Windows x86-64 and Linux x86-64 |
| OpenRCT2 | [0.5.8](https://github.com/OpenRCT2/OpenRCT2/releases/tag/v0.5.8), [0.5.7](https://github.com/OpenRCT2/OpenRCT2/releases/tag/v0.5.7) | macOS universal, Windows x86-64 and Linux x86-64 |

Build numbers use semantic versions internally. OpenLoco 26.12 appears as 26.12.0. Launch arguments use the upstream [OpenLoco parser](https://github.com/OpenLoco/OpenLoco/blob/v26.12/src/OpenLoco/src/CommandLine.cpp) and [OpenRCT2 parser](https://github.com/OpenRCT2/OpenRCT2/blob/v0.5.8/src/openrct2/command_line/RootCommands.cpp). Matching original game files are required. The app includes no game files or engine binaries. Local profiles for sa_modern, ReSAMP and OpenMW are available under **Manage local versions**.

**Mac warning** — Strict signature verification failed on both Mac releases of both engines in this catalog. The upstream SHA-256 values matched. These are different checks. LudoKeep applies quarantine to downloaded Mac bundles, uses the system application opener for marketplace launches and disables unattended updates for unverified Mac builds. macOS may block launch. No downloaded game engine was launched during validation. Wait for a trusted signed release if macOS rejects the app.

## Installation and updates

1. Inspect **Source** and hover over the digest to see the complete SHA-256. For a remote catalog, review **Package publisher** and approve the public key separately before permitting downloads. A publisher trusted for package installation can distribute executable code.
2. Under **Package checks**, optionally select a trusted existing ClamAV `clamscan` executable. The scanner runs on the staged package. A nonzero exit or process error cancels the install. Scanning is off by default. Checksums, signatures and antivirus results cannot guarantee an engine is harmless.
3. Use **Install** or **Update**. The package is checked against the catalog's exact size and digest. ZIP entries are validated before writing each file in an isolated temporary folder. The installer rejects traversal, links, case collisions and special files. It caps archives at 20,000 entries, 512 MiB compressed and 2 GiB expanded. Linux AppImages are stored directly after verification. No post-install scripts run.
4. LudoKeep retains the previous engine. When replacing the selected version of the same engine, it takes a filtered local snapshot of configured saves under `BeforeUpgrade` in the application data directory. A failed snapshot prevents activation. An absent or empty save profile yields no snapshot. Settings carry forward only for matching save groups.
5. Open **Library** to play. **Roll back** switches to a retained version and disables automatic updates. It does not replace your current saves. The prior snapshot path is shown in version details. Copy the required files while the game is closed if a downgrade needs the older format.
6. **Auto-update** is opt-in for eligible versions. While the app is open and idle, it considers newer native versions from the same GitHub repository in the current trusted catalog. The feed itself is configured in **Storage → Engine & save rules**. The first failed automatic attempt can be retried manually. No public update service is configured by default.

## Maintainer checks

Update `catalog/engines.toml`, review the game detection markers and pin the GitHub release page, asset, target OS, CPU, size, SHA-256 and executable path. Never add arbitrary shell commands to a catalog. Review the upstream source, build process, licensing, signature and malware scan independently before publication. Use the [signed catalog guide](CATALOG.md).

```sh
mise exec -- cargo run --release --locked --example check_releases
mise exec -- cargo clippy --release --locked --all-targets -- -D warnings
mise exec -- ./scripts/test-vaults.sh
```

The first command compares metadata against the upstream GitHub Releases API. For full artifact tests, place the original 12 files from the catalog in an isolated directory under their original filenames and run the following on Apple Silicon. This also downloads one OpenLoco release directly to exercise the HTTPS client. The tests unpack into temporary directories without executing the engines.

```sh
LK_MARKET_FIXTURES=/absolute/path/to/archives LK_MARKET_HTTP=yes mise exec -- ./scripts/test-vaults.sh
```

Without those environment variables, the live transport and upstream checks skip their external work. The regression checks currently expect 12 distinct files and the known Mac signature failures. Re-evaluate both when changing releases. The test harness uses simulated data for version switching. It checks scanner failure handling without a real malware sample or a live ClamAV database.
