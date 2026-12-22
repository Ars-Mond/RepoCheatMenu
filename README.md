> [!WARNING]
> My GitHub account was temporarily suspended for 4-5 weeks. So that GitHub's automated checks are not triggered by `version.dll` again, GitHub Actions are disabled for now and no new releases are published on GitHub.
> If you came here from GitHub, please use the mirror of this repository on Codeberg: [codeberg.org/Ars_Mond/RepoCheatMenu](https://codeberg.org/Ars_Mond/RepoCheatMenu). New versions are released there: [releases](https://codeberg.org/Ars_Mond/RepoCheatMenu/releases).

# RepoCheatMenu

**English** | [Русский](README.ru.md)

An internal menu for **R.E.P.O.** written in Rust with Dear ImGui. It is a port of the RepoHax C++ study project: the Unity/Mono SDK, hooks and menu were rewritten from scratch, while feature logic follows the original code.

| English | Russian |
|---|---|
| ![Settings tab of the menu in English](docs/images/menu-settings-en.png) | ![Settings tab of the menu in Russian](docs/images/menu-settings-ru.png) |

![In game: enemy, valuable and item ESP with the radar in the corner](docs/images/ingame-esp-radar.webp)

| | |
|---|---|
| ![Stats tab](docs/images/menu-stats-en.png) | ![Entities tab](docs/images/menu-entities-en.png) |
| ![Vision tab](docs/images/menu-vision-en.png) | ![Valuables tab](docs/images/menu-valuables-en.png) |
| ![Items tab](docs/images/menu-items-en.png) | ![Aimbot tab](docs/images/menu-aimbot-en.png) |
| ![Level tab](docs/images/menu-level-en.png) | ![Miscellaneous tab](docs/images/menu-misc-en.png) |
| ![Cosmetics tab](docs/images/menu-cosmetics-en.png) | |

> [!IMPORTANT]
> This is strictly a learning project. It exists to study how Unity games on the Mono runtime work from the inside and how native code can hook into them; it is not meant to give anyone an unfair advantage.
> The software is provided "as is", without warranty of any kind. The author takes no responsibility for any consequences of its use, including account or game bans, lost progress, crashes, or violations of the game's terms of service.
> Use it at your own risk, only in single-player or with the consent of everyone in the lobby.

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for how the project is structured.

## Building

```bash
cargo build --release
```

The output is `target/x86_64-pc-windows-msvc/release/version.dll`. The C runtime is linked statically (`.cargo/config.toml`), so the VC++ Redistributable is not required.

A size-optimized build (`opt-level = "z"`) is available as a separate profile:

```bash
cargo build --profile release-min
```

Its output is `target/x86_64-pc-windows-msvc/release-min/version.dll`.

## Releases

Releases are published on Codeberg. The `Release` workflow (`.forgejo/workflows/release.yml`) runs on Codeberg's Forgejo Actions on version tags: it verifies the tag and creates the release with its name and notes, but does not build anything, because Codeberg's hosted runners are Linux only. The DLLs are built locally (`cargo build --release` and `cargo build --profile release-min`) and attached to the release by hand. If a release for the tag already exists, the workflow updates its name and notes and keeps its files.

The GitHub workflow `Build and release` (`.github/workflows/build.yml`) builds the DLLs on a Windows runner and attaches them itself; GitHub Actions are disabled for now, see the notice at the top. It runs only on version tags, so ordinary commits do not spend GitHub Actions minutes, and can also be started manually from the Actions tab to build the DLL without publishing a release.

To publish a release:

1. Set `version` in `Cargo.toml` (for example, `0.2.0`). If the game was updated, also put the game version the mod was tested with into `REPO_VERSION` (for example, `0.5.0`). Commit both to `master`.
2. Push a matching tag:

   ```bash
   git tag v0.2.0
   git push origin v0.2.0
   ```

The release is published only if the tag has the form `vMAJOR.MINOR.PATCH`, points to a commit on `master` and matches the `Cargo.toml` version. It contains `version.dll`, the size-optimized `version.min.dll` (rename it to `version.dll` before use) and a SHA-256 checksum for each.

The release is named `RepoCheatMenu vX.Y.Z for REPO vA.B.C` after `Cargo.toml` and `REPO_VERSION`. Its description states the game version and lists the commits since the previous release tag. At startup the mod logs a warning if the running game reports a different version than `REPO_VERSION`; the menu title shows both versions.

## Installation

1. Copy `version.dll` into the folder that contains `REPO.exe`.
2. Start the game. The `~` key opens and closes the menu (it can be changed in the settings).

If the menu does not appear, launch the game with `-force-d3d11`: the overlay renders through Direct3D 11 only.

Files the mod creates in the game folder. On the first launch, missing config files are created with default values; existing files are never overwritten.

| File | Purpose |
|---|---|
| `repo_cheat_menu.log` | startup and error log |
| `repo_cheat_menu.toml` | menu hotkey, aimbot key, closing the menu with Escape, freeze extraction, free camera, cinematic mode, shop discount and fourth inventory slot hotkeys, language, background dimming, ESP colors and text sizes, menu window position and size |
| `configs/<name>.toml` | settings profiles, including the aimbot target order as `[[aimbot_targets]]` tables; `default` is loaded on startup |
| `cosmetic_backups/<save>_<date>_<time>.bkp` | backups of the game's cosmetics save file (`MetaSave.es3`) made from the Cosmetics tab |

Example profile (missing keys take default values):

```toml
[health]
godmode = true

[movement]
inf_stamina = true
walk_mult = 2

[flashlight]
angle = 90
```

## Features

Menu tabs follow the layout of the original menu. "Host" marks features that work only for the host or in single-player.

- **Stats**
  - Health: godmode, heal to max
  - Movement: infinite stamina, walk/sprint/crouch speed multipliers, infinite jumps, no tumbling from external sources
  - Grab: high strength with an adjustable multiplier (host), unlimited range, no overcharge
  - Upgrades: apply an upgrade lying in the level to yourself, automatic use per upgrade type
  - Upgrade levels: view and change every upgrade level of any player, applied at once and synced to everyone (host)
  - Health packs: apply a medkit lying in the level to yourself
- **Entities**
  - Enemies: spawn (host), kill all (host), enemies ignore you (host), no grab time limit (host), ESP mode
  - Players: ESP mode, tumble / kill / revive the selected player (host), switch voice chat between alive and dead
- **Vision**: better vision, third person, field of view, the game's cinematic mode (hides the HUD) with a hotkey, the game's free camera with optional smoothing and a hotkey, flashlight intensity and angle, flashlight while crouching, full dead head battery, a radar in a screen corner with the plan of the current floor taken from the game's map and optional enemies, players, heads of dead players, valuables and items
- **Valuables**: ESP mode within a distance, no damage (host), set all prices to zero or maximum (host), extraction points ESP (the active point turns yellow while frozen), freeze extraction with an optional hotkey (host), activate the next extraction point, pack valuables onto the extraction platform (host) with an optional outline of the packing area, spawn a valuable with a starting price (host)
- **Items**: ESP mode for items lying in the level within a distance, full weapon battery (host), laser sight, a fourth inventory slot with its own key (in single player, as host, or as a guest of a host who has it too; an item left in it comes back into it in the next level), cosmetic boxes (maximum spawn attempts from the first level, guaranteed spawn: at least one per level or one of each rarity (host), ESP mode colored by rarity, teleport the farthest box (host), spawn a box (host)), a discount on the shop item in your hands or held last, by a chosen percentage or at random like the shop keeper, with a hotkey (host), spawn items (host)
- **Aimbot**: aims ranged weapons (melee weapons are not affected) at enemies inside a field of view around the crosshair, by turning the camera, only the weapon (host) or the weapon through the game's "rotate object" control (everyone; the view freezes while it turns), within the weapon range or an own maximum distance, with an optional hold key (mouse buttons 2 to 5 too), smoothing, an on-screen field of view, a check that a shot from the muzzle would reach the enemy, and the target picked as the nearest, the one with the most health or by a custom order of enemy types; no recoil (camera shake for everyone, the push on the weapon for the host)
- **Level**: change the completed levels count (host), skip to the next level (host), reveal the map (removes the cover from unexplored rooms), map filter (host)
- **Miscellaneous**: truck ESP, teleport to truck, no limit of 10 save files when starting a new game, lobby size up to the server limit (host), set currency (host)
- **Cosmetics**: catalog of every cosmetic with search and rarity filters, unlock several cosmetics at once (selected with Ctrl / Shift), add or remove cosmetic tokens of any rarity, back up the cosmetics save file and restore a backup, open the backups folder, unlock or reset the collection
- **Settings**: language (English, Russian, Latin, Serbian in Cyrillic, Finnish, German, Portuguese, Simplified Chinese, Japanese, Korean), menu hotkey (hotkeys can be combined with Ctrl, Shift and Alt), closing the menu with Escape, background dimming, ESP colors and text size per group, profiles

Differences from the original:

- The design and resources (custom GUI, icons, images, Nunito Sans font) were not ported: the menu uses standard ImGui widgets and fonts embedded in the DLL: JetBrains Mono (`resources/fonts/jetbrains_mono`) for Latin and Cyrillic, plus Sarasa Mono Slab SC (`resources/fonts/sarasa_mono`) for Chinese, Japanese and Korean. At build time `build.rs` cuts Sarasa down to the characters the translations use (with the `allsorts` crate), so the DLL embeds about 300 KB of it instead of 25 MB; the build fails if a translation uses a character the font lacks. ESP icons are simple shapes, except the extraction point and truck icons (`resources/icons`). In the shop, extraction points, the truck and the packing area are not drawn.
- X-ray highlighting uses Unity's built-in `Hidden/Internal-Colored` shader, tinted with the ESP color of each group, instead of the shader from the original asset bundle; enemies can be highlighted too.
- ESP of enemies, players, valuables, items and cosmetic boxes has one mode selector: off, text, box, text + box, x-ray, text + x-ray. Box and x-ray modes add a vertical bar on the right with health (enemies, players) or durability (valuables, cosmetic boxes). On clients the game does not update enemy health, so the bar follows the damage the host reports. Heads of dead players are shown with the player ESP in a color of their own.
- The map filter overrides the game's level choice only while at least one map is banned.
- Packing valuables onto the extraction platform is not in the original. It samples the real collider shapes (boxes, spheres, capsules, mesh bounds) and stacks them with a heightmap: each valuable tries every axis-aligned rotation, rests where it touches the stack first, must be stable (its centroid above what supports it), and the arrangement is computed in several orders (size, footprint, mass, value) on a worker thread. Valuables are moved bottom layer first with impact damage disabled, and those that roll off are packed again once everything settles. The idea comes from [r.e.p.o-cheat](https://github.com/D4rkks/r.e.p.o-cheat) (MIT), whose calibrated platform size is used when the game's extraction area mesh is unavailable.
- "Enemies ignore me" uses the game's tester no-aggro list (`EnemyDirector.debugNoVision`) instead of the original disabled option; enemies still react to noise.

## Checks

```bash
cargo fmt --all
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all-features
```

## License

Distributed under the [GNU General Public License v3.0](LICENSE) (`GPL-3.0-only`).
