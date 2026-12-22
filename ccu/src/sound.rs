//! Campaign shelling and tactical barrage sounds.

use crate::memory::{rd, readable_span};
use crate::native_sound::{
    localized_radio_name, play_sfx, play_sfx_silent, play_sfx_silent_with_status,
};
use crate::shelling::Depth;
use crate::standalone;
use crate::time::pick;
use std::ffi::CStr;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::OnceLock;

/// Strategic shelling barrage, separate from radio chatter so it can be silenced alone.
static SHELLING_SOUNDS: AtomicBool = AtomicBool::new(false);
/// Volume multiplier for the active enemy-radio voice line; zero cuts it off.
static VOICE_ALERT_STATUS: AtomicU32 = AtomicU32::new(1.0f32.to_bits());
/// Light artillery ducking while a radio voice line is playing.
static ARTILLERY_DUCK: AtomicU32 = AtomicU32::new(1.0f32.to_bits());
const VOICE_DUCK_GAIN: f32 = 0.70;

fn artillery_volume(volume: f32) -> f32 {
    volume * f32::from_bits(ARTILLERY_DUCK.load(Ordering::Relaxed))
}

/// Lightly lowers or restores the artillery/explosion mix around a voice line.
pub(crate) fn set_voice_ducking(ducking: bool) {
    let gain = if ducking { VOICE_DUCK_GAIN } else { 1.0 };
    ARTILLERY_DUCK.store(gain.to_bits(), Ordering::Relaxed);
}

/// The four stock `Media/Snd/shell_out_big_far_*` samples.
const SND_SHELL: [&[u8]; 4] = [
    b"shell_out_big_far_01\0",
    b"shell_out_big_far_02\0",
    b"shell_out_big_far_03\0",
    b"shell_out_big_far_04\0",
];
/// One heavy report that opens every barrage before the per-barrel volley.
const SND_SHELL_LOUD: &[u8] = b"shell_out_big_far_01\0";
/// Far 37 mm shell-out samples for native C-RAM fire.
const SND_CIWS_FAR: [&[u8]; 3] = [
    b"shell_out_small_far_01\0",
    b"shell_out_small_far_02\0",
    b"shell_out_small_far_03\0",
];
/// Incoming whistle variants and their lengths in seconds. The loose files live
/// below the game folder; passing the path needs no vanilla `sound.res` edit
/// (see `hf_notes/docs/sound.md`).
const SND_INCOMING_WHISTLES: [(&[u8], f64); 4] = [
    (b"Media\\Snd\\ARTILLERY\\incoming_whistle_1.ogg\0", 3.44),
    (b"Media\\Snd\\ARTILLERY\\incoming_whistle_2.ogg\0", 1.70),
    (b"Media\\Snd\\ARTILLERY\\incoming_whistle_3.ogg\0", 1.88),
    (b"Media\\Snd\\ARTILLERY\\incoming_whistle_4.ogg\0", 1.71),
];
pub(crate) const INCOMING_WHISTLE_VARIANTS: usize = SND_INCOMING_WHISTLES.len();
/// The single stock `Media/Snd/voice_alert_04.ogg` line, played by loose file path.
const SND_VOICE_ALERT: &[u8] = b"Media\\Snd\\voice_alert_04.ogg\0";
/// Calm crowd ambience for the pre-strike lead-in, played from a random excerpt.
const SND_CROWD_CALM: &[u8] = b"Media\\Snd\\crowd_calm_01.wav\0";
const CROWD_CALM_VOLUME: f32 = 70.0;
const CROWD_CALM_MARGIN_SECONDS: f64 = 0.35;
static CROWD_CALM_STATUS: AtomicU32 = AtomicU32::new(1.0f32.to_bits());
static CROWD_CALM_HANDLE: AtomicU32 = AtomicU32::new(0);
static BASS_STOP: OnceLock<Option<usize>> = OnceLock::new();
static BASS_GET_LENGTH: OnceLock<Option<usize>> = OnceLock::new();
static BASS_SECONDS_TO_BYTES: OnceLock<Option<usize>> = OnceLock::new();
static BASS_SET_POSITION: OnceLock<Option<usize>> = OnceLock::new();
/// Native `Sound` audio container table, per-channel slot counts, and record fields.
const SOUND_AUDIO_TABLE: usize = 0x1_47fc_7660;
const SOUND_CHANNEL_COUNTS: usize = 0x1_403c_2cc0;
const SOUND_CHANNEL_KINDS: usize = 13;
const SOUND_CHANNEL_LIMIT: usize = 4096;
const SOUND_HANDLE_OFFSET: usize = 0x2c;
const SOUND_FADE_VOLUME_OFFSET: usize = 0x88;
/// Enemy radio traffic sits under the barrage: quiet and slightly dark-pitched
/// so it reads as a distant transmission.
const VOICE_ALERT_VOLUME_BASE: f32 = 32.0;
const VOICE_ALERT_VOLUME_RANGE: f32 = 8.0;
const VOICE_ALERT_PITCH_BASE: f32 = 0.89;
const VOICE_ALERT_PITCH_RANGE: f32 = 0.05;
const SND_SHELL_RUMBLE: [&[u8]; 4] = [
    b"explosion_big_far_01\0",
    b"explosion_big_far_02\0",
    b"explosion_big_far_03\0",
    b"explosion_big_far_04\0",
];
const SND_SHELL_WINDUP: &[u8] = b"gunfire_servo\0";
const SND_SHELL_RADIO_FIRE: [&[u8]; 4] = [
    b"radio_go1_01\0",
    b"radio_go2_01\0",
    b"radio_go3_01\0",
    b"radio_go4_01\0",
];
const SND_INTERCOM_OUT: &[u8] = b"intercom_out\0";
const SHELL_VOLUME: f32 = 56.0;
const SHELL_LOUD_VOLUME: f32 = 104.0;
const SHELL_WINDUP_VOLUME: f32 = 52.0;
pub(crate) const WARNING_WHISTLE_VOLUME: f32 = 62.0;
const SND_RAID_WIND: &[u8] = b"wind_02\0";
const RAID_WIND_VOLUME: f32 = 30.0;
// Bass-heavy stock palette for the tactical barrage. The old small/medium-far
// samples read thin at the replay's camera distance, so misses and hull hits now
// both use the big-far family and a lowered pitch.
const SND_RAID_DISTANT: [&[u8]; 4] = [
    b"explosion_big_far_01\0",
    b"explosion_big_far_02\0",
    b"explosion_big_far_03\0",
    b"explosion_big_far_04\0",
];
const SND_RAID_CRACK: [&[u8]; 4] = [
    b"explosion_med_far_01\0",
    b"explosion_med_far_02\0",
    b"explosion_med_far_03\0",
    b"explosion_med_far_04\0",
];
/// Thin, distant samples for background rounds.
const SND_RAID_FAR: [&[u8]; 4] = [
    b"explosion_small_far_01\0",
    b"explosion_small_far_02\0",
    b"explosion_small_far_03\0",
    b"explosion_small_far_04\0",
];
const SND_RAID_METAL: [&[u8]; 2] = [b"metall_hit_01\0", b"metall_hit_02\0"];
// These stock WAVs contain flat-topped transients at the start. Use the clipped
// source rather than clipping the master mix or stacking another sound on every hit.
const SND_RAID_CLIPPED: [&[u8]; 2] = [b"explosion_big_01\0", b"explosion_big_04\0"];

/// Enables or disables the shelling barrage report.
pub(crate) fn configure_shelling(enabled: bool) {
    SHELLING_SOUNDS.store(enabled, Ordering::Relaxed);
}

/// The single rangefinding round that opens a barrage the moment FIRE is pressed, before the
/// servo wind-up and the crew acknowledgement.
pub(crate) unsafe fn shelling_ranging_shot(weight: u32) {
    if SHELLING_SOUNDS.load(Ordering::Relaxed) {
        let volume = SHELL_VOLUME + 12.0 * (weight.min(48) as f32 / 48.0);
        play_sfx(
            SND_SHELL[pick(SND_SHELL.len())],
            artillery_volume(volume),
            "shelling rangefinding round",
        );
    }
}

/// Plays a radio sound by its `sound.res` name, in the player's language.
unsafe fn play_radio(name: &[u8], what: &str) {
    if !SHELLING_SOUNDS.load(Ordering::Relaxed) {
        return;
    }
    let localized = localized_radio_name(name);
    play_sfx(&localized, 60.0, what);
}

/// Play heavy turret servo wind-up as cannons slew into firing elevation.
pub(crate) unsafe fn shelling_windup() {
    if SHELLING_SOUNDS.load(Ordering::Relaxed) {
        let result = play_sfx_silent(SND_SHELL_WINDUP, SHELL_WINDUP_VOLUME, 0.96);
        log::info!("CCU sound (shelling wind-up) gunfire_servo -> {result}");
    }
}

/// One heavy report that always opens the barrage, before the 1.5 s pause and
/// the per-barrel volley.
pub(crate) unsafe fn shelling_loud_shot(weight: u32) {
    if SHELLING_SOUNDS.load(Ordering::Relaxed) {
        let volume = SHELL_LOUD_VOLUME + 10.0 * (weight.min(48) as f32 / 48.0);
        play_sfx(
            SND_SHELL_LOUD,
            artillery_volume(volume),
            "shelling opening report",
        );
    }
}

/// Play one randomly selected distant shot for one barrel in the opening salvo.
pub(crate) unsafe fn shelling_opening_shot(weight: u32) {
    if SHELLING_SOUNDS.load(Ordering::Relaxed) {
        let volume = SHELL_VOLUME + 12.0 * (weight.min(48) as f32 / 48.0);
        play_sfx(
            SND_SHELL[pick(SND_SHELL.len())],
            artillery_volume(volume),
            "shelling opening",
        );
    }
}

/// Duration of one incoming whistle variant, in seconds.
pub(crate) fn incoming_whistle_seconds(variant: usize) -> f64 {
    SND_INCOMING_WHISTLES[variant % INCOMING_WHISTLE_VARIANTS].1
}

/// Incoming whistle for the warning round or a sampled barrage shell. The
/// selected variant's full length times the warning round and the cue tail.
pub(crate) unsafe fn shelling_incoming_whistle(variant: usize, volume: f32) {
    if SHELLING_SOUNDS.load(Ordering::Relaxed) {
        let name = SND_INCOMING_WHISTLES[variant % INCOMING_WHISTLE_VARIANTS].0;
        play_sfx(name, artillery_volume(volume), "shelling incoming whistle");
    }
}

/// Plays one alert voice line as a distant enemy radio transmission: quiet and
/// darkened, with no squelch or close click around it.
pub(crate) unsafe fn shelling_voice_alert(variant: usize) {
    if !SHELLING_SOUNDS.load(Ordering::Relaxed) {
        return;
    }
    let name = SND_VOICE_ALERT;
    let volume = VOICE_ALERT_VOLUME_BASE + pick(9) as f32 * (VOICE_ALERT_VOLUME_RANGE / 8.0);
    let pitch = VOICE_ALERT_PITCH_BASE + pick(11) as f32 * (VOICE_ALERT_PITCH_RANGE / 10.0);
    let result = play_sfx_silent_with_status(name, volume, pitch, &VOICE_ALERT_STATUS);
    log::info!(
        "sound (shelling alert voice) {} v{variant} vol={volume:.0} pitch={pitch:.2} -> {result}",
        String::from_utf8_lossy(&name[..name.len() - 1])
    );
}

/// Silences the active alert-voice line immediately, as when an explosion cuts it off.
pub(crate) fn cut_off_shelling_voice_alert() {
    VOICE_ALERT_STATUS.store(0, Ordering::Relaxed);
}

unsafe fn bass_export(name: &CStr, cache: &OnceLock<Option<usize>>) -> Option<usize> {
    *cache.get_or_init(|| standalone::find_export(name))
}

/// Finds the BASS handle of the live native sound record carrying `fade` as its volume pointer.
unsafe fn find_sound_handle(fade: *const AtomicU32) -> Option<u32> {
    let table = rd::<usize>(SOUND_AUDIO_TABLE)?;
    if !readable_span(table, SOUND_CHANNEL_KINDS * std::mem::size_of::<usize>()) {
        return None;
    }
    let fade_address = fade as usize;
    for kind in 0..SOUND_CHANNEL_KINDS {
        let count = rd::<i32>(SOUND_CHANNEL_COUNTS + kind * 4)?;
        if count <= 0 || count as usize > SOUND_CHANNEL_LIMIT {
            continue;
        }
        let Some(array) = rd::<usize>(table + kind * 8) else {
            continue;
        };
        if !readable_span(array, count as usize * std::mem::size_of::<usize>()) {
            continue;
        }
        for slot in 0..count as usize {
            let Some(record) = rd::<usize>(array + slot * 8) else {
                continue;
            };
            if record < 0x1_0000 || !readable_span(record, SOUND_FADE_VOLUME_OFFSET + 8) {
                continue;
            }
            if rd::<usize>(record + SOUND_FADE_VOLUME_OFFSET) != Some(fade_address) {
                continue;
            }
            if let Some(handle) = rd::<i32>(record + SOUND_HANDLE_OFFSET) {
                if handle != 0 {
                    return Some(handle as u32);
                }
            }
        }
    }
    None
}

/// Stops any calm crowd clip currently playing.
pub(crate) unsafe fn stop_shelling_crowd_calm() {
    let handle = CROWD_CALM_HANDLE.swap(0, Ordering::Relaxed);
    CROWD_CALM_STATUS.store(0, Ordering::Relaxed);
    if handle == 0 {
        return;
    }
    let Some(address) = bass_export(c"BASS_ChannelStop", &BASS_STOP) else {
        return;
    };
    let stop: unsafe extern "system" fn(u32) -> i32 = std::mem::transmute(address);
    let _ = stop(handle);
}

/// Starts a random calm-crowd file at a random excerpt that still has at least
/// `play_seconds` of audio left; the caller stops it at the first impact.
pub(crate) unsafe fn shelling_crowd_calm(play_seconds: f64) {
    if !SHELLING_SOUNDS.load(Ordering::Relaxed) {
        return;
    }
    stop_shelling_crowd_calm();
    let name = SND_CROWD_CALM;
    let result = play_sfx_silent_with_status(name, CROWD_CALM_VOLUME, 1.0, &CROWD_CALM_STATUS);
    log::info!(
        "sound (shelling calm crowd) {} -> {result}",
        String::from_utf8_lossy(&name[..name.len() - 1])
    );
    if result <= 0.0 {
        return;
    }
    let Some(handle) = find_sound_handle(&CROWD_CALM_STATUS) else {
        log::warn!("CCU sound (calm crowd): live record/handle not found; playing from start");
        return;
    };
    CROWD_CALM_HANDLE.store(handle, Ordering::Relaxed);
    let (Some(get_length), Some(seconds_to_bytes), Some(set_position)) = (
        bass_export(c"BASS_ChannelGetLength", &BASS_GET_LENGTH),
        bass_export(c"BASS_ChannelSeconds2Bytes", &BASS_SECONDS_TO_BYTES),
        bass_export(c"BASS_ChannelSetPosition", &BASS_SET_POSITION),
    ) else {
        return;
    };
    let get_length: unsafe extern "system" fn(u32, u32) -> u64 = std::mem::transmute(get_length);
    let seconds_to_bytes: unsafe extern "system" fn(u32, f64) -> u64 =
        std::mem::transmute(seconds_to_bytes);
    let set_position: unsafe extern "system" fn(u32, u64, u32) -> i32 =
        std::mem::transmute(set_position);
    let total = get_length(handle, 0);
    let needed = seconds_to_bytes(handle, play_seconds.max(0.0) + CROWD_CALM_MARGIN_SECONDS);
    if total == 0 || total == u64::MAX || needed == 0 || needed == u64::MAX || total <= needed + 4 {
        return;
    }
    let frames = (total - needed) / 4;
    if frames == 0 {
        return;
    }
    let seed = ((pick(65_536) as u64) << 16) | pick(65_536) as u64;
    let offset = (seed % frames) * 4;
    let moved = set_position(handle, offset, 0);
    log::info!(
        "CCU sound (calm crowd): crowd_calm_01, random offset {offset}/{total} bytes, seek -> {moved}"
    );
}

/// Localized crew radio confirmation when starting a bombardment.
pub(crate) unsafe fn shelling_radio_fire() {
    play_radio(
        SND_SHELL_RADIO_FIRE[pick(SND_SHELL_RADIO_FIRE.len())],
        "shelling fire",
    );
}

/// Short intercom click-off when aborting a bombardment.
pub(crate) unsafe fn shelling_radio_abort() {
    if SHELLING_SOUNDS.load(Ordering::Relaxed) {
        let _ = play_sfx_silent(SND_INTERCOM_OUT, 42.0, 1.0);
    }
}

/// One shot of a follow-up burst. The stock 01 WAV has ~5,100 clipped samples;
/// preserve that crack at the source instead of distorting the entire game mix.
pub(crate) unsafe fn shelling_burst_shot(weight: u32) {
    if SHELLING_SOUNDS.load(Ordering::Relaxed) {
        let pitch = 0.90 + pick(15) as f32 * 0.01;
        let volume = 80.0 + 12.0 * (weight.min(48) as f32 / 48.0);
        let _ = play_sfx_silent(SND_SHELL[0], artillery_volume(volume), pitch);
    }
}

/// Start a single stock wind cue before any tactical rounds appear.
pub(crate) unsafe fn shelling_wind() {
    if SHELLING_SOUNDS.load(Ordering::Relaxed) {
        let _ = play_sfx_silent(SND_RAID_WIND, artillery_volume(RAID_WIND_VOLUME), 1.0);
    }
}

/// One native 37 mm C-RAM shot. Uses the stock far small-shell sample with a little pitch chaos.
pub(crate) unsafe fn shelling_ciws_shot(cue: u32) {
    if !SHELLING_SOUNDS.load(Ordering::Relaxed) {
        return;
    }
    let variant = (cue as usize).wrapping_mul(7) % SND_CIWS_FAR.len();
    let pitch = 0.94 + ((cue >> 3) & 0x0f) as f32 * (0.10 / 15.0);
    let _ = play_sfx_silent(SND_CIWS_FAR[variant], artillery_volume(52.0), pitch);
}

/// Vary loudness, pitch and the odds of a hard-clipped onset without changing the master mix.
pub(crate) unsafe fn shelling_impact(ground: bool, intensity: f32, cue: u32, depth: Depth) {
    if !SHELLING_SOUNDS.load(Ordering::Relaxed) {
        return;
    }
    let variant = (cue >> 8) as usize;
    let strength = ((cue >> 16) & 0xff) as f32 / 255.0;
    let variation = ((cue >> 24) & 0xff) as f32 * (0.12 / 255.0);
    // Ground depth sets the whole palette: distant small-far, mid med-far and
    // near big-far, with a matching volume and pitch ladder. Hull hits keep the
    // close metallic/clipped palette because they happen on the ships.
    let (sample, gain, pitch) = if ground {
        match depth {
            Depth::Far => (
                SND_RAID_FAR[variant % SND_RAID_FAR.len()],
                42.0,
                0.58 + variation,
            ),
            Depth::Mid => (
                SND_RAID_CRACK[variant % SND_RAID_CRACK.len()],
                68.0,
                0.72 + variation,
            ),
            Depth::Near => (
                SND_RAID_DISTANT[variant % SND_RAID_DISTANT.len()],
                102.0,
                0.82 + variation,
            ),
            Depth::Foreground => (
                SND_RAID_CLIPPED[variant % SND_RAID_CLIPPED.len()],
                118.0,
                0.90 + variation,
            ),
        }
    } else {
        let (sample, gain, pitch) = match cue & 15 {
            0..=7 => (
                SND_RAID_CLIPPED[variant % SND_RAID_CLIPPED.len()],
                112.0,
                0.80,
            ),
            8..=9 => (SND_RAID_METAL[variant % SND_RAID_METAL.len()], 104.0, 0.86),
            10..=13 => (SND_RAID_CRACK[variant % SND_RAID_CRACK.len()], 108.0, 0.78),
            _ => (
                SND_RAID_DISTANT[variant % SND_RAID_DISTANT.len()],
                92.0,
                0.74,
            ),
        };
        (sample, gain, pitch + variation)
    };
    let _ = play_sfx_silent(
        sample,
        artillery_volume(gain + 8.0 * strength + 6.0 * intensity),
        pitch,
    );
    // Roll a low echo under every other non-far landing so salvos keep rumbling
    // across the basin instead of stopping at the sample tail. Far rounds stay
    // dry so they read as distant.
    if depth == Depth::Foreground || (depth != Depth::Far && ((cue >> 5) & 1) == 0) {
        let rumble_pitch = 0.58 + ((cue >> 19) & 0x3f) as f32 * (0.12 / 63.0);
        let _ = play_sfx_silent(
            SND_SHELL_RUMBLE[variant % SND_SHELL_RUMBLE.len()],
            artillery_volume(52.0 + 12.0 * intensity),
            rumble_pitch,
        );
    }
}

/// The warning round's impact. Two bass layers plus a deep tail make the first
/// shell clearly heavier than the rounds that follow.
pub(crate) unsafe fn shelling_opening_impact(cue: u32) {
    if !SHELLING_SOUNDS.load(Ordering::Relaxed) {
        return;
    }
    let variant = (cue >> 3) as usize;
    let _ = play_sfx_silent(
        SND_RAID_CLIPPED[variant % SND_RAID_CLIPPED.len()],
        artillery_volume(116.0),
        0.66,
    );
    let _ = play_sfx_silent(
        SND_RAID_DISTANT[variant % SND_RAID_DISTANT.len()],
        artillery_volume(92.0),
        0.58,
    );
    let _ = play_sfx_silent(
        SND_SHELL_RUMBLE[(variant + 2) % SND_SHELL_RUMBLE.len()],
        artillery_volume(70.0),
        0.52,
    );
}
