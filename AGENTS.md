# LudoKeep development

Work from this folder. Use mise exec for development commands and keep the project-local mise.toml pins. Manage tools only through mise. Never use Homebrew or add independent rustup tooling. Ask before installing anything outside mise. Preserve existing toolchains.

Use ./scripts/test-vaults.sh through mise exec for isolated encrypted fixtures. Keep credentials, personal library state, game files and local build artifacts outside the source tree. LudoKeep is a general game library. The SA-MP launcher is a separate project.

For local app updates, install the verified macOS bundle at /Applications/LudoKeep.app. Build and test outside the source tree first. Use a reversible swap only when games and transfers are idle. Preserve personal data and reopen the app only if it was running.

For running builds with update support, use `mise exec -- ./scripts/quit-for-update.sh` to request idle shutdown. A busy response or timeout defers installation. Do not send a quit signal or infer idleness from a gap between rclone processes. Recheck that the app has exited before swapping.
