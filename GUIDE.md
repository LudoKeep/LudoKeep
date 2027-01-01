# LudoKeep user guide

A native Rust desktop launcher for a personal game collection. Bring your own game data, engines and storage. The source package includes the interface and its artwork. No game content, engine binaries, server addresses or cloud credentials are distributed with it.

## Build

The mise file pins Rust and rclone. Review it before trusting the project. Use a host with the native compiler and desktop libraries required by eframe and rfd. Linux needs a desktop session with OpenGL and a file picker portal.

```sh
mise trust
mise install
mise exec -- cargo test --locked
mise exec -- cargo run --release --locked
```

On macOS, `mise exec -- ./package-mac.sh` produces a locally signed app under the Cargo target directory. On Linux and Windows use the executable from `target/release`. The GitHub Actions workflow builds the desktop executable for all three systems. Test each build on its target before publishing.

For a local update, remember whether the app was running and use `mise exec -- ./scripts/quit-for-update.sh` before the swap. The running app checks its workers and queue on the UI thread. A busy response or timeout defers the update. Never force a quit. Recheck for games, transfers and a relaunched app immediately before a reversible swap. Reopen only if previously running.

## Connect storage

On first launch or under **Storage → Connection**, choose **Connect new storage**. Packaged builds after 0.1.1 include rclone. If you build from source, keep rclone on PATH or choose the executable in **rclone settings**.

![Storage picker with search and shortcuts for Google Drive, Dropbox, OneDrive and S3](docs/storage-setup.jpg)

1. Pick a provider. Search for Nextcloud under WebDAV or Cloudflare R2 under S3. Available options come from your rclone version. Some providers require extra setup, including [Google Drive](GOOGLE-DRIVE.md). Advanced setup lets you supply your own OAuth credentials.
2. Sign in through your browser or answer the provider’s prompts. Pick a new or empty folder. For S3, include the bucket name. For local storage, pick a mounted folder that stays available.
3. **Test encrypted storage** uploads, reads and removes a small encrypted file. A failed or interrupted check may leave a test file. No games are uploaded during setup.
4. Choose a unique passphrase of at least 14 characters and save the recovery kit to a new file. Keep it offline and store the passphrase separately. **Save kit and connect** adds a storage remote and a crypt remote to your local rclone configuration and selects the encrypted library. Protect the local config because it contains usable credentials. Keep external key files separately.

For an existing library, select its encrypted remote or [recover your config](RECOVERY.md). Creating a new library generates different keys. For password-locked or linked rclone configs, configure the remote in rclone and rescan.

## Your library

Use the sidebar button or **Command-S** on macOS (**Ctrl-S** elsewhere) to toggle the Home sidebar. Home remembers separate choices for wide and compact windows. Narrow windows default to icons with tooltips. **Favorites** and **Collections** narrow the library. Expand Collections to pick a group or manage memberships. In compact mode the folder opens the collections browser. **Home** clears the search and filters.

Use the arrows on **Recently played** to browse up to four games. Search or filter to focus on the grid or list. **Sort & filter** controls ordering, availability, tags and collections. The sidebar opens **Storage**, **Transfers** and **Settings**. Select the provider at the bottom for connection details.

Select a cover or list row to open a game. The sidebar keeps **Home**, **Manage**, Play or Install, the favorite star and any launcher choices in reach as you scroll. Choose **Overview** for game details, **Activity** for play history and **Configuration** for settings and library recovery. **Cloud saves**, **Mods** and **Artwork** each have their own page. **Engines** appears for data-only games and games with alternative engines. **Home** or Escape returns to your search and filters. The play button on a cover launches directly.

For a native Mac game, choose **Add game → Mac app…** or select a store installation. A compatible app opens directly with **Play**. To add another way to launch it, use **Manage → Add alternative engine**. The launcher picker then lets you return to **Mac app**.

Standalone apps appear once in **Files & backups** as **Mac application**. When a store folder contains one compatible top-level app, importing the folder keeps the app and sibling game files together. If there are multiple apps, set the original application in advanced launch options. LudoKeep leaves the choice to you. Approve automatic updates for external copies under **Details**. Existing archive limits apply, including restrictions on symbolic links. Check backup status before removing local files.

On another Mac, join the same library, select **Install** and review the application trust prompt. Compatible bundles restore without a separate engine. macOS security checks and store requirements can still apply. Update other LudoKeep clients before syncing standalone apps, since earlier versions only recognize game-data folders as primary catalog entries.

Choose an existing encrypted remote or create a library on first launch. LudoKeep remembers it for later sessions. With an existing library, use **Storage → Connection → Change library** only when switching storage. A new connection can populate cloud-only entries for titles with one unambiguous data version. Recovery points remain the way to bring back complete settings and save profiles.

**Overview** shows the description, genres, tags, developer, publisher, release date and play history. Click a cached screenshot to enlarge it. Use **Manage → Edit game** for your own details and **Manage → Look up on Steam** or **Refresh details** to retry a match. A manual lookup fills gaps and keeps your edits.

**Files & backups** compares the current device with the selected library. Choose **Details** on a game data, engine, mod or artwork row to compare device and cloud copies. Use **Copy path** for the local location. Expand **Versions & files** to see cloud copies and browse their contents. Use **Manage** beside Original game data to reveal the folder, edit paths or start the applicable uninstall flow. For Steam or GOG games, the store handles removal. Refresh beside the last check time reads the local listing again. **Tools → Check contents** compares local bytes with the linked backup. **Verify** reads back the selected cloud version. A cloud copy can be older than a local edit. The automatic backup switch applies to approved assets across the library. Use **Back up now** to select components and inspect included files. Hidden files appear first. New files or changes to the reviewed listing block that folder upload and require a fresh review. Artwork previews show local and cloud status. Open **Details** for paths and version verification. Save history remains on **Cloud saves**, and configuration travels through recovery points.

**Install** on a cloud-only game opens a restore preview. Review required data and optional packages, select a destination, and check available space. Confirming the preview adds the restore to Transfers. Keep browsing while it runs. Click the progress notification to open Transfers, inspect a paused job or retry it. LudoKeep saves the selected versions and destination locally and checks them again when the job starts. One game restores at a time, with up to six blocks downloading in parallel. Verified blocks are written as they arrive. Synced components use their current references. Installation reuses matching blocks, refuses changed files and never starts a game. Selected mods stay with the game. Review newly restored mods before enabling them. Only select executables you trust. Alternatively, use **Locate existing** to link a local installation or install with the original store first. Steam handoff requires a Steam app ID and a working Steam URL handler. GOG installation is manual.

**Add game** scans local Steam and GOG install records, including supported Mac bottle locations. Search by game name, installation path or Steam app ID. Filter by **Steam**, **GOG** or **Local**. Counts reflect your search and **Hide imported**, which starts on. Turn it off to see existing installations marked **In library**. The refresh button rescans the default sources and folders added during this import.

**Scan library** adds another library root and checks for known game files. **Choose folder** selects one installation directly, including games the scanner does not recognize. **Other** lets you choose an application or archive. Select a result to review its edition, title, artwork and folder alongside the list. In a narrow window, **Back** returns to the filtered list. **Steam previews** is on by default. When local artwork is missing, it requests thumbnails for visible matches before selection and a banner for the selected game. Requests use Steam app IDs, never folder paths or search text. Turning it off hides online previews and stops new requests. This setting is separate from downloading artwork after import.

Review the selected path before clicking **Import game**. This queues the entire folder, including hidden files. A store manifest locates the game but cannot distinguish a clean installation from a modified folder. For a clean base, import a clean install and keep custom engines outside it.

Game data, artwork, selected archives and separately linked launchers enter a background queue. Link or install an engine to back up that version separately. Open **Transfers** with the arrows in the Home toolbar for grouped game assets, search, status filters, session history and upload/download rates. Rates are recent payload bytes per second, including verification reads. Game progress counts original bytes, so compressed transfer sizes differ. Prepared archives report hashing, upload and verification phases. Stop, retry or remove pending work from the page. Stop waits for in-flight operations. Launch with `--transfers` to open this page, optionally adding `--retry-failed` to retry failures for the selected remote (excludes user-stopped jobs). Jobs survive restart and stay bound to the original remote name. Existing verified blocks can be reused. Existing local titles require an explicit **Back up**. No import uploads occur from merely scanning a library. Verify that a remote still points to the intended provider before reconfiguring rclone.

### Installation ownership

Each game has a stable local ID. On macOS the default folder is `~/Library/Application Support/LudoKeep/Games/<ID>`. LudoKeep organizes imported components while idle, after transfers finish. On APFS it tries a clone first, then checks the copy against the original. Linked paths change only after validation. Use **Show in Finder** to locate the active copy before editing it. Changes to the original source no longer update a private copy.

Steam and GOG retain control of their installations. Folders containing known save locations, Git working trees and unsafe links need separate handling. Import sources, prepared archives and the engine catalog remain available outside the game. Restores on a custom drive use `Games/<ID>/Installed/<snapshot ID>` on that drive. The cloud still stores reusable content by snapshot and block ID. Save profiles and recovery points remain separate.

The library matches backup receipts to the game ID, storage library, component and path. A rename keeps those links intact. An ambiguous or missing receipt blocks uninstall. Uninstall keeps the full local cover and banner. Images embedded in a removable component are copied and verified before removal. Older thumbnail previews still work.

**Storage** shows games and their backup status. **Manage → Uninstall** keeps the title in the library. Managed installs are removed only after checking the local tree and cloud blocks. Store installations stay on disk for Steam or GOG to remove. For Steam, right-click the game in its library and choose **Manage → Uninstall**. Use Steam in the original CrossOver bottle for Windows installations. Keep LudoKeep open until the folder disappears. Eligible standalone folders can move to Trash after verification. Cancel leaves the installation linked. Choose **Install** to restore locally. Keep another backup and the recovery kit.

When the current backup needs verification, LudoKeep reads up to four blocks concurrently. Completed blocks survive interruptions for up to seven days from the start of the check. The same vault, snapshot and cloud block listing are required to reuse progress. Local changes still block removal. Restart an interrupted uninstall from Manage to review the removal again.

The uninstall review includes separately backed-up engines, launchers and mods. Deselect anything you want to keep. Shared locations, store assets, known save folders and unverified extras stay on disk. Two separate engine installations can use the same build ID. If both games use one path, that installation stays in place.

A verified backup receipt can avoid a full cloud download for up to seven days. LudoKeep checks the connected library, cloud inventory and local files again. Missing evidence requires a full check or stops removal. Idle checks gradually read back game data and can use network bandwidth. Change this under Storage. Permanent eviction still requires full verification.

**Play** switches to **Quit game** for a tracked process. Confirming terminates that process and can lose unsaved progress. LudoKeep records elapsed time and checks enabled saves on exit. Mac apps launched via the system open helper show **Running** and must be closed from their own window. A game that delegates to an unrelated process may outlive its launcher.

## Use

1. Choose **Add game**. Pick a single ISO disc image, a shared game data folder, a launchable application, or a prebuilt backup archive. Give the entry a name and optionally supply a JPEG or PNG banner.
2. Select a game in the library and choose **Engines → Add engine…**. On macOS this opens the file picker directly. Cancelling leaves the current engine unchanged. Select a trusted Mac app, a disk image containing one top-level app, or a standalone executable. The same picker accepts a dedicated engine folder including hidden files and plugins. LudoKeep detects the main executable and asks you to choose if several match. The importer rejects symbolic links and wrapper scripts. It never runs installers. Disk images mount read-only on macOS and are ejected after copying.
3. Select an installed engine in the left pane to make it the default for Play. LudoKeep matches known engines against game data files when no engine is ready. For unknown packages you decide whether the game is compatible. Games can choose the same build. Each gets an independent working copy. **Launch options → Edit** edits arguments and save rules for one game. Put each argument on its own line and use `{data}` or `{saves}` for local paths. Avoid secrets. **Unlink** keeps the installed package.
4. By default LudoKeep shows engines for this OS and CPU, including compatible universal Mac builds. Under **Advanced**, enable **Show non-native engines** to see other installed and cloud builds. Choose **Configure** to explicitly select an available compatibility method for one game. Supply your own runtime and bottle or prefix if needed. Turning the option off clears these settings. LudoKeep never installs compatibility tools. Actual compatibility depends on the engine, OS and runtime.
5. New imported packages queue one backup per build in your connected encrypted library. Use cloud restore to reinstall a game and its linked engine on another device. The source engine stays available to other games. Uninstall can remove a game’s verified private copy. LudoKeep checks executable headers, not publisher trust. It does not sandbox games.

### Engine settings

Open **Engines** on a game. The selected engine is the default for Play. **Launch options → Edit** changes launch arguments, environment variables and compatibility settings. **Save location** lets you choose managed saves for supported launchers or select a custom folder. Changing folders leaves existing files in place.

**Versions** shows the selected package, build ID, platform and backup status. For an imported build, use **Replace build** to select the same package name, executable layout and platform. The new build inherits the game’s launch options and save profile. The previous files stay on disk. For a different launcher use **Add engine**.

## Library health

Open **Storage → Library** from Home to see linked copies, pending changes and issues requiring review. Use the filter menu and game search to narrow the list. Save progress is tracked separately for the selected launcher. Open the matching files, saves, transfers or conflict review directly. A linked backup identifies an available version. **Check local contents** reads local files against their indexed versions, while **Verify** in Files & backups reads cloud blocks. **Measure storage** requests the logical size under the selected encrypted remote’s LudoKeep folder including old versions. Compression and provider overhead can change billed usage.

**Settings** collects metadata lookups, engine visibility, Home layout, signed save rules and automatic checks. **Storage** separates the library, recovery points, package schedules, archives and the encrypted connection.

## Managed saves

LudoKeep keeps managed progress in its application support directory under `Managed Saves/game-<save ID>/<profile>`. These folders survive uninstall and reinstall, including installations on another volume. The default profile is named `default`. Named compatibility groups use `group-<group>`.

A launcher that accepts a save folder should use its documented option and `{saves}` on separate argument lines. LudoKeep allocates a dedicated folder for a new profile. The built-in sa_modern launch mode also supports managed saves. Existing configured paths stay in place. New empty managed profiles can sync with the connected library. Existing progress in an unapproved folder needs review first.

Open **Cloud saves → Advanced settings** to choose managed storage or a custom folder. Switching folders leaves files at the old location. Back up current progress first. For games with fixed save locations, keep the native folder and use **Choose save folder** to select it. Standalone apps that manage progress themselves continue to do so. A direct Finder launch does not run LudoKeep sync. It uses the same saves only when the standalone launcher is configured to reach the managed folder.

## Engine configuration sync

A recovery point is a dated snapshot for rebuilding the library. It records the game list, details, engine setup and references to verified components. A full recovery can restore saved launch arguments and supported environment overrides. A selective settings restore keeps local launch options. Engine package backups hold the files.

Portable engine settings sync automatically with library metadata by game ID and engine slot, even before the engine package is backed up. Restoring the engine itself requires a separate package backup. LudoKeep applies settings to the matching engine at install and preserves local custom settings on first adoption. Keep all devices updated because older versions cannot read launch records.

All four modes sync their launch type, compatibility rule, approved environment overrides and supported arguments. Save preferences include the on/off choice, custom folder preference, ID, group, interval, slot filter and include/exclude patterns. Each device keeps its own folders, runner and storage approval. Review custom folders on a new device and confirm changed file rules before sync starts. Interval changes retain an existing approval. Standalone applications such as ReSAMP still manage their own progress. Configuration sync does not copy an application’s private settings files.

Use one argument per line. Supported values include `{data}`, `{saves}`, `{mod}`, common data, display and resolution flags, unsigned 16-bit numbers and resolutions such as `1920x1080`. Standalone launchers manage their own mods. If an option is unsupported, that engine configuration stays out of live sync. Full recovery points still include arguments, so keep credentials out of these fields.

Under **Environment variables** enter one assignment per line. `GLUE5_GAME_DIR={data}` and `LUDOKEEP_GAME_DATA={data}` expand on the launching device. Use `GLUE5_SAVE_DIR={saves}` or `REVC_SAVE_DIR={saves}` with builds that support those overrides. Glue 5 uses the Default story profile and reVC accepts paths up to 200 bytes. San Andreas Modern uses `GTASA_USER_DIR` automatically. The library syncs the placeholders and resolves local paths on launch. Supported SDL switches accept 0 or 1 for SDL_VIDEO_FULLSCREEN_SPACES, SDL_RENDER_VSYNC, SDL_JOYSTICK_HIDAPI, SDL_MOUSE_RELATIVE_MODE_WARP and SDL_VIDEO_HIGHDPI_DISABLED. SDL_RENDER_DRIVER accepts metal, software, opengl, vulkan, direct3d11 or direct3d12. No shell expansion or automatic capture of the system environment occurs.

## Storage and recovery

The wizard creates the rclone crypt remote for you. The library reads the encrypted index automatically. Connection controls are under **Storage → Connection**. You can specify an rclone executable under rclone settings. The application runs rclone noninteractively. Locked configurations must be accessible to that process.

Attach a prepared game archive in **Edit** or a separate engine archive under **Manage → Engine backup**. Check the filename before choosing **Back up**. Supported extensions include zip, dmg, 7z, tar, gz, zst and iso. LudoKeep sends only the selected file. Archive backup does not package folders or settings. Automatic saves use the same encrypted destination and a separate version history. Each upload is read back in full to verify SHA-256, so allow for download bandwidth. Restores write to a temporary file in the chosen directory, check the digest and refuse overwrites. They do not run downloaded code.

The crypt remote holds ordinary files under `LudoKeep/v1/<title>/<sha256>.<extension>`. You can recover them with rclone without LudoKeep. The digest detects accidental corruption. It does not establish who published a file. Keep an independent copy and the crypt password and optional salt in a separate secure location. The local library file is plain JSON. It contains paths, engine arguments and the selected remote name. Credentials belong in rclone.

Background inventory refresh keeps a disposable local SQLite cache of decrypted component descriptions and relative filenames in `inventory-v1.sqlite3`. Close LudoKeep before removing the cache. The separate `staged-v2.sqlite3` holds durable pending edits and the device identity. Additional storage profiles use separate staged-v2 files keyed by remote alias. Keep every writer database private and never copy it to another device. Switch sources through **Storage → Connection**. Pending edits remain with the original profile. Use separate aliases for different libraries.

### Live library metadata

On an activated profile, Home refreshes titles, favorites and references to game data, artwork, engines and mods from the encrypted journal while idle. Open **Storage → Library → Library sync & automatic backups → Sync now** to refresh immediately. To join from another device, connect the same encrypted source and choose **Storage → Join existing library sync**. Resolve competing versions in Storage. A new source cannot silently replace the active vault. See the [cloud library plan](SYNC-PLAN.md) for first-device activation and recovery limitations. Each idle sync can cache up to six missing verified JPEG or PNG images (up to 12 MiB each), including cloud-only games. Install game files and compatible engines on demand. Saved progress uses a separate history.

### Automatic asset backups

Upgrade every device sharing this vault before using asset sync. Older versions cannot read asset events or mod descriptors.

- With live library sync active, **Storage → Automatically back up approved game data, artwork, engines and mods** is enabled by default. Linked games are checked at startup and about every five minutes while idle. **Sync now** requests a fresh scan. Pause stops new checks and queued automatic transfers. A transfer already running can finish. Import jobs, manual backups, scheduled plans and recovery points run independently.
- The first backup normally happens on import, artwork download or engine installation. For an older game, LudoKeep adopts an existing version after matching its package and bytes. If no match exists, review each path and use **Files & backups → Back up now** once. Images downloaded into the managed artwork cache can enter the queue automatically.
- For an external game folder with a linked backup, open **Files & backups → Original game data → Details** and enable **Automatically back up game updates**. This permission is specific to that game, folder and library. LudoKeep waits for Steam updates to finish. New, missing, renamed, hidden or potentially private files and changes to managed installations need review. Use **Check local contents** for a full comparison if file timestamps are unreliable.
- Use **Mods → Choose folder** to approve a dedicated folder outside game data, engines and saves. The first backup includes hidden files. Review it for personal information. Later additions, removals, renamed files, hidden entries and suspicious filenames can require manual review. The checks cannot recognize every secret. Mods already inside an imported game folder remain part of that game data snapshot.
- Check **Storage → Review asset backups** and **Transfers** for exceptions. Changed approved files must be stable for at least ten seconds. LudoKeep checks the identity and file contents again during automatic uploads. A stale transfer can be removed from Transfers before scanning again.
- Use **Artwork → Restore**, **Engines → Install engine** or **Mods → Restore copy** on another device. Restore keeps existing files. A mod copy stays separate until you decide how to use it. No mod loader runs automatically. Review engine settings before playing. A cloud version identifies a saved snapshot and does not guarantee the local copy matches it.

The application data folder is `LudoKeep` beneath the platform local-data directory (macOS Application Support, Windows LocalAppData, Linux XDG_DATA_HOME or ~/.local/share). It holds library.json and any managed engine copies. Back it up separately. Re-link absolute paths when moving machines.

### Mods and load order

Use **Mods → Add mod** for each dedicated mod folder. Choose **Back up** to review its first upload. Each named mod has independent cloud versions. Update other devices before writing named mod records. The older shared folder remains separate.

Duplicate a profile to try another order. Enable trusted mods and use the arrows to set their order. **Compatibility & versions** lets you specify the required engine, restore a copy, and select that copy for this profile. Switching versions keeps the original folder. The engine must support external mods. In its local arguments, add a line such as `--mod={mod}` using the syntax that engine expects. LudoKeep repeats that line for each enabled mod in order. It never overlays files in the game directory. An engine requirement is a user choice, without automatic testing of mod compatibility.

### Restoring to another device

Connect the same encrypted library and join sync. Choose **Install** on a cloud game. Review the game, optional components, destination and executable trust. Choose **Find settings in recovery points** for missing details, play history, a compatible engine preference and a separate copy of the active save profile when available. Settings require a matching recovery point. Check **Cloud saves** before enabling sync on the new device. A point can be older than the latest save history. Review local paths and arguments separately.

**Transfers** shows progress, retry controls and the last 30 verified backup records across destinations, filtered to the current source. Eligible transient failures retry after 15 seconds, one minute and five minutes. Interrupted jobs without a reusable approval require review. The history stores hashes of titles and destinations alongside categories, sizes and times.

## Automatic cloud saves

Choose an encrypted remote under **Storage**. A new managed profile starts syncing automatically when created with a connected library. Explicitly disabled profiles stay off. Server-managed progress is excluded. The macOS sa_modern profile syncs only numbered GTASAsf slots.

On each device, select the same underlying encrypted vault, save ID, compatibility group and filter. Custom folder paths and permissions stay on this device. Update all devices before syncing a custom folder preference. The game must use a compatible save format. Changing the selected remote pauses automatic transfers until you reapply that game’s settings. Reconfiguring the same remote name in rclone itself cannot be detected reliably.

LudoKeep checks for updates before launching. While the child process runs it checkpoints changed files every five minutes by default (adjustable from 1 to 60), and checks again after exit. It never pulls files over a running session. Keep LudoKeep open and launch the actual game process or an application that remains open for the entire session. A wrapper that exits early cannot track the game. If preflight fails you can start offline. The launcher retries on the next interval, after exit or on the next launch. Synced means the last check succeeded.

A conflict pauses launch. Review the local count and cloud history, then confirm **Keep this device** or **Use cloud**. Choose **Restore all** to bring back an older version. Check the result and press Play again. An empty local directory pulls the current cloud version. Separate recovery copies of replaced local files remain in hidden .ludokeep-recovery-* directories inside the selected folder. Version history and recovery copies are retained until you manage them yourself. Monitor storage use.

The sync scope is ordinary files beneath the selected directory, excluding dot-prefixed entries. Links and nonportable names are unsupported. Do not point this at a broad personal folder. Only use this feature with a trusted private remote. LudoKeep uses the same rclone crypt backend and LudoKeep/v1 root as archive backups. Under `saves/<save-id>/<group>/history` (legacy profiles use `saves/<save-id>/history`) each revision is a SHA-256-named JSON document containing file paths mapped to content hashes, parent revision hashes, UTC milliseconds and platform. The matching content lives under blobs/<hash>. For manual recovery, use rclone through the crypt remote to download the chosen revision and its referenced blobs. Verify hashes and copy each blob into a new folder using its recorded relative filename. Never delete individual history entries or blobs, which can be shared across versions.

## Development

Use `mise exec -- ./scripts/test-vaults.sh` for integration tests on macOS or Linux. The harness creates a private rclone configuration and temporary local storage for four crypt remotes and one unencrypted negative control. It deletes only this test directory on exit. Never run ignored tests against personal remotes.

This local preview has been tested on Apple Silicon. Windows and Linux are build targets and have not been validated in a desktop session. The [engine marketplace](MARKETPLACE.md) includes pinned OpenLoco and OpenRCT2 downloads. Their macOS bundles failed strict Apple signature checks and may be blocked. The macOS profiles support the separate sa_modern and ReSAMP helpers when supplied by the user.

## Credits

The original launcher code is provided under the MIT license. Inter 4.1 comes from rsms/inter under the SIL Open Font License. Phosphor icons come from phosphor-icons/web under MIT. Both font license texts are in fonts/. The landscape is AI-generated. Third-party software and user-supplied files retain their own terms.

## Choosing a save folder

An amber marker beside **Cloud saves** means new progress needs attention even if game files already have a cloud copy. Open **Cloud saves** to see what to do. You can still play locally.

For games with a fixed save location, select **Choose save folder**, pick the dedicated folder the game writes to and review the sync settings. **Apply settings** enables sync when the switch is on. Expand **Save profile and file rules** to restrict included files or add exclusions. Cancel leaves the profile unchanged.

LudoKeep no longer watches gameplay for file changes, scans for likely locations or exchanges location hints. Configured folders and existing save histories remain available. A restored custom profile requires selecting its folder on the new device.

An engine manifest in `catalog/engines.toml` declares a stable ID, display name, canonical game and save rules. A format and version give a group such as `gtasa-pc-v1`. Only declare the same group for interchangeable save files. Grouping does not convert files or prove compatibility. Test on copies first. Use a new version for incompatible changes. ReSAMP progress stays on the server. OpenMW and classic Morrowind have separate groups. Unassigned custom engines use a group derived from the version name, so use distinct and consistent names. Legacy profiles retain their old vault path on one launcher, preferring sa_modern if present. Selecting a new group starts a separate history.

The signed catalog retains compatibility with older data, including the [Ludusavi manifest](https://github.com/mtkennerly/ludusavi-manifest/tree/8a6a88a5d1ab0690929f4eb6b3f78f6fd80c9e8b) under the [MIT license](catalog/Ludusavi-LICENSE). LudoKeep no longer uses that data to search for save folders.

See [Publishing signed catalogs](CATALOG.md) to update the rules independently of the desktop release.

## Cloud library

In **Storage → Schedules**, expand a title under **Add a schedule** and review each source path, including any hidden files. **Back up now** sends one component. **Daily** schedules an initial copy and another check every 24 hours while LudoKeep is running and no game or transfer is active. Failed attempts are retried after an hour. Switch remotes to schedule a second destination. An existing schedule stays bound to its named remote, even after switching. **Pause** keeps the schedule for later. **Stop** removes that schedule and leaves the cloud copy intact.

ISO images, game folders, artwork, engine packages installed through Manage and Mac app bundles are separate components. Linked standalone executables cover only the executable. Archive their required companion files separately or install a full package first. The folder format preserves regular files, empty folders and the Unix executable flag. It rejects symlinks, special files and ambiguous portable names. Extended attributes, ACLs, ownership and timestamps are outside the format. Close programs using the files before backing up.

**Files & backups → Engines → Previous versions** shows replaced engine builds while their cloud packages exist. Update every device before using this journal format. When an installed replacement has a matching backup receipt, LudoKeep compares the executable path inside the package and its platform. A single unambiguous replacement becomes the restore choice for that game. Two engines still configured together remain separate. A matching title alone never retires a build.

Use **Verify** for a full readback or **Restore a separate copy** to inspect an older build outside your installation. **More → Delete from cloud** checks the current build, cloud journal, local use and library recovery points before deleting the previous package index. It leaves shared data blocks, saves and local files intact. Finish syncing other devices before cleanup. Offline edits cannot be checked until they reach the vault.

Open **Storage → Library → Versions** to browse a game's cloud copies by component. A title match alone does not establish a link to this device. Click a short ID to copy the full version identifier. **Browse files** shows names, folders and sizes. Lists longer than five entries have a filter for filenames or paths. Hover over a file to see its full path. The index has no creation dates, so linked versions appear first.

**Choose folder** restores a separate verified copy under `Installed/<version ID>` inside the selected folder. It leaves the library entry and current installation unchanged. To resume an interrupted restore, choose the same folder again.

Expand **LudoKeep managed copy** to use the app's internal storage. **Restore managed copy** writes to a private staging folder in LudoKeep's local data directory, then checks every block before making the install available. **Resume** reuses matching blocks even within a large file. **Use in library** links the verified installation by game title. Review the engine mode and arguments under Manage before pressing Play. Only link trusted programs. Existing installed components and local game paths are protected. If this copy is already linked, reinstalling to the same location restores the link.

**Verify** reads back every block. **Free up space** is limited to managed installs. It requires confirmation, a matching local tree, a complete verified remote copy and no overlapping configured save directory. Close other apps first. Keep another independent backup and your crypt keys. This advanced action leaves original source folders alone. The separate Uninstall dialog also offers a Trash option for eligible folders.

The encrypted remote stores immutable indexes and shared SHA-256 blocks under `LudoKeep/v1/collection`. A bounded pipeline allows up to eight uploads and six streaming verification reads. It prepares up to two 32 MiB blocks at a time plus one input buffer. For Drive, the upload cutoff is 40 MiB for blocks so each encrypted block fits a single upload. Standalone archives use 64 MiB Drive chunks. These settings apply to LudoKeep commands only. LudoKeep tries fast gzip for new blocks of at least 4 KiB and stores it only if smaller. Rclone crypt encrypts either representation. Readback is streamed and checked against the SHA-256 of the original bytes. Version 2 descriptors support mixed raw and compressed blocks and relative sibling dylib links in app frameworks. This version reads version 1 backups. Update all devices before creating version 2 backups because older clients cannot read them. Upload retries reuse existing blocks, but verification still downloads all unique blocks. This can consume considerable bandwidth. Do not remove shared blocks manually. Cloud saves and prepared archives have separate storage and restore workflows.

See [Roadmap and validation](ROADMAP.md) for the tested scope and remaining work.

## Disaster recovery

Open **Storage → Recovery points**. See [Recovery guide](RECOVERY.md) for the offline key kit, automatic backup schedule, weekly verification, replication, retention and restore drill. **Restore light** brings back library entries, artwork and saves. Use **Install** on a title when you want to play. **Restore all** also downloads the game folders and engines in the recovery point.

## Library and play history

Use **Add game** or **Edit game** for a custom banner, cover, tags and collections. **Collections** lets you edit membership in bulk. Removing a collection keeps the games. Use **Filter** to narrow the shelf or **Sort → Recent** to order the full library by last launch. The launcher tracks the child process through exit, checkpointing about once a minute. An engine that hands off to another process can undercount playtime. The library stores lifetime totals and up to 30 recent sessions per title.

In **Add game**, **Game match** shows up to five local suggestions from the title index. A Steam app ID from the installation or a unique exact title match can preselect a game. Check the edition before importing. For example, search for Vice City to choose between the original and the Definitive Edition. You can also import without a match.

For an existing library entry, open **Manage → Find or change match…**. Search with a different title or a numeric Steam app ID. Select a suggestion to preview the online result, then choose **Link match**. Cancel leaves the library unchanged. Linking fills gaps and updates the provider reference. Existing text and cover images remain in place, even if they came from an earlier match. A metadata link does not change the Steam installation ID, game location, saves or automatic lookup preference.

For GTA Liberty City Stories and GTA Vice City Stories, the full title or GTA prefix selects a built-in console profile with [Libretro](https://github.com/libretro/libretro-thumbnails) box art and screenshots. Existing games can use **Manage → Look up console details & art**. This one-time lookup leaves the automatic lookup preference unchanged.

For other games without a Steam ID, choose **Search Wikipedia by title** in Game match or **Look up on Wikipedia** in Manage. This sends the title to English Wikipedia and can fetch a summary and cover. The match must identify an individual video game with the same normalized title. The saved Wikidata ID protects against a different match after renaming. Availability varies. Overview links to the source article and license.

New Steam imports use nearby artwork and the Steam library cache first. Automatic details are enabled by default, including for libraries previously saved with the old default-off setting. Steam lookups send an app ID or title to Steam. Title searches require a unique exact match after normalization. The open game takes priority. Background attempts are spaced out and run once per game identity per session. Unavailable fields stay empty. Store dates can differ from original release dates.

LudoKeep fills missing details, including gameplay tags from Steam categories, and caches up to two screenshot thumbnails. Existing text, custom images, linked cloud artwork and fields cleared in Edit game are preserved. Downloaded covers and banners are separate backup components. **Settings → Automatically fill missing details from the selected source** controls automatic details. Matched imports can still fetch missing artwork separately. Choose **Use local details and artwork only** during import, or **Keep this game’s details and artwork local** in Edit game to skip automatic requests for that game. Choosing **Import without a match** also skips automatic lookup.

## Restoring one save

Close the game. Open the game and select **Cloud saves**. Cloud saves checks the history automatically. Select **View files** on a version to inspect individual files. History compares each version with the local folder. A full restore removes local-only files from the active folder. If progress diverges, review both sides and resolve the conflict before restoring individual files.

Once synced, choose **Restore file** and confirm. The launcher checks the reviewed state again, verifies the downloaded file, preserves unrelated slots and publishes a new version. Older versions remain available. For games that keep one save across multiple linked files, use **Restore all** instead.

**Preview** reads a PNG or JPEG already included by the save profile, up to 8 MiB and 8192 pixels per side, with a decoder memory limit. It verifies the file and shows a thumbnail in memory. It does not capture the desktop or decode screenshots embedded inside proprietary saves. Marketplace upgrades with configured saves also keep a local copy under BeforeUpgrade. See the installed version details for its location.

## Private Mac profiles

The standalone SA-MP browser handles server selection, independently of LudoKeep. The Mac sa_modern profile supplies absent Display labels from a temporary text overlay. This uses the local GXT tables and English fallback labels without changing the original files. Launching directly outside this profile does not apply the overlay.

### Shared San Andreas data on macOS

The local San Andreas integration uses one game folder for sa_modern and the separate SA-MP browser. The latter contains the ReSAMP helper and receives the chosen folder at launch. The original combined app and DMG are no longer linked by automatic detection. Previously linked custom archives are kept unless you detach them.

With both matching Mac engines, the shared data and the portable launcher template installed, open the game's **Overview** and choose **Export portable game**. Select a destination outside the library with no existing San Andreas R5.app. LudoKeep stages one app and verifies the original signature before publishing it. This requires the original unmodified release assets. Saves, settings and personal server lists are separate. For USB backups, use a Mac filesystem supporting symbolic links and executable permissions or put the app inside a disk image.

### Games on ISO images

Choose **Add game → ISO…** and select one nonempty .iso file per title. Use **Choose engine…** to link the executable that reads that image, or add an engine later. LudoKeep passes the absolute image path as one argument and runs a linked binary from its own directory. To change argument order, put `{data}` on the desired line in Launch arguments. No mounting or extraction is required by LudoKeep. Your engine must support the disc format.

The backup includes the selected image and separately selected components. Sibling images, settings, external texture or audio packs, and save folders are outside the image. Configure those separately. On another device, choose **Install**, select the image and a compatible engine, and review the engine trust prompt. **Locate existing** can reconnect an ISO already on disk.
