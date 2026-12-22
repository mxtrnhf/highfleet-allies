//! Page-checked memory helpers and `EscadraString` access for Steam 1.163.
//!
//! Game-owned strings and objects are borrowed memory: nothing here frees them, drops them, or
//! wraps them in owning Rust types. Every raw read validates readability and every raw write
//! validates writability across the full byte span via `VirtualQuery` before touching memory.

use std::ffi::{c_char, c_void};
use std::mem::size_of;

use windows_sys::Win32::System::Memory::{
    VirtualQuery, MEMORY_BASIC_INFORMATION, MEM_COMMIT, PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE,
    PAGE_EXECUTE_WRITECOPY, PAGE_GUARD, PAGE_NOACCESS, PAGE_READONLY, PAGE_READWRITE,
    PAGE_WRITECOPY,
};

const PAGE_SIZE: usize = 4096;
const PAGE_WRITABLE: u32 =
    PAGE_READWRITE | PAGE_WRITECOPY | PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY;
const PAGE_READABLE: u32 = PAGE_READONLY
    | PAGE_READWRITE
    | PAGE_WRITECOPY
    | PAGE_EXECUTE_READ
    | PAGE_EXECUTE_READWRITE
    | PAGE_EXECUTE_WRITECOPY;

const GAME_STRING_LENGTH_OFFSET: usize = 0x10;
const GAME_STRING_CAPACITY_OFFSET: usize = 0x18;
const MAX_GAME_STRING_BYTES: usize = 4096;
const COPY_STRING_RVA: usize = 0x0000_56e0;

/// One game-owned `EscadraString` layout: `{ char buf[16]; u64 length; u64 maxLength }`.
/// Stack instances with `inline` storage are only passed to native functions that consume
/// an owning string constructed through `write_game_string` (`CopyString`).
#[repr(C)]
pub struct GameString {
    pub inline: [u8; 16],
    pub length: u64,
    pub max_length: u64,
}

impl GameString {
    pub fn empty() -> Self {
        Self {
            inline: [0; 16],
            length: 0,
            max_length: 0xf,
        }
    }
}

/// A borrowed, pointer-backed `EscadraString`: `max_length > 0xf` makes the game read `buf`
/// as a pointer to `length` bytes without owning or freeing them.
#[repr(C)]
pub struct BorrowedRow {
    pub data: *const u8,
    pub reserved: u64,
    pub length: u64,
    pub max_length: u64,
}

/// # Safety
/// `address` may be any integer address; `VirtualQuery` itself is safe for arbitrary addresses.
pub unsafe fn page_query(address: usize) -> Option<MEMORY_BASIC_INFORMATION> {
    let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    if unsafe {
        VirtualQuery(
            address as *const c_void,
            &mut info,
            size_of::<MEMORY_BASIC_INFORMATION>(),
        )
    } == 0
    {
        return None;
    }
    Some(info)
}

/// # Safety
/// Pure query; safe to call for any address/length. Returns false for null/low pages, wrap
/// around, uncommitted pages, guard/no-access pages, and non-readable protections.
pub unsafe fn readable_span(address: usize, bytes: usize) -> bool {
    if address < 0x1_0000 {
        return false;
    }
    if bytes == 0 {
        return true;
    }
    let Some(end) = address.checked_add(bytes) else {
        return false;
    };
    let mut cursor = address;
    while cursor < end {
        let Some(info) = (unsafe { page_query(cursor) }) else {
            return false;
        };
        if info.State != MEM_COMMIT
            || info.Protect & (PAGE_NOACCESS | PAGE_GUARD) != 0
            || info.Protect & PAGE_READABLE == 0
        {
            return false;
        }
        let Some(next_page) = (cursor / PAGE_SIZE + 1).checked_mul(PAGE_SIZE) else {
            return false;
        };
        cursor = next_page;
    }
    true
}

/// # Safety
/// Pure query; same contract as `readable_span`, requiring writable page protections.
pub unsafe fn writable_span(address: usize, bytes: usize) -> bool {
    if address < 0x1_0000 {
        return false;
    }
    if bytes == 0 {
        return true;
    }
    let Some(end) = address.checked_add(bytes) else {
        return false;
    };
    let mut cursor = address;
    while cursor < end {
        let Some(info) = (unsafe { page_query(cursor) }) else {
            return false;
        };
        if info.State != MEM_COMMIT
            || info.Protect & (PAGE_NOACCESS | PAGE_GUARD) != 0
            || info.Protect & PAGE_WRITABLE == 0
        {
            return false;
        }
        let Some(next_page) = (cursor / PAGE_SIZE + 1).checked_mul(PAGE_SIZE) else {
            return false;
        };
        cursor = next_page;
    }
    true
}

/// Reads a NUL-terminated string from an external caller with bounded, page-checked access.
/// Never dereferences beyond `max_bytes` and never crosses an unreadable page.
///
/// # Safety
/// `ptr` is an arbitrary raw pointer from a caller; validated via `VirtualQuery` before reads.
pub unsafe fn read_cstr_bounded(ptr: *const c_char, max_bytes: usize) -> Option<Vec<u8>> {
    if ptr.is_null() || max_bytes == 0 {
        return None;
    }
    let address = ptr as usize;
    let mut out = Vec::with_capacity(32);
    for index in 0..max_bytes {
        let cursor = address.checked_add(index)?;
        // Step one byte at a time; validate once per page (and at the starting address).
        if (index == 0 || cursor % PAGE_SIZE == 0) && !unsafe { readable_span(cursor, 1) } {
            return None;
        }
        // SAFETY: this byte's page was validated above and we are within the same page.
        let byte = unsafe { (cursor as *const u8).read_volatile() };
        if byte == 0 {
            return Some(out);
        }
        out.push(byte);
    }
    None
}

/// Reads a borrowed game `EscadraString` into Rust-owned bytes (plain `Vec<u8>`, not a
/// `GameString` copy — never drops native string memory).
///
/// # Safety
/// Reads only page-validated spans; `address` is an arbitrary pointer checked before reading.
pub unsafe fn read_game_string(address: usize) -> Option<Vec<u8>> {
    if address == 0 || !unsafe { readable_span(address, 0x20) } {
        return None;
    }
    // SAFETY: 0x20-byte string header span validated above.
    let length =
        unsafe { ((address + GAME_STRING_LENGTH_OFFSET) as *const u64).read_unaligned() } as usize;
    let capacity =
        unsafe { ((address + GAME_STRING_CAPACITY_OFFSET) as *const u64).read_unaligned() }
            as usize;
    if length > MAX_GAME_STRING_BYTES {
        return None;
    }
    let data = if capacity > 0xf {
        // SAFETY: header span validated; heap pointer read at offset 0.
        let pointer = unsafe { (address as *const usize).read_unaligned() };
        if length > 0 && !unsafe { readable_span(pointer, length) } {
            return None;
        }
        pointer
    } else {
        address
    };
    if length == 0 {
        return Some(Vec::new());
    }
    if !unsafe { readable_span(data, length) } {
        return None;
    }
    // SAFETY: `length` bytes at `data` were validated readable above; copied to Rust-owned Vec.
    Some(unsafe { std::slice::from_raw_parts(data as *const u8, length).to_vec() })
}

/// Assigns bytes into an existing game string via the game's own `CopyString` (`0x1400056e0`),
/// which allocates through the game allocator and releases any previous buffer. Never call
/// on a `BorrowedRow` or other non-owned string layout.
///
/// # Safety
/// `destination` must point to a valid game-constructed `EscadraString` (either a live game
/// global string or a stack `GameString::empty()`), called on the game thread.
pub unsafe fn write_game_string(base: usize, destination: usize, bytes: &[u8]) -> bool {
    if !unsafe { readable_span(destination, 0x20) } || !unsafe { writable_span(destination, 0x20) }
    {
        return false;
    }
    // SAFETY: verified 1.163 `CopyString` signature `(EscadraString*, const u8*, size_t)`.
    let copy_string: unsafe extern "C" fn(usize, *const u8, usize) -> usize =
        unsafe { std::mem::transmute(base + COPY_STRING_RVA) };
    unsafe {
        copy_string(destination, bytes.as_ptr(), bytes.len());
    }
    true
}

/// # Safety
/// Returns `Some` only when `[address, address + 8)` is readable.
pub unsafe fn read_usize_at(address: usize) -> Option<usize> {
    unsafe { readable_span(address, size_of::<usize>()) }
        .then(|| unsafe { (address as *const usize).read_unaligned() })
}

/// # Safety
/// Returns `Some` only when `[address, address + 4)` is readable.
pub unsafe fn read_u32_at(address: usize) -> Option<u32> {
    unsafe { readable_span(address, size_of::<u32>()) }
        .then(|| unsafe { (address as *const u32).read_unaligned() })
}

/// # Safety
/// Returns `Some` only when `[address, address + 4)` is readable.
pub unsafe fn read_i32_at(address: usize) -> Option<i32> {
    unsafe { readable_span(address, size_of::<i32>()) }
        .then(|| unsafe { (address as *const i32).read_unaligned() })
}

/// # Safety
/// Returns `Some` only when `[address, address + 8)` is readable.
pub unsafe fn read_i64_at(address: usize) -> Option<i64> {
    unsafe { readable_span(address, size_of::<i64>()) }
        .then(|| unsafe { (address as *const i64).read_unaligned() })
}

/// # Safety
/// Returns `Some` only when `[address, address + 4)` is readable.
pub unsafe fn read_f32_at(address: usize) -> Option<f32> {
    unsafe { readable_span(address, size_of::<f32>()) }
        .then(|| unsafe { (address as *const f32).read_unaligned() })
}

/// # Safety
/// Returns `Some` only when `address` is readable.
pub unsafe fn read_u8_at(address: usize) -> Option<u8> {
    unsafe { readable_span(address, 1) }.then(|| unsafe { (address as *const u8).read_volatile() })
}

/// # Safety
/// Writes only if `[address, address + 4)` is writable. Returns whether the write happened.
pub unsafe fn write_f32_at(address: usize, value: f32) -> bool {
    if !unsafe { writable_span(address, size_of::<f32>()) } {
        return false;
    }
    unsafe { (address as *mut f32).write_volatile(value) };
    true
}

/// # Safety
/// Writes only if `[address, address + 4)` is writable. Returns whether the write happened.
pub unsafe fn write_i32_at(address: usize, value: i32) -> bool {
    if !unsafe { writable_span(address, size_of::<i32>()) } {
        return false;
    }
    unsafe { (address as *mut i32).write_volatile(value) };
    true
}

/// # Safety
/// Writes only if `address` is writable. Returns whether the write happened.
pub unsafe fn write_u8_at(address: usize, value: u8) -> bool {
    if !unsafe { writable_span(address, 1) } {
        return false;
    }
    unsafe { (address as *mut u8).write_volatile(value) };
    true
}
