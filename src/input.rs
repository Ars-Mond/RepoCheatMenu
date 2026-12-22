//! WinAPI hooks that free the cursor and keep the game from reacting to input while the menu is open.
//!
//! Unity locks, hides and recenters the cursor every frame and polls the keyboard state.
//! While the menu is visible, the hooks below remember what the game asked for, show an unclipped arrow cursor, report a frozen cursor position and return empty key state.
//! Window messages are filtered separately by `hudhook` (see [`crate::ui::Menu`]).
//!
//! Cursor visibility (`ShowCursor`) is tracked per thread, so the menu is opened and closed on the window thread: the render thread only raises [`MENU_TOGGLE_REQUESTED`], and the message-pump hooks act on it.

use std::ffi::{CStr, c_void};
use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use hudhook::mh::MH_STATUS;
use hudhook::windows::Win32::Foundation::{HMODULE, POINT, RECT};
use hudhook::windows::Win32::System::Diagnostics::Debug::{
    IMAGE_NT_HEADERS64, RtlCaptureStackBackTrace,
};
use hudhook::windows::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
    GetModuleHandleExW, GetModuleHandleW, GetProcAddress,
};
use hudhook::windows::Win32::System::SystemServices::IMAGE_DOS_HEADER;
use hudhook::windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyNameTextW, MAPVK_VK_TO_VSC, MapVirtualKeyW,
};
use hudhook::windows::Win32::UI::Input::{
    GetRawInputData, HRAWINPUT, RAWINPUT, RAWINPUTHEADER, RID_INPUT, RIM_TYPEMOUSE,
};
use hudhook::windows::Win32::UI::WindowsAndMessaging::{
    GetClipCursor, GetCursor, IDC_ARROW, LoadCursorW, MSG, WM_ACTIVATEAPP, WM_INPUT, WM_KILLFOCUS,
    WM_MBUTTONDBLCLK, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_RBUTTONDBLCLK, WM_RBUTTONDOWN, WM_RBUTTONUP,
    WM_XBUTTONDBLCLK, WM_XBUTTONDOWN, WM_XBUTTONUP,
};
use hudhook::windows::core::{PCSTR, PCWSTR, w};

use crate::hook::{Hook, HookError};
use crate::settings::{self, MENU_TOGGLE_REQUESTED, MENU_VISIBLE};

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

/// Virtual-key codes of the modifiers ImGui tracks.
const VK_SHIFT: i32 = 0x10;
const VK_CONTROL: i32 = 0x11;
const VK_MENU: i32 = 0x12;
const VK_APPS: i32 = 0x5D;
const VK_LSHIFT: i32 = 0xA0;
const VK_RMENU: i32 = 0xA5;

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

    OWN_IMAGE.get_or_init(own_image);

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

/// Mouse buttons 2 to 5 held down according to the game window's messages, one bit per button in the order of [`TRACKED_MOUSE_BUTTONS`].
///
/// The game reads the mouse through Raw Input, and `GetAsyncKeyState` does not always see its buttons then; the window still receives `WM_INPUT` (and, without `RIDEV_NOLEGACY`, the classic button messages), which [`track_mouse_message`] follows.
static MOUSE_BUTTONS: AtomicU8 = AtomicU8::new(0);

/// Virtual keys of the tracked mouse buttons: right, middle and the two side buttons. The aimbot key may use them; the left button starts a hotkey capture, so it is never one.
pub(crate) const TRACKED_MOUSE_BUTTONS: [i32; 4] = [0x02, 0x04, 0x05, 0x06];

/// `RAWMOUSE.usButtonFlags` bits: `(down, up)` for each of [`TRACKED_MOUSE_BUTTONS`].
const RAW_BUTTON_FLAGS: [(u16, u16); 4] = [
    (0x0004, 0x0008),
    (0x0010, 0x0020),
    (0x0040, 0x0080),
    (0x0100, 0x0200),
];

/// `XBUTTON1` in the high word of `WM_XBUTTON*`'s `wParam`; anything else is the second side button.
const XBUTTON1: usize = 1;

fn set_mouse_button(index: usize, down: bool) {
    let bit = 1u8 << index;
    if down {
        MOUSE_BUTTONS.fetch_or(bit, Ordering::AcqRel);
    } else {
        MOUSE_BUTTONS.fetch_and(!bit, Ordering::AcqRel);
    }
}

/// Follows the mouse buttons 2 to 5 through a message of the game window; called for every message before the window procedure.
///
/// Losing focus releases them all, since the button-up message then goes elsewhere.
pub(crate) fn track_mouse_message(msg: u32, wparam: usize, lparam: isize) {
    let side = || usize::from(((wparam >> 16) & 0xFFFF) != XBUTTON1) + 2;
    match msg {
        WM_RBUTTONDOWN | WM_RBUTTONDBLCLK => set_mouse_button(0, true),
        WM_RBUTTONUP => set_mouse_button(0, false),
        WM_MBUTTONDOWN | WM_MBUTTONDBLCLK => set_mouse_button(1, true),
        WM_MBUTTONUP => set_mouse_button(1, false),
        WM_XBUTTONDOWN | WM_XBUTTONDBLCLK => set_mouse_button(side(), true),
        WM_XBUTTONUP => set_mouse_button(side(), false),
        WM_KILLFOCUS => MOUSE_BUTTONS.store(0, Ordering::Release),
        WM_ACTIVATEAPP if wparam == 0 => MOUSE_BUTTONS.store(0, Ordering::Release),
        WM_INPUT => track_raw_mouse(lparam),
        _ => {}
    }
}

fn track_raw_mouse(lparam: isize) {
    let mut input = RAWINPUT::default();
    let mut size = u32::try_from(size_of::<RAWINPUT>()).unwrap_or(u32::MAX);
    let header = u32::try_from(size_of::<RAWINPUTHEADER>()).unwrap_or(u32::MAX);
    // SAFETY: `lparam` of WM_INPUT is the raw input handle; the buffer is a whole RAWINPUT, which fits every mouse packet. Reading does not consume the input, so the game still gets it.
    let read = unsafe {
        GetRawInputData(
            HRAWINPUT(lparam as *mut c_void),
            RID_INPUT,
            Some((&raw mut input).cast()),
            &raw mut size,
            header,
        )
    };
    if read == u32::MAX || input.header.dwType != RIM_TYPEMOUSE.0 {
        return;
    }
    // SAFETY: the header says the packet is a mouse packet, so the mouse arm of the union is the one written.
    let flags = unsafe { input.data.mouse.Anonymous.Anonymous.usButtonFlags };
    for (index, (down, up)) in RAW_BUTTON_FLAGS.into_iter().enumerate() {
        if flags & down != 0 {
            set_mouse_button(index, true);
        }
        if flags & up != 0 {
            set_mouse_button(index, false);
        }
    }
}

/// Returns `true` if `vk` is held down, bypassing the input blocking applied to the game.
///
/// Mouse buttons 2 to 5 also count as held when the window messages say so, see [`MOUSE_BUTTONS`].
pub(crate) fn is_key_down(vk: i32) -> bool {
    if let Some(index) = TRACKED_MOUSE_BUTTONS
        .iter()
        .position(|&button| button == vk)
    {
        if MOUSE_BUTTONS.load(Ordering::Acquire) & (1 << index) != 0 {
            return true;
        }
    }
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

/// Returns `true` while a hotkey is held: its key is down and exactly its modifiers are held.
///
/// Modifiers must match exactly, so `Ctrl+F` does not also fire a plain `F` hotkey and vice versa.
pub(crate) fn is_hotkey_down(hotkey: i32) -> bool {
    let required = |flag: i32| hotkey & flag != 0;
    is_key_down(settings::hotkey_key(hotkey))
        && is_key_down(VK_CONTROL) == required(settings::HOTKEY_CTRL)
        && is_key_down(VK_SHIFT) == required(settings::HOTKEY_SHIFT)
        && is_key_down(VK_MENU) == required(settings::HOTKEY_ALT)
}

/// Returns the modifier flags of the Ctrl, Shift and Alt keys held right now.
pub(crate) fn held_modifiers() -> i32 {
    [
        (VK_CONTROL, settings::HOTKEY_CTRL),
        (VK_SHIFT, settings::HOTKEY_SHIFT),
        (VK_MENU, settings::HOTKEY_ALT),
    ]
    .into_iter()
    .filter(|&(vk, _)| is_key_down(vk))
    .fold(0, |flags, (_, flag)| flags | flag)
}

/// Whether `vk` is a modifier key (Shift, Ctrl, Alt or Windows, generic or left/right), which cannot be a hotkey on its own.
pub(crate) fn is_modifier_key(vk: i32) -> bool {
    matches!(vk, VK_SHIFT..=VK_MENU | VK_LSHIFT..=VK_RMENU | 0x5B | 0x5C)
}

/// Returns a human-readable name of a hotkey, e.g. `~`, `F5` or `Ctrl+Shift+F`.
pub(crate) fn hotkey_name(hotkey: i32) -> String {
    format!(
        "{}{}",
        modifier_prefix(hotkey),
        key_name(settings::hotkey_key(hotkey))
    )
}

/// Returns the modifiers of a hotkey as a `Ctrl+Shift+Alt+` style prefix, in that fixed order.
fn modifier_prefix(hotkey: i32) -> String {
    [
        (settings::HOTKEY_CTRL, "Ctrl+"),
        (settings::HOTKEY_SHIFT, "Shift+"),
        (settings::HOTKEY_ALT, "Alt+"),
    ]
    .into_iter()
    .filter(|&(flag, _)| hotkey & flag != 0)
    .map(|(_, name)| name)
    .collect()
}

/// Returns a human-readable name of a virtual key, e.g. `~` or `F5`.
fn key_name(vk: i32) -> String {
    if let Some(index) = TRACKED_MOUSE_BUTTONS
        .iter()
        .position(|&button| button == vk)
    {
        // The buttons are listed in order: right is mouse 2, middle is mouse 3, the side buttons are 4 and 5.
        return format!("Mouse{}", index + 2);
    }
    let fallback = || format!("VK 0x{vk:02X}");
    let Ok(code) = u32::try_from(vk) else {
        return fallback();
    };

    // SAFETY: MapVirtualKeyW accepts any code and returns 0 for unknown keys.
    let scan = unsafe { MapVirtualKeyW(code, MAPVK_VK_TO_VSC) };
    if scan == 0 {
        return fallback();
    }
    let mut buf = [0u16; 64];
    // GetKeyNameTextW expects the scan code in bits 16..24 of an lParam-style value; scan codes fit in 8 bits.
    let lparam = i32::try_from(scan << 16).unwrap_or(0);
    // SAFETY: `buf` is a valid writable buffer; the function writes at most its length.
    let len = unsafe { GetKeyNameTextW(lparam, &mut buf) };
    match usize::try_from(len) {
        Ok(len) if len > 0 => String::from_utf16_lossy(buf.get(..len).unwrap_or(&[])),
        _ => fallback(),
    }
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
    // `hudhook` reads Ctrl/Shift/Alt through GetKeyState to feed ImGui shortcuts (Ctrl+A/C/V, Shift selection), so its calls keep the real modifier state while the game still sees nothing pressed.
    if BLOCK_GAME_INPUT.load(Ordering::Acquire) && !(is_modifier(vk) && called_from_own_image()) {
        return 0;
    }
    // SAFETY: the detour runs only after installation; the signature matches GetKeyState.
    unsafe { GET_KEY_STATE.original::<KeyStateFn>()(vk) }
}

/// Whether `vk` is a modifier key ImGui tracks: Shift, Ctrl, Alt (generic or left/right) or the menu key.
fn is_modifier(vk: i32) -> bool {
    matches!(vk, VK_SHIFT..=VK_MENU | VK_LSHIFT..=VK_RMENU | VK_APPS)
}

/// Address range of this DLL's image, set by [`install`]; `None` if it could not be determined.
static OWN_IMAGE: OnceLock<Option<Range<usize>>> = OnceLock::new();

/// Finds the address range of the image that contains this function.
fn own_image() -> Option<Range<usize>> {
    let mut module = HMODULE::default();
    // SAFETY: FROM_ADDRESS treats the name argument as an address inside the module; UNCHANGED_REFCOUNT leaves the module's reference count alone.
    unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            PCWSTR(own_image as *const () as *const u16),
            &mut module,
        )
    }
    .ok()?;
    let base = module.0 as usize;
    // SAFETY: a loaded module starts with valid DOS and NT headers, and this DLL is a 64-bit image.
    let size = unsafe {
        let dos = &*(base as *const IMAGE_DOS_HEADER);
        let nt = &*((base + usize::try_from(dos.e_lfanew).ok()?) as *const IMAGE_NT_HEADERS64);
        nt.OptionalHeader.SizeOfImage
    };
    Some(base..base + usize::try_from(size).ok()?)
}

/// Whether the code that called the current key state detour belongs to this DLL (`hudhook` or the menu).
///
/// MinHook enters a detour with a jump, so the detour's return address points into the caller of the hooked export.
/// Frame 0 of the capture lies in this function and frame 1 in the detour, so skipping two frames leaves the detour's return address. Both functions must stay real frames, hence `inline(never)` here.
#[inline(never)]
fn called_from_own_image() -> bool {
    let Some(Some(image)) = OWN_IMAGE.get() else {
        return false;
    };
    let mut frames = [std::ptr::null_mut(); 1];
    // SAFETY: the buffer is valid for one frame; the function only walks the current thread's stack.
    let captured = unsafe { RtlCaptureStackBackTrace(2, &mut frames, None) };
    captured == 1 && image.contains(&(frames[0] as usize))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modifier_prefix_lists_flags_in_order() {
        assert_eq!(modifier_prefix(0x46), "");
        let all = 0x46 | settings::HOTKEY_ALT | settings::HOTKEY_SHIFT | settings::HOTKEY_CTRL;
        assert_eq!(modifier_prefix(all), "Ctrl+Shift+Alt+");
        assert_eq!(modifier_prefix(0x46 | settings::HOTKEY_ALT), "Alt+");
    }

    #[test]
    fn mouse_buttons_follow_window_messages() {
        MOUSE_BUTTONS.store(0, Ordering::Release);
        track_mouse_message(WM_XBUTTONDOWN, 2 << 16, 0);
        assert_eq!(MOUSE_BUTTONS.load(Ordering::Acquire), 0b1000);
        track_mouse_message(WM_RBUTTONDOWN, 0, 0);
        track_mouse_message(WM_XBUTTONDOWN, 1 << 16, 0);
        assert_eq!(MOUSE_BUTTONS.load(Ordering::Acquire), 0b1101);
        track_mouse_message(WM_XBUTTONUP, 2 << 16, 0);
        assert_eq!(MOUSE_BUTTONS.load(Ordering::Acquire), 0b0101);
        track_mouse_message(WM_KILLFOCUS, 0, 0);
        assert_eq!(MOUSE_BUTTONS.load(Ordering::Acquire), 0);
    }
}
