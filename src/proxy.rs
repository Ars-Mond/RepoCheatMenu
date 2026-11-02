//! `version.dll` proxy exports.
//!
//! The game imports `version.dll`; Windows finds this DLL in the game directory first, which loads the mod without an injector.
//! Every export forwards to the real `version.dll` from the system directory, resolved lazily on first use.

use std::ffi::{CStr, c_void};
use std::sync::OnceLock;

use hudhook::windows::Win32::Foundation::HMODULE;
use hudhook::windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use hudhook::windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use hudhook::windows::core::{PCSTR, PCWSTR};

/// Handle of the system `version.dll`, stored as an integer so it can live in a `static`.
static SYSTEM_VERSION_DLL: OnceLock<usize> = OnceLock::new();

fn system_module() -> Option<HMODULE> {
    let handle = *SYSTEM_VERSION_DLL.get_or_init(|| {
        let mut buf = [0u16; 260];
        // SAFETY: `buf` is a valid writable buffer; the function returns the number of characters written.
        let len = unsafe { GetSystemDirectoryW(Some(&mut buf)) } as usize;
        let Some(dir) = buf.get(..len).filter(|d| !d.is_empty()) else {
            return 0;
        };
        let mut path: Vec<u16> = dir.to_vec();
        path.extend("\\version.dll".encode_utf16());
        path.push(0);
        // SAFETY: `path` is a NUL-terminated wide string; loading a system DLL by absolute path cannot pick up this proxy again.
        unsafe { LoadLibraryW(PCWSTR(path.as_ptr())) }.map_or(0, |m| m.0 as usize)
    });
    (handle != 0).then_some(HMODULE(handle as *mut c_void))
}

/// Returns the address of export `name` in the system `version.dll`, or `None` if it cannot be loaded.
fn resolve(name: &CStr) -> Option<usize> {
    let module = system_module()?;
    // SAFETY: `module` is a loaded module and `name` is NUL-terminated.
    unsafe { GetProcAddress(module, PCSTR(name.as_ptr().cast())) }.map(|f| f as usize)
}

/// Defines forwarding exports. When the real function cannot be resolved, the export returns 0 (`FALSE`), which the WinAPI treats as failure.
macro_rules! forward {
    ($( fn $name:ident($($arg:ident: $ty:ty),* $(,)?) -> $ret:ty; )*) => {$(
        #[doc = concat!("Forwards to `", stringify!($name), "` of the system `version.dll`.")]
        ///
        /// # Safety
        ///
        /// Same contract as the WinAPI function of the same name.
        #[unsafe(no_mangle)]
        pub unsafe extern "system" fn $name($($arg: $ty),*) -> $ret {
            static REAL: OnceLock<Option<usize>> = OnceLock::new();
            let name = const {
                match CStr::from_bytes_with_nul(concat!(stringify!($name), "\0").as_bytes()) {
                    Ok(name) => name,
                    Err(_) => panic!("export names contain no interior NUL"),
                }
            };
            let Some(addr) = *REAL.get_or_init(|| resolve(name)) else {
                return 0;
            };
            // SAFETY: `addr` is the export of the same name, whose signature this function replicates.
            let real = unsafe { std::mem::transmute::<usize, unsafe extern "system" fn($($ty),*) -> $ret>(addr) };
            // SAFETY: the caller upholds the WinAPI contract, which is forwarded unchanged.
            unsafe { real($($arg),*) }
        }
    )*};
}

type Pv = *mut c_void;
type Pcv = *const c_void;
type Pcstr = *const u8;
type Pstr = *mut u8;
type Pcwstr = *const u16;
type Pwstr = *mut u16;

forward! {
    fn GetFileVersionInfoA(file: Pcstr, handle: u32, len: u32, data: Pv) -> i32;
    fn GetFileVersionInfoByHandle(flags: u32, file: Pv, data: *mut Pv, len: *mut u32) -> i32;
    fn GetFileVersionInfoExA(flags: u32, file: Pcstr, handle: u32, len: u32, data: Pv) -> i32;
    fn GetFileVersionInfoExW(flags: u32, file: Pcwstr, handle: u32, len: u32, data: Pv) -> i32;
    fn GetFileVersionInfoSizeA(file: Pcstr, handle: *mut u32) -> u32;
    fn GetFileVersionInfoSizeExA(flags: u32, file: Pcstr, handle: *mut u32) -> u32;
    fn GetFileVersionInfoSizeExW(flags: u32, file: Pcwstr, handle: *mut u32) -> u32;
    fn GetFileVersionInfoSizeW(file: Pcwstr, handle: *mut u32) -> u32;
    fn GetFileVersionInfoW(file: Pcwstr, handle: u32, len: u32, data: Pv) -> i32;
    fn VerFindFileA(flags: u32, file: Pcstr, win_dir: Pcstr, app_dir: Pcstr, cur_dir: Pstr, cur_len: *mut u32, dest_dir: Pstr, dest_len: *mut u32) -> u32;
    fn VerFindFileW(flags: u32, file: Pcwstr, win_dir: Pcwstr, app_dir: Pcwstr, cur_dir: Pwstr, cur_len: *mut u32, dest_dir: Pwstr, dest_len: *mut u32) -> u32;
    fn VerInstallFileA(flags: u32, src_file: Pcstr, dest_file: Pcstr, src_dir: Pcstr, dest_dir: Pcstr, cur_dir: Pcstr, tmp_file: Pstr, tmp_len: *mut u32) -> u32;
    fn VerInstallFileW(flags: u32, src_file: Pcwstr, dest_file: Pcwstr, src_dir: Pcwstr, dest_dir: Pcwstr, cur_dir: Pcwstr, tmp_file: Pwstr, tmp_len: *mut u32) -> u32;
    fn VerLanguageNameA(lang: u32, buf: Pstr, len: u32) -> u32;
    fn VerLanguageNameW(lang: u32, buf: Pwstr, len: u32) -> u32;
    fn VerQueryValueA(block: Pcv, sub_block: Pcstr, buf: *mut Pv, len: *mut u32) -> i32;
    fn VerQueryValueW(block: Pcv, sub_block: Pcwstr, buf: *mut Pv, len: *mut u32) -> i32;
}
