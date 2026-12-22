//! Campaign balance model for HGBB; all distances and times are on the strategic map.
//!
//! The hit model is a **proposal**, not measured ballistics: shells land in a 2D dispersion
//! pattern whose radius grows with firing distance and fleet speed, and the chance of a hit is
//! the probability that the pattern falls inside the target's footprint.
//!
//! ```latex
//! \sigma = \frac{1}{M} \sqrt{\sigma_{\text{base}}^2 + (k_D \cdot D)^2 + (k_V \cdot V)^2}
//! ```
//!
//! ```latex
//! p = 1 - \exp\left(-\frac{W \cdot H}{2 \pi \sigma^2}\right)
//! ```
//!
//! `W` and `H` are the target hull's full bounding-box width and height in metres (1 world unit
//! is treated as 1 metre), `D` the firing distance in kilometres clamped to `0.5..=100`, `V` the
//! firing fleet's map speed in km/h clamped to `0..=100`, and `M` the fire-control multiplier:
//! `1` without a usable radar picture, `1.25` when the firing fleet's FCR has the target in the
//! matching domain. `M` divides the dispersion, so a tighter radar picture raises the hit chance.
//! Each round records its own launch-time `D`, `V` and `M` (plus the target's airborne state),
//! so movement and radar-mode changes after the order only affect rounds launched later. An
//! airborne target multiplies the dispersion by `k_air = 2.5` (binary state: landed vs airborne,
//! refreshed on in-flight rounds until their impact clock). The exponential uses the equal-area
//! disk approximation for a `W x H` rectangle, which matches the exact 2D Gaussian integral in
//! the small-p regime. For the 120 m x 80 m reference hull with FCR off, a stationary landed
//! barrage takes about 8.7 shells per 100 rounds at 50 km, 2.4 at 100 km and 66.9 at 5 km; at
//! 50 km the rate falls to 5.1 at 50 km/h and 2.3 at 100 km/h. With FCR on at 50 km stationary it
//! rises to 13.2. The airborne multiplier cuts those landed rates to about 1.4 at 50 km, 0.4 at
//! 100 km and 16.2 at 5 km.
//!
//! Air defense is a separate second-stage check for rounds that already rolled a ballistic hit.
//! Upward 37 mm mounts on the target and, at 40% weight, the other ships in the roll slice form
//! an umbrella around the target: `N_eff = N_i + 0.4 * sum(N_j, j != i)`. For an incoming battery
//! of `B` barrels the interception chance is capped at 40%:
//!
//! ```latex
//! P_{int}(N_{\text{eff}}, B) = 0.40 \left(1 - e^{-N_{\text{eff}} / (3.0 + 0.5 B)}\right)
//! ```
//!
//! A hit is intercepted when an independent deterministic roll for that round falls below this
//! chance. Interceptions are returned separately so the tactical raid can render them without
//! changing the ballistic dispersion or the fleet-level hit normalization.

const MAX_RANGE_KM: f32 = 100.0;
/// Point-blank gun and barrel dispersion in metres.
const SIGMA_BASE_M: f64 = 35.0;
/// Range dispersion growth in metres per kilometre.
const SIGMA_PER_KM: f64 = 2.5;
/// Platform speed dispersion in metres per km/h of firing fleet speed.
const SIGMA_PER_KMH: f64 = 2.2;
const MIN_SPEED_KMH: f64 = 0.0;
const MAX_SPEED_KMH: f64 = 100.0;
/// Fire-control dispersion divisor for a target the fleet's ground-mode FCR can see. `1` without
/// a usable radar picture, `1.25` with it; the multiplier divides sigma. This is a balance value,
/// not a measured radar improvement.
pub(super) const RADAR_HIT_MULTIPLIER: f64 = 1.25;
/// Airborne-target dispersion multiplier: binary landed vs airborne, applied to sigma.
const AIRBORNE_SIGMA_MULTIPLIER: f64 = 2.5;
/// Air defense interception ceiling for a would-be ballistic hit.
const AD_INTERCEPT_MAX: f64 = 0.40;
/// Allied ships contribute this fraction of their upward 37 mm mounts to a neighbour's umbrella.
const AD_ALLIED_UMBRELLA: f64 = 0.40;
/// Saturation denominator baseline and per-barrel term for the incoming battery.
const AD_SATURATION_BASE: f64 = 3.0;
const AD_SATURATION_PER_BARREL: f64 = 0.5;
/// Distinct salt for the second-stage interception roll, independent of the ballistic hit roll.
const INTERCEPT_ROLL_SALT: u64 = 0x6a09_e667_f3bc_c908;
/// World units per metre for hull sizes. The game never shows a length in metres; 1 unit ≈ 1 m is
/// the scale that makes world gravity (9.82 u/s²) and the ships' airspeeds physical.
pub(super) const METRES_PER_WORLD_UNIT: f32 = 1.0;
/// Hull footprint the map preview assumes, in metres. The real shell count is resolved per ship
/// from the actual hulls once the raid has loaded its defenders.
pub(super) const REFERENCE_FOOTPRINT: Footprint = Footprint {
    width_m: 120.0,
    height_m: 80.0,
};
/// Below this distance the dispersion is held finite; every shell can still miss at close range.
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
        first_impact_minutes: f32,
        expected_hits: f64,
        any_hit_percent: f64,
    },
}

/// Maximum firing distance in kilometres. The envelope is flat: altitude no longer extends it.
pub(super) fn range_km() -> f32 {
    MAX_RANGE_KM
}

/// One target's full bounding-box footprint in metres.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Footprint {
    pub width_m: f32,
    pub height_m: f32,
}

impl Footprint {
    /// Whether both bounding-box extents are positive finite metres.
    pub(super) fn has_area(self) -> bool {
        self.area_m2() > 0.0
    }

    /// Positive finite area in square metres, or `0.0` when either extent is unusable.
    fn area_m2(self) -> f64 {
        if !self.width_m.is_finite()
            || !self.height_m.is_finite()
            || self.width_m <= 0.0
            || self.height_m <= 0.0
        {
            return 0.0;
        }
        f64::from(self.width_m) * f64::from(self.height_m)
    }
}

/// Launch-time snapshot for one shell. Accuracy uses the fleet's `distance_km` and `speed_kmh`
/// when this round left the barrel; `hit_multiplier` is locked to `1.25` only if the FCR was in
/// the target's matching domain at launch. `target_airborne` stays live until `impact_clock`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct RoundShot {
    pub launch_clock: f64,
    pub impact_clock: f64,
    pub distance_km: f32,
    pub speed_kmh: f64,
    pub hit_multiplier: f64,
    pub target_airborne: bool,
}

impl RoundShot {
    /// This round's chance of landing on `footprint`.
    pub(super) fn hit_chance(&self, footprint: Footprint) -> f64 {
        round_hit_chance(
            self.distance_km,
            footprint,
            self.hit_multiplier,
            self.speed_kmh,
            self.target_airborne,
        )
    }
}

/// One shell's chance of landing on `footprint` at `distance_km` while firing at `speed_kmh`
/// kilometres per hour with fire-control multiplier `hit_multiplier`.
pub(super) fn round_hit_chance(
    distance_km: f32,
    footprint: Footprint,
    hit_multiplier: f64,
    speed_kmh: f64,
    target_airborne: bool,
) -> f64 {
    if !distance_km.is_finite()
        || !hit_multiplier.is_finite()
        || hit_multiplier < 1.0
        || !speed_kmh.is_finite()
    {
        return 0.0;
    }
    let area = footprint.area_m2();
    if area <= 0.0 {
        return 0.0;
    }
    let distance = f64::from(distance_km).clamp(MIN_DISTANCE_KM, f64::from(MAX_RANGE_KM));
    let speed = speed_kmh.clamp(MIN_SPEED_KMH, MAX_SPEED_KMH);
    let dispersion = (SIGMA_BASE_M.powi(2)
        + (SIGMA_PER_KM * distance).powi(2)
        + (SIGMA_PER_KMH * speed).powi(2))
    .sqrt()
        / hit_multiplier;
    let sigma = dispersion
        * if target_airborne {
            AIRBORNE_SIGMA_MULTIPLIER
        } else {
            1.0
        };
    let exponent = -area / (2.0 * std::f64::consts::PI * sigma * sigma);
    (1.0 - exponent.exp()).clamp(0.0, 1.0)
}

/// Produces a firing preview for the reference footprint.
pub(super) fn estimate(
    distance_km: f32,
    rounds: u32,
    hit_multiplier: f64,
    speed_kmh: f64,
    target_airborne: bool,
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
    let round_chance = round_hit_chance(
        distance_km,
        REFERENCE_FOOTPRINT,
        hit_multiplier,
        speed_kmh,
        target_airborne,
    );
    // Independent rounds: the chance of at least one hit rises with volume while
    // the expected number of hits is the quantity the raid consumes.
    let any_hit = 1.0 - (1.0 - round_chance).powi(i32::try_from(rounds).unwrap_or(i32::MAX));
    Some(Estimate::InRange {
        first_impact_minutes: (flight_seconds(distance_km) / SECONDS_PER_MINUTE) as f32,
        expected_hits: f64::from(rounds) * round_chance,
        any_hit_percent: 100.0 * any_hit,
    })
}

/// Chance that an upward 37 mm umbrella with `effective_37mm` guns intercepts one incoming
/// round from a battery of `barrels` guns. Invalid or non-positive gun counts intercept nothing.
pub(super) fn intercept_chance(effective_37mm: f64, barrels: u32) -> f64 {
    if !effective_37mm.is_finite() || effective_37mm <= 0.0 {
        return 0.0;
    }
    let denom = AD_SATURATION_BASE + AD_SATURATION_PER_BARREL * f64::from(barrels.max(1));
    (AD_INTERCEPT_MAX * (1.0 - (-effective_37mm / denom).exp())).clamp(0.0, AD_INTERCEPT_MAX)
}

/// Per-ship resolution of one barrage: ballistic hits that survive air defense, plus the
/// would-be hits that were intercepted in mid-air. The two vectors have the same length as the
/// footprint/gun slices.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct ResolvedBarrage {
    pub hits: Vec<u32>,
    pub intercepted: Vec<u32>,
}

/// How many shells land on and are intercepted above each ship of one barrage.
///
/// Every round is resolved on its own with the `RoundShot` launch snapshot: it lands on ship `i`
/// with that ship's chance, or it misses. When the ships together cover more than the whole
/// dispersion pattern the chances are scaled down, so a barrage can never land more shells than
/// it fired. A round that rolled a ballistic hit then faces an independent second-stage air
/// defense roll using the upward 37 mm mounts in the supplied slice; `upward_37mm` holds one
/// count per ship and `barrels` is the firing battery's barrel count. Missing/non-finite gun
/// entries contribute zero. `footprints` holds one hull footprint per ship, in the order the
/// caller wants the counts back. Consecutive rounds with the same firing parameters reuse the
/// normalized chances.
pub(super) fn shells_on_ships(
    seed: u64,
    shots: &[RoundShot],
    footprints: &[Footprint],
    upward_37mm: &[u32],
    barrels: u32,
) -> ResolvedBarrage {
    let count = footprints.len();
    let mut result = ResolvedBarrage {
        hits: vec![0_u32; count],
        intercepted: vec![0_u32; count],
    };
    if shots.is_empty() || count == 0 {
        return result;
    }
    let total_guns: f64 = (0..count)
        .map(|index| f64::from(upward_37mm.get(index).copied().unwrap_or(0)))
        .sum();
    let intercept_chances: Vec<f64> = (0..count)
        .map(|index| {
            let own = f64::from(upward_37mm.get(index).copied().unwrap_or(0));
            let effective = own + AD_ALLIED_UMBRELLA * (total_guns - own).max(0.0);
            intercept_chance(effective, barrels)
        })
        .collect();
    let mut cached_key = None;
    let mut chances = Vec::new();
    for (index, shot) in shots.iter().enumerate() {
        let key = (
            shot.distance_km.to_bits(),
            shot.speed_kmh.to_bits(),
            shot.hit_multiplier.to_bits(),
            shot.target_airborne,
        );
        if cached_key != Some(key) {
            chances = footprints
                .iter()
                .map(|&footprint| shot.hit_chance(footprint))
                .collect();
            let total: f64 = chances.iter().sum();
            if total > 1.0 {
                for chance in &mut chances {
                    *chance /= total;
                }
            }
            cached_key = Some(key);
        }
        let round_index = u32::try_from(index).unwrap_or(u32::MAX);
        let mut remaining = unit_roll(seed, round_index);
        for (ship_index, &chance) in chances.iter().enumerate() {
            if remaining < chance {
                let intercept = intercept_chances.get(ship_index).copied().unwrap_or(0.0);
                if intercept > 0.0 && intercept_roll(seed, round_index) < intercept {
                    result.intercepted[ship_index] += 1;
                } else {
                    result.hits[ship_index] += 1;
                }
                break;
            }
            remaining -= chance;
        }
    }
    result
}

/// Whether round `round_index` is an effective hit on the reference footprint for map display.
pub(super) fn reference_round_hits(seed: u64, round_index: u32, shot: &RoundShot) -> bool {
    unit_roll(seed, round_index) < shot.hit_chance(REFERENCE_FOOTPRINT)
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

/// Independent deterministic second-stage roll in `[0, 1)` for air-defense interception.
fn intercept_roll(seed: u64, index: u32) -> f64 {
    (round_roll(seed ^ INTERCEPT_ROLL_SALT, index) >> 40) as f64 / f64::from(1u32 << 24)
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
