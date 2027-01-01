# Publishing signed catalogs

The app works offline with bundled revision 1. A publisher can deliver new engine save rules and the Ludusavi index in one signed file. A new parser, launch mode or executable still requires an app or engine update. The feed contains metadata only. Release entries pin GitHub URLs, sizes and SHA-256 digests inside the signed catalog. The user must separately trust the feed key for executable downloads. Review the [marketplace checks](MARKETPLACE.md) before publishing. Older builds with a strict parser may reject new fields and keep their cached catalog.

## Prepare a release

Run the commands from the project root. Set KEY to a private file on a secure volume outside the project. Keep a protected backup. Generate the signing key once and distribute the printed Ed25519 public key through a trusted independent channel.

```sh
KEY=/path/to/private/catalog.pk8
mise exec -- cargo run --release --locked --example publish -- keygen "$KEY"
```

Review changes to `catalog/engines.toml`. Keep IDs stable. Increment the save format version if compatibility changes. To refresh the optional upstream index, download and review a pinned revision of [data/manifest.yaml](https://github.com/mtkennerly/ludusavi-manifest/blob/master/data/manifest.yaml), update the license and attribution if needed and run the importer.

```sh
mise exec -- cargo run --release --locked --example import_ludusavi -- /path/to/manifest.yaml
```

Use a strictly increasing release number and a fresh staging directory every time. The publisher verifies its own output. To revert a bad change, sign the corrected content with a higher revision.

```sh
mise exec -- cargo test --locked
mise exec -- cargo run --release --locked --example publish -- pack "$KEY" 2 ../public-r2
```

## Cloudflare Pages

If you have the sibling `LudoKeep-ops` checkout, follow its [Terraform setup](../LudoKeep-ops/README.md) once. After packing a release, run `(cd ../LudoKeep-ops && mise run deploy -- ../public-r2)` with the new output folder. This publishes to production and prints the feed URL.

For manual setup, create a dedicated [Direct Upload project](https://developers.cloudflare.com/pages/get-started/direct-upload/). Upload only the generated directory containing catalog.lk, _headers and Ludusavi-LICENSE.txt. Keep the private key, game library and user data outside this directory. For an existing authenticated Pages project you can deploy with Wrangler. Replace the project name and use its production branch.

```sh
mise exec node@24.22.0 npm:wrangler@4.142.0 -- wrangler pages deploy ../public-r2 --project-name YOUR_PROJECT --branch main
```

Use the stable production URL ending in /catalog.lk. Other public HTTPS servers can host the same bytes. Serve the packet directly without redirects. The included headers request five minutes of caching.

## Connect a desktop

Open **Storage → Engine & save rules**, enter the public HTTPS URL and the trusted 64-digit public key, choose daily checks if desired, then click **Save & check now**. Check the displayed revision. A check downloads the complete feed without sending game titles, local paths or vault credentials. The host can see ordinary request metadata such as the client IP address.

Catalogs contain a 64-byte Ed25519 signature followed by the exact gzip-compressed JSON bytes it signs. The client limits both download and expansion to 8 MiB, validates schema 1 and refuses older revisions while a newer verified copy is available. It checks the cached packet on startup and falls back to bundled rules if the cache is unusable. The app contacts no catalog server until configured. **Use bundled rules** disconnects the feed. Existing approved profiles remain unchanged until you select a suggestion and apply settings again.

The importer regenerates both catalog/ludusavi.json and catalog/steam.json from the reviewed upstream manifest. The latter supplies 50,587 title and alias mappings in this snapshot. Review both files before signing. The optional Steam index travels inside the signed catalog and can update without replacing the launcher.
