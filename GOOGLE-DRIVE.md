# A private Google Drive library

These steps use a personal Google account and a new, empty library. Use the built-in wizard or configure rclone manually. Do not share the client secret, tokens, crypt passwords or rclone configuration.

## Google setup

1. In [Google Cloud](https://console.cloud.google.com/), create or select a project and enable the [Google Drive API](https://console.cloud.google.com/apis/library/drive.googleapis.com).
2. In [Google Auth Platform](https://console.cloud.google.com/auth/overview), configure Branding with a name and your own support and contact email. Choose **External** for a personal account. Add your account as a test user if prompted.
3. Under Data Access, add the scope `https://www.googleapis.com/auth/drive.file`. For a new library this limits rclone to files created through that client. Let rclone create its own folder. Preserve the OAuth client for use across devices. Switching client IDs can hide existing files from the new client. [Google scope guide](https://developers.google.com/workspace/drive/api/guides/api-specific-auth) · [rclone Drive scopes](https://rclone.org/drive/#drive-file)
4. Under Clients, create a **Desktop app** client. Store its ID and secret securely.
5. Under Audience, choose **Publish app** and confirm the status is **In production** before signing into rclone. This changes the OAuth status. Your files stay private. Personal use generally requires no public verification. If publishing is disabled, check the Branding requirements in the [rclone Drive guide](https://rclone.org/drive/#making-your-own-client-id). Google applies the [seven-day expiry](https://developers.google.com/identity/protocols/oauth2#expiration) to external Testing grants for Drive.

## Connect in LudoKeep

Choose **Connect new storage → Google Drive**. Enter the desktop client ID and secret. Keep `drive.file` selected, skip the service account file and advanced settings, then sign in. For a personal My Drive, decline Shared Drive. Choose a new folder, run the storage test and save your recovery kit. Keep the original client credentials.

## Manual rclone setup

Run `rclone config` in Terminal. Create two new remotes without changing any existing ones.

1. Name the first `gdrive`, select the `drive` backend, enter your own ID and secret, and choose `drive.file`. Leave the service account file blank, skip advanced options and sign in using your browser. For personal My Drive decline Shared Drive and save the remote. If you first authorized in Testing, run `rclone config reconnect gdrive:` after publishing.
2. Name the second `ludokeep-drive`, select `crypt` and wrap `gdrive:LudoKeep-Vault`. Choose standard filename encryption and enable directory name encryption. Use strong unique values for password and second password (salt). Save both separately in a password manager before relying on the backup. See the [crypt documentation](https://rclone.org/crypt/).
3. Exit configuration and run `rclone listremotes --long`. Expect a drive and a crypt entry. No mount or Google Drive desktop client is needed.

## Test the library

Open **Storage → Change library → Rescan**, select **ludokeep-drive** and choose **Use this library**. On first launch select it in setup. Existing backups and jobs remain on their original storage.

Import a small dedicated test game folder, then use **Launch with → Manage → Import engine** for a trusted package. Watch Transfers and wait for verification. Run `rclone lsf ludokeep-drive:LudoKeep/v1/collection/index` to check for readable indexes. In the Drive web UI, files beneath LudoKeep-Vault should have encrypted names. Test a restore before deleting local copies. Keep a separate backup on another device.
