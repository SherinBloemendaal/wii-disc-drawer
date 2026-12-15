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

[Highlights](#-highlights) · [Install](#-install) · [The Mac app](#-the-mac-app) · [Usage](#-usage) · [How it keeps your games safe](#-how-it-keeps-your-games-safe) · [Formats](#-formats) · [Building](#-building) · [Releasing](#-releasing)

</div>

<br>

> [!NOTE]
> Wii Disc Drawer is a Mac app and a command line tool, built on the same core. It is for copies of discs you own; it does not download games.

## ✨ Highlights

- **Every direction.** Convert between ISO, WBFS, RVZ, WIA, CISO and GCZ, both ways: RVZ to WBFS, WBFS to ISO, ISO to RVZ and every other pair.
- **The layout your loader reads.** Games go to `wbfs/Title [ID6]/ID6.wbfs`, split into 4 GiB parts for FAT32, the layout USB Loader GX, WiiFlow and CFG read.
- **Checked after every write.** Each image is read back before it counts: the same disc bit for bit, or for a source with already broken hashes, the same game data. Something that does not match is removed, never kept.
- **Nothing half done.** Work happens in a hidden folder and moves into place only once it passed its check. Stop with Ctrl-C and nothing is left behind.
- **Never overwrites.** An existing file or a game that is already on the drive is refused.
- **Your Wii's region.** Set your console's region once, and a game from another region is refused unless you say otherwise.
- **Nothing left out.** By default the whole disc is kept, update partition included, so the original disc can be restored bit for bit.
- **Full titles and covers.** Titles in your language, and the covers USB Loader GX and WiiFlow show, from [GameTDB](https://www.gametdb.com).
- **Share your collection.** Export the list of games on a drive as CSV, HTML or JSON.
- **GameCube for Nintendont.** GameCube games go to `games/Title [ID6]/game.iso`, the second disc next to it as `disc2.iso`, as the Nintendont README describes.
- **Keep the drive tidy.** Remove games (to the Trash by default), rename their folders, find duplicates, and fix folder and file names loaders do not expect.
- **Copy between drives.** Copy games from an old drive or a folder, skipping the ones already there, checked like every other write.
- **Verify against Redump.** Hash trees of every Wii partition, digests stored in RVZ and WIA, and a Redump DAT if you have one.
- **Homebrew from the Open Shop Channel.** Search, install, update and remove apps in `apps/`, each download checked against its size and MD5 and moved into place only once it unpacked safely.
- **Wiiload.** Send a `.dol`, `.elf` or zipped app straight to the Homebrew Channel over your network.
- **Cheats for USB Loader GX.** Download a game's codes into `txtcodes/ID6.txt` and write the codes you pick to `codes/ID6.gct`.

## 📦 Install

**The Mac app:** download `Wii-Disc-Drawer-X.Y.Z.dmg` from the [latest release](https://github.com/SherinBloemendaal/wii-disc-drawer/releases/latest), open it and drag Wii Disc Drawer to Applications. It needs macOS 26 and runs on Apple Silicon and Intel.

**The command line tool:**

```bash
curl -fsSL https://sherin.dev/wii-disc-drawer/install.sh | bash
```

The script downloads `drawer-macos.tar.gz` from the GitHub release, checks it against `SHA256SUMS`, and installs `drawer` into `/usr/local/bin` (or `~/.local/bin` when that is not writable; override with `DRAWER_INSTALL`). Pin a release with `bash -s v0.1.0`. Releases are signed with the Developer ID of Vitrion B.V. and notarized by Apple.

## 🖥️ The Mac app

Plug in the USB drive or SD card of your Wii and the app shows its games with their covers from GameTDB.

- **Add by dragging.** Drop disc images on the library or on a drive in the sidebar. Each one is checked first (what it is, whether it is on the drive already, its region), then converted for the loader, written and checked again, with progress per game.
- **Your Wii's region.** Tell the app which Wii you have and a game from another region gets a warning before it goes on the drive, and a mark in the library.
- **Your source folder.** Pick the folder on your Mac where you keep your disc images. The app holds it against the drive and shows what is not on the drive yet, what is, another revision of a game, and what is only on the drive; pick the missing games and add them in one go. A game counts as there when the drive has the same disc in the same revision, in any format.
- **Look after the drive.** Move games to the Trash, rename them, tidy every folder into the layout loaders read, check a game again against its hashes, and save the list of games as HTML or CSV.
- **Convert.** Turn images into WBFS, ISO, RVZ or CISO, from a drive or from files on your Mac, with the same check after writing.
- **Homebrew and cheats.** Install, update and remove apps from the Open Shop Channel, send a program to the Homebrew Channel over the network, and switch on cheat codes per game.
- **Shared settings.** The console region and the title language are the ones `drawer config` sets; the app and the tool read the same file.
- **English and Dutch.**

## 🧭 Usage

```bash
drawer config console pal                      # the region of your Wii: pal, ntsc-u, ntsc-j or korea
drawer info game.rvz                           # ID, title, region, format and size
drawer add game.rvz other.iso --drive /Volumes/WII
drawer list --drive /Volumes/WII               # the games on the drive
drawer list --drive /Volumes/WII --duplicates  # discs that are on the drive more than once
drawer remove RMGP01 --drive /Volumes/WII      # by ID, title or path; to the Trash unless --permanent
drawer rename RMGP01 --drive /Volumes/WII      # folder to Title [ID6], or pick a title with --title
drawer tidy --drive /Volumes/WII               # names loaders do not expect; --apply fixes them
drawer copy /Volumes/OLD --drive /Volumes/WII  # skips games already there; --dry-run shows the plan
drawer convert game.wbfs game.rvz              # the format follows from the extension
drawer convert game.rvz game.wbfs --split      # 4 GiB parts for FAT32
drawer verify game.wbfs --dat "Nintendo - Wii.dat"
drawer config language nl                      # titles and covers in Dutch, English where there is none
drawer gametdb update                          # download the GameTDB titles database, or refresh it
drawer covers --drive /Volumes/WII             # covers for USB Loader GX
drawer covers --drive /Volumes/WII --loader wiiflow --kind 2d --kind full
drawer list --drive /Volumes/WII --format html > games.html   # or csv, json
drawer homebrew search emulator                # apps in the Open Shop Channel
drawer homebrew install wiimc --drive /Volumes/WII
drawer homebrew list --drive /Volumes/WII      # installed apps, and which have an update
drawer homebrew update --drive /Volumes/WII    # update every app that has an update
drawer homebrew remove wiimc --drive /Volumes/WII
drawer wiiload boot.dol --host 192.168.1.20    # send an app to the Homebrew Channel
drawer cheats RMCP01 --drive /Volumes/WII --list
drawer cheats RMCP01 --drive /Volumes/WII --gct 1,4,7
drawer cheats --drive /Volumes/WII             # cheats for every game on the drive
```

`info`, `verify`, `list`, `tidy`, `homebrew list` and `homebrew search` print JSON with `--json`. `drawer <command> --help` lists every option.

`add` takes GameCube discs too. Nintendont plays GameCube games of every region, so they are not checked for region. Nintendont reads disc 1 and disc 2 of a game; `tidy` also moves a GameCube game that sits in `wbfs` to `games`, and a Wii game in `games` to `wbfs`. `copy` copies a WBFS, ISO or CISO file as it is and compares it byte for byte; other formats are converted as `add` does. It does not check region: it copies what the source holds.

Homebrew and cheats go where the Homebrew Channel and USB Loader GX look: `apps/`, `txtcodes/` and `codes/` at the root of the device they start from. When your loader starts from the SD card, point `--drive` at the SD card. An existing cheat file is kept, with any edits you made, unless you pass `--refresh`. A homebrew update replaces the app's folder in `apps/` and leaves files outside it, such as the app's settings, as they are.

### WBFS partitions

Old USB loaders and Wii Backup Manager can format a whole drive as WBFS instead of FAT32. `drawer partition` reads and writes such a partition, on a device or in a disk image file:

```bash
diskutil list                                               # find the drive, such as disk4
sudo drawer partition list /dev/rdisk4                      # the games and the free space
sudo drawer partition extract /dev/rdisk4 RMGP01 game.rvz   # copy a game off, in any format
sudo drawer partition verify /dev/rdisk4 RMGP01             # check a game where it is
sudo drawer partition check /dev/rdisk4                     # look for problems in the tables
sudo drawer partition repair /dev/rdisk4 --dry-run          # what a repair of the free table changes
sudo drawer partition add /dev/rdisk4 game.rvz --confirm-device disk4
sudo drawer partition remove /dev/rdisk4 RMGP01 --confirm-device disk4
sudo drawer partition format /dev/rdisk4 --confirm-device disk4   # erases the drive
drawer partition format wbfs.img --size 64G                 # or a new image file
```

A device needs `sudo`, because macOS only gives root raw access. Commands that write need `--confirm-device` with the exact name of the device, and refuse a drive with a mounted volume (eject it first with `diskutil unmountDisk disk4`), an internal disk and the startup disk. `format` uses 512-byte sectors like the common tools; `--sector-size` picks 1024, 2048 or 4096. A partition does not store the junk data of a Wii disc, so a game copied off it reads zeroes there and rarely matches Redump; the game data itself is complete.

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
| A source whose own hashes are already broken          | Accepts only the same game data, and says so              | Tools that made WBFS files often blanked unused sectors. Their hashes cannot be kept; the game data is compared instead. |
| A WBFS file                                           | Checks that every block with game data is stored          | A loader reads a missing block as zeroes. That is fine for padding, and breaks the game for real data.            |
| Leaving out the update partition                      | Off unless you ask, and only for WBFS and CISO            | With it the original disc can be restored bit for bit. Without it the result is checked against its hash trees.   |
| A file or game that already exists                    | Refuses                                                   | Your copies are often the only ones.                                                                              |
| A failure, a full drive, or Ctrl-C                    | Removes what it wrote                                     | Work happens in a hidden folder; loaders only see games that passed their check.                                  |
| Removing a game                                       | Moves it to the Trash of the drive, after asking          | Until you empty the Trash, a mistake can be undone. `--permanent` deletes for good.                               |
| Renaming and tidying                                  | Shows the plan first; renames are all or nothing          | When one rename fails, the others are undone, so a game is never left half renamed.                               |
| Copying a game that is already there                  | Skips it, never overwrites                                | Same ID and the same size counts as there. `--compare-digests` also compares the disc data of another format.     |
| A game from another region than your Wii              | Refuses, unless you pass `--allow-other-region`           | It does not start on your Wii without a region patch.                                                             |
| Writing to a WBFS partition on a device               | Needs `--confirm-device` with its exact name; refuses a mounted volume, an internal disk and the startup disk | A wrong device name would erase someone's data.                                       |
| Adding to or removing from a WBFS partition           | Writes game data first, checks it, then the tables; refuses while the tables disagree | A crash leaves at worst lost space, never a game whose blocks are marked free.                        |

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

The command line tool requires Rust 1.85 or later. The Mac app also needs Xcode 26 (Swift 6.2) on macOS 26.

```bash
cargo build --release          # target/release/drawer
cargo test                     # unit tests and end-to-end tests on a made-up disc
cargo clippy --all-targets -- -D warnings
```

The tests on a real Wii disc read a backup of your own and write only to a temporary folder:

```bash
DRAWER_TEST_WII_IMAGE=/path/to/game.wbfs cargo test -p drawer-core --test wii -- --ignored
```

The Mac app:

```bash
./build-app.sh                 # build/Wii Disc Drawer.app for this Mac, ad-hoc signed
UNIVERSAL=1 ./build-app.sh     # Apple Silicon and Intel in one app
scripts/make-dmg.sh            # build/Wii-Disc-Drawer-X.Y.Z.dmg from the app
scripts/build-rust.sh && swift test   # the Swift tests, against the Rust core
```

`build-app.sh` builds the Rust core first (`scripts/build-rust.sh`, into `build/rust`), then the SwiftUI app with `swift build`. With `SIGN_IDENTITY` set to a Developer ID it signs with the hardened runtime, ready for notarization. The app's texts live in `Sources/WiiDiscDrawer/Resources/Localizable.xcstrings`; `scripts/strings.py missing` lists the ones that have no Dutch yet, and `scripts/strings.py build nl.json` adds them.

### How the app talks to the core

The app links the Rust core in as a static library, through a small C interface: `crates/drawer-ffi`. It has two functions, `drawer_call(method, request, progress, context)` and `drawer_free(answer)`. A method is a name such as `drive.scan` or `drive.add`; the request and the answer are JSON, and an error comes back as `{"error": {"kind", "message", ...}}` with a stable kind the app can act on. Long tasks report progress through a C callback, and returning `false` from it stops the task, which then removes what it wrote. `Sources/DrawerKit` wraps this in typed Swift calls that run off the main thread and stop when their Swift task is cancelled.

This was chosen over UniFFI because the boundary is narrow and the core's types already serialize to JSON with serde: the bridge needs no code generator, no generated Swift to keep in step and no extra build tooling, Swift decodes the answers with `Codable`, and the whole interface fits in one short header. The cost, a JSON round trip per call, is nothing next to reading and writing gigabytes of disc data.

<details>
<summary><b>Project layout</b></summary>

<br>

| Path                    | What it holds                                                                           |
| ----------------------- | --------------------------------------------------------------------------------------- |
| `crates/drawer-core`    | Reading, converting and checking images, the drive layout, the region check, Redump.    |
| `crates/drawer-core/src/gametdb` | The GameTDB titles database and covers.                                       |
| `crates/drawer-cli`     | The `drawer` command.                                                                   |
| `crates/drawer-ffi`     | The C interface the Mac app calls: `include/drawer.h`, its methods in `src/api.rs`.     |
| `Sources/DrawerKit`     | Swift access to the core: typed calls, progress and cancelling.                         |
| `Sources/WiiDiscDrawer` | The SwiftUI app, with its String Catalog in `Resources/`.                               |
| `Tests/DrawerKitTests`  | Swift tests of the bridge against the real core.                                        |
| `build-app.sh`          | Builds the Mac app; `scripts/build-rust.sh` builds the core for it.                     |
| `scripts/make-dmg.sh`   | Builds the DMG, with `scripts/dmg-settings.py`.                                         |
| `art/`                  | The app icon and the DMG background, as SVG.                                            |
| `Resources/`            | `Info.plist`, `AppIcon.icns` and the DMG background, for the Mac app.                   |
| `assets/`               | The pictures in this README.                                                            |
| `scripts/make-art.sh`   | Turns `art/` into `Resources/` and `assets/icon-256.png`.                               |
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

The [Release workflow](.github/workflows/release.yml) then tests, builds `drawer` and the Mac app for Apple Silicon and Intel, signs and notarizes both, and publishes `drawer-macos.tar.gz`, `Wii-Disc-Drawer-X.Y.Z.dmg` and `WiiDiscDrawer.zip` (the app on its own) with `SHA256SUMS`. The DMG is signed, notarized and stapled itself, and so is the app in it and in the zip. The app takes its version from the tag. A tag with a suffix, like `v1.2.0-beta.1`, is published as a prerelease.

### Developer ID and notarization

With these six repository secrets the Release workflow signs `drawer`, the app and the DMG with the Developer ID of Vitrion B.V., with the hardened runtime, and has Apple notarize them with the team's App Store Connect API key. Without any of them the release is ad-hoc signed and not notarized. With only some of them it fails.

| Secret                       | What                                                                               |
| ---------------------------- | ---------------------------------------------------------------------------------- |
| `APPLE_CERTIFICATE`          | The Developer ID Application certificate with its key, as a `.p12` file in base64. |
| `APPLE_CERTIFICATE_PASSWORD` | The password of that `.p12` file.                                                  |
| `APPLE_TEAM_ID`              | The team of the certificate. The workflow refuses a certificate of another team.   |
| `APPLE_API_KEY`              | The key ID of the App Store Connect API key that notarizes.                        |
| `APPLE_API_ISSUER`           | The issuer ID of that key.                                                         |
| `APPLE_API_KEY_P8`           | The contents of that key's `.p8` file.                                             |

## 🙏 Credits

- Homebrew comes from the [Open Shop Channel](https://oscwii.org), through the API of its Repository Manager, and is made by the authors of each app. Wii Disc Drawer is an Open Shop Channel client.
- Cheat codes come from [GameHacking.org](https://gamehacking.org), through the codes.rc24.xyz mirror that USB Loader GX, WiiFlow Lite and Dolphin use too. GameTDB does not host cheat files.
- Every request names Wii Disc Drawer and this repository in its User-Agent, carries no personal data, and cheat downloads wait a second between games.

## ⚖️ Trademarks

Wii, GameCube and Nintendo are trademarks of Nintendo. Wii Disc Drawer is not made by or affiliated with Nintendo.

## 📄 License

MIT. See [LICENSE](LICENSE).
