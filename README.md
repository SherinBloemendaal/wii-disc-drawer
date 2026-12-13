<div align="center">

<img src="assets/icon-256.png" alt="Wii Disc Drawer icon" width="128">

# Wii Disc Drawer

<a href="https://github.com/SherinBloemendaal/wii-disc-drawer/actions/workflows/ci.yml"><img src="https://github.com/SherinBloemendaal/wii-disc-drawer/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
<a href="https://github.com/SherinBloemendaal/wii-disc-drawer/releases/latest"><img src="https://img.shields.io/github/v/release/SherinBloemendaal/wii-disc-drawer?style=flat-square&color=1FA6DB" alt="Latest release"></a>
<a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-yellow.svg?style=flat-square" alt="License: MIT"></a>
<img src="https://img.shields.io/badge/rust-1.85%2B-DEA584.svg?style=flat-square" alt="Rust 1.85+">
<img src="https://img.shields.io/badge/platform-macOS-555555.svg?style=flat-square" alt="macOS">

**Wii Disc Drawer** puts your own Wii game backups on a USB drive for USB Loader GX, WiiFlow and CFG, from your Mac.<br>
Website: [sherin.dev/wii-disc-drawer](https://sherin.dev/wii-disc-drawer/) · Repo: [github.com/SherinBloemendaal/wii-disc-drawer](https://github.com/SherinBloemendaal/wii-disc-drawer)

[Highlights](#-highlights) · [Install](#-install) · [Usage](#-usage) · [How it keeps your games safe](#-how-it-keeps-your-games-safe) · [Formats](#-formats) · [Building](#-building) · [Releasing](#-releasing)

</div>

<br>

> [!NOTE]
> This is the command line tool, the first part of Wii Disc Drawer. The Mac app with covers, cheats and homebrew follows. Wii Disc Drawer is for copies of discs you own; it does not download games.

## ✨ Highlights

- **Every direction.** Convert between ISO, WBFS, RVZ, WIA, CISO and GCZ, both ways: RVZ to WBFS, WBFS to ISO, ISO to RVZ and every other pair.
- **The layout your loader reads.** Games go to `wbfs/Title [ID6]/ID6.wbfs`, split into 4 GiB parts for FAT32, the layout USB Loader GX, WiiFlow and CFG read.
- **Checked after every write.** Each image is read back before it counts. Something that does not match is removed, never kept.
- **Nothing half done.** Work happens in a hidden folder and moves into place only once it passed its check. Stop with Ctrl-C and nothing is left behind.
- **Never overwrites.** An existing file or a game that is already on the drive is refused.
- **Your Wii's region.** Set your console's region once, and a game from another region is refused unless you say otherwise.
- **Nothing left out.** By default the whole disc is kept, update partition included, so the original disc can be restored bit for bit.
- **Full titles and covers.** Titles in your language, and the covers USB Loader GX and WiiFlow show, from [GameTDB](https://www.gametdb.com).
- **Share your collection.** Export the list of games on a drive as CSV, HTML or JSON.
- **Verify against Redump.** Hash trees of every Wii partition, digests stored in RVZ and WIA, and a Redump DAT if you have one.

## 📦 Install

There is no release yet. Build it from source (see [Building](#-building)); the one-line install below works from the first release on.

```bash
curl -fsSL https://sherin.dev/wii-disc-drawer/install.sh | bash
```

The script downloads `drawer-macos.tar.gz` from the GitHub release, checks it against `SHA256SUMS`, and installs `drawer` into `/usr/local/bin` (or `~/.local/bin` when that is not writable; override with `DRAWER_INSTALL`). Pin a release with `bash -s v0.1.0`. Releases are signed with the Developer ID of Vitrion B.V. and notarized by Apple.

## 🧭 Usage

```bash
drawer config console pal                      # the region of your Wii: pal, ntsc-u, ntsc-j or korea
drawer info game.rvz                           # ID, title, region, format and size
drawer add game.rvz other.iso --drive /Volumes/WII
drawer list --drive /Volumes/WII               # the games on the drive
drawer convert game.wbfs game.rvz              # the format follows from the extension
drawer convert game.rvz game.wbfs --split      # 4 GiB parts for FAT32
drawer verify game.wbfs --dat "Nintendo - Wii.dat"
drawer config language nl                      # titles and covers in Dutch, English where there is none
drawer gametdb update                          # download the GameTDB titles database, or refresh it
drawer covers --drive /Volumes/WII             # covers for USB Loader GX
drawer covers --drive /Volumes/WII --loader wiiflow --kind 2d --kind full
drawer list --drive /Volumes/WII --format html > games.html   # or csv, json
```

`info`, `verify` and `list` print JSON with `--json`. `drawer <command> --help` lists every option.

### 🖼️ Titles and covers from GameTDB

Titles, developers, genres, players, controllers and ratings, and the covers, come from [GameTDB](https://www.gametdb.com), the open database of Wii and GameCube games that USB loaders use. Thanks to everyone who keeps it up to date; add a missing game or cover there.

- `drawer gametdb update` downloads `wiitdb.zip` (about 10 MB) into `~/Library/Caches/Wii Disc Drawer`. Run it again to refresh. `list` and `info` then show the full title in your language; `drawer gametdb show RMGP01` shows everything GameTDB knows about a game.
- `drawer covers` fetches only the covers that are missing, one request at a time with a pause in between. Covers are tried in the language of the disc, or of your settings for a disc for all of Europe, then in English. Requests name only the tool and its version.
- With `--to` the covers go to another root, such as the SD card that holds `apps/usbloader_gx`. `--dry-run` shows what would be fetched.

| Kind (`--kind`) | USB Loader GX (`--loader usbloader-gx`, the default) | WiiFlow (`--loader wiiflow`) |
| --------------- | ---------------------------------------------------- | ---------------------------- |
| `2d`            | `apps/usbloader_gx/images/2D/ID6.png`                | `wiiflow/covers/ID6.png`     |
| `3d`            | `apps/usbloader_gx/images/ID6.png`                   |                              |
| `disc`          | `apps/usbloader_gx/images/disc/ID6.png`              |                              |
| `full`          | `apps/usbloader_gx/images/full/ID6.png`              | `wiiflow/boxcovers/ID6.png`  |

These are the folders both loaders use when their settings are left as they are. `--loader both` fills both.

## 🔒 How it keeps your games safe

| What                                                  | What Wii Disc Drawer does                                 | Why                                                                                                               |
| ----------------------------------------------------- | --------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------- |
| Writing a converted image                             | Reads it back and compares it with the source             | A copy only counts once it is proven to be the same disc.                                                         |
| A WBFS file                                           | Checks that every block with game data is stored          | A loader reads a missing block as zeroes. That is fine for padding, and breaks the game for real data.            |
| Leaving out the update partition                      | Off unless you ask, and only for WBFS and CISO            | With it the original disc can be restored bit for bit. Without it the result is checked against its hash trees.   |
| A file or game that already exists                    | Refuses                                                   | Your copies are often the only ones.                                                                              |
| A failure, a full drive, or Ctrl-C                    | Removes what it wrote                                     | Work happens in a hidden folder; loaders only see games that passed their check.                                  |
| A game from another region than your Wii              | Refuses, unless you pass `--allow-other-region`           | It does not start on your Wii without a region patch.                                                             |
| A WBFS partition (the old format of a whole drive)    | Not supported in this release                             | Reading it, and moving it to FAT32 with a backup first, comes in the next part.                                   |

## 💿 Formats

| Format | Reads | Writes | Notes                                                                    |
| ------ | ----- | ------ | ------------------------------------------------------------------------ |
| ISO    | yes   | yes    | The plain disc.                                                          |
| WBFS   | yes   | yes    | What USB loaders read. Leaves out unused blocks.                         |
| RVZ    | yes   | yes    | Dolphin's compressed format. Smallest, and lossless.                     |
| WIA    | yes   | yes    | Compressed format of Wiimm's tools. Lossless.                            |
| CISO   | yes   | yes    | Compact ISO.                                                             |
| GCZ    | yes   | yes    | Dolphin's older compressed format.                                       |
| NFS    | yes   | no     | Wii U virtual console.                                                   |
| TGC    | yes   | no     | GameCube demo discs.                                                     |

Disc formats are handled by [nod](https://github.com/encounter/nod) (MIT or Apache-2.0).

## 🔨 Building

Requires Rust 1.85 or later.

```bash
cargo build --release          # target/release/drawer
cargo test                     # unit tests and end-to-end tests on a made-up disc
cargo clippy --all-targets -- -D warnings
```

The tests on a real Wii disc read a backup of your own and write only to a temporary folder:

```bash
DRAWER_TEST_WII_IMAGE=/path/to/game.wbfs cargo test -p drawer-core --test wii -- --ignored
```

<details>
<summary><b>Project layout</b></summary>

<br>

| Path                    | What it holds                                                                           |
| ----------------------- | --------------------------------------------------------------------------------------- |
| `crates/drawer-core`    | Reading, converting and checking images, the drive layout, the region check, Redump.    |
| `crates/drawer-core/src/gametdb` | The GameTDB titles database and covers.                                       |
| `crates/drawer-cli`     | The `drawer` command.                                                                   |
| `art/`                  | The app icon, as SVG.                                                                   |
| `Resources/`            | `AppIcon.icns`, for the Mac app.                                                        |
| `assets/`               | The pictures in this README.                                                            |
| `scripts/make-art.sh`   | Turns `art/` into `Resources/AppIcon.icns` and `assets/icon-256.png`.                   |
| `install.sh`            | The install script.                                                                     |
| `release-notes/`        | The notes of every release.                                                             |

</details>

## 🚀 Releasing

Releases are built by GitHub Actions. For version `X.Y.Z`:

1. Write `release-notes/vX.Y.Z.md`.
2. Set `version` in `Cargo.toml` to `X.Y.Z` and run `cargo build` so `Cargo.lock` follows.
3. Commit both as `chore(release): release X.Y.Z`.
4. Tag that commit `vX.Y.Z` and push the commit and the tag.

```bash
git commit -am "chore(release): release X.Y.Z"
git tag vX.Y.Z
git push origin main vX.Y.Z
```

The [Release workflow](.github/workflows/release.yml) then tests, builds `drawer` for Apple Silicon and Intel in one binary, signs and notarizes it, and publishes `drawer-macos.tar.gz` with `SHA256SUMS`. A tag with a suffix, like `v1.2.0-beta.1`, is published as a prerelease.

### Developer ID and notarization

With these six repository secrets the Release workflow signs `drawer` with the Developer ID of Vitrion B.V., with the hardened runtime, and has Apple notarize it with the team's App Store Connect API key. Without any of them the release is ad-hoc signed and not notarized. With only some of them it fails.

| Secret                       | What                                                                               |
| ---------------------------- | ---------------------------------------------------------------------------------- |
| `APPLE_CERTIFICATE`          | The Developer ID Application certificate with its key, as a `.p12` file in base64. |
| `APPLE_CERTIFICATE_PASSWORD` | The password of that `.p12` file.                                                  |
| `APPLE_TEAM_ID`              | The team of the certificate. The workflow refuses a certificate of another team.   |
| `APPLE_API_KEY`              | The key ID of the App Store Connect API key that notarizes.                        |
| `APPLE_API_ISSUER`           | The issuer ID of that key.                                                         |
| `APPLE_API_KEY_P8`           | The contents of that key's `.p8` file.                                             |

## ⚖️ Trademarks

Wii, GameCube and Nintendo are trademarks of Nintendo. Wii Disc Drawer is not made by or affiliated with Nintendo.

## 📄 License

MIT. See [LICENSE](LICENSE).
