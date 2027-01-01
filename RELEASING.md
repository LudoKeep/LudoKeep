# Signed desktop releases

Use **Actions → Signed desktop release → Run workflow** on main. Enter the Cargo version without the v. The workflow publishes a new GitHub release, which also becomes the Sparkle update source. Do not mark an unrelated release as latest.

1. Bump the package version in Cargo.toml and refresh Cargo.lock. Use a higher numeric three-part version. Add release notes in `release/notes/vX.Y.Z.md`.
2. Review and merge the changes. Check Desktop CI. Run the release workflow on that commit. Keep main stable until it finishes.
3. Download the DMG, appcast.xml and SHA256SUMS. Check the hashes, the stapled ticket and Gatekeeper. Test a real upgrade from the previous release on a disposable Mac profile. Check deferred restarts during transfers and games.

The release job uses a GitHub-hosted Apple silicon runner. It runs the isolated vault suite, bundles Sparkle, signs nested code and the app with Developer ID and hardened runtime, submits the app for notarization and staples the accepted ticket. It signs, notarizes and staples the disk image. Sparkle signs the final DMG and feed and checks the enclosure against the pinned public key. A draft becomes public only after all assets upload. If publication is interrupted, inspect any draft and tag before retrying.

## Storage sign-in

The release workflow reads `LUDOKEEP_DROPBOX_APP_KEY` and `LUDOKEEP_ONEDRIVE_CLIENT_ID` from GitHub repository variables. These are public desktop identifiers. Leave them unset to use rclone’s normal setup flow. Never supply an app secret or user token. Test browser consent, token refresh and an encrypted round trip with a disposable account before shipping a new provider registration.

The packaging scripts copy rclone from the pinned mise installation. Keep `release/rclone-LICENSE` in sync when changing the pin.

## Credentials

The GitHub environment **release** is restricted to main. Its secrets are MACOS_CERTIFICATE_P12_BASE64, MACOS_CERTIFICATE_PASSWORD, APPLE_NOTARY_KEY_P8, APPLE_NOTARY_KEY_ID, APPLE_NOTARY_ISSUER_ID and SPARKLE_PRIVATE_KEY. Only the signing step receives them. The temporary signing keychain is removed when signing finishes. Keep the Developer ID certificate current and back up the Sparkle key separately. The catalog uses a different signing key.

## Local verification

Use a fresh external Cargo target directory. The default package script builds an ad hoc local app without updates. For a development check of the Sparkle integration on macOS, run the following from the project root.

```sh
export CARGO_TARGET_DIR="$(mktemp -d)/target"
. release/sparkle.env
mise install "github:sparkle-project/Sparkle@$SPARKLE_VERSION"
mise exec -- ./scripts/test-vaults.sh
mise exec -- ./package-mac.sh --sparkle
```

The second bundle is in `$CARGO_TARGET_DIR/distribution`. Never distribute ad hoc builds. Sparkle is macOS-only. The release workflow packages Windows and Linux x64 archives and signs GitHub build provenance for all downloads. Verify a file with `gh attestation verify FILE --repo LudoKeep/LudoKeep`. Windows builds do not carry an Authenticode signature.
