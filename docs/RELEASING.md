# Releasing

A release is a tag. Pushing `v1.2.0` runs `.github/workflows/release.yml`, which archives the
Mac app, signs it with Developer ID, notarises and staples it, packs it in a DMG, signs that
for Sparkle, publishes it to gannin.ai, and moves the Homebrew cask to it. Gannin's copies
already installed see it in their next update check, or straight away from Gannin › Check for
Updates.

The archive builds `ci-metrics/` with Rust for Apple silicon and Intel and links it into the app
statically, so there's nothing more to sign. Archiving by hand needs both Rust targets (see the
README).

Every release has its section in [`CHANGELOG.md`](../CHANGELOG.md), which becomes its notes.

1. **Changes go in as they're made.** Each pull request with a change someone using the app
   would notice adds a line under `## [Unreleased]`, in an `Added`, `Changed` or `Fixed` group
   ([Keep a Changelog](https://keepachangelog.com/en/1.1.0/), as Orchard does). The PR
   template's checklist asks for it. CI, docs and harness files (plans, sessions, skills) need
   no entry.
2. **Promote Unreleased** on a branch, look over what it says, and merge it in a pull request:
   ```bash
   scripts/promote-changelog.sh 1.2.0
   ```
   It renames `## [Unreleased]` to `## [1.2.0] - <today>` and puts an empty Unreleased above
   it. It refuses a version that already has a section, or an Unreleased with nothing in it.
3. **Tag the merged commit** and push the tag:
   ```bash
   git tag -a v1.2.0 -m "A headline for the release"
   git push origin v1.2.0
   ```

The tag's first line is the release's title. Its notes, on GitHub and in Sparkle's update
panel, are the version's section of `CHANGELOG.md` at the tag (Markdown for GitHub, HTML for
Sparkle, both from `.github/scripts/changelog_to_html.py`, the script Orchard uses). Any more
lines in the tag message (`-m "Title" -m "A word before the changes"`) go above the changes as
an introduction. A tag whose commit has no section for its version, or an empty one, fails
the release's first steps, before anything is built: promote and merge, then delete the tag
(`git push origin :v1.2.0`, `git tag -d v1.2.0`) and tag again.

Tags are `v<major>.<minor>.<patch>`; the app's version comes from the
tag (project.yml keeps `0.0.0`, and CI fails a pull request that changes it) and its build
number from the workflow's run, so it only goes up. A build from a pull request or a local build
is `0.0.0`, and Sparkle (`App/Updater.swift`, Gannin › Check for Updates) doesn't check for
updates by itself in one. It reads `https://gannin.ai/appcast.xml` and verifies updates with
the public key in `Gannin/Info.plist`.

The app was `dev.andon.getgannin` before it was `dev.andon.gannin`; `App/BundleMove.swift`
brings its preferences, Application Support folder and token across once.

## Where things go

- **The GitHub release here** has the macOS and Linux builds:
  - Swift app (macOS): `Gannin-<version>.dmg`, its `.sha256`, the same DMG as `Gannin.dmg`, and `appcast.xml`. The appcast's enclosure is the release's `Gannin-<version>.dmg`, and the site's Download for Mac button is `releases/latest/download/Gannin.dmg`, so every download, by hand or by Sparkle, counts in the release's download numbers (which Delivery › Releases reads).
  - GPUI app (macOS): `Gannin-GPUI-<version>.dmg`, its `.sha256`, and `Gannin-GPUI.dmg`, signed with Developer ID, notarised and stapled alongside the Swift build.
  - GPUI app (Linux): `Gannin-GPUI-<version>-linux-{x86_64,aarch64}.tar.gz`, their `.sha256` files, and `Gannin-GPUI-linux-{x86_64,aarch64}.tar.gz` (each tarball bundles `bin/gannin`, a `.desktop` entry, hicolor icons, and an `install.sh` for `~/.local` or a custom `PREFIX`).
  - GPUI update feed: `gpui-update.json` (also published to `https://gannin.ai/gpui-update.json` for GPUI's built-in updater, with macOS DMG and Linux x86_64/aarch64 checksums and URLs).
- **gannin.ai** is this repo's GitHub Pages site, deployed by `pages.yml`: `site/`, the user
  docs built from `docs-site/` into `/docs`, and the
  latest release's `appcast.xml`, so `https://gannin.ai/appcast.xml` is always the newest. It
  deploys on every push to `main` that touches `site/` or `docs-site/`, and a release starts it once the
  release is up, so the appcast never points at a file that isn't there.

## Homebrew

`brew install --cask andrew-waters/tap/gannin` installs from
[andrew-waters/homebrew-tap](https://github.com/andrew-waters/homebrew-tap), whose
`Casks/gannin.rb` names the version and the DMG's sha256. The release's last step clones the
tap with the `HOMEBREW_TAP_DEPLOY_KEY` deploy key and moves both to the new release. It never
fails the release: when the key is missing or the push fails, it warns, and the cask stays
on the last version until it's bumped by hand:

```bash
brew tap andrew-waters/tap && cd "$(brew --repository andrew-waters/tap)" && git pull
# set version and sha256 (the release's Gannin-<version>.dmg.sha256) in Casks/gannin.rb
brew style andrew-waters/tap/gannin && brew audit --cask --online andrew-waters/tap/gannin
git commit -am "gannin 1.2.0" && git push
```

The cask is `auto_updates true`, because Sparkle updates the app: `brew upgrade` skips it, and
Homebrew's record of the version can lag the installed app, which is expected. Its `livecheck`
reads gannin.ai's appcast. The official homebrew/cask repo wants a more widely used app (it
counts stars and forks); moving there later means submitting the same cask and
pointing the tap at it with a `tap_migrations.json` entry.

## Secrets

Set on this repo (Settings › Secrets and variables › Actions), or with `gh secret set`:

| Secret | What it is |
| ------ | ---------- |
| `DEVELOPER_ID_CERTIFICATE_P12` | The Developer ID Application certificate and key, exported as .p12, base64 encoded (`base64 -i cert.p12`). The same one Orchard uses. |
| `DEVELOPER_ID_CERTIFICATE_PASSWORD` | Its export password. |
| `ASC_KEY_ID`, `ASC_ISSUER_ID`, `ASC_KEY_P8` | An App Store Connect API key (Users and Access › Integrations › App Store Connect API, Admin role): its ID, the issuer ID and the .p8's contents. xcodebuild signs the Developer ID export with it, and notarytool notarises with it. |
| `HOMEBREW_TAP_DEPLOY_KEY` | The private half of an SSH deploy key with write access on andrew-waters/homebrew-tap, for the cask bump. A new one: `ssh-keygen -t ed25519 -N "" -f tap_key`, `gh repo deploy-key add tap_key.pub --repo andrew-waters/homebrew-tap --allow-write`, `gh secret set HOMEBREW_TAP_DEPLOY_KEY < tap_key`, then delete both files. |
| `SPARKLE_PRIVATE_KEY` | The update signing key, kept in the login keychain under the account `gannin` (`generate_keys --account gannin -x key.txt` exports it). Its public half is `SUPublicEDKey` in `Gannin/Info.plist`. |

## Before the first release

- **DNS.** gannin.ai is on Cloudflare. In its DNS, add for the apex `gannin.ai`:
  - `A` records to `185.199.108.153`, `185.199.109.153`, `185.199.110.153` and `185.199.111.153`
  - `AAAA` records to `2606:50c0:8000::153`, `2606:50c0:8001::153`, `2606:50c0:8002::153` and
    `2606:50c0:8003::153`
  - a `CNAME` for `www` to `andrew-waters.github.io`

  all **DNS only** (grey cloud) until GitHub has issued the certificate and Enforce HTTPS is
  on in this repo's Pages settings (Settings › Pages, with GitHub Actions as the source and
  `gannin.ai` as the custom domain). Proxying through Cloudflare after that is fine with SSL
  set to Full (strict). For a verified domain, add the `TXT` record GitHub shows under your
  account's Settings › Pages › Verified domains.

## Moving from gannin-site

gannin.ai used to be served from a separate public repo, andrew-waters/gannin-site, while this
one was private: `publish-site.yml` mirrored `site/` there and releases pushed the DMGs to its
`downloads` branch (andrew-waters/gannin#25). To move over:

1. Attach `Gannin.dmg` and an `appcast.xml` to the latest release. The appcast is gannin-site's
   with only the enclosure URL changed to the release's DMG, which is the same file, so its
   signature and length still hold.
2. In this repo's Settings › Pages, pick GitHub Actions as the source, and run `pages.yml`.
3. Remove `gannin.ai` from gannin-site's Pages, then set it here and turn on Enforce HTTPS once
   the certificate is issued. DNS doesn't change: both repos are this account's Pages.
4. Check `https://gannin.ai/appcast.xml` and the Download for Mac button.
5. Delete the `SITE_DEPLOY_KEY` secret here and the deploy key on gannin-site, and archive
   gannin-site.

## The bundle ID

Gannin was `dev.andon.getgannin` before it was `dev.andon.gannin`. On the first launch under
the new ID, `BundleMove` copies the old preferences, the old Application Support folder and
the GitHub token (the keychain may ask once). The store (`UserData/Gannin.store`) is where it
was. Nothing old is deleted. Gannin no longer uses iCloud: what you enter stays on the device,
and what the team shares lives in the org's harness.
