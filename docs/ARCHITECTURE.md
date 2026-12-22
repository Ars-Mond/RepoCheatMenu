# Architecture

**English** | [Русский](ARCHITECTURE.ru.md)

## Modules and their counterparts in the original project

| Module | Responsibility | RepoHax counterpart |
|---|---|---|
| `lib.rs`, `startup.rs` | `DllMain`, initialization order | `dllmain.cpp`, `cheat.cpp` |
| `proxy.rs` | `version.dll` exports forwarded to the system DLL | `version.cpp` |
| `mono.rs` | Mono embedding API: images, classes, fields, methods, thunks; strings, arrays, `List<T>`, `Dictionary<K, V>`, boxing | `haxsdk/unity` |
| `game/binding.rs` | the `mono_class!` and `call_thunk!` macros | `META` / `FIELD` / `METHOD` macros |
| `game/unity.rs` | engine and Photon bindings, math types (`Vector3`, `Bounds`, ...) | `haxsdk/unity` (`UnityEngine`, `Photon`) |
| `game/classes.rs` | game class bindings | `game_classes.h` |
| `game/player_loop.rs` | native functions of the player loop steps | `GetPlayerLoopPtr` in `game_hooks.cpp` |
| `game/hooks.rs` | hooks of game, engine and player loop functions | `game_hooks.cpp` |
| `game/world.rs` | main-thread logic: status, object pools, menu commands, camera, ESP collection, chams, laser | `game_hooks.cpp` (`EventSystem.Update`, loop hooks, `Parse*`) |
| `game/state.rs` | data exchanged with the UI: game snapshot, ESP frame, command queue | `Context` fields and triple buffers in `cheat.h` |
| `game/pack.rs` | packing valuables onto the extraction platform: measuring colliders, the zone, staged teleports, re-packing what rolled off | none |
| `game/aimbot.rs` | aimbot for ranged weapons (camera or weapon turning, target choice, wall check) and no recoil | none |
| `game/enemy_health.rs` | enemy health on clients, where the game changes it only on the host: the damage of hurt messages summed per enemy | none |
| `game/radar.rs` | the radar: the plan of the current floor read from the game's map, and dots for enemies, players, heads, valuables and items around the camera | none |
| `game/discount.rs` | the shop discount on the shop item held now or last | none |
| `game/inventory.rs` | the fourth inventory slot: a copy of the game's third HUD slot registered as slot index 3, its hotkey and carrying its item over to the next level | none |
| `packing.rs` | game-independent 2.5D heightmap packer used by `game/pack.rs` | none |
| `hook.rs` | MinHook wrapper | `safetyhook` |
| `input.rs` | cursor and keyboard hooks, menu toggling on the window thread | `win_hooks.cpp` |
| `ui/` | ImGui menu, ESP drawing and localization into 10 languages (`ui/lang/`, one file per language) | `visuals.cpp`, `widgets.cpp`, `haxsdk/gui` |
| `settings.rs`, `config.rs` | shared settings, TOML and profiles | `cheat.h` (`Context`), `config.cpp` |

Rendering and the DX11 `Present` hook come from the [`hudhook`](https://github.com/veeenu/hudhook) crate, which also ships the MinHook used for all other hooks. The custom `haxsdk/gui` engine was not ported.

## Startup sequence

1. `DllMain` only spawns the startup thread: waiting under the loader lock would hang the game.
2. If the process has no `UnityPlayer.dll` (for example, the crash handler from the game folder), the mod does nothing.
3. Wait for the Mono runtime module and load the `mono_*` function table.
4. A temporary `mono_runtime_invoke` hook waits for the first managed `Update` call, after which game classes are initialized.
5. Attach the thread to Mono, resolve the engine and game bindings by name, find the native functions of three player loop steps, detach.
6. Install `user32.dll` hooks (cursor, keyboard, message loop).
7. Install the player loop hooks, then the game hooks one by one: a game hook that cannot be installed is logged and skipped, so only the features that rely on it stop working.
8. Wait for `d3d11.dll`, hook `Present` with the ImGui menu, load the `default` profile.

## Threads

- **Unity main thread** (game hooks): the only thread that touches managed objects. Player loop hooks drive it:
  - around `Update.ScriptRunBehaviourUpdate` — collects upgrades and medkits whose `Update` ran this frame;
  - before `PostLateUpdate.PlayerSendFrameStarted` — updates the game status, fills object pools, executes menu commands, publishes the game snapshot, applies camera settings and collects ESP markers;
  - before `PostLateUpdate.PresentAfterDraw` — restores the camera so game logic never sees the changed values.
- **Render thread** (`Present`): ImGui and ESP drawing. It is not attached to Mono and never dereferences managed objects: it reads the latest `GameView` and `EspFrame` from `game/state.rs` and queues `Command`s for the main thread.
- **Window thread** (`PeekMessage`/`GetMessage` hooks): opens and closes the menu, because cursor visibility in Windows is per-thread.

Objects are passed to the UI as opaque ids (pointer values). The main thread checks that an id is still in the corresponding live list before using it. Shared state is guarded by mutexes that are never held across a call into managed code, because managed code may re-enter other hooks.

## Adding a feature

1. Describe the class with `mono_class!` in `game/classes.rs` (or `game/unity.rs` for engine types) and add it to `resolve_all`.
2. Install a hook in `game/hooks.rs`, or add a `Command` in `game/state.rs` and execute it in `game/world.rs`.
3. Add a settings field in `settings.rs`; it is saved to TOML profiles automatically.
4. Add the key to `ui/lang/mod.rs`, its text to every language file in `ui/lang/` (`en.rs`, `ru.rs` and the others) and a widget to `ui/tabs.rs`.
