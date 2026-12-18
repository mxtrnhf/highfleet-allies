use std::{
    ffi::{c_char, CStr},
    io::{ErrorKind, Write},
    mem::{size_of, size_of_val},
    sync::atomic::{AtomicBool, Ordering},
};

use windows_sys::Win32::{
    Foundation::HMODULE,
    System::{
        LibraryLoader::{GetModuleHandleA, GetProcAddress},
        ProcessStatus::K32EnumProcessModules,
        Threading::GetCurrentProcess,
    },
};

static SUPPORTED: AtomicBool = AtomicBool::new(false);

/// Accept the Modloader game version for this DLL.
///
/// # Safety
/// `version` points to a NUL-terminated loader string for this call.
pub unsafe fn version(version: *const c_char) -> bool {
    let supported = !version.is_null() && CStr::from_ptr(version).to_bytes() == b"Steam 1.163";
    SUPPORTED.store(supported, Ordering::Relaxed);
    supported
}

pub fn check_game() -> Result<(), String> {
    if !SUPPORTED.load(Ordering::Relaxed) {
        return Err("requires HighFleet Steam 1.163".into());
    }
    // SAFETY: Null asks Windows for the current executable's handle.
    if unsafe { GetModuleHandleA(std::ptr::null()) } as usize != crate::native::IMAGE_BASE {
        return Err("unexpected executable image base".into());
    }
    Ok(())
}

/// Locate a versioned export in any loaded module. The caller controls retry timing;
/// this probes every module once and returns the first matching address.
///
/// # Safety
/// Call on the game thread after Modloader has initialized the participating DLLs.
/// The returned address is borrowed from a loaded module and must remain unpublished
/// if that module can unload.
pub unsafe fn find_export(name: &CStr) -> Option<usize> {
    find_exports(name).into_iter().next()
}

/// Locate every loaded module exporting `name`.
///
/// # Safety
/// Same contract as [`find_export`]. Returned addresses stay borrowed from loaded modules.
pub unsafe fn find_exports(name: &CStr) -> Vec<usize> {
    let mut modules: Vec<HMODULE> = vec![std::ptr::null_mut(); 256];
    let mut needed = 0;
    loop {
        let bytes = size_of_val(modules.as_slice()) as u32;
        if K32EnumProcessModules(
            GetCurrentProcess(),
            modules.as_mut_ptr(),
            bytes,
            &mut needed,
        ) == 0
        {
            return Vec::new();
        }
        if needed <= bytes {
            modules.truncate(needed as usize / size_of::<HMODULE>());
            break;
        }
        let count = needed as usize / size_of::<HMODULE>();
        if count > 4096 {
            return Vec::new();
        }
        modules.resize(count, std::ptr::null_mut());
    }
    modules
        .into_iter()
        .filter_map(|module| {
            GetProcAddress(module, name.as_ptr().cast()).map(|address| address as usize)
        })
        .collect()
}

/// Read the JSON config, creating a default file on the first launch.
pub fn config<T>(path: &str) -> Result<T, String>
where
    T: Default + serde::Serialize + serde::de::DeserializeOwned,
{
    let result = match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| e.to_string()),
        Err(error) if error.kind() == ErrorKind::NotFound => {
            let defaults = T::default();
            // Preserve a config created between the read and the create attempt.
            let bytes = serde_json::to_vec_pretty(&defaults).map_err(|e| e.to_string())?;
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(path)
            {
                Ok(mut file) => file
                    .write_all(&bytes)
                    .and_then(|()| file.write_all(b"\n"))
                    .map(|()| defaults)
                    .map_err(|e| e.to_string()),
                Err(error) => Err(error.to_string()),
            }
        }
        Err(error) => Err(error.to_string()),
    };
    result.map_err(|error| format!("{path}: {error}"))
}
