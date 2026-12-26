//! Loading a shared library by its absolute path, so that no search order of the system chooses
//! which file it is.

use std::path::Path;

use crate::abi::InitFn;

const INIT: &std::ffi::CStr = c"tern_plugin_init";

/// The `tern_plugin_init` of the library in the file. The library is not unloaded.
///
/// # Safety
///
/// Loading runs code of the file: see [`crate::load`].
#[cfg(unix)]
pub unsafe fn init_of(path: &Path) -> Result<InitFn, String> {
    use std::ffi::{CStr, CString};
    use std::os::unix::ffi::OsStrExt;

    let bytes = path.as_os_str().as_bytes();
    // The loader reads `$ORIGIN`, `$LIB` and `$PLATFORM` in the path it is given, and would load
    // another file than the one that was allowed.
    if bytes.contains(&b'$') {
        return Err("a plugin is not loaded from a path with a $ in it".to_string());
    }
    let name = CString::new(bytes).map_err(|_| "the path has a 0 byte".to_string())?;
    let said = || {
        // SAFETY: `dlerror` gives null or a text that lasts until the next call of the loader
        // on this thread.
        let text = unsafe { libc::dlerror() };
        if text.is_null() {
            "it cannot be loaded".to_string()
        } else {
            // SAFETY: not null, and a C string.
            unsafe { CStr::from_ptr(text) }
                .to_string_lossy()
                .into_owned()
        }
    };
    // Every symbol at once: one that is missing is an error here and not an end of the program
    // later. Local: a plugin does not give names to another.
    // SAFETY: a C string, and flags of the function. The path has a `/`, so nothing is searched.
    let library = unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
    if library.is_null() {
        return Err(said());
    }
    // SAFETY: an open library and a C string.
    let symbol = unsafe { libc::dlsym(library, INIT.as_ptr()) };
    if symbol.is_null() {
        return Err("it has no function tern_plugin_init: it is not a plugin of tern".to_string());
    }
    // SAFETY: the function of that name has this signature, by the interface.
    Ok(unsafe { std::mem::transmute::<*mut libc::c_void, InitFn>(symbol) })
}

/// The `tern_plugin_init` of the library in the file. The library is not unloaded.
///
/// # Safety
///
/// Loading runs code of the file: see [`crate::load`].
#[cfg(windows)]
pub unsafe fn init_of(path: &Path) -> Result<InitFn, String> {
    use std::os::windows::ffi::OsStrExt;

    use windows_sys::Win32::System::LibraryLoader::{
        GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
    };

    let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    if wide.contains(&0) {
        return Err("the path has a 0 byte".to_string());
    }
    wide.push(0);
    // What the library needs besides is looked for in the folder of Windows only: not beside it,
    // beside `tern`, in the current folder or on PATH.
    // SAFETY: a string that ends in 0, no file handle, and a flag of the function.
    let library = unsafe {
        LoadLibraryExW(
            wide.as_ptr(),
            std::ptr::null_mut(),
            LOAD_LIBRARY_SEARCH_SYSTEM32,
        )
    };
    if library.is_null() {
        return Err(std::io::Error::last_os_error().to_string());
    }
    // SAFETY: a loaded library and a C string.
    let symbol = unsafe { GetProcAddress(library, INIT.as_ptr().cast()) };
    let Some(symbol) = symbol else {
        return Err("it has no function tern_plugin_init: it is not a plugin of tern".to_string());
    };
    // SAFETY: the function of that name has this signature, by the interface.
    Ok(unsafe { std::mem::transmute::<unsafe extern "system" fn() -> isize, InitFn>(symbol) })
}
