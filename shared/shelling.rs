//! Shared CCU shelling cross-DLL ABI table (`hf_ccu_shelling_v2`) and preview record.
//!
//! `ccu` exports this table from a process-lifetime static; `aces` resolves it lazily and
//! validates `abi_version` and `struct_size` through raw scalar reads before reading any
//! function pointer. `ShellingPreview` carries the same header from the caller: `aces` sets
//! `abi_version`/`struct_size` before calling `preview`, and `ccu` verifies them and checks
//! writable storage before writing one record. Both sides compile the exact same types from
//! this module instead of hand-mirroring struct definitions.

use std::mem::{offset_of, size_of};

/// ABI version for the headered `hf_ccu_shelling_v2` table and `ShellingPreview`.
pub const SHELLING_ABI_VERSION: u32 = 2;

pub type PreviewFn = unsafe extern "C" fn(f32, u32, *mut ShellingPreview) -> u8;
pub type StartFn = unsafe extern "C" fn(*const usize, usize, u32, f32, u64, f32, f32) -> u8;

/// Result of the Shipworks firing preview. Plain C data; callers initialize `abi_version` and
/// `struct_size` (to `size_of::<ShellingPreview>() as u32`) before passing it to `preview`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct ShellingPreview {
    pub abi_version: u32,
    pub struct_size: u32,
    pub status: u8,
    pub reserved: [u8; 3],
    pub distance_km: f32,
    pub range_km: f32,
    pub first_impact_minutes: f32,
    pub expected_hits: f64,
    pub any_hit_percent: f64,
}

impl ShellingPreview {
    pub const EMPTY: Self = Self {
        abi_version: SHELLING_ABI_VERSION,
        struct_size: size_of::<Self>() as u32,
        status: 0,
        reserved: [0; 3],
        distance_km: 0.0,
        range_km: 0.0,
        first_impact_minutes: 0.0,
        expected_hits: 0.0,
        any_hit_percent: 0.0,
    };
}

/// Versioned cross-mod entry points returned by `hf_ccu_shelling_v2` (null while CCU is disabled).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct ShellingApi {
    pub abi_version: u32,
    pub struct_size: u32,
    pub preview: PreviewFn,
    pub start: StartFn,
}

const _: () = {
    assert!(size_of::<ShellingPreview>() == 40);
    assert!(offset_of!(ShellingPreview, abi_version) == 0);
    assert!(offset_of!(ShellingPreview, struct_size) == 4);
    assert!(offset_of!(ShellingPreview, status) == 8);
    assert!(offset_of!(ShellingPreview, distance_km) == 12);
    assert!(offset_of!(ShellingPreview, range_km) == 16);
    assert!(offset_of!(ShellingPreview, first_impact_minutes) == 20);
    assert!(offset_of!(ShellingPreview, expected_hits) == 24);
    assert!(offset_of!(ShellingPreview, any_hit_percent) == 32);
    assert!(size_of::<ShellingApi>() == 24);
    assert!(offset_of!(ShellingApi, abi_version) == 0);
    assert!(offset_of!(ShellingApi, struct_size) == 4);
    assert!(offset_of!(ShellingApi, preview) == 8);
    assert!(offset_of!(ShellingApi, start) == 16);
};
