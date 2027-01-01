# LudoKeep release roadmap

See the [incremental cloud library plan](SYNC-PLAN.md) for live sync, rollout checks and the remaining backup and game management work.

## Shared engine library

Tested on Apple Silicon with synthetic app and DMG packages, architecture filtering, separate game settings, shared installation, a single queued backup and recovery through an isolated encrypted rclone vault. Compatibility tools and actual gameplay still need platform testing. Packages with symbolic links and installer-only disk images are unsupported.

## Cloud library preview

Tested on Apple Silicon with a clean, temporary rclone configuration. All four encrypted test destinations used local storage. No personal game files or remote credentials are required.

- `mise exec -- cargo clippy --release --locked --all-targets -- -D warnings` passed.
- `mise exec -- ./scripts/test-vaults.sh` passed 16 tests.
- `collection_ui::tests::scheduled_multiple_destinations` persisted schedules, ran six jobs across two encrypted vaults, removed the fixture sources and database, then reinstalled game data, artwork and an engine with a companion file. A Unix fixture executable checked that it could read the restored data and its companion through the normal game launch path.
- `collection::tests::resume_fresh_install_and_detect_corruption` forced small blocks, repeated a backup, deliberately corrupted a remote block, resumed from a verified prefix and checked overwrite protection. Cleanup refused changed files, additional files, an overlapping save folder and a missing cloud block. An intact managed copy could be removed and reinstalled.
- The existing save tests covered encrypted two-device sync, incompatible groups, conflicts, rollback and a child process session. Catalog tests covered signature rejection and offline recovery.
- `mise exec -- ./package-mac.sh` built an ad hoc signed ARM64 app. The Storage preview was inspected using a temporary local database.

## Disaster recovery preview

- `recovery::tests::fresh_restore_from_replica` checks scheduled backup and verification, scope changes, manual retention, a second encrypted vault, a fresh portable database, light and full restores and launch with a recovered save. The test deletes only its synthetic source tree and confirms that replay cannot overwrite newer local progress.
- `key_kit::tests::kit_restores_remote_credentials` encrypts the disposable rclone config, rejects an incorrect passphrase and existing output, compares restored bytes and reads the remote list with the recovered file.
- See [Recovery guide](RECOVERY.md) for coverage and exclusions. The Storage preview uses a simulated remote label. No real provider or credentials were used.
- Rust reports a future compatibility warning from the transitive dependency `proc-macro-error2` 2.0.1. Review before changing toolchains.

## Engine marketplace preview

- The [marketplace guide](MARKETPLACE.md) records the exact source releases, trust model and validation commands. The GitHub metadata check matched 14 target entries across four releases. Two universal builds share bytes across CPU targets.
- The full fixture run passed 21 tests with the archive directory and live HTTPS check enabled. It covered 12 package hashes and extraction, detection, rejected paths and links, the scanner failure path, pre-update save filtering, side-by-side installation and persisted rollback.
- All four upstream Mac app bundles failed strict signature verification. Quarantine checks passed. No downloaded engines were executed. A matching digest does not prove an engine is safe. A live antivirus installation, successful upstream Mac signature validation and gameplay tests are still outstanding.

## Library and save history

- Added per-title details, local artwork matching, opt-in Steam lookup, play history, filters, collections, tags and favorites. Tested OpenTTD with LK_STEAM_HTTP=yes and the disposable vault suite. A local signed test catalog included 50,587 Steam mappings and 12,368 save rules. Nothing was published.
- Added per-version comparisons, file lists, PNG/JPEG previews and selective restore. The two_devices test exercises stale and invalid selections, deleted slot recovery, preservation of unrelated progress, sync to another device and preview without installing the screenshot. Run `mise exec -- ./scripts/test-vaults.sh` with disposable local crypt remotes created by the script. The offline run reported 26 passes. Live Steam and external package tests require their environment flags and otherwise return early.
- Marketplace updates snapshot matched save files locally before switching engines. Screenshots require separate supported image files in the save profile. Real game save compatibility needs platform-specific checks.

## Remaining milestones

1. Validate provider interruption, quota handling, large libraries and real-world recovery on the release platforms.
2. Validate eligible signed engines and automatic updates on each platform. Test real gameplay and optional antivirus integration before public beta.
3. Check artwork matching and playtime with third-party launchers across platforms.
4. Verify linked-file saves and game-generated screenshot layouts on actual engines. Test pre-upgrade recovery on each platform.
5. Public beta. Review package and update signatures, malware checks and community contributions. Test macOS notarization, Windows signing, Linux packaging and clean installs. Public deployment requires authorization.
6. Optional extensions. Controller fullscreen mode, Steam Deck, mods, LAN transfers and rclone VFS streaming with bounded local caching.

## Import, storage and sessions

- Run `mise exec -- cargo clippy --release --locked --all-targets -- -D warnings`, `mise exec -- ./scripts/test-vaults.sh` and `mise exec -- ./package-mac.sh`. The Apple Silicon fixture run reported 30 passes. Optional network and upstream fixture checks require the flags above. The standalone server browser has its own build and tests.
- `stores::detect_store_installs` detected Steam and GOG fixtures, deduplicated overlapping roots and rejected an escaping install directory. `imports::import_restart_uninstall_reinstall` verified queue persistence, remote binding, separate game and engine backups, byte accounting, cancellation, unencrypted-remote rejection, cloud-only linking, source changes, managed removal and verified reinstall. No real provider or real Trash action was exercised.
- `sync_ui::tests::stop_session` launched a disposable child, rejected a request targeting another index, confirmed the running and closing states, terminated the child and restored the last written save to a fresh path after exit.
- Rendered setup, storage, import and running states with an isolated example library. Checked the temporary Display overlay against copies of the five local game language tables. An independent GXT reader found 72 new entries per language and all previous entries preserved. Interactive verification in the game remains outstanding.
