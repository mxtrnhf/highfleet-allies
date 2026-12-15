//! Campaign balance model for HGBB; all distances and times are on the strategic map.
//!
//! The hit model is a **proposal**, not measured ballistics: one shell's chance of landing on a
//! ship is proportional to the ship's size in metres and inversely proportional to the distance
//! in kilometres.
//!
//! ```latex
//! p = \min\left(1,\; K \cdot M \cdot \frac{4}{V} \cdot \frac{L}{D}\right)
//! ```
//!
//! `L` is the target hull's longer bounding-box side in metres (1 world unit is treated as
//! 1 metre), `D` the firing distance in kilometres, `V` the firing fleet's current speed in
//! km/h clamped to `1..=100`, and `K = 0.01` the balance coefficient. `M` is the fire-control
//! multiplier: `1` without a usable radar picture, `1.25` when the firing fleet's ground-mode
//! FCR has the target. A stationary (V = 1) 120 m hull takes about 4.8 shells per 100 rounds at
//! 100 km, 9.6 at 50 km and 48 at 10 km, saturating at 4.8 km; at 50 km/h it takes 0.096, 0.192
//! and 0.96.

const MAX_RANGE_KM: f32 = 100.0;
/// Balance coefficient of the hit model, in kilometres per metre.
pub(super) const HIT_COEFFICIENT: f64 = 0.01;
/// Speed accuracy factor numerator; accuracy is multiplied by `4 / clamp(speed_kmh, 1, 100)`.
const SPEED_ACCURACY_SCALE: f64 = 4.0;
const MIN_SPEED_KMH: f64 = 1.0;
const MAX_SPEED_KMH: f64 = 100.0;
/// Flat fire-control bonus for a target the fleet's ground-mode FCR can see. This is a balance
/// value, not a measured radar improvement.
pub(super) const RADAR_HIT_MULTIPLIER: f64 = 1.25;
/// World units per metre for hull sizes. The game never shows a length in metres; 1 unit ≈ 1 m is
/// the scale that makes world gravity (9.82 u/s²) and the ships' airspeeds physical.
pub(super) const METRES_PER_WORLD_UNIT: f32 = 1.0;
/// Hull size the map preview assumes, in metres. The real shell count is resolved per ship from
/// the actual hulls once the raid has loaded its defenders.
pub(super) const REFERENCE_SHIP_M: f64 = 120.0;
/// Below this distance every shell lands; it only keeps the division finite.
const MIN_DISTANCE_KM: f64 = 0.5;
const SECONDS_PER_MINUTE: f64 = 60.0;
// Strategic map pacing, not tactical projectile speed. Equal distances mean equal ETAs.
const MAP_SHELL_SPEED_KM_PER_SECOND: f64 = 1.0;
const MIN_FLIGHT_SECONDS: f64 = 5.0;

pub(super) fn flight_seconds(distance_km: f32) -> f64 {
    (f64::from(distance_km) / MAP_SHELL_SPEED_KM_PER_SECOND).max(MIN_FLIGHT_SECONDS)
}

/// Approximate map pacing. Reloading mounts use their sustained output; a
/// non-reloading mount can contribute its starting magazine at the native rate.
pub(super) fn mount_rate(
    capacity: i32,
    reload_seconds: f32,
    rounds_per_minute: f32,
) -> Option<f64> {
    if capacity <= 0
        || !reload_seconds.is_finite()
        || reload_seconds < 0.0
        || !rounds_per_minute.is_finite()
        || rounds_per_minute <= 0.0
    {
        return None;
    }
    let fire_rate = f64::from(rounds_per_minute) / SECONDS_PER_MINUTE;
    Some(if reload_seconds == 0.0 {
        fire_rate
    } else {
        fire_rate.min(f64::from(capacity) / f64::from(reload_seconds))
    })
}

pub(super) enum Estimate {
    OutOfRange {
        distance_km: f32,
        range_km: f32,
    },
    InRange {
        rounds: u32,
        first_impact_minutes: f32,
        expected_hits: f64,
        any_hit_percent: f64,
    },
}

/// Maximum firing distance in kilometres. The envelope is flat: altitude no longer extends it.
pub(super) fn range_km() -> f32 {
    MAX_RANGE_KM
}

/// One shell's chance of landing on a hull of `size_m` metres at `distance_km` while firing at
/// `speed_kmh` kilometres per hour.
pub(super) fn round_hit_chance(
    distance_km: f32,
    size_m: f64,
    hit_multiplier: f64,
    speed_kmh: f64,
) -> f64 {
    if !distance_km.is_finite()
        || !size_m.is_finite()
        || size_m <= 0.0
        || !hit_multiplier.is_finite()
        || hit_multiplier < 1.0
        || !speed_kmh.is_finite()
    {
        return 0.0;
    }
    let distance = f64::from(distance_km).max(MIN_DISTANCE_KM);
    let speed = speed_kmh.clamp(MIN_SPEED_KMH, MAX_SPEED_KMH);
    let speed_factor = SPEED_ACCURACY_SCALE / speed;
    (HIT_COEFFICIENT * hit_multiplier * size_m * speed_factor / distance).clamp(0.0, 1.0)
}

/// Produces a firing preview for the reference hull.
pub(super) fn estimate(
    distance_km: f32,
    rounds: u32,
    hit_multiplier: f64,
    speed_kmh: f64,
) -> Option<Estimate> {
    if !distance_km.is_finite() || distance_km < 0.0 || rounds == 0 {
        return None;
    }
    let range_km = range_km();
    if distance_km > range_km {
        return Some(Estimate::OutOfRange {
            distance_km,
            range_km,
        });
    }
    let round_chance = round_hit_chance(distance_km, REFERENCE_SHIP_M, hit_multiplier, speed_kmh);
    // Independent rounds: the chance of at least one hit rises with volume while
    // the expected number of hits is the quantity the raid consumes.
    let any_hit = 1.0 - (1.0 - round_chance).powi(i32::try_from(rounds).unwrap_or(i32::MAX));
    Some(Estimate::InRange {
        rounds,
        first_impact_minutes: (flight_seconds(distance_km) / SECONDS_PER_MINUTE) as f32,
        expected_hits: f64::from(rounds) * round_chance,
        any_hit_percent: 100.0 * any_hit,
    })
}

/// How many shells land on each ship of one barrage.
///
/// Every round is resolved on its own: it lands on ship `i` with that ship's chance, or it
/// misses. When the ships together cover more than the whole dispersion pattern the chances are
/// scaled down, so a barrage can never land more shells than it fired. `sizes_m` holds one hull
/// size per ship, in the order the caller wants the counts back.
pub(super) fn shells_on_ships(
    seed: u64,
    rounds: u32,
    distance_km: f32,
    sizes_m: &[f32],
    hit_multiplier: f64,
    speed_kmh: f64,
) -> Vec<u32> {
    let mut chances: Vec<f64> = sizes_m
        .iter()
        .map(|&size| round_hit_chance(distance_km, f64::from(size), hit_multiplier, speed_kmh))
        .collect();
    let total: f64 = chances.iter().sum();
    if total > 1.0 {
        for chance in &mut chances {
            *chance /= total;
        }
    }
    let mut counts = vec![0_u32; sizes_m.len()];
    for index in 0..rounds {
        let mut remaining = unit_roll(seed, index);
        for (ship, &chance) in counts.iter_mut().zip(&chances) {
            if remaining < chance {
                *ship += 1;
                break;
            }
            remaining -= chance;
        }
    }
    counts
}

/// Resolve effective rounds for the map display. Both the strike and the map display use these.
pub(super) fn effective_rounds(seed: u64, rounds: u32, chance: f64) -> Vec<u32> {
    (0..rounds)
        .filter(|&index| unit_roll(seed, index) < chance)
        .collect()
}

/// At time zero the first round launches; the rest follow at `period` intervals.
pub(super) fn launched_rounds(elapsed: f64, period: f64, rounds: u32) -> u32 {
    ((elapsed / period).floor() as u32)
        .saturating_add(1)
        .min(rounds)
}

/// Deterministic per-round sample in `[0, 1)`, independent of presentation and its random draws.
fn unit_roll(seed: u64, index: u32) -> f64 {
    (round_roll(seed, index) >> 40) as f64 / f64::from(1u32 << 24)
}

/// Deterministic per-round hash.
pub(super) fn round_roll(seed: u64, index: u32) -> u64 {
    let mut value = seed ^ f64::from(index).to_bits() ^ u64::from(index).wrapping_mul(0x9e37_79b9);
    value ^= value >> 30;
    value = value.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    value ^= value >> 27;
    value = value.wrapping_mul(0x94d0_49bb_1331_11eb);
    value ^ (value >> 31)
}
