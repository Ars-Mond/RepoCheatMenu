//! WinAPI hooks that free the cursor and keep the game from reacting to input while the menu is open.
//!
//! Unity locks, hides and recenters the cursor every frame and polls the keyboard state.
//! While the menu is visible, the hooks below remember what the game asked for, show an unclipped arrow cursor, report a frozen cursor position and return empty key state.
//! Window messages are filtered separately by `hudhook` (see [`crate::ui::Menu`]).
//!
//! Cursor visibility (`ShowCursor`) is tracked per thread, so the menu is opened and closed on the window thread: the render thread only raises [`MENU_TOGGLE_REQUESTED`], and the message-pump hooks act on it.

use std::ffi::{CStr, c_void};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use hudhook::mh::MH_STATUS;
use hudhook::windows::Win32::Foundation::{HMODULE, POINT, RECT};
use hudhook::windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use hudhook::windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use hudhook::windows::Win32::UI::WindowsAndMessaging::{
    GetClipCursor, GetCursor, IDC_ARROW, LoadCursorW, MSG,
};
use hudhook::windows::core::{PCSTR, w};

use crate::hook::{Hook, HookError};
use crate::settings::{MENU_TOGGLE_REQUESTED, MENU_VISIBLE};

type SetCursorFn = unsafe extern "system" fn(*mut c_void) -> *mut c_void;
type GetCursorPosFn = unsafe extern "system" fn(*mut POINT) -> i32;
type ShowCursorFn = unsafe extern "system" fn(i32) -> i32;
type ClipCursorFn = unsafe extern "system" fn(*const RECT) -> i32;
type SetCursorPosFn = unsafe extern "system" fn(i32, i32) -> i32;
type KeyStateFn = unsafe extern "system" fn(i32) -> i16;
type GetKeyboardStateFn = unsafe extern "system" fn(*mut u8) -> i32;
type PeekMessageFn = unsafe extern "system" fn(*mut MSG, *mut c_void, u32, u32, u32) -> i32;
type GetMessageFn = unsafe extern "system" fn(*mut MSG, *mut c_void, u32, u32) -> i32;

static SET_CURSOR: Hook = Hook::new("SetCursor");
static GET_CURSOR_POS: Hook = Hook::new("GetCursorPos");
static SHOW_CURSOR: Hook = Hook::new("ShowCursor");
static CLIP_CURSOR: Hook = Hook::new("ClipCursor");
static SET_CURSOR_POS: Hook = Hook::new("SetCursorPos");
static GET_ASYNC_KEY_STATE: Hook = Hook::new("GetAsyncKeyState");
static GET_KEY_STATE: Hook = Hook::new("GetKeyState");
static GET_KEYBOARD_STATE: Hook = Hook::new("GetKeyboardState");
static PEEK_MESSAGE_A: Hook = Hook::new("PeekMessageA");
static PEEK_MESSAGE_W: Hook = Hook::new("PeekMessageW");
static GET_MESSAGE_A: Hook = Hook::new("GetMessageA");
static GET_MESSAGE_W: Hook = Hook::new("GetMessageW");

/// Whether keyboard state queries from the game should report "nothing pressed".
static BLOCK_GAME_INPUT: AtomicBool = AtomicBool::new(false);

/// Cursor state the game requested while the menu overrides it.
struct CursorState {
    /// Position reported to the game while the menu is open.
    locked_pos: Option<POINT>,
    force_visible: bool,
    orig_visible: bool,
    force_unclip: bool,
    orig_clip: Option<RECT>,
    force_arrow: bool,
    /// `HCURSOR` values stored as integers so the state stays `Send`.
    orig_cursor: usize,
    arrow_cursor: usize,
}

static CURSOR: Mutex<CursorState> = Mutex::new(CursorState {
    locked_pos: None,
    force_visible: false,
    orig_visible: false,
    force_unclip: false,
    orig_clip: None,
    force_arrow: false,
    orig_cursor: 0,
    arrow_cursor: 0,
});

/// Locks the cursor state.
///
/// Detours hold the lock only while touching the state and call trampolines (never the hooked exports), so the lock is not re-entered.
fn cursor() -> MutexGuard<'static, CursorState> {
    CURSOR.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Installs all input hooks into `user32.dll`.
///
/// # Errors
///
/// Returns [`HookError`] if an export is missing or cannot be hooked.
pub(crate) fn install() -> Result<(), HookError> {
    // SAFETY: user32.dll is always loaded in a GUI process; the handle is not freed.
    let user32 = unsafe { GetModuleHandleW(w!("user32.dll")) }.map_err(|_| HookError {
        name: "user32.dll",
        status: MH_STATUS::MH_ERROR_MODULE_NOT_FOUND,
    })?;

    // SAFETY: LoadCursorW with a system cursor id has no preconditions.
    if let Ok(arrow) = unsafe { LoadCursorW(None, IDC_ARROW) } {
        cursor().arrow_cursor = arrow.0 as usize;
    }

    // SAFETY: every detour below has the exact signature and calling convention of the export it replaces.
    unsafe {
        install_export(
            &SET_CURSOR,
            user32,
            c"SetCursor",
            hooked_set_cursor as SetCursorFn as *mut c_void,
        )?;
        install_export(
            &GET_CURSOR_POS,
            user32,
            c"GetCursorPos",
            hooked_get_cursor_pos as GetCursorPosFn as *mut c_void,
        )?;
        install_export(
            &SHOW_CURSOR,
            user32,
            c"ShowCursor",
            hooked_show_cursor as ShowCursorFn as *mut c_void,
        )?;
        install_export(
            &CLIP_CURSOR,
            user32,
            c"ClipCursor",
            hooked_clip_cursor as ClipCursorFn as *mut c_void,
        )?;
        install_export(
            &SET_CURSOR_POS,
            user32,
            c"SetCursorPos",
            hooked_set_cursor_pos as SetCursorPosFn as *mut c_void,
        )?;
        install_export(
            &GET_ASYNC_KEY_STATE,
            user32,
            c"GetAsyncKeyState",
            hooked_get_async_key_state as KeyStateFn as *mut c_void,
        )?;
        install_export(
            &GET_KEY_STATE,
            user32,
            c"GetKeyState",
            hooked_get_key_state as KeyStateFn as *mut c_void,
        )?;
        install_export(
            &GET_KEYBOARD_STATE,
            user32,
            c"GetKeyboardState",
            hooked_get_keyboard_state as GetKeyboardStateFn as *mut c_void,
        )?;
        install_export(
            &PEEK_MESSAGE_A,
            user32,
            c"PeekMessageA",
            hooked_peek_message_a as PeekMessageFn as *mut c_void,
        )?;
        install_export(
            &PEEK_MESSAGE_W,
            user32,
            c"PeekMessageW",
            hooked_peek_message_w as PeekMessageFn as *mut c_void,
        )?;
        install_export(
            &GET_MESSAGE_A,
            user32,
            c"GetMessageA",
            hooked_get_message_a as GetMessageFn as *mut c_void,
        )?;
        install_export(
            &GET_MESSAGE_W,
            user32,
            c"GetMessageW",
            hooked_get_message_w as GetMessageFn as *mut c_void,
        )?;
    }
    Ok(())
}

/// Hooks export `proc` of `module`.
///
/// # Safety
///
/// `detour` must match the signature and calling convention of the export.
unsafe fn install_export(
    hook: &Hook,
    module: HMODULE,
    proc: &CStr,
    detour: *mut c_void,
) -> Result<(), HookError> {
    // SAFETY: `module` is a loaded module and `proc` is NUL-terminated.
    let target =
        unsafe { GetProcAddress(module, PCSTR(proc.as_ptr().cast())) }.ok_or(HookError {
            name: hook.name(),
            status: MH_STATUS::MH_ERROR_FUNCTION_NOT_FOUND,
        })?;
    // SAFETY: forwarded from the caller.
    unsafe { hook.install(target as *mut c_void, detour) }
}

/// Returns `true` if `vk` is held down, bypassing the input blocking applied to the game.
pub(crate) fn is_key_down(vk: i32) -> bool {
    let state = if GET_ASYNC_KEY_STATE.is_installed() {
        // SAFETY: the hook is installed and `KeyStateFn` is the signature of GetAsyncKeyState.
        unsafe { GET_ASYNC_KEY_STATE.original::<KeyStateFn>()(vk) }
    } else {
        // SAFETY: GetAsyncKeyState accepts any key code.
        unsafe { GetAsyncKeyState(vk) }
    };
    // The most significant bit reports "currently down".
    state < 0
}

/// Applies a pending open/close request. Must run on the window thread.
fn process_menu_toggle() {
    if MENU_TOGGLE_REQUESTED.swap(false, Ordering::AcqRel) {
        if MENU_VISIBLE.load(Ordering::Acquire) {
            close_menu();
        } else {
            open_menu();
        }
    }
}

fn open_menu() {
    let mut state = cursor();

    // SAFETY: all trampolines used below belong to installed hooks with matching signatures; open_menu is only reached from message-pump detours, i.e. after `install`.
    unsafe {
        let mut pos = POINT::default();
        if GET_CURSOR_POS.original::<GetCursorPosFn>()(&mut pos) != 0 {
            state.locked_pos = Some(pos);
        }

        if !state.force_visible {
            let show_cursor = SHOW_CURSOR.original::<ShowCursorFn>();
            // The display counter shows the cursor when it is >= 0; after the increment, `> 0` means it was visible before.
            let mut count = show_cursor(1);
            state.orig_visible = count > 0;
            while count != 0 {
                count = show_cursor(i32::from(count < 0));
            }
            state.force_visible = true;
        }

        if !state.force_arrow {
            state.orig_cursor = GetCursor().0 as usize;
            SET_CURSOR.original::<SetCursorFn>()(state.arrow_cursor as *mut c_void);
            state.force_arrow = true;
        }

        if !state.force_unclip {
            let mut clip = RECT::default();
            state.orig_clip = GetClipCursor(&mut clip).is_ok().then_some(clip);
            CLIP_CURSOR.original::<ClipCursorFn>()(std::ptr::null());
            state.force_unclip = true;
        }
    }

    BLOCK_GAME_INPUT.store(true, Ordering::Release);
    MENU_VISIBLE.store(true, Ordering::Release);
}

fn close_menu() {
    let mut state = cursor();

    // SAFETY: see `open_menu`.
    unsafe {
        if state.force_visible {
            state.force_visible = false;
            let show_cursor = SHOW_CURSOR.original::<ShowCursorFn>();
            let mut count = show_cursor(1);
            while count != 0 {
                count = show_cursor(i32::from(count < 0));
            }
            if !state.orig_visible {
                show_cursor(0);
            }
        }

        if state.force_arrow {
            state.force_arrow = false;
            SET_CURSOR.original::<SetCursorFn>()(state.orig_cursor as *mut c_void);
        }

        if state.force_unclip {
            state.force_unclip = false;
            let clip = state.orig_clip.take();
            CLIP_CURSOR.original::<ClipCursorFn>()(
                clip.as_ref().map_or(std::ptr::null(), std::ptr::from_ref),
            );
        }
    }

    state.locked_pos = None;
    BLOCK_GAME_INPUT.store(false, Ordering::Release);
    MENU_VISIBLE.store(false, Ordering::Release);
}

unsafe extern "system" fn hooked_set_cursor(icon: *mut c_void) -> *mut c_void {
    let icon = {
        let mut state = cursor();
        if state.force_arrow {
            state.orig_cursor = icon as usize;
            state.arrow_cursor as *mut c_void
        } else {
            icon
        }
    };
    // SAFETY: the detour runs only after installation; the signature matches SetCursor.
    unsafe { SET_CURSOR.original::<SetCursorFn>()(icon) }
}

unsafe extern "system" fn hooked_get_cursor_pos(point: *mut POINT) -> i32 {
    if let Some(pos) = cursor().locked_pos {
        if point.is_null() {
            return 0;
        }
        // SAFETY: the caller passes a writable POINT, as GetCursorPos requires; null is handled above.
        unsafe { point.write(pos) };
        return 1;
    }
    // SAFETY: the detour runs only after installation; the signature matches GetCursorPos.
    unsafe { GET_CURSOR_POS.original::<GetCursorPosFn>()(point) }
}

unsafe extern "system" fn hooked_show_cursor(show: i32) -> i32 {
    {
        let mut state = cursor();
        if state.force_visible {
            state.orig_visible = show != 0;
            return if show != 0 { 1 } else { -1 };
        }
    }
    // SAFETY: the detour runs only after installation; the signature matches ShowCursor.
    unsafe { SHOW_CURSOR.original::<ShowCursorFn>()(show) }
}

unsafe extern "system" fn hooked_clip_cursor(rect: *const RECT) -> i32 {
    let rect = {
        let mut state = cursor();
        if state.force_unclip {
            // SAFETY: a non-null `rect` points to a RECT supplied by the caller, as ClipCursor requires.
            state.orig_clip = unsafe { rect.as_ref() }.copied();
            std::ptr::null()
        } else {
            rect
        }
    };
    // SAFETY: the detour runs only after installation; the signature matches ClipCursor.
    unsafe { CLIP_CURSOR.original::<ClipCursorFn>()(rect) }
}

unsafe extern "system" fn hooked_set_cursor_pos(x: i32, y: i32) -> i32 {
    if cursor().locked_pos.is_some() {
        return 1;
    }
    // SAFETY: the detour runs only after installation; the signature matches SetCursorPos.
    unsafe { SET_CURSOR_POS.original::<SetCursorPosFn>()(x, y) }
}

unsafe extern "system" fn hooked_get_async_key_state(vk: i32) -> i16 {
    if BLOCK_GAME_INPUT.load(Ordering::Acquire) {
        return 0;
    }
    // SAFETY: the detour runs only after installation; the signature matches GetAsyncKeyState.
    unsafe { GET_ASYNC_KEY_STATE.original::<KeyStateFn>()(vk) }
}

unsafe extern "system" fn hooked_get_key_state(vk: i32) -> i16 {
    if BLOCK_GAME_INPUT.load(Ordering::Acquire) {
        return 0;
    }
    // SAFETY: the detour runs only after installation; the signature matches GetKeyState.
    unsafe { GET_KEY_STATE.original::<KeyStateFn>()(vk) }
}

unsafe extern "system" fn hooked_get_keyboard_state(keys: *mut u8) -> i32 {
    // SAFETY: the detour runs only after installation; the signature matches GetKeyboardState.
    let result = unsafe { GET_KEYBOARD_STATE.original::<GetKeyboardStateFn>()(keys) };
    if result != 0 && !keys.is_null() && BLOCK_GAME_INPUT.load(Ordering::Acquire) {
        // SAFETY: GetKeyboardState requires a 256-byte buffer, which the call above has just filled.
        unsafe { keys.write_bytes(0, 256) };
    }
    result
}

unsafe extern "system" fn hooked_peek_message_a(
    msg: *mut MSG,
    hwnd: *mut c_void,
    min: u32,
    max: u32,
    remove: u32,
) -> i32 {
    process_menu_toggle();
    // SAFETY: the detour runs only after installation; the signature matches PeekMessageA.
    unsafe { PEEK_MESSAGE_A.original::<PeekMessageFn>()(msg, hwnd, min, max, remove) }
}

unsafe extern "system" fn hooked_peek_message_w(
    msg: *mut MSG,
    hwnd: *mut c_void,
    min: u32,
    max: u32,
    remove: u32,
) -> i32 {
    process_menu_toggle();
    // SAFETY: the detour runs only after installation; the signature matches PeekMessageW.
    unsafe { PEEK_MESSAGE_W.original::<PeekMessageFn>()(msg, hwnd, min, max, remove) }
}

unsafe extern "system" fn hooked_get_message_a(
    msg: *mut MSG,
    hwnd: *mut c_void,
    min: u32,
    max: u32,
) -> i32 {
    process_menu_toggle();
    // SAFETY: the detour runs only after installation; the signature matches GetMessageA.
    unsafe { GET_MESSAGE_A.original::<GetMessageFn>()(msg, hwnd, min, max) }
}

unsafe extern "system" fn hooked_get_message_w(
    msg: *mut MSG,
    hwnd: *mut c_void,
    min: u32,
    max: u32,
) -> i32 {
    process_menu_toggle();
    // SAFETY: the detour runs only after installation; the signature matches GetMessageW.
    unsafe { GET_MESSAGE_W.original::<GetMessageFn>()(msg, hwnd, min, max) }
}
