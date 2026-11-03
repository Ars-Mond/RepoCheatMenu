# RepoCheatMenu

**English** | [Русский](README.ru.md)

An internal menu for **R.E.P.O.** written in Rust with Dear ImGui. It is a port of the RepoHax C++ study project: the Unity/Mono SDK, hooks and menu were rewritten from scratch, while feature logic follows the original code.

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

The `Build and release` workflow (`.github/workflows/build.yml`) runs only on version tags, so ordinary commits do not spend GitHub Actions minutes. It can also be started manually from the Actions tab to build the DLL without publishing a release. To publish a release:

1. Set `version` in `Cargo.toml` (for example, `0.2.0`) and commit it to `master`.
2. Push a matching tag:

   ```bash
   git tag v0.2.0
   git push origin v0.2.0
   ```

The release is published only if the tag has the form `vMAJOR.MINOR.PATCH`, points to a commit on `master` and matches the `Cargo.toml` version. It contains `version.dll`, the size-optimized `version.min.dll` (rename it to `version.dll` before use) and a SHA-256 checksum for each.

## Installation

1. Copy `version.dll` into the folder that contains `REPO.exe`.
2. Start the game. The `~` key opens and closes the menu (it can be changed in the settings).

If the menu does not appear, launch the game with `-force-d3d11`: the overlay renders through Direct3D 11 only.

Files the mod creates in the game folder:

| File | Purpose |
|---|---|
| `repo_cheat_menu.log` | startup and error log |
| `repo_cheat_menu.toml` | menu hotkey and language |
| `configs/<name>.toml` | settings profiles; `default` is loaded on startup |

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

## Ported so far

- [x] Loading through the `version.dll` proxy
- [x] Waiting for Mono and the first `Update`, resolving classes by name
- [x] ImGui menu: tabs, Cyrillic text (system Segoe UI font), English and Russian
- [x] Rebindable menu hotkey, game input blocking, free cursor
- [x] TOML profiles: save, load, delete, reset; `default` is loaded automatically
- [x] Health: godmode, heal to max
- [x] Movement: infinite stamina, walk/sprint/crouch speed multipliers, infinite jumps, no tumbling
- [x] Flashlight: intensity, angle, works while crouching

## Still to port

- [ ] Grabbing: strength, range, no overcharge
- [ ] Upgrades and health packs: apply to self, auto-apply
- [ ] Enemies: spawn, blind, unlimited hold time, kill all
- [ ] Players: tumble, kill, revive, voice chat
- [ ] Vision: enhanced vision, third person, FOV, dead head charge
- [ ] ESP (enemies, players, valuables, extraction points, truck, cosmetic boxes) and chams. Requires a PlayerLoop (`PostLateUpdate`) hook and world-to-screen projection.
- [ ] Valuables: no damage, zero/max price, spawn
- [ ] Weapons: battery, laser sight
- [ ] Items and cosmetics: spawn, unlock, extraction limit
- [ ] Level: completed level count, next level, map filter, currency, freeze extraction, teleport to truck
- [ ] ESP colors in settings
- [ ] Tab icons, upgrade images and the Nunito Sans font

## Checks

```bash
cargo fmt --all
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all-features
```

## License

Distributed under the [GNU General Public License v3.0](LICENSE) (`GPL-3.0-only`).
