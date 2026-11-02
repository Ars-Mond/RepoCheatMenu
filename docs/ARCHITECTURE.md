# Architecture

**English** | [Русский](ARCHITECTURE.ru.md)

## Modules and their counterparts in the original project

| Module | Responsibility | RepoHax counterpart |
|---|---|---|
| `lib.rs`, `startup.rs` | `DllMain`, initialization order | `dllmain.cpp`, `cheat.cpp` |
| `proxy.rs` | `version.dll` exports forwarded to the system DLL | `version.cpp` |
| `mono.rs` | Mono embedding API: images, classes, fields, methods, thunks | `haxsdk/unity` |
| `game/classes.rs` | the `mono_class!` macro and game class bindings | `game_classes.h` |
| `game/hooks.rs` | game method hooks | `game_hooks.cpp` |
| `hook.rs` | MinHook wrapper | `safetyhook` |
| `input.rs` | cursor and keyboard hooks, menu toggling on the window thread | `win_hooks.cpp` |
| `ui/` | ImGui menu and localization (EN/RU) | `visuals.cpp`, `widgets.cpp`, `haxsdk/gui` |
| `settings.rs`, `config.rs` | shared state, TOML and profiles | `cheat.h` (`Context`), `config.cpp` |

Rendering and the DX11 `Present` hook come from the [`hudhook`](https://github.com/veeenu/hudhook) crate, which also ships the MinHook used for all other hooks. The custom `haxsdk/gui` engine was not ported.

## Startup sequence

1. `DllMain` only spawns the startup thread: waiting under the loader lock would hang the game.
2. If the process has no `UnityPlayer.dll` (for example, the crash handler from the game folder), the mod does nothing.
3. Wait for the Mono runtime module and load the `mono_*` function table.
4. A temporary `mono_runtime_invoke` hook waits for the first managed `Update` call, after which game classes are initialized.
5. Attach the thread to Mono, resolve every class from `game/classes.rs` by name, detach.
6. Install `user32.dll` hooks (cursor, keyboard, message loop).
7. Wait for `d3d11.dll` and hook `Present` with the ImGui menu.
8. Install game method hooks and load the `default` profile.

## Threads

- **Render thread** (`Present`): ImGui and reading settings. It is not attached to Mono, so managed code is never called from it.
- **Unity main thread** (game hooks): applies settings and executes menu requests (such as healing) through `mono_method_get_unmanaged_thunk`.
- **Window thread** (`PeekMessage`/`GetMessage` hooks): opens and closes the menu, because cursor visibility in Windows is per-thread.

Settings are small `Copy` structs behind an `RwLock`: hooks take a snapshot, the menu edits a copy and writes it back. One-shot requests (healing, menu toggle) are passed through `AtomicBool` flags.

## Adding a feature

1. Describe the class with `mono_class!` in `game/classes.rs` and add it to `resolve_all`.
2. Install a hook in `game/hooks.rs` following the existing ones.
3. Add a settings field in `settings.rs`; it is saved to TOML profiles automatically.
4. Add strings to `ui/lang.rs` and a widget to `ui/mod.rs`.
