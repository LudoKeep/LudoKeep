<div align="center">
  <img src="mark.png" width="74" alt="">
  <h1>LudoKeep</h1>
  <p><strong>Your games. Your cloud.</strong></p>
  <p>A desktop library for source ports, static recompilations and DRM-free games.</p>
  <p><a href="https://ludokeep.com/">Website</a> · <a href="https://github.com/LudoKeep/LudoKeep/releases">All releases</a> · <a href="GUIDE.md">User guide</a> · <a href="GOOGLE-DRIVE.md">Set up Google Drive</a> · <a href="RECOVERY.md">Recovery</a></p>
</div>

![LudoKeep showing Morrowind, Vice City, Quake, RollerCoaster Tycoon 2 and Sonic ’06 in a sample library](website/assets/library.jpg)

Play Morrowind with [OpenMW](https://openmw.org/), build a park in [OpenRCT2](https://openrct2.io/) or add your own build of [Sonic ’06](https://github.com/sonicnext-dev/MarathonRecomp). Pick the engine that starts when you hit **Play**. The original files, engine builds and mods can each have their own backup.

- **Keep a shelf of games** with custom covers, favorites, collections and play history. Import folders, standalone apps and existing Steam or GOG installs.
- **Free up space.** Verify a backup before removing a managed install. Keep its cover on the shelf and reinstall it when you’re ready.
- **Bring your saves along.** Set a save folder for each launcher, compare changes across computers and restore an earlier save.

## Pick your storage

<img src="website/assets/providers/google-drive-2020.svg" width="34" alt="Google Drive">&nbsp;&nbsp;
<img src="website/assets/providers/dropbox.svg" width="34" alt="Dropbox">&nbsp;&nbsp;
<img src="website/assets/providers/microsoft-onedrive.svg" width="38" alt="OneDrive">&nbsp;&nbsp;
<img src="website/assets/providers/nextcloud.svg" width="36" alt="Nextcloud">&nbsp;&nbsp;
<img src="website/assets/providers/aws-s3.svg" width="32" alt="Amazon S3">&nbsp;&nbsp;
<img src="website/assets/providers/backblaze.svg" width="32" alt="Backblaze B2">&nbsp;&nbsp;
<img src="website/assets/providers/cloudflare-icon.svg" width="42" alt="Cloudflare R2">

Use Google Drive, Dropbox, OneDrive, Nextcloud, S3, a NAS or another [writable rclone backend](https://rclone.org/overview/).

**End-to-end encrypted by default.** [rclone crypt](https://rclone.org/crypt/) encrypts files and names on your computer before upload. Your provider can still see approximate file sizes and modification times. Keep file encryption enabled and save your passwords somewhere separate. Keep an independent backup, too.

## Get started

| Platform | Latest download | Install |
| --- | --- | --- |
| <img src="website/assets/platforms/apple.svg" width="18" alt=""> macOS 12+ · Apple silicon | [DMG](https://github.com/LudoKeep/LudoKeep/releases/latest/download/LudoKeep-macos-arm64.dmg) | Drag LudoKeep to Applications. |
| <img src="website/assets/platforms/windows.svg" width="18" alt=""> Windows · x64 | [ZIP](https://github.com/LudoKeep/LudoKeep/releases/latest/download/LudoKeep-windows-x64.zip) | Extract and run `ludokeep.exe`. |
| <img src="website/assets/platforms/linux.svg" width="18" alt=""> Linux · x64 | [tar.gz](https://github.com/LudoKeep/LudoKeep/releases/latest/download/LudoKeep-linux-x64.tar.gz) | Extract and run `./ludokeep`. |

[Build from source](GUIDE.md#build) · [Verify a download](RELEASING.md)


1. Configure [rclone](https://rclone.org/) with your storage provider, then create a **crypt** remote that wraps a folder on it. Select that encrypted remote in LudoKeep. If rclone isn’t detected, select its executable under **rclone settings**.
2. Choose **Add game**, review the files and import. New imports queue a backup, including hidden files. Add a compatible build under **Engines** if needed.

You supply the games and launchers. LudoKeep doesn’t recompile games or remove store requirements. The screenshot uses sample play history and install states.

Mac releases check for updates with Sparkle. Change automatic checks or check manually in **Settings**. If a game or transfer is active, LudoKeep defers the update restart.

[MIT license](LICENSE) · [Third-party credits](CREDITS.md) · [Release process](RELEASING.md)
