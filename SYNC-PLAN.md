# LudoKeep cloud library plan

Design record and acceptance criteria for incremental library sync. This describes the target behavior. Check the code and test results before treating a milestone as available. Keep this document current when a decision changes.

## What the user should experience

Connect an encrypted rclone library on a fresh Mac and see the collection in Home. Opening Home should never require downloading a game or reading every file index. On later launches show the cached collection immediately, including offline. Installing, changing or removing a game on one computer must preserve the ability to restore it on another.

**Three independent questions** drive the interface.

- **Installed here?** Check local paths and compatible launchers on this device.
- **Backed up?** Compare the selected vault's verified versions with current local content. Show pending changes, failed work, stale checks and unavailable storage honestly.
- **Saves synced?** Use the separate save history and compatibility rules for the selected engine. A backed-up game can have unsynced saves.

## Implementation checkpoint

The [fifth checkpoint](#fifth-checkpoint--game-details-files-and-restore) covers the new game screens. The third checkpoint describes live Home sync. See the [fourth checkpoint](#fourth-checkpoint--assets) for asset coverage and rollout. Earlier checkpoints are historical.

- **v1 background refresh** uses [inventory-v1.sqlite3](src/collection/cache.rs) beside the local library. A fresh listing determines membership. Reuse a descriptor only after checking its digest and decoding it again. A miss or invalid entry triggers a fresh download. Initial connection, explicit verification, restoration and removal continue to use the existing remote paths. This still lists all descriptor names and decodes each current descriptor. The cache contains unencrypted metadata including relative file names. It is disposable, restricted to the user on Unix and can retain old entries until removed with the app closed.
- **v2 prototype** supports title, favorite and original data snapshot reference edits. [SQLite replay](src/journal.rs) stores accepted events and current field values in a single transaction. The newest accepted row for each device doubles as its checkpoint. The caller supplies a stable vault ID and a listing. The [fixture](src/journal/tests.rs) uses `LudoKeep/v2/<vault>/changes/` with 32 lowercase hexadecimal characters per vault, game and writer ID, 19 decimal digits per sequence, and a SHA-256 digest in the name. The desktop UI still runs v1. The new commands operate on a separate stage.
- **Low-level batch replay bounds** are 64 KiB per change, 10,000 new changes and 16 MiB of new bodies per pull. A gap, invalid parent, fork or malformed record rejects this whole batch. A caller must retry with the missing history. The prototype still examines all supplied names. Do not infer constant-time discovery from the number of downloaded bodies.
### Second checkpoint — incremental discovery, outgoing changes and migration

- [Discovery](src/journal/discovery.rs) lists writer IDs and only the next needed 128-record range for each writer. Range numbers are zero-based, padded to 19 digits. The first range holds sequences 1–128. Each change commits separately. On a gap, invalid field parent, failed read or fork, keep the valid prefix and let other writers advance. A subsequent pass can retry the blocked writer. A completed historical range needs a separate audit to detect late forks.
- [Transport](src/sync_stage/transport.rs) requires an encrypted rclone source and checks the 32-byte lowercase hexadecimal identity at `LudoKeep/v2/identity` against the staged vault ID before pulling. Discovery listings and individual records are each capped at 64 KiB. One pass reads at most one range per writer. Check the returned `more` and blocked writers. The current command performs one pass only.
- [Outgoing changes](src/journal/outbox.rs) commit the per-vault writer ID, local field state and exact queued bytes together. Publication retries use the same digest and sequence. Remove the pending row only after identical readback. Concurrent field heads require explicit resolution against the exact alternatives reviewed. The live transport added in checkpoint three uses the same exact-byte readback rule.
- [Migration](src/migration.rs) groups v1 game data by normalized title to detect ambiguity. Only a consistent remote receipt or exact managed installation path proves a local binding. A unique cloud-only data snapshot can seed a game without a local favorite. Derive the initial game ID from the vault and first data snapshot digest, then retain this ID across later versions. Preserve all component references locally even where a typed v2 edit does not exist yet. Save history stays separate.

#### Running the migration commands

Use the newly built executable through mise from the project directory with an external `CARGO_TARGET_DIR`. These commands run before the UI starts. They do not switch the active database.

1. `mise exec -- cargo run --release --locked -- --preview-library-migration` reads the selected vault's v1 descriptors and local library, reports matches and review items, and compares fingerprints against an existing stage. It does not verify game payload blocks.
2. `mise exec -- cargo run --release --locked -- --stage-library-migration` creates `staged-v2.sqlite3` beside `library.json` only for a legacy vault with no v2 identity. The provisional vault ID is local. Pending v1 transfers prevent staging. A temporary database holds the original JSON bytes, input fingerprints, inventory references, bindings, review items and initial journal edits. Check integrity and source stability before publishing the file locally without overwriting. Repeating with unchanged inputs is a no-op. Changed inputs preserve the old stage and require review.
3. `--pull-staged-library` only works after a matching cloud identity exists. It updates the staged journal, never the original library. Activation is a separate operation in checkpoint three.

The stage contains private plaintext metadata, a durable writer identity and pending edits. Keep it in the local application profile. Never distribute it, treat it as a cache, or clone it to start another writer. Leaving the stage inactive preserves the v1 workflow. It is a point-in-time copy. Reconcile later v1 edits before any cutover.



### Third checkpoint — live metadata and Home

**Scope.** The live encrypted journal synchronizes titles, favorites and original game data references. The local `library.json` remains a persistent device view and launch configuration. SQLite holds the journal, identity, binding history, unapplied alternatives, accepted baseline and outgoing bytes. The application profile currently supports one active journal. Other remote aliases are not interchangeable. No automatic deletion propagates to the vault.

**First device.** After preview and staging, run `mise exec -- cargo run --release --locked -- --activate-library-sync` with an external build target. Only one device should initialize a vault. The [transport](src/sync_stage/transport.rs) refuses a nonempty unidentified v2 root, divergent identities, duplicate names and forks. It writes the identity without replacing an existing one and reads it back. Rclone cannot guarantee atomic creation across all providers. Never race two initializers. Retry interrupted setup with the original stage. A missing marker on an active source must be investigated.

**Checks.** Activation verifies descriptor and block availability for referenced game data, checks the projected Home mapping and original source stability, audits historical journal paths and bytes, sends pending edits, then audits again. Only after readback and an empty outgoing queue is the local activation marker committed. Block presence does not prove full binary integrity. The existing install, removal and verification workflows still do their own checks.

**Other devices.** Select the same encrypted library and use Storage → Join existing library sync. A fresh profile adopts the existing identity and replays cloud edits first. Never copy a writer database between computers. A joined game can be shown as Cloud only without downloading its payload. The fourth checkpoint adds asset installs. Save profiles and portable settings still use the recovery workflows.

**Steady state.** [Live sync](src/sync_stage/live.rs) runs in a background worker at startup, after local saves and roughly every five minutes when idle. Storage shows status, retry and Sync now. The worker retries failures after a minute. [Reconciliation](src/sync_stage/reconcile.rs) records known local edits against the accepted baseline before pulling. It then checks fresh v1 membership using the descriptor cache and adds unambiguous new entries. Separate fields merge independently. Competing journal heads are retained for review in Storage. A gap, incompatible source, unresolved conflict or missing reference can pause the Home update. The last accepted library remains available.

**Home.** [Projection](src/sync_stage/projection.rs) binds records by stable ID, verified managed target or remote-scoped receipt. It preserves installed files, local engines, preferences, save settings and sessions. A newer data reference may retarget a missing managed installation without modifying an installed version. The foreground rejects stale worker results after edits or source changes, saves the local view, and then records accepted baselines. Storage and Home hide inactive-vault managed cloud-only entries. The v1 recovery code allows renamed game data only with a matching recorded snapshot reference.

**Scope after the six milestones.** Typed journal configuration references and persistent remote hiding remain future options. Configuration uses recovery points. The v1 bridge still enumerates descriptor names and reuses cached descriptions. A single local remove does not delete the remote entry and rediscovery may bring it back. Do not equate metadata sync with game payload coverage or save sync. Preserve the writer database on rollback and never merge a pre-activation writer backup back into an active history without auditing its head.

## Starting point (historical)

Earlier checkpoints below describe each build at the time. The six-milestone report at the end supersedes their limits.


- [Library](src/main.rs) persists local state in `library.json`. [Home](src/cinema/home.rs) reads those entries. [Import and discovery](src/imports.rs) can populate unambiguous data snapshots on initial connection. Refreshing Storage does not continuously reconcile Home with the active vault. The current cloud-only label derives from missing managed components, which alone cannot establish remote availability.
- [Collection storage](src/collection.rs) already shares content-addressed blocks and immutable component indexes under `LudoKeep/v1/collection`. The original uncached listing fetches each index. Reuse this storage. The proposed library protocol version is separate from its file descriptor versions.
- Imports, newly acquired artwork and engine packages already queue backups in supported cases. Daily checks and [recovery points](RECOVERY.md) are separate options. Repeated changes to arbitrary game folders are not automatically covered by the import receipt.
- [Install today](src/cinema/detail.rs) starts [restoration](src/recovery.rs) of missing managed components. Existing store files are retained when switching to cloud only. Store handoff, component selection and the new management pages below are design targets.

## Where state belongs

| State | Authority and lifecycle |
| --- | --- |
| Shared library | Encrypted vault. Stable game IDs survive renames. Keep metadata, favorites, collections, engine preferences, distinct play sessions and references to versioned components. Use separate IDs for different editions. |
| Local SQLite | Cache the shared view per vault, applied changes, checkpoints, conflicts and thumbnail references. Keep durable pending edits, device identity, installation bindings, transfer progress and local preferences separate from rebuildable tables. Never sync a live database file. |
| Components | Store game data, launchers, engine builds, mods, artwork and approved configuration as independently verifiable versions. Reuse shared engine builds. Download payloads on demand. |
| Saves | Keep existing filtered, versioned sync, with per-engine compatibility groups and conflict handling. Reference the profile from the game. Avoid double backup through folder discovery. |
| Secrets and machine details | Keep credentials, absolute paths, scanner settings, launch trust and machine-specific arguments local. Use the separate offline recovery kit. |

Example logical layout for a managed game. Folder names are for people. The ID in the game record identifies the game even if a title changes.

```text
Games/GTA Vice City/
  Original Game Data/
  Engines/reVC/1.0/
  Mods/
  Artwork/
  Configuration/
  Saves/
  game.json
```

A component can map to an existing Steam or GOG folder, shared engine, or external save directory. Record the binding locally. Do not silently relocate files, duplicate shared builds, follow arbitrary links or upload paths from another device. Keep managed base data separate from modifications where supported. An imported folder may already contain mods. Label its provenance accurately.

## Sync protocol

Use small immutable records inside the encrypted vault. A 200 MB catalog rewrite for a favorite change is unacceptable. No shared counter, mutable global head or need for atomic updates across providers. A device has a durable unique writer ID and advances its own sequence. A checkpoint records each writer's last contiguous sequence and digest.

The [v2 journal prototype](src/journal.rs) models a record under `changes/<device>/<range>/<sequence>-<digest>.json` relative to a vault-specific root. The device sequence starts at 1. Two kinds of references serve different purposes.

- `previous` is the preceding digest from **this device**, across all fields and games. It detects missing history.
- `parents` names the edits this update supersedes for **this field of this game**, including other devices. Two edits to the same field that share a parent remain independent alternatives. Resolving the conflict references both digests.

Keep the v1 inventory cache independent from this protocol. A cached component listing cannot establish which v2 changes have been applied.

1. **Write locally.** Commit the intended edit and a durable outgoing record together. Bind work to the vault identity as well as the configured source. A renamed or repointed rclone alias needs identity checks. A restored clone must start a new writer identity.
2. **Publish dependencies first.** Upload and read back changed blocks, then their immutable component manifests. Publish the change last. Include a schema version, device ID, sequence, previous digest, stable entity identity and typed change. Bind the immutable object name to the digest of its bytes. Persist those exact bytes for retries. Do not embed binary payloads or full file inventories.
3. **Discover changes.** Use bounded per-device listings or small immutable summaries to discover new writers and revisions. Never depend on a single overwritten pointer. List or probe recent ranges and periodically reconcile missed writers. Avoid a full historical listing on each refresh. Treat hints as accelerators. Missing listings, partial uploads and temporary provider errors are never evidence of deletion.
4. **Pull and validate.** Fetch only unseen records after each checkpoint. Check namespace, size, supported schema, hash, sequence continuity and predecessor. Reject invalid paths, IDs, references and excessive expanded size. Buffer out-of-order records. Retry a gap without advancing past it. Quarantine divergent records at the same sequence. Exact repeats are harmless.
5. **Apply transactionally.** Commit the local changes and their checkpoint together in SQLite. Replay after a crash must give the same result. Keep unresolved alternatives visible and durable. Publish a refreshed Home view after commit. Ignore stale work from a previously selected vault. On network failure keep the last good view with its check time and retry with backoff.
6. **Reconcile conflicts.** Ordering is per writer. Across writers use observed base versions or causal context to distinguish a new edit from concurrent edits. Merge independent fields, deduplicate sessions by ID and retain concurrent incompatible revisions for user review. Do not settle conflicts by arrival time or device clock. A resolution is another change referencing the alternatives. Explicit remote removal needs a durable deletion record. Local uninstall never emits one.

For example, a Mac at writer A revision 42 and writer B revision 7 receives A44 and B8. If a batch fails on the gap, roll it back. The scheduler can retry independent B8 in its own batch while waiting for A43. It must verify A43 and A44 in order before recording A44. An unknown change schema pauses affected replay. Database schema migrations are local application upgrades, independent of this change history.

### Fresh installs and repair

Periodically publish a compressed, verified **library checkpoint** with the per-writer positions, component references and conflict state. Split large checkpoints into independently fetched chunks, with a small immutable descriptor published last. Keep artwork and detailed inventories separate. Reuse unchanged chunks. Validate before replacing a working cache, then replay every writer beyond the recorded positions, including newly discovered writers. Fall back to an older valid checkpoint or rebuild from retained history if damaged.

A checkpoint accelerates discovery. It does not replace component backups, save history or disaster recovery points. Retain old records and referenced blocks until a separate retention policy accounts for offline devices, conflicts, rollback and shared references. Initial implementation does no automatic pruning.

## Automatic backup by default

- On import show the destination and scope. For approved game components, queue backups after import, engine or mod changes, artwork downloads and configuration edits. Watch for storefront updates. Reconcile periodically and at startup to catch missed events. Scan locally while idle, coalesce changes and retry interrupted jobs. Avoid uploading mid-write files during play or storefront updates.
- Keep the latest verified version while a replacement is pending. Review unknown files, sensitive or hidden additions and scope expansions before uploading. Exclude caches, temporary files and secrets. Surface exclusions. Never silently claim full coverage when a file cannot be classified or read.
- A missing folder can mean an offline disk. Preserve history, distinguish disconnected paths from intentional uninstall, and offer Locate. Deleting local data never propagates as cloud deletion. Only show **Fully backed up** when all in-scope changes are covered. Show the last check separately from a full integrity verification.

## Game details and installation

Use a dedicated opaque tab strip below the artwork, equal vertical padding and the active underline at the bottom. Keep Play or Install, engine selection, favorite and Manage accessible across tabs. Make installation, backup and save status separate links. Manage includes Show in Finder, Edit game and the appropriate uninstall action.

1. **Overview.** Prioritize description, genres, screenshots, developer, release, source, playtime and session history. Follow the persistent backup indicator to Files & backups. Keep Cloud saves, Engines and Artwork available as their own tabs.
2. **Files & backups.** Show source, local breadcrumb, size, Finder and Uninstall. Compare each component on this device with the named provider. Show automatic backup, pending count, progress, last check, Back up now and version history. Expand rows to inspect files, locations, changed items and exclusions. Link saves to their own history. Reserve mods for supported workflows.
3. **Install from cloud only.** Offer Restore from the selected vault, Install via the original store where supported, or Locate existing installation. Preview required data, optional compatible engines, mods, artwork and configuration, versions, destination, download size and free space. Stage and verify downloads, resume safely, avoid overwrites and reconnect components. Keep saves separate. Require review before running untrusted or incompatible software. Return to Play only when ready.

Before local removal verify recoverability, explain which files and saves remain, and warn about unsynced changes. Steam or GOG owns its installation. Hand off or show instructions and confirm what happened by checking local state. Managed removal retains tree checks, save overlap checks and explicit confirmation. Restoring from the cloud creates a separate managed install. Store licensing, compatibility and a working native engine still matter.

## Delivery sequence and release gates

These are acceptance targets, not a report of completed tests. Keep the old read and restore paths available until migration and rollback are proven.

1. **Local replay.** Exercise immutable changes and SQLite in isolation. Test duplicate delivery, gaps, malformed objects, forks, transaction rollback, restart, two writers, independent vaults and schema upgrades.
2. **Transport and cache.** Use disposable encrypted remotes. Test retries, partial publication, stale listings, offline startup, source switches during a fetch, changed aliases and fresh-device replay. Verify an unchanged refresh fetches no component indexes or game bytes.
3. **Migration.** Start with a read-only inventory of v1 and a copy of local JSON. Match stable component IDs and receipts, flag duplicate names, multiple versions and uncertain bindings. Produce a dry-run report. Preserve settings, histories, pending transfers, save profiles and legacy paths. Import idempotently into a separate database. Compare old and new views before enabling new writes. Keep v1 and the original JSON intact. Roll back by disabling the new path and preserving pending work. No live vault migration during fixture development.
4. **Dynamic Home and checkpointing.** Reconcile only the active vault's entries with local installs. Preserve local-only games when switching. Test a large synthetic catalog, corrupt checkpoint fallback, thumbnail caching and incremental request counts. Reconcile legacy writes during transition or explicitly gate older writers.
5. **Backups and UI.** Test missed filesystem events, concurrent edits, exclusions, unknown files and an interrupted store update. Exercise all three layouts at narrow and wide widths. Import, verify, uninstall a fixture, restore on a fresh device and verify game data, engine bindings and save history. Confirm no cloud deletion or local overwrite.
6. **Rollout.** Validate bandwidth and provider limits before enabling background writes broadly. Keep deployment separate from prototype work. Preserve active sessions and transfers. Never use personal data as test fixtures.

Use project-pinned mise tooling from the project root with a build target outside the source tree. Run `mise exec -- cargo fmt --check`, `mise exec -- cargo clippy --release --locked --all-targets -- -D warnings` and `mise exec -- ./scripts/test-vaults.sh`. The last command creates isolated encrypted fixtures.

## First checkpoint verification

On Apple Silicon, formatting and strict Clippy passed. The isolated script passed 5 library tests and 61 application tests. No optional public Steam requests were enabled. The encrypted journal fixture fetched one record initially, zero after reopening SQLite, one after a new edit and two on a fresh device. The synthetic 10,000-game test fetched only the added favorite edit on the second pass. This measures record fetches, not provider latency. Two writers converged after an explicit resolution, and invalid batches preserved the prior position. The v1 tests covered damaged cache entries, isolation by remote, fresh membership and unavailable cache storage.

## Second checkpoint verification

The locked release build, formatting and strict Clippy passed on Apple Silicon. The isolated test script passed 12 library and 65 application tests. No optional public network tests were enabled. The existing transitive `proc-macro-error2` future compatibility advisory remains.

- [Encrypted integration tests](src/sync_stage/tests.rs) staged a synthetic legacy library without losing unknown fields, repeated staging unchanged, refused changed inputs, rejected absent or incorrect vault identities, published through the fixture-only adapter, rebuilt a fresh peer and pulled a favorite edit back. The original JSON and v1 snapshot were unchanged.
- The encrypted range test withheld change 127 of 129. The receiver retained the first 126, resumed through 128 after repair and fetched 129 on the next pass. Separate unit tests cover concurrent writers, blocked writers, exact retries after lost acknowledgments, bad readbacks, conflict review and batch rollback.
- Local rollout stopped at **inactive staging**. A read-only preview, local stage and repeat preview agreed on both game bindings and eight component references with no ambiguous game matches. The six queued edits contain only title, favorite and game data reference per game. Checked SQLite integrity, file permissions, edit digests and byte equality of the original JSON. The active app remains on v1. No v2 marker or data was written to the personal remote. This verifies metadata mapping only, not every payload or a complete restore.

## Third checkpoint verification

Live sync is active on the rollout Mac. This supersedes the inactive staging status above.

- Formatting, strict release Clippy and the isolated encrypted suite passed with 12 library and 74 application tests. Two simulated devices exercised offline edits, conflict resolution and recovery after interrupted acknowledgments. The worker now hands the lock to the UI through the Home commit and explicitly releases it afterward.
- A read-only preview matched two games and eight component descriptors. Activation on the encrypted Google Drive remote published the vault identity and six changes. The audit read back all six changes. SQLite passed its integrity check and the outgoing queue was empty.
- The installed app matched the packaged build and passed strict signature verification. The first Home update took about 90 seconds. A file open stalled and then resumed without intervention. The cause remains unknown. Both games acquired their sync bindings and accepted baselines. Every pre-existing JSON field matched the rollback copy.
- Keep the prior app and local state backups. Audit remote history before reusing a writer database from backup. Join the existing vault on other devices. Only titles, favorites and game data references use this journal today. A complete payload restore on another physical Mac remains unverified.

## Fourth checkpoint — assets

Track banner, cover, linked engines, shared runtime builds and one explicitly selected mod folder per game. Each asset slot has an independent journal history. Device paths and executable permissions stay local. Older clients must upgrade before replaying new journal fields or reading mod descriptors.

Use the existing immutable snapshot store and persistent Transfers queue. Recover missing legacy receipts only from exact local content matches. Recheck approved assets while idle and bind automatic jobs to the vault identity and inspected bytes. Pause for review on expanded scope or unsafe files. Keep prior versions available. Restore into managed locations without overwriting local edits. Test with isolated encrypted storage before deployment.

### Asset implementation and limits

- [Journal](src/journal.rs) and [receipt reconciliation](src/sync_stage/asset_refs.rs) store independent references per game for banner, cover, mods, individual named engines and shared build IDs. SQLite remembers observed receipts. Unchanged local receipts cannot revert another writer. Concurrent changes preserve competing heads for Storage review.
- [Asset checks](src/assets.rs) use the live worker and the current encrypted inventory at startup and roughly every five minutes while idle. Sync now forces a check. Enrollment follows a previous backup receipt or a matching legacy version. The app can also queue its own content-addressed artwork. External legacy paths without a match require manual backup. Shared packages are deduplicated by local source.
- [Safety checks](src/asset_scan.rs) compare file membership, require a quiet period and flag unsafe names, links and hidden items. They cannot detect arbitrary sensitive content. The [persistent transfer queue](src/imports.rs) checks the vault identity and the [packer](src/collection.rs) checks the approved inventory and each block before transmission. Original versions survive failures. Inspect Transfers for stale jobs and Storage for review items.
- [Mods](src/mods.rs) supports one dedicated external folder. Initial approval covers its full contents including hidden files. Copies install separately. Neither restoring nor unlinking installs a loader or modifies a game folder. Recovery points include approved mods and discard the local enrollment on restore.
- Engine and artwork installs are explicit. No device launch arguments are imported from the journal. Keep game data, configuration changes, arbitrary storefront updates and save sync separate. Automatic checks currently cover assets on games bound to the active vault. Future work includes filesystem notifications, review of folder additions, verified local versus remote differences in Home, and scoped updates to original game data.

### Fourth checkpoint verification

- Formatting, strict release Clippy and the isolated encrypted suite passed on Apple Silicon with 13 library and 81 application tests. The existing transitive proc-macro-error2 future compatibility advisory remains.
- Tests covered two-device artwork discovery, five independent asset kinds, competing receipts, vault mismatch, changed blocks during transfer, scope expansion, pause and restart, cover and shared runtime installs, mod enrollment and recovery from a replica. These fixtures use local encrypted rclone destinations. A second physical Mac and the personal vault were outside this test run.
- Verified the signed ARM64 build, idle state, database integrity and empty outgoing queue. Installed by reversible swap with the app closed. Verified the installed bundle against the package and compared the local JSON and writer database byte for byte before and after. The first live asset check is pending the next launch. Keep the previous bundle for rollback, with the older journal compatibility limit above.

## Fifth checkpoint — game details, files and restore

Implement the three approved views together. Use the compact artwork header and opaque tabs across Overview, Files & backups and the inline restore preview. Route Install from Home and Storage through the same review. Keep store removal under the store's control. Check the selected encrypted backup before removal. Verify optional component choices, free space and the destination before installing. Only offer configuration from recovery points, since the journal has no independent settings payload. Test window widths of 860 and 1220 and use isolated encrypted fixtures.

### Implemented screens

- [Game details](src/cinema/detail.rs) uses one banner and an opaque navigation strip with separate installation, backup and save links. Manage exposes Finder, editing and removal. [Overview](src/cinema/overview.rs) shows description, tags, activity, details and up to two cached screenshots from Steam metadata lookup.
- [Files & backups](src/imports/files.rs) compares device and named vault by component. Expand rows to inspect individual files, linked versions and differences. The background listing compares structure and metadata. Check contents compares local block bytes. Verify downloads a cloud version. The automatic switch is library-wide for enrolled artwork, engines and mods. Existing game data changes still need explicit backup.
- [Restore preview](src/restore.rs) is inline on Files & backups. Home and Storage offer the same review, including size, location, component choices and a trust check for executables. [Installation](src/install.rs) verifies the active source and selected descriptors, checks actual space and reusable files, installs optional components before data and reconnects only if the game is unchanged. Mods stay in separate managed storage. An existing folder can be linked without certifying its contents.
- [Store removal](src/imports.rs) verifies the local tree and remote copy before handoff. Steam can open its library entry with an app ID. GOG uses instructions. The running app watches the original path and waits for the folder to disappear while its parent remains available. A store that leaves files behind may need manual review. Store clients own installation licenses and removal.
- Remaining limits include full configuration selection from the restore preview, store-specific detection of residual files, and testing against real Steam, GOG and a second Mac. Synced slots restore the referenced version. Other versions remain inspectable and verifiable. No journal history is rewritten by the preview.

### Fifth checkpoint verification

- Formatting and strict Clippy passed. The isolated suite passed 13 library tests and 90 application tests. It exercised an encrypted restore to a separate destination with game data, shared engine, cover and mods, including changed vault, stale game state, existing files, resumed verification and relinking. UI tests cover preview selection and cancellation, tab navigation, status links and header layout. A temporary store folder test covered removal and an unavailable parent directory.
- Rendered the three views against a synthetic library at 860×620 and 1220×800. Fixed an overlap between the navigation and content, then repeated the visual checks. The ARM64 production bundle passed signature verification and an isolated CLI startup check. Installed in Applications with the app closed, compared the installed bundle with the package and retained the previous app.
- The profile had six queued asset reference updates before installation. No game or transfer was running. SQLite passed integrity checks and the JSON, writer database and queued records matched byte for byte after the swap. Remote publication of those pending changes remains unverified. No live store removal or personal cloud restore was performed.

### Follow-up — file review and uninstall

- Manual backups from the game page use a [review sheet](src/imports/files/review.rs). A background inventory shows component sizes, hidden files first, and expandable locations. The queue persists a digest of each reviewed folder listing. Packing rejects a changed listing before uploading. This checks names, sizes and metadata, not same-size content changes. Automatic approvals retain their separate content checks.
- [Artwork](src/imports/files/art.rs) shows cover and banner previews with separate local and cloud status. Paths, differences, versions and verification live under Details. Engines links to the expanded Files & backups row. Cloud-only engine installation remains available on Engines.
- Uninstall offers no keep-files transition. Standalone folders require explicit Trash confirmation and matching data. Managed installs retain verified eviction. Steam and GOG require store removal. For CrossOver, open Steam in the named bottle manually. Keep LudoKeep open during handoff. An externally linked launcher alone is ineligible for removal.
- Verified formatting, strict Clippy, 13 library and 93 app tests with disposable vaults. Checked rendered sheets and art cards at 860 and 1220 pixels. Verified the packaged signature, isolated startup, installed bundle and unchanged library and sync database hashes. Store removal was simulated with temporary files. No live uninstall or upload was performed.

### Follow-up — quiet completions and current file status

- Background uploads still populate Transfers and save receipts. Routine queued, verified and synced events no longer write a persistent success banner. Explicit verification results, warnings and actionable prompts remain visible.
- Recheck the last inspected game when its backup completes, even on Overview. Discard the previous scan receiver and poll the replacement before drawing the status links. A newly verified source and vault receipt supplies the comparison version while the journal catches up. Reconciliation clears this temporary state. Restore still reads the confirmed journal references.
- Regression coverage includes same-version uploads, late scan results, subsequent local changes, a previous journal reference, persistent warnings, and scheduled verification across two encrypted destinations.

### Layered save discovery — implementation and verification

1. Respect configured per-engine profiles, explicit opt-outs, and server progress. Resolve known engines with verified game markers before bundled game rules. Scope native reVC to Vice City slots.
2. For an unresolved game, compare bounded metadata before launch, during play and after exit. Rank changed slots ahead of existing save-like files. Present candidates with their file scope in Cloud saves. Never silently enroll guesses.
3. Persist a confirmed choice in the current engine profile. Allow optional encrypted sharing of a portable rule within the same library. Review on receiving devices.
4. Exercise first launch, repeated sessions, false positives, ambiguity, changed identities, encrypted fixtures and the UI. Package outside the project and install only while idle.
5. Use compact file rows and optional local/cloud details across groups in the game sidebar layout.

- [Engine rules](src/rules.rs) match exact executable names plus data markers for supported native imports. [Observation](src/discovery.rs) samples metadata in bounded game-specific locations. The scanner considers up to 32 directories, 2048 entries per directory and three nested levels, with up to eight candidates for review.
- [Session and review](src/sync_ui/search.rs) starts a prelaunch check on a worker, samples during tracked play and checks once after exit. Received matches never enroll themselves. Confirmed settings persist in the existing profile. [Portable hints](src/discovery_portable.rs) are opt-in, encrypted and independently reviewed. They are separate from save history and the metadata journal.
- Known limits include launchers that detach from the tracked process, writes preserving size and timestamps, and nonstandard layouts. Runtime changes can come from other apps. Cross-platform translation of inferred folders is not implemented.
- Verified 13 library and 110 application tests, formatting, strict Clippy, isolated startup and signed bundle comparison. A fixture launched a child game, detected its new slot, reviewed the candidate, reloaded the saved engine profile and backed up two slots while excluding settings. Inspected synthetic views at 860 and 1220 pixels. The installed app recognized native reVC on reopen. No real game session or live save transfer was used for testing.

### Left-pane game details — installed and verified

- Replace the horizontal detail tabs with a persistent game sidebar. Keep Home, Manage, favorite, Play or Install and the engine picker available while the right pane scrolls. Keep the cinematic artwork on Overview.
- Use compact component lists with separate local and cloud details. Expose file inspection, versions and paths on demand. Keep backup review, cloud-only restore and verified store removal intact.
- Move session history and configuration to dedicated destinations. Use Storage for library recovery points.

- Initial navigation tests passed across eight destinations, including return to filtered Home. The restore preview stacks its panels when the content area is narrow. Synthetic previews at 860 × 620 and 1220 × 800 informed the sidebar spacing.
- Final checks passed with 13 library tests and 111 application tests using isolated vaults, including favorite changes from the sidebar, component status and adaptive restore. Formatting, strict Clippy, isolated startup, deep signature verification and comparison of the installed bundle with the packaged build passed. Updated /Applications/LudoKeep.app while idle and reopened it. Library JSON and staged database hashes matched across the swap. No live restore, removal or upload was used for testing.

### Files & backups polish — installed and verified

- Place local installation actions in Manage and local content checks in Tools. Keep the last listing time and refresh beside the page title.
- Share the device and cloud action layout across original data, engines, mods and artwork. Keep transfer progress, version inspection, backup review and store-specific uninstall safeguards.
- Reduce the footer to the library-wide automatic asset switch, Storage and Transfers. Check compact and wide layouts before the local update.
- Verified game data, engine, mod and artwork previews at 860 and 1220 pixels. A Steam fixture exercises Manage and Tools, checks the local contents and confirms the fixture and upload queue are unchanged.
- Verified formatting, strict Clippy, 13 library and 112 application tests with isolated vaults. Checked startup with an empty home, verified the signed release and compared the installed app byte for byte. The app was closed and remained closed. Library JSON and staged database hashes matched across the swap. No personal game was removed or uploaded for testing.

## Six milestones — cloud library

Work in tested increments. Keep private libraries intact and track real-device validation separately from fixture results.

1. **Backup coverage**. Discover changed, missing and new originals including storefront updates. Require approval before expanding upload scope. Distinguish save, settings, metadata and package coverage.
2. **Fresh-device restore**. Rebuild Home from encrypted storage. Select portable settings with data, compatible engines, artwork, mods and saves. Revalidate local bindings.
3. **Library health**. Report covered games, changes, review, unprotected saves and storage usage. Filter to affected games with relevant actions.
4. **Everyday controls**. Improve storage, transfer progress and retry history, Home indicators, save discovery and recovery and central preferences.
5. **Mods**. Support independent mod backups, enablement, ordered profiles, compatibility and version rollback.
6. **Reliability**. Incremental inventory and checkpoints, vault profiles, conflict handling, interrupted transfer recovery, and second-device and store lifecycle testing.

Release gates include isolated encrypted tests, formatting, strict Clippy, compact and wide layout checks, verified packaging, idle reversible installation and source archive verification. Track live Steam, GOG and second-Mac results independently. Never infer live validation from a simulated device.

### Library health and everyday controls — first integration

- Added filters for linked files, pending work, review items and save status. Device comparison and logical storage measurement are explicit actions. Home cover indicators open Files & backups.
- Reorganized Storage and Settings. Scoped recovery capture to the selected library, including unbound games. Manual Storage backups now go through file review.
- Checked desktop and compact previews. Local tests distinguish same-size edits, missing assets, failed jobs and unconfigured saves. The first encrypted suite exposed a fixture-list assertion that requires updating as new isolated remotes are added.

### Integrated implementation

1. [Original data](src/assets/data.rs) now checks receipt identity, the cloud head, folder membership and file stamps. Steam changes must settle. Eligible updates require a per-game opt-in and unchanged membership. Sensitive changes, managed folder edits and membership changes stop for review. Configuration uses scoped scheduled recovery points. Routine check stamps do not invalidate schedules. Save profiles, metadata and asset backups retain separate authorization.
2. [Restore](src/restore/config.rs) offers missing details, history, engine preference and a disabled save copy from a matching recovery point. The preview checks up to 64 candidate components and reports incomplete searches. One exact compatible native engine may be preselected. Trust is explicit and reset on refresh. Device paths, permissions and command lines stay local in this flow. Portable hints prefer same-system matches and reject disagreement across systems.
3. [Library health](src/imports/files/health.rs) reports linked packages, review, pending jobs, save status and measured logical bytes in the selected storage root. Local byte checks run in the background. Results last five minutes and are tied to the paths and linked versions. Rows reuse filesystem results for up to two seconds while scrolling. Home flags detected differences.
4. Storage separates the library, recovery, schedules, archives and connection. Settings consolidates device preferences. [Transfers](src/imports/retry.rs) persists dispatch, scopes retries, stops for renewed approval and backs off transient failures. Verified history retains 30 records. Save recovery and local rollback copies are available through Cloud saves.
5. [Mod profiles](src/mods/profiles.rs) support independent named folders and versions, engine requirements, ordered arguments and separate rollback copies. Recovery keeps profile order with local pins removed and a disabled selection. The legacy shared folder remains supported. Upgrade every reader before syncing named mods.
6. [Checkpoints](src/journal/checkpoint.rs) pack 128 acknowledged changes per writer and fall back to individual changes. Descriptor reuse is bounded by 4,096 entries and 32 MiB encoded size. Membership still comes from storage. [Storage profiles](src/sync_stage/profiles.rs) isolate outgoing edits and reject conflicting identities. Storage surfaces competing heads and conflict loading errors. Resolution checks the reviewed heads before applying a choice.

### Validation scope

Encrypted local fixtures exercise Steam updates across restart, store removal and residual files, GOG reinstall from backup, multiple writers and pending edits, selective fresh-device restore, portable rules, independent mod versions, retry approval and checkpoint fallback. Synthetic preview sizes are 860 and 1220 pixels. Real Steam and GOG clients, physical second-device restoration, personal Drive transfers, production throughput, Windows and Linux execution and gameplay with third-party mods require separate field verification. No personal game should be removed for these tests.

### Local release verification

- All six milestones implemented and tested in isolation. The integrated run of `mise exec -- ./scripts/test-vaults.sh` passed 14 library tests and 133 application tests with zero failures or skips. Nested child tests are counted only once. Formatting and release Clippy with warnings denied passed. Cargo retains the upstream future compatibility advisory for proc-macro-error2 2.0.1.
- Packaged the Apple Silicon app from project source and checked isolated startup with an empty home. Verified the signature and compared the installed bundle against the package. The prior app was open and idle. Quit normally, swapped under the writer lock, verified unchanged library JSON and writer database hashes during the swap, and reopened the installed app. Preserved the prior bundle for rollback. Older builds may not understand named mod records.
- Local source archive contains 98 project files. Check archive membership, CRC and byte equality against the project on each refresh. No publishing.

## Native macOS games

Implemented. Recognize standalone native apps at import, simplify launch and navigation, preserve explicit alternatives, and verify that app bundles survive encrypted backup and fresh-device restore. Keep execution trust explicit and check data-only games for regressions.

### Native app integration

The picker recognizes an app selected directly or a single compatible top-level app in a store folder. Direct import backs up the bundle. Folder import keeps sibling content. The launcher descriptor can now be the primary game reference on Home. Separate launchers beside game data remain companions. A native game with no alternatives hides the engine controls. Manage offers an explicit alternative.

Initial encrypted two-device restore and compact and wide navigation tests passed. Extended automatic update checks to approved external app bundles. Final release results follow.

### Native app release verification

- The final isolated suite passed 14 library and 136 app tests with no failures or skips. Checked navigation at 860 and 1220 pixels, the return of engine controls with an alternative, encrypted discovery and restore of both app and folder packages, trust gating, preservation of adjacent files, ambiguous bundles, automatic update consent, save additions and revoked approval.
- Formatting and release Clippy passed. The existing dependency advisory for proc-macro-error2 remains. Verified the signed Apple Silicon build with an isolated startup check. Swapped the idle app in Applications, matched it against the build, verified unchanged library and writer database hashes during the swap and confirmed the app reopened. Retained the prior bundle.
- Tests used disposable bundles with a native system executable. No personal game launch, store entitlement, second physical Mac or live Drive round trip was tested. Existing backup restrictions on symbolic links still apply. Update older readers before sharing standalone app entries.

## Automatic game details

Implemented. Backfill missing Steam details and artwork for existing and newly matched games. Preserve user fields and per-game exclusions, put manual actions in Manage, test offline behavior and verify the installed build.

### Backfill integration

Live checks in disposable libraries returned descriptions for San Andreas and Vice City. Added publisher and gameplay tags, protected existing art and manual text, and prioritized the open game. Remember explicit clears made in the editor. The new opt-out is separate from the old default-off flag. Local-only and declined matches remain excluded. Manage contains Edit and lookup actions.

### Automatic metadata release verification

- Formatting, strict release Clippy and the encrypted suite with public Steam tests enabled passed. 14 library and 139 application tests passed, including lookup for San Andreas, Vice City and OpenTTD, edits during lookup, deliberate clears, legacy defaults and the Manage menu. Cargo still reports an upstream proc-macro-error2 future compatibility advisory.
- Checked startup against an empty temporary home, performed a reversible swap when idle and verified the signature and installed contents. Library JSON and sync database hashes matched during the swap. After reopening, the installed build filled gaps in both existing games and retained all previously populated details and artwork paths.
- Automatic details default on for older profiles. An explicit opt-out persists under Settings. Manual refresh is available for offline or incomplete results. Steam gameplay categories supply tags when available.

### Storage sidebar and backup browser

Complete. Consolidate Library health and Storage around one coverage calculation. Use a shared left sidebar for Storage, Transfers and Settings. Keep Home filters and import source selection contextual. Show linked copies, local audit results, pending uploads and review items separately from save progress. Group versions by game and component, preserving verification, managed copies, recovery and explicit source review for schedules. Existing manifests carry no timestamp, so never infer recency from listing order. Test wide and minimum layouts, encrypted fixtures, packaging and reversible installation.

Implemented the shared navigation, coverage filters, version inspection, separate verified restores and daily pause/resume. Rendered fixture screens at 860 × 620 and 1220 × 800. Validation complete.

- Confirmed sidebar clicks across every destination, scoped version matches, stale selection rejection, daily pause and resume, and separate recovery from a disposable encrypted vault. Verified that a second attempt protects edits at the destination and preserves the original game. No personal cloud restore.
- Formatting and release Clippy passed. 14 library and 142 application tests passed. Verified isolated startup, signature and byte equality of the production build installed in Applications. Swapped when idle and reopened the previously running app. Library and sync database hashes stayed unchanged through the swap.
- Home and import retain their contextual filters. The former Library health shortcut now opens Settings. Storage opens directly to combined health and cloud inventory.

### Home sidebar

Complete. Move Favorites, Collections, Storage, Transfers and Settings into a collapsible Home sidebar. Keep provider status visible, support keyboard toggling, and default to icons on compact windows. Preserve filters, launch actions and game detail navigation. Validate both layouts, encrypted test fixtures, packaging, installation and Spotlight cleanup.

Implemented the Home and Home-origin Transfers sidebar, inline collection choices, compact shortcuts, pinned settings and provider status. Width-specific preferences use local library fields with defaults for existing installations. The full-width recent banner has previous and next controls. Search, Favorites and active filters hide it. Navigation and persistence checks passed.

Release verified. Rendered grid, list and sidebar variants with fixtures at 860 × 620 and 1220 × 800. All 159 tests passed including sidebar navigation, saved width preferences, shortcut, recent games, Favorites, and isolated encrypted storage. Formatting, release Clippy and signed bundle checks passed. Installed in Applications when idle, reopened and verified byte equality. Library and sync database hashes were unchanged during replacement. Build staging and rollback stayed outside Spotlight. Only the installed app appeared in the bundle search.

### Single-file game data

Complete. Accept explicitly selected ISO images as game data, keep folders and native apps working, pass the image as one engine argument, back up only the selected file, and restore a verified file on a fresh device. Check launch, inventory, removal and restore safeguards with isolated fixtures. Do not import or move personal discs.

The ISO picker, optional engine link, single-argument launch, game readiness, component backup, cloud install and reconnect are implemented. Existing Data snapshots carry the image without a catalog migration. Focused encrypted restore, changed-file protection and reconnect checks passed. Additional runtime files, including external HD packs and adjacent settings, stay outside image backups.

Release verified. All 163 tests passed, including compact and wide import review, launch with a disposable executable, explicit argument placement, encrypted image and engine restore, changed-file protection and reconnect. Formatting and release Clippy passed. The ad hoc signed arm64 bundle passed isolated startup, strict signature and byte comparison checks. Replaced the idle Applications copy and reopened it. Library and sync database hashes stayed unchanged during replacement. Spotlight returned only the installed copy. Personal images were neither imported nor launched. ISO support validates the file type by extension and regular-file checks. The engine handles disc compatibility.

### Faster uninstall

In progress. Persist recent verified snapshot receipts, check live cloud block membership and local changes before removal, and refresh integrity in the background when idle. Fall back to full verification on uncertainty. Keep irreversible eviction strict, block unsafe removal, test encrypted fixtures and install the signed build when idle.

Verified upload and fresh install paths now create local receipts. The uninstall review shows whether a full readback is expected. The worker inspects enabled save profiles and validates the live descriptor, block metadata and current local files. The floating progress toast waits 400 ms, shows the current phase and leaves errors available to dismiss. Encrypted receipt tests passed covering local changes, expired and damaged receipts, interrupted background checks and missing or corrupt blocks. Full regression testing in progress.

Scope extended after the first 165 tests passed. Include individually backed-up engines, artwork and mod packages in the uninstall review. Default to exclusive components and explain any exclusions. Preserve shared files, saves and store-owned folders. Recheck the selection after store removal and keep changed or unverified items on disk.

Restore transfer update in progress. Persist reviewed game installs in the local queue and run one restore at a time outside the foreground slot. Show progress and failures in Transfers via a clickable toast. Revalidate the chosen library, game, destination and snapshot IDs on dispatch. Overlap up to three authenticated block downloads, write in order and retain verified partial files. An observed restore on the prior build advanced by 448 MiB in 30 seconds with one rclone child at a time. This measures logical output, not a provider throttle.

The restore queue now reloads reviewed selections from disk, runs outside the foreground task and checks the original game again before linking. A click on the progress notification opens Transfers. The two-copy test distinguishes matching engine build IDs from shared filesystem paths. Existing engine imports still support the shared pool.

Proposed next step for engines. Keep a reusable cloud version and install independent copies under a stable local game ID, with a separate engine directory per build. Use filesystem cloning where available and a verified copy elsewhere. Preserve each game's launch settings and saves. Migrate existing shared paths only after validating each replacement, retain the original while referenced, and leave external installs untouched. Test two-game updates, removal of either game, interrupted migration and fresh-device restore.

Release candidate passed formatting, release Clippy, all 166 isolated tests, strict signature verification and an isolated startup check. Tests cover durable queue reload, duplicate rejection, clickable transfer progress, parallel multi-block restore, receipt renewal, corrupt cloud data, shared paths versus independent copies, and removing an installed ISO with its engine in a disposable library. An earlier temporary disk-image mount failed once and passed on both full reruns. Queued restores now request the cloud inventory again after a connection failure. Waiting for the existing transfer queue to drain before replacing the app.

Installed the verified arm64 build in /Applications after all three queued jobs completed and the game and transfer checks were idle. Reopened the previously running app, confirmed its running path, compared the installed bundle byte for byte, and verified its signature. The library and sync database hashes were unchanged during replacement. Retained a rollback outside Spotlight. Parallel download speed on the personal Drive remains unmeasured.

### Game-owned installations

In progress. Give each local game a stable device-only folder in Games, independent of title edits and cloud identity. Clone eligible installations into private staging and validate before changing any links. Preserve source folders, store-controlled game data, save locations and existing backup history. Keep platform-managed saves outside the removable set. Restore selected game components together, retain engine and mod settings, and remove only reviewed components with verified backups. Test independent copies, changed files, repeated migration, interrupted installs and custom destinations before local rollout.

Implementation update. Device-local IDs now bind game folders and receipts independently of display names. A unique legacy ISO receipt can seed the library binding after a rename. Conflicting receipts and other remotes are rejected. Managed restore uses Games/<local ID>/Installed/<snapshot ID>, with saves kept outside removal. The encrypted custom-drive test caught an empty version directory left after uninstall. Removing the verified package as a unit fixed reinstall. Recovery tests now check independent local engine paths and identical cloud builds.

Local rollout complete. Migrated five games and 15 components, checked receipt IDs and independent engine copies, and retained original sources and save history. Passed 169 isolated tests, formatting, release Clippy and signature verification. Installed and reopened the verified Applications bundle.

### Additional metadata providers

In progress. Offer ID-based Stories matches with Libretro artwork and an explicit Wikipedia lookup for other non-Steam games. Respect offline imports, explicit Steam IDs, edits and cleared artwork. Test with disposable caches before updating Applications.

Completed and installed. All five pre-existing games now have synced IDs and matching game-data receipts. Added ID-bound console profiles for Liberty City Stories and Vice City Stories, Libretro covers and screenshots, and an explicit exact-title Wikipedia option for games without Steam IDs. The two existing Stories entries retain local-only lookup settings. Manage offers a one-time request. Other console profiles and automatic multi-provider searches are outside this release.

Passed 173 isolated tests including live sample downloads in a temporary cache, formatting and release Clippy. Verified the signed Applications bundle byte for byte, preserved library and sync hashes through the swap, and reopened the running app. No personal game was uninstalled or launched.

### Change a match after import

In progress. Search by a separate title or Steam ID, preview a result and link it without changing the installation or its store identity. Preserve user fields, artwork and lookup preferences. Verify cancellation and persistence.

Completed and installed. Manage now includes Find or change match, with a query independent of the library title, provider preview, cancellation and explicit linking. A separate Steam metadata ID drives refresh, cache and Overview links while preserving installation identity. Linking fills missing fields and keeps existing text and cover artwork.

Verified 175 isolated tests including cancellation, persistence, local cache selection, menu rendering and live disposable provider requests. Formatting, release Clippy, isolated startup and signature checks passed. Checked idle state, installed a byte-identical bundle in Applications, verified unchanged library and sync hashes at swap, and reopened the running app.

### Local artwork and backup completion

In progress. Retain full covers and banners through uninstall, including embedded files. Separate index upload, readback and receipt checks in Transfers. Overlap independent receipt checks while preserving all integrity requirements.

### Portable engine settings

Chosen approach. Extend the encrypted journal with settings per game and engine. Older readers reject new records. All current devices are updated. Sync by default on every vault. Sync portable arguments, working directory choice and approved environment overrides. Keep local paths, unknown arguments and credentials off the live journal. Restore settings for the matching engine only. Preserve local edits and review concurrent versions.

Local release complete. Covers and banners stay out of uninstall selections. Nested artwork is copied and verified before removal. Live sync fetches bounded missing PNG/JPEG images by linked digest. Transfer progress distinguishes index upload, verification, parallel vault and block inventory checks, and receipt storage. No performance claim for the user's remote without comparable timing.

Engine settings use per-slot Launch events. Settings follow library sync independently of package backup approval. Portable custom engine arguments, approved environment overrides and working folder selection participate. Unsupported options remain out of the journal. Existing full recovery points can include launch arguments. Native runner paths and general environment capture are excluded. Inline engine management remains a mockup.

Release checks passed with 178 isolated tests, release Clippy, formatting, isolated startup, bundle verification and byte comparison. Swapped while idle, verified unchanged library and database hashes during replacement, and reopened Applications/LudoKeep.app.

## Portable Stories save integration

The separate VCS and LCS macOS launcher builds accept the ISO followed by `--save-dir` and the expanded `{saves}` directory as separate arguments. Each title uses its own first memory card and save ID. LudoKeep runs the normal preflight, five-minute checks and exit sync. Finder launches use the native card without running sync. Hidden card ordering files remain local. The second memory card and runtime settings are outside this profile.

Verified both launch paths, concurrent launch exclusion, per-game argument expansion, encrypted periodic and exit uploads, and fresh-device restore in fixtures. The live checks covered a populated card with a fresh download and an empty card with no synthetic upload. The separate personal launcher builds stay outside this source archive. Both launchers use portable arguments eligible for automatic metadata sync.

Automatic settings sync release verified. All 178 isolated tests passed, along with formatting, release Clippy, isolated startup and signed bundle checks. The live journal drained four settings records. Independent encrypted-remote reads matched all four local digests and payloads, including both Stories save-directory arguments.

## All engine configurations

Implemented explicit launch mode, compatibility rule and portable save preferences per game and engine slot. The extended record covers Data, Executable, Modern and External modes. Old records retain their original encoding. All participating devices need the updated reader before receiving new records. Supported arguments and environment overrides follow the existing allowlists. Local folders, storage approvals, runner binaries and credentials stay off the journal.

A new or changed save scope needs local review. Interval-only edits retain approval. A remote profile without a local folder has no local files to inspect during uninstall or recovery. Existing local folders retain their safety checks. Standalone launchers still manage their own progress. Separate recovery copies remain paused locally.

Encrypted two-device replay, configuration restore, reinstall, legacy record decoding, scope changes, invalid inputs and local approval checks passed. All 182 tests passed together, including the macOS disk-image fixture after a transient mount failure. Formatting, release Clippy, isolated startup, code signing and byte comparison passed. Replaced the Applications bundle while idle and reopened it. Independently downloaded and verified all six encrypted configuration records against their local settings and digests. No journal changes remained pending. Active engine choices and local entries were unchanged. The two rebuilt Stories packages still need separate matching package backups for a full reinstall.

## Managed save folders

Implemented. Store dedicated local profiles under the persistent LudoKeep application support directory, outside Games and Engines. Default to managed storage for launchers accepting a save path. Preserve existing explicit folders and retain folder selection for fixed-location games. Keep absolute paths local. Protect both Stories memory cards, migrate without changing the cloud IDs, and redirect their standalone locations to the same folders. Exercise uninstall, reinstall, sync, standalone launches and rollback in disposable locations before the live migration.


Release verification passed. All 185 tests, formatting, release Clippy, isolated startup and signed bundle comparison passed. An encrypted fixture retained normal and hidden files across game and engine removal, then reconnected the card on reinstall. Simulated failure rolled both cards, baselines and library paths back successfully. Both Stories builds booted standalone, with the managed argument and standalone again under disposable homes.

Migrated both real memory cards while idle. Their original folders now link to the persistent cards for standalone use. Preserved sync IDs, local history baseline and slot files. Verified the live library changed only in the two folder paths. The populated card matched the encrypted history and all five file hashes. The other card was empty. No live game was uninstalled. Package backups for the two rebuilt launchers remain separate.

## Engine versions

Complete. Keep build IDs immutable. Promote a verified replacement for the same engine family and game, preserve older builds under Previous versions and omit them from default restore. Reject deletion when another game, an installation, pending work or a recovery point still requires the old version. Never remove shared content blocks during package removal. Verify both Stories packages, migrate only engine references and preserve cards, settings and active sessions.

Implemented the per-game replacement record and Previous versions controls. Testing fresh and upgraded libraries with a dedicated encrypted fixture. The first run proved recovery-point protection and removal. Updated the expected fixture inventory and added coverage for devices that have already linked both builds, stale receipts, separate restore and reinstalls.

The expanded encrypted tests passed, including two configured builds, upgrade from a library with both versions linked, prevention of stale receipt resurrection, protection of a recovery point, and a real fixture reinstall after removing the earlier index. The packaged app passed signing and isolated startup checks. Both Stories uploads completed block readback, local comparison and index readback. Confirmed both pairs of obsolete local copies match their original descriptors. Live reference migration and protected cleanup are next.

Installed with an idle bundle swap, retained the previous build for rollback and reopened the running app. Compared the installed package byte-for-byte and verified its signature. The prior client had already adopted both new package receipts from cloud inventory. The new app queued one per-game retirement for each prior build. The managed cards matched their pre-install hashes.

Both new build links are active and the outgoing queue drained. Checked the LCS replacement against cloud storage, audited all journal records and checked recovery dependencies before removing the superseded index. Confirmed the old index was absent and its replacement remained valid. The VCS check yielded to a concurrent sync and will retry with the same exclusive guard.

Completed the VCS audit after the background sync released the lock. Verified the two superseded indexes are absent, each current index appears once and both active packages pass local content, signature and cloud integrity checks. Kept shared blocks intact. Moved four obsolete local packages to reversible rollback storage outside the library and removed their obsolete receipts. Confirmed the running app, empty outgoing queue, managed save hashes, standalone links, play history and launch configuration after cleanup. No personal games were reinstalled or launched. All 187 tests, formatting, release Clippy and signed bundle comparison passed. A complete journal audit takes several minutes on this Drive connection.

## Engines workspace

Complete. Replace the Launch with list and Manage detour with the selected two-pane design. Keep installed engines, Launch options, Save location and Versions visible in the left pane. Reuse save validation and version safety checks. Preserve native direct launch, engine-specific arguments and saves. Exercise navigation, replacement and compact layouts before an idle Applications update.

The workspace is in place. Engine selection changes the default for Play. Add engine, launch editing and save folder changes stay in the detail pane. Versions uses Files & backups checks, filters prior builds by executable and platform, and offers replacement for imported engines. The compact navigation and save-profile persistence tests passed. The test library now initializes through the real loader to avoid triggering the legacy game-wide save migration. Running the expanded suite with a native bundle replacement fixture.

All 190 tests passed, including a macOS bundle replacement test. Formatting, release Clippy and isolated startup passed. Installed the verified application with an idle, reversible swap and reopened it. Verified the signature and exact bundle contents, library and sync hashes across the swap, and game profiles, receipts and managed card contents after startup. No personal engine was replaced.

## Direct engine import

On macOS, Add engine opens the native picker immediately. Cancellation and completion keep the user on the engine page. Only folders with multiple launcher candidates require a choice.

All 191 tests passed, including simulated picker responses covering cancellation, ambiguous folders, failed import, game targeting and backup queueing. Formatting and release Clippy passed. Isolated startup, signature and bundle comparison passed. Installed in Applications and reopened. The first quit interrupted an uninstall check between rclone calls. All five game paths remained present and the library state and managed save hashes matched the pre-quit snapshot. No uninstall was retried.

## Resumable uninstall checks and safe updates

Completed. The foreground check shares progress with idle batches of up to four concurrent block reads. Each successful digest check is recorded independently, including when another download fails. Legacy sequential checkpoints are accepted. Resume requires the same remote, vault, descriptor and block inventory within seven days. The final check confirms cloud identity, descriptor and inventory before issuing a receipt. Local checks and save protections still apply. An interrupted uninstall needs a new user request.

Use `mise exec -- ./scripts/quit-for-update.sh` for local app updates. The running app refuses while a game, transfer, library sync, verification, scan or pending edit is active. It stops scheduling work before acknowledging shutdown. Busy and timeout both defer the update.

Final isolated run passed all 194 tests including interrupted parallel batches, cursor invalidation, encrypted backup corruption and update refusal. A temporary disk image failed to mount on an intermediate run and passed on the full rerun. Formatting, release Clippy, isolated packaged shutdown, busy helper response, bundle comparison and signature checks passed. The previous version lacked the handshake, so worker activity, queues, sync lock and game processes were checked before a reversible swap. Reopened the previously running application. Library and sync hashes matched across the swap. Game profiles, receipts and managed saves matched after startup. No personal uninstall or live Drive benchmark.

Transfers design preview only. Show cover, game title, component, operation and reused block count on active transfers. Keep completed rows compact. The prototype supports status filtering, search and details.

## Managed saves for Glue 5, San Andreas and Vice City

Completed. Glue 5 maps the Default story profile through `GLUE5_SAVE_DIR={saves}`. The reVC Mac build uses `REVC_SAVE_DIR={saves}` for story slots. San Andreas Modern already passes its user folder via `GTASA_USER_DIR`. The normal standalone locations on this Mac link to the managed folders. The two older ports keep settings locally in their user folders and only matching slots sync. Preserve those links when relocating this library. Other devices need their own standalone links if they also launch outside LudoKeep.

Migrated with the original IDs and groups, enabled automatic sync and retained originals as rollback copies. Both new engine backups and all three cloud launch configurations were read back. Confirmed the new versions are active and the outgoing queue is empty. Restored the GTA V slot and backup and the San Andreas slot separately and compared hashes. Vice City has no local or cloud slot yet. Multiplayer and Stories were left alone.

Verified 196 LudoKeep tests and 63 Glue 5 runtime tests, the compiled reVC slot override and fallback, standalone Glue 5 startup, installed launch commands, and encrypted preflight, tick, exit and second-device restore fixtures. No in-game save was created or overwritten. The signed app was installed after cooperative idle shutdown and reopened.

## Simplified cloud saves — complete

- Default to managed folders for launchers with explicit save-path support. Preserve existing bindings, deliberate opt-outs, server progress and recovery history.
- Remove save guessing, observation and shared hints. Offer a dedicated folder picker when needed. Keep paths local and require review for ambiguous or populated folders.
- Show an amber warning on game details independently of game-data backup status. Validate with isolated fixtures and use the idle update guard.

Implemented managed defaults, manual confirmation and filter editing, a portable custom-mode preference and the game warning. Removed all three save discovery modules. The initial suite exposed stale assertions for uninstalled games and paused sync. Updated those checks and added a two-size warning navigation test plus an encrypted manual-folder round trip.

Verified 15 library and 165 app tests with isolated encrypted fixtures. Formatting, strict Clippy, isolated startup, deep signature verification and installed bundle comparison passed. Updated /Applications/LudoKeep.app after the idle handshake and reopened the running app. Verified library and sync database hashes across the swap, then game settings, receipts and managed save hashes after restart. All five active launcher profiles already used approved managed saves. No live gameplay or personal cloud restore was needed. Keep clients updated before syncing the optional custom-folder flag.

## Version history polish — complete

Unify the version summaries and file browser across Files & backups, Storage, previous engines and mod backups. Keep linked copies distinct from title matches. Preserve existing action eligibility and confirmations. Check compact and wide layouts and isolated vault workflows before an idle update.

Added shared version cards, short copyable IDs, local path breadcrumbs, and a virtualized file list with name and path filtering for lists over five entries. Moved old engine deletion under More and retained verification and confirmation. No changes to storage formats or transfer logic.

Verified 15 library and 166 app tests including compact and wide layouts, filter matching, independent disclosure and isolated encrypted vaults. Formatting and strict Clippy passed. Verified startup, signature, installed bundle contents and data preservation. The first update request was busy. Installed after idle confirmation, then reopened the app.

## Sync button — complete

Use the existing Play rectangle for a dark olive status with a fixed cloud and rotating lime arrows. Keep the favorite control stationary and prevent repeated launch requests during save work.

Implemented on Home and game details, including a compact icon for quick play and a Launching state during preflight. Verified fixed bounds and rotating arrows at four sizes, strict Clippy, formatting and the isolated encrypted suite. Passed isolated startup and deep signature checks. Installed after idle check and verified bundle contents, library and managed saves.

## Restore throughput — complete

Replace the three ordered requests with six workers feeding one staging writer in completion order. Keep digest checks, resume checks, final verification and progress accounting. Preserve verified results from other workers if a block fails.

Verified with isolated encrypted fixtures including corruption, resume and a blocked first request. In three synthetic 53-request trials with 30 and 105 ms delays, median elapsed time fell from 1.035 s to 0.399 s. This measures scheduling only. Live Drive speed remains unmeasured. Verified startup, signature, installed contents and preservation of library and saves after idle swap.

## Steam import filtering — complete

Exclude Steamworks Common Redistributables by Steam app ID 228980 during discovery, including CrossOver and linked Steam libraries. Leave existing games and manual imports untouched.

## Game-aware Transfers — complete

Bind game details to live jobs, keep recent activity compact, and surface actual reused blocks and progress. Preserve transfer controls, verification checks and private local history. Combine with Steamworks filtering after the update guard permits an idle swap.

The active card now shows a cover, game title, component, remote, operation badge, progress and expandable details. Recent actions use compact cover rows and elapsed time. Search is always visible. The first layout run found an extra separator in the completed cloud save summary, corrected before retesting.

Passed the focused layout test at 630, 860, 1040 and 1220 px, main and linked Steam library filtering, the full isolated suite, formatting and strict Clippy. Installed both changes together after idle checks. Verified startup, installed bundle contents, deep signature and library and save preservation.
