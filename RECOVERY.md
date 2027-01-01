# Recovering LudoKeep

A recovery point is an encrypted, portable snapshot of the library. Keep a verified replica and an offline way to reopen the encrypted remotes. Check your own restore before relying on it for the only copy of a game.

The **Connect new storage** wizard creates a kit for just the new connection and its encryption keys. Use **Recover config** below to decrypt it. The manual export below includes every connection in the selected file.

## Prepare the offline kit

1. In **Storage → Recovery points → Offline rclone key kit**, choose **Create kit**. Enter a unique passphrase of at least 14 characters twice.
2. Choose the actual rclone configuration file. If needed, locate it with `mise exec -- rclone config file`. The kit includes the **entire file**, which can contain credentials for unrelated accounts. Choose a new private destination outside any backed-up game folder.
3. LudoKeep uses the age passphrase format and checks the encrypted payload by decrypting it before writing the kit. Keep a copy on independent storage. Store the passphrase separately.
4. Preserve the original configuration password, recovery codes, external credential files, environment settings and provider account access separately. The kit contains only the selected file. Refresh it when credentials change.
5. Test **Recover config** to a new private file. The recovered file is sensitive. The tool refuses to replace an existing file and never automatically activates the recovered configuration. Review it before use. To test a recovered configuration without replacing the current one, use `mise exec -- rclone --config /path/to/rclone-recovered.conf listremotes`. To run LudoKeep with that reviewed configuration, set `RCLONE_CONFIG` in the environment of the application process.

## Create and verify

- Choose a crypt remote in **Storage**. Check the selected game folders, engine packages, launch arguments and save profiles. Remove secrets from launch arguments. Close games and other programs writing to the source folders.
- **Create recovery point** uploads and checks game data, installed engines, original launcher files, artwork, approved mod folders and the current filtered contents of enabled save folders. It also captures saves previously recovered to the managed location. Game folders include hidden files. Standalone executables only include the selected file unless LudoKeep knows the package folder. Linked prepared archives and previous save history use separate backup workflows.
- The portable database preserves titles, favorites, active versions, modes, arguments, rule IDs, save groups, filters and intervals. The app rebuilds paths locally. Machine-specific configuration including the rclone executable, feed trust, vault choices and automatic backup schedules stays local. Each point references exact SHA-256 component IDs. An evicted managed component must still be present in the selected vault.
- Full library recovery preserves named mod profiles with a disabled profile selected. Reconnect trusted folders or select verified versions locally. Folder permissions and version pins stay on the source device.
- **Create daily while idle** starts the first backup while the app is open and idle. It checks again after 24 hours. Changing the library or selected vault pauses that schedule until the approved configuration returns or you approve a new one. **Read back and verify the latest point weekly** independently checks the latest point on the selected vault. Failed work retries after an hour. The application needs to be running. Verification downloads the contents and can consume significant bandwidth.
- **Browse points → Verify** checks a specific point. For a second copy, choose a separate crypt remote under **Replica vault** and click **Replicate** on a point. This is a manual, one-point operation. LudoKeep copies the referenced blocks and indexes and checks them at the destination before publishing the point. Choose independent physical storage and accounts where possible.
- To trim history, select how many recent records to keep, then confirm **Remove older points**. The app checks that the list is current and verifies the newest point first. This permanently removes only older point records in that vault. Shared component indexes and data blocks remain. This action does not reclaim space used by those blocks.

## Restore on a new computer

1. Restore and review the rclone config if needed. Connect to the original or replica vault, then click **Browse points**. Choose **Verify** before the restore if you want a full remote readback.
2. Use **Restore light** on a low-storage machine. It downloads artwork, save files and component descriptions. The library shows **Install** for missing data and the selected engine. Keep the corresponding vault selected. Change engine versions to install others when needed. Use **Restore all** to download every component. Engine recovery requires the matching operating system and CPU architecture.
3. Full restore keeps mod copies separate. Use **Mods** to find the managed path. Review the files and choose an external folder to resume automatic backups. Existing library entries remain. A name collision adds a renamed entry. Changed managed files stop the restore so local progress is protected. A failed operation can leave verified managed files or resumable staging files. Restore does not run downloaded programs.
4. Check the launch mode and arguments. Absolute paths inside arguments may need editing. Use `{data}` for the game folder and `{saves}` for the selected save folder where supported. sa_modern uses the configured save folder. Engines with hardcoded save paths may require copying the recovered saves into their own location. Inspect the exact folder in **Cloud saves**. Re-enable sync only after checking the local and remote versions.
5. Launch a trusted game and load a known save. Retain independent copies until you have tested the actual games and credentials.

The local test suite exercises small fixtures on Apple Silicon using temporary local crypt remotes. Remote provider availability, real-world account recovery, native game format compatibility and Windows or Linux behavior need separate validation.

Portable library data includes play history, metadata, tags, favorites and collections. Light and full recovery can both restore backed-up covers and banners. Local BeforeUpgrade copies stay on their original machine. Use encrypted save history for recovery on another machine.
