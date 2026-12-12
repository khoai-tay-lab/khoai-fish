use super::types::*;
use rand::Rng;
pub const FOOD_LIFETIME: f32 = 120.;
const FOOD_DAMPING: f32 = 4.5;
const FORAGE_SPEED_MULTIPLIER: f32 = 1.8;
const MAX_TURN_RATE: f32 = 3.2;
#[derive(Clone, Copy, Debug)]
pub struct PosteriorEvidence {
    pub visit_score: f32,
    pub recency_rank: Option<usize>,
    pub current_fish: usize,
    pub max_capacity: usize,
    pub distance: f32,
}

pub fn normalized_posteriors(candidates: &[PosteriorEvidence]) -> Vec<f32> {
    let prior_total: f32 = candidates
        .iter()
        .map(|item| item.visit_score.max(0.0) + 1.0)
        .sum();
    if prior_total <= 0.0 {
        return vec![0.0; candidates.len()];
    }
    let weights: Vec<f32> = candidates
        .iter()
        .map(|item| {
            let prior = (item.visit_score.max(0.0) + 1.0) / prior_total;
            let recency = item
                .recency_rank
                .map_or(0.12, |rank| (0.60 - rank as f32 * 0.05).max(0.15));
            let capacity = if item.max_capacity == 0 {
                0.0
            } else {
                (1.0 - item.current_fish as f32 / item.max_capacity as f32).max(0.0)
            };
            let proximity = (-item.distance.max(0.0) / 450.0).exp();
            prior * recency * capacity * proximity
        })
        .collect();
    let total: f32 = weights.iter().sum();
    if total <= 0.0 {
        return vec![0.0; candidates.len()];
    }
    weights.into_iter().map(|weight| weight / total).collect()
}

pub fn habitat_posteriors(candidates: &[PosteriorEvidence], active: bool) -> Vec<f32> {
    let conditional = normalized_posteriors(candidates);
    if conditional.iter().all(|probability| *probability == 0.0) {
        return std::iter::once(1.0)
            .chain(std::iter::repeat_n(0.0, candidates.len()))
            .collect();
    }
    const DESKTOP_PRIOR: f32 = 0.5;
    let desktop_time = if active { 0.90 } else { 0.10 };
    let container_time = 1.0 - desktop_time;
    let desktop_weight = DESKTOP_PRIOR * desktop_time;
    let container_weight = (1.0 - DESKTOP_PRIOR) * container_time;
    let normalizer = desktop_weight + container_weight;
    std::iter::once(desktop_weight / normalizer)
        .chain(
            conditional
                .into_iter()
                .map(|probability| probability * container_weight / normalizer),
        )
        .collect()
}

pub fn local_folder_posteriors(children: &[PosteriorEvidence]) -> Vec<f32> {
    let weights: Vec<f32> = children
        .iter()
        .map(|child| {
            let capacity = if child.max_capacity == 0 {
                0.0
            } else {
                (1.0 - child.current_fish as f32 / child.max_capacity as f32).max(0.0)
            };
            let recency = child
                .recency_rank
                .map_or(0.25, |rank| (0.60 - rank as f32 * 0.05).max(0.25));
            capacity * recency
        })
        .collect();
    let child_total: f32 = weights.iter().sum();
    let normalizer = if child_total > 0.0 { 1.0 } else { 0.70 };
    std::iter::once(0.45 / normalizer)
        .chain(std::iter::once(0.25 / normalizer))
        .chain(weights.into_iter().map(|weight| {
            if child_total > 0.0 {
                0.30 * weight / child_total
            } else {
                0.0
            }
        }))
        .collect()
}

pub fn weighted_index(weights: &[f32], roll: f32) -> Option<usize> {
    let total: f32 = weights
        .iter()
        .copied()
        .filter(|weight| weight.is_finite() && *weight > 0.0)
        .sum();
    if total <= 0.0 {
        return None;
    }
    let mut draw = roll.clamp(0.0, 1.0 - f32::EPSILON) * total;
    for (index, &weight) in weights.iter().enumerate() {
        if weight.is_finite() && weight > 0.0 {
            if draw < weight {
                return Some(index);
            }
            draw -= weight;
        }
    }
    weights
        .iter()
        .rposition(|weight| weight.is_finite() && *weight > 0.0)
}

#[derive(Clone, Copy)]
pub struct BehaviorProfile {
    pub cohesion: f32,
    pub alignment: f32,
    pub turning: f32,
    pub cursor_radius: f32,
    pub cursor_force: f32,
    pub preferred_weight: f32,
}

pub fn behavior_profile(behavior: BehaviorArchetype) -> BehaviorProfile {
    match behavior {
        BehaviorArchetype::Schooling => BehaviorProfile {
            cohesion: 2.2,
            alignment: 1.8,
            turning: 1.4,
            cursor_radius: 1.3,
            cursor_force: 12.,
            preferred_weight: 1.,
        },
        BehaviorArchetype::GracefulCruiser => BehaviorProfile {
            cohesion: 0.5,
            alignment: 0.5,
            turning: 0.38,
            cursor_radius: 0.75,
            cursor_force: 4.,
            preferred_weight: 2.,
        },
        BehaviorArchetype::Territorial => BehaviorProfile {
            cohesion: 0.,
            alignment: 0.,
            turning: 1.,
            cursor_radius: 1.,
            cursor_force: 7.,
            preferred_weight: 1.,
        },
        BehaviorArchetype::BottomDweller => BehaviorProfile {
            cohesion: 0.35,
            alignment: 0.5,
            turning: 0.75,
            cursor_radius: 0.9,
            cursor_force: 5.,
            preferred_weight: 1.,
        },
        BehaviorArchetype::PatrolPredator => BehaviorProfile {
            cohesion: 0.1,
            alignment: 0.2,
            turning: 0.3,
            cursor_radius: 0.6,
            cursor_force: 3.,
            preferred_weight: 1.,
        },
    }
}

pub fn update_facing(fish: &mut Fish) {
    if fish.vx > 12. {
        fish.facing_left = false;
    }
    if fish.vx < -12. {
        fish.facing_left = true;
    }
}

pub fn portal_capture(from: (f32, f32), to: (f32, f32), bounds: Rect) -> bool {
    let center = bounds.center();
    let radius = (bounds.w as f32 * 0.5)
        .hypot(bounds.h as f32 * 0.5)
        .max(24.0);
    let dx = to.0 - from.0;
    let dy = to.1 - from.1;
    let length_sq = dx * dx + dy * dy;
    let t = if length_sq > 0.0 {
        ((center.0 - from.0) * dx + (center.1 - from.1) * dy) / length_sq
    } else {
        0.0
    }
    .clamp(0.0, 1.0);
    bounds.contains(to.0, to.1)
        || (from.0 + t * dx - center.0).hypot(from.1 + t * dy - center.1) <= radius
}

pub struct Neighbors<'a> {
    pub fish: &'a [Fish],
    pub species: &'a [Species],
    pub food: &'a [Food],
    pub tanks: &'a [u64],
    pub pools: &'a [WindowPool],
}

pub fn food_bounds(food: &Food, pools: &[WindowPool]) -> Option<Rect> {
    match food.owner_window_id {
        None => pools
            .first()
            .filter(|pool| pool.window_id == 0 && pool.target_path == food.container_path),
        Some(id) => pools.iter().find(|pool| {
            pool.window_id == id && pool.target_path == food.container_path && !pool.is_minimized
        }),
    }
    .map(|pool| pool.bounds)
}

pub fn can_access_food(fish: &Fish, food: &Food, connected: &[u64]) -> bool {
    let owner = (fish.owner_window_id != 0).then_some(fish.owner_window_id);
    (fish.current_container == food.container_path && owner == food.owner_window_id)
        || (fish.owner_window_id != 0
            && food
                .owner_window_id
                .is_some_and(|id| id != fish.owner_window_id && connected.contains(&id)))
}

pub fn food_remaining_time(food: &Food, _bounds: Rect) -> f32 {
    (FOOD_LIFETIME - food.age).max(0.)
}

pub fn food_intercept(
    fish: &Fish,
    food: &Food,
    bounds: Rect,
    base_speed: f32,
) -> Option<((f32, f32), f32)> {
    if !bounds.contains(food.x, food.y) || base_speed <= 0. {
        return None;
    }
    let available = food_remaining_time(food, bounds);
    if available <= 0. {
        return None;
    }
    let distance = (food.x - fish.screen_x).hypot(food.y - fish.screen_y);
    let travel = distance / (base_speed * FORAGE_SPEED_MULTIPLIER);
    if travel > available * 0.9 {
        return None;
    }
    let lead = (travel * 0.6).min(0.5);
    let drift = (1. - (-FOOD_DAMPING * lead).exp()) / FOOD_DAMPING;
    let target = (
        (food.x + food.vx * drift).clamp(bounds.x as f32, (bounds.x + bounds.w - 1) as f32),
        (food.y + food.vy * drift).clamp(bounds.y as f32, (bounds.y + bounds.h - 1) as f32),
    );
    Some((target, travel))
}

pub fn food_burst_velocity(rng: &mut impl Rng) -> (f32, f32) {
    let theta = rng.gen_range(0.0..std::f32::consts::TAU);
    let speed = rng.gen_range(35.0..=185.0);
    (theta.cos() * speed, theta.sin() * speed)
}

fn scent_sample(id: usize, phase: f32) -> f32 {
    let tick = (phase.max(0.0) * 4.0).floor() as u32;
    let mut value = (id as u32).wrapping_mul(0x9e3779b9) ^ tick.wrapping_mul(0x85ebca6b);
    value ^= value >> 16;
    value = value.wrapping_mul(0x7feb352d);
    value ^= value >> 15;
    value = value.wrapping_mul(0x846ca68b);
    value ^= value >> 16;
    value as f32 / u32::MAX as f32 * 2.0 - 1.0
}

fn scent_direction(dx: f32, dy: f32, radius: f32, sample: f32) -> ((f32, f32), f32) {
    let distance = dx.hypot(dy);
    let ratio = (distance / radius).clamp(0.0, 1.0);
    let angle = dy.atan2(dx) + sample.clamp(-1.0, 1.0) * 0.65 * ratio;
    ((angle.cos(), angle.sin()), ratio)
}

fn forage_speed(max_speed: f32, ratio: f32) -> f32 {
    max_speed * FORAGE_SPEED_MULTIPLIER * (1.0 - 0.25 * ratio)
}

fn integrate_steering(f: &mut Fish, desired: (f32, f32), max_accel: f32, dt: f32) {
    if dt <= 0.0 {
        return;
    }
    let current_speed = f.vx.hypot(f.vy);
    let desired_speed = desired.0.hypot(desired.1);
    let mut target = desired;
    if current_speed > 0.001 && desired_speed > 0.001 {
        let heading = f.vy.atan2(f.vx);
        let desired_heading = desired.1.atan2(desired.0);
        let delta = (desired_heading - heading + std::f32::consts::PI)
            .rem_euclid(std::f32::consts::TAU)
            - std::f32::consts::PI;
        let next = heading + delta.clamp(-MAX_TURN_RATE * dt, MAX_TURN_RATE * dt);
        target = (next.cos() * desired_speed, next.sin() * desired_speed);
    }
    let change = (target.0 - f.vx, target.1 - f.vy);
    let change_length = change.0.hypot(change.1);
    let scale = if change_length > max_accel * dt {
        max_accel * dt / change_length
    } else {
        1.0
    };
    f.vx += change.0 * scale;
    f.vy += change.1 * scale;
}

pub fn connected_windows(owner: u64, pools: &[WindowPool]) -> Vec<u64> {
    let mut connected = vec![owner];
    if owner == 0 {
        return connected;
    }
    let mut index = 0;
    while index < connected.len() {
        if let Some(current) = pools
            .iter()
            .find(|p| p.window_id == connected[index] && !p.is_minimized)
        {
            for pool in pools.iter().filter(|p| p.window_id != 0 && !p.is_minimized) {
                if current.bounds.overlaps(&pool.bounds) && !connected.contains(&pool.window_id) {
                    connected.push(pool.window_id);
                }
            }
        }
        index += 1;
    }
    connected
}

pub fn steer(
    f: &mut Fish,
    species: &Species,
    neighbors: &Neighbors<'_>,
    bounds: Rect,
    cursor: Option<(f32, f32)>,
    radius: f32,
    food_smell_radius: f32,
    speed: f32,
    attraction: Option<(f32, f32, f32)>,
    dt: f32,
) {
    let profile = behavior_profile(species.behavior);
    f.visual_phase += dt.max(0.);
    f.flare_timer = (f.flare_timer - dt.max(0.)).max(0.);
    if f.state == FishState::Evacuate {
        f.target_food_id = None;
        f.screen_x += f.vx * dt;
        f.screen_y += f.vy * dt;
        let decay = (-0.6 * dt).exp();
        f.vx *= decay;
        f.vy *= decay;
        update_facing(f);
        return;
    }
    let (mut ax, mut ay, mut cx, mut cy, mut vx, mut vy, mut n) = (0., 0., 0., 0., 0., 0., 0.);
    let mut intruder = false;
    for p in neighbors
        .fish
        .iter()
        .filter(|p| !p.dormant && p.id != f.id && neighbors.tanks.contains(&p.owner_window_id))
    {
        let dx = f.screen_x - p.screen_x;
        let dy = f.screen_y - p.screen_y;
        let d2 = dx * dx + dy * dy;
        if d2 < 10000. {
            intruder |= d2 < 3600.;
            cx += p.screen_x;
            cy += p.screen_y;
            vx += p.vx;
            vy += p.vy;
            n += 1.;
            if d2 < 900. {
                ax += dx / d2.max(1.) * 900.;
                ay += dy / d2.max(1.) * 900.;
            }
            if species.visual_scale < 1.
                && neighbors.species.iter().any(|kind| {
                    kind.id == p.species_id && kind.behavior == BehaviorArchetype::PatrolPredator
                })
            {
                ax += dx / d2.max(1.) * 1800.;
                ay += dy / d2.max(1.) * 1800.;
            }
        }
    }
    if n > 0. {
        ax += (cx / n - f.screen_x) * 0.15 * profile.cohesion
            + (vx / n - f.vx) * 0.5 * profile.alignment;
        ay += (cy / n - f.screen_y) * 0.15 * profile.cohesion
            + (vy / n - f.vy) * 0.5 * profile.alignment;
    }
    if species.behavior == BehaviorArchetype::Territorial {
        if intruder {
            f.flare_timer = 0.8;
        }
        let zone_x = bounds.x as f32 + bounds.w as f32 * (0.25 + (f.id % 4) as f32 * 0.16);
        let zone_y = bounds.y as f32 + bounds.h as f32 * (0.3 + (f.id % 3) as f32 * 0.16);
        ax += (zone_x - f.screen_x) * 0.35;
        ay += (zone_y - f.screen_y) * 0.35;
    }
    if species.behavior == BehaviorArchetype::BottomDweller {
        ay += ((bounds.y + bounds.h - 24) as f32 - f.screen_y) * 0.85;
    }
    if let Some((x, y, weight)) = attraction {
        let dx = x - f.screen_x;
        let dy = y - f.screen_y;
        let distance = dx.hypot(dy).max(1.);
        ax += dx / distance * speed * 1.5 * weight;
        ay += dy / distance * speed * 1.5 * weight;
    }
    let (dx, dy, fleeing) = if let Some((cursor_x, cursor_y)) = cursor {
        let dx = f.screen_x - cursor_x;
        let dy = f.screen_y - cursor_y;
        (
            dx,
            dy,
            dx * dx + dy * dy < (radius * profile.cursor_radius).powi(2),
        )
    } else {
        (0., 0., false)
    };
    let target = (f.habitat_goal == HabitatGoal::Stay)
        .then(|| {
            neighbors
                .food
                .iter()
                .filter_map(|food| {
                    if !can_access_food(f, food, neighbors.tanks) {
                        return None;
                    }
                    let bounds = food_bounds(food, neighbors.pools)?;
                    let distance = (food.x - f.screen_x).hypot(food.y - f.screen_y);
                    if distance > food_smell_radius
                        || food_intercept(f, food, bounds, speed).is_none()
                    {
                        return None;
                    }
                    Some((food, distance))
                })
                .min_by(|a, b| a.1.total_cmp(&b.1))
        })
        .flatten();
    f.target_food_id = if fleeing {
        None
    } else {
        target.map(|(food, _)| food.id)
    };
    if f.state != FishState::Evacuate {
        f.state = if fleeing {
            FishState::FleeCursor
        } else if target.is_some() {
            FishState::SeekFood
        } else {
            FishState::SwimIdle
        };
    }
    if fleeing {
        ax += if dx.abs() + dy.abs() < 0.1 {
            speed * profile.cursor_force
        } else {
            dx * profile.cursor_force
        };
        ay += dy * profile.cursor_force;
    }
    let dash = species.behavior == BehaviorArchetype::PatrolPredator
        && (f.visual_phase + f.id as f32 * 1.7).rem_euclid(8.) < 0.45;
    if dash {
        let length = f.vx.hypot(f.vy).max(1.);
        ax += f.vx / length * speed * 5.;
        ay += f.vy / length * speed * 5.;
    }
    let desired = if !fleeing {
        target.map(|(food, _)| {
            let dx = food.x - f.screen_x;
            let dy = food.y - f.screen_y;
            let ((ux, uy), ratio) = scent_direction(
                dx,
                dy,
                food_smell_radius,
                scent_sample(f.id, f.visual_phase),
            );
            let heading = if dx.hypot(dy) < 0.001 {
                let length = f.vx.hypot(f.vy).max(0.001);
                (f.vx / length, f.vy / length)
            } else {
                (ux, uy)
            };
            let sprint = forage_speed(speed, ratio);
            (heading.0 * sprint, heading.1 * sprint)
        })
    } else {
        None
    };
    let desired = desired.unwrap_or_else(|| {
        let mut heading = (
            f.vx + ax * dt * profile.turning,
            f.vy + ay * dt * profile.turning,
        );
        if !fleeing {
            if let Some((x, y, weight)) = attraction {
                heading.0 += (x - f.screen_x) * weight;
                heading.1 += (y - f.screen_y) * weight;
            }
        }
        let length = heading.0.hypot(heading.1);
        let unit = if length > 0.001 {
            (heading.0 / length, heading.1 / length)
        } else {
            (1.0, 0.0)
        };
        let target_speed = if dash {
            speed * 2.3
        } else if fleeing {
            speed * 2.0
        } else {
            speed
        };
        (unit.0 * target_speed, unit.1 * target_speed)
    });
    integrate_steering(f, desired, speed * 8.0, dt);
    f.screen_x += f.vx * dt;
    f.screen_y += f.vy * dt;
    update_facing(f);
}
pub fn contain(f: &mut Fish, r: Rect) {
    // Tank boundaries use screen-space anchors so overlapping pools stay connected.
    let left = r.x as f32;
    let right = (r.x + r.w).max(r.x) as f32;
    let top = r.y as f32;
    let bottom = (r.y + r.h).max(r.y) as f32;
    if f.screen_x < left {
        f.screen_x = left;
        f.vx = f.vx.abs();
    }
    if f.screen_x > right {
        f.screen_x = right;
        f.vx = -f.vx.abs();
    }
    if f.screen_y < top {
        f.screen_y = top;
        f.vy = f.vy.abs();
    }
    if f.screen_y > bottom {
        f.screen_y = bottom;
        f.vy = -f.vy.abs();
    }
}

pub fn reflect_if_inside(f: &mut Fish, bounds: Rect, previous: (f32, f32)) -> bool {
    if !bounds.contains(previous.0, previous.1) {
        return false;
    }
    contain(f, bounds);
    true
}

pub fn overflow_impulse(f: &mut Fish, bounds: Rect) {
    let nearest_x = f
        .screen_x
        .clamp(bounds.x as f32, (bounds.x + bounds.w) as f32);
    let nearest_y = f
        .screen_y
        .clamp(bounds.y as f32, (bounds.y + bounds.h) as f32);
    let dx = f.screen_x - nearest_x;
    let dy = f.screen_y - nearest_y;
    let distance = dx.hypot(dy).max(0.001);
    f.vx = dx / distance * 70. + f.vx * 0.2;
    f.vy = dy / distance * 70. + f.vy * 0.2;
}

pub fn place_inside(f: &mut Fish, r: Rect) {
    let seed = (f.id as u64).wrapping_mul(2654435761);
    let fx = 0.2 + (seed % 601) as f32 / 1000.;
    let fy = 0.2 + ((seed / 601) % 601) as f32 / 1000.;
    f.screen_x = r.x as f32 + (r.w - 60).max(0) as f32 * fx;
    f.screen_y = r.y as f32 + 13_f32.min(r.h as f32) + (r.h - 17).max(0) as f32 * fy;
}

pub fn exit_target(_f: &Fish, r: Rect) -> (f32, f32) {
    (
        (r.x + 12).min(r.x + r.w - 1) as f32,
        (r.y + 12).min(r.y + r.h - 1) as f32,
    )
}

pub fn steer_to_exit(f: &mut Fish, bounds: Rect, dt: f32) {
    let (x, y) = exit_target(f, bounds);
    let length = (x - f.screen_x).hypot(y - f.screen_y).max(1.);
    f.vx += (x - f.screen_x) / length * 40. * dt;
    f.vy += (y - f.screen_y) / length * 40. * dt;
}

pub fn update_food(food: &mut Food, dt: f32) {
    if dt <= 0. {
        return;
    }
    let damping = (-FOOD_DAMPING * dt).exp();
    let drift = (1. - damping) / FOOD_DAMPING;
    food.x += food.vx * drift;
    food.y += food.vy * drift;
    food.vx *= damping;
    food.vy *= damping;
    if food.vx.hypot(food.vy) < 0.05 {
        food.vx = 0.;
        food.vy = 0.;
    }
    food.age += dt;
}

pub fn at_exit(f: &Fish, r: Rect) -> bool {
    let (x, y) = exit_target(f, r);
    (f.screen_x - x).hypot(f.screen_y - y) <= 18.
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn posterior_normalizes_and_full_containers_have_zero_probability() {
        let evidence = [
            PosteriorEvidence {
                visit_score: 0.0,
                recency_rank: None,
                current_fish: 0,
                max_capacity: 10,
                distance: 50.0,
            },
            PosteriorEvidence {
                visit_score: 8.0,
                recency_rank: Some(0),
                current_fish: 0,
                max_capacity: 10,
                distance: 100.0,
            },
            PosteriorEvidence {
                visit_score: 20.0,
                recency_rank: Some(1),
                current_fish: 10,
                max_capacity: 10,
                distance: 10.0,
            },
        ];
        let posterior = normalized_posteriors(&evidence);
        assert!((posterior.iter().sum::<f32>() - 1.0).abs() < 1e-6);
        assert_eq!(posterior[2], 0.0);
        assert!(posterior[1] > posterior[0]);
        assert_eq!(weighted_index(&posterior, 0.0), Some(0));
        assert_eq!(weighted_index(&posterior, 0.9), Some(1));
    }

    #[test]
    fn desktop_share_follows_active_hours() {
        let folders = [PosteriorEvidence {
            visit_score: 30.0,
            recency_rank: Some(0),
            current_fish: 0,
            max_capacity: 64,
            distance: 300.0,
        }];
        let active = habitat_posteriors(&folders, true);
        let inactive = habitat_posteriors(&folders, false);
        assert!((active.iter().sum::<f32>() - 1.0).abs() < 1e-6);
        assert!((inactive.iter().sum::<f32>() - 1.0).abs() < 1e-6);
        assert!((active[0] - 0.90).abs() < 1e-6);
        assert!((inactive[0] - 0.10).abs() < 1e-6);
        assert_eq!(habitat_posteriors(&[], false), vec![1.0]);
    }

    #[test]
    fn local_folder_posterior_reserves_thirty_percent_for_available_children() {
        let children = [
            PosteriorEvidence {
                visit_score: 0.0,
                recency_rank: None,
                current_fish: 0,
                max_capacity: 10,
                distance: 900.0,
            },
            PosteriorEvidence {
                visit_score: 0.0,
                recency_rank: Some(0),
                current_fish: 10,
                max_capacity: 10,
                distance: 10.0,
            },
        ];
        let posterior = local_folder_posteriors(&children);
        assert!((posterior.iter().sum::<f32>() - 1.0).abs() < 1e-6);
        assert_eq!(posterior[0], 0.45);
        assert_eq!(posterior[1], 0.25);
        assert!((posterior[2] - 0.30).abs() < 1e-6);
        assert_eq!(posterior[3], 0.0);
        let entries = (0..10_000)
            .filter(|index| {
                weighted_index(&posterior, (*index as f32 + 0.5) / 10_000.0)
                    .is_some_and(|choice| choice >= 2)
            })
            .count();
        assert!((2_500..=3_500).contains(&entries));
    }

    #[test]
    fn portal_capture_accepts_icon_area_and_crossing_at_physical_pixels() {
        let icon = Rect {
            x: 100,
            y: 100,
            w: 40,
            h: 40,
        };
        assert!(portal_capture((150.0, 120.0), (140.0, 120.0), icon));
        assert!(portal_capture((80.0, 120.0), (160.0, 120.0), icon));
        assert!(!portal_capture((80.0, 165.0), (160.0, 165.0), icon));
        let wide_icon = Rect {
            x: 100,
            y: 100,
            w: 84,
            h: 84,
        };
        assert!(portal_capture((220.0, 142.0), (200.0, 142.0), wide_icon));
    }
    fn fish_at(id: usize, x: f32, y: f32, owner: u64, path: &str) -> Fish {
        Fish {
            id,
            species_id: 1,
            screen_x: x,
            screen_y: y,
            vx: 0.,
            vy: 0.,
            state: FishState::SwimIdle,
            owner_window_id: owner,
            current_container: path.into(),
            depth: u32::from(owner != 0),
            dormant: false,
            transition_cooldown: 0.,
            last_portal: None,
            decision_timer: 0.,
            dwell_timer: 300.,
            facing_left: false,
            visual_phase: 0.,
            flare_timer: 0.,
            bubble_timer: 0.,
            habitat_goal: HabitatGoal::Stay,
            target_food_id: None,
            was_active: false,
            decision_delay: None,
        }
    }

    #[test]
    fn species_archetypes_change_motion_and_facing_holds_through_deadzone() {
        let species: Vec<Species> =
            serde_json::from_str(include_str!("../../assets/species.json")).unwrap();
        let schooling = behavior_profile(BehaviorArchetype::Schooling);
        let graceful = behavior_profile(BehaviorArchetype::GracefulCruiser);
        let territorial = behavior_profile(BehaviorArchetype::Territorial);
        let bottom = behavior_profile(BehaviorArchetype::BottomDweller);
        let predator = behavior_profile(BehaviorArchetype::PatrolPredator);
        assert!(schooling.cohesion > graceful.cohesion && schooling.turning > graceful.turning);
        assert_eq!(territorial.cohesion, 0.);
        assert!(graceful.preferred_weight > schooling.preferred_weight);
        assert!(bottom.turning > predator.turning);
        let mut fish = fish_at(0, 100., 100., 0, "/Desktop");
        fish.vx = -13.;
        update_facing(&mut fish);
        assert!(fish.facing_left);
        fish.vx = 0.;
        update_facing(&mut fish);
        assert!(fish.facing_left);
        fish.vx = 13.;
        update_facing(&mut fish);
        assert!(!fish.facing_left);
        let betta = species
            .iter()
            .find(|species| species.behavior == BehaviorArchetype::Territorial)
            .unwrap();
        let peer = fish_at(1, 105., 100., 0, "/Desktop");
        steer(
            &mut fish,
            betta,
            &Neighbors {
                fish: &[peer],
                species: &species,
                food: &[],
                tanks: &[0],
                pools: &[],
            },
            Rect {
                x: 0,
                y: 0,
                w: 500,
                h: 500,
            },
            None,
            50.,
            260.,
            30.,
            None,
            0.05,
        );
        assert!(fish.flare_timer > 0.);
    }

    #[test]
    fn wall_reflection_requires_a_previous_position_inside_the_tank() {
        let bounds = Rect {
            x: 100,
            y: 100,
            w: 300,
            h: 300,
        };
        let mut fish = fish_at(0, 410., 200., 10, "/Desktop/folder");
        fish.vx = 30.;
        assert!(reflect_if_inside(&mut fish, bounds, (390., 200.)));
        assert_eq!(fish.screen_x, 400.);
        assert_eq!(fish.vx, -30.);
        fish.screen_x = 410.;
        fish.vx = 30.;
        assert!(!reflect_if_inside(&mut fish, bounds, (410., 200.)));
        assert_eq!(fish.screen_x, 410.);
        assert_eq!(fish.vx, 30.);
    }

    fn pellet(id: u64, x: f32, y: f32, owner: Option<u64>, path: &str) -> Food {
        Food {
            id,
            x,
            y,
            vx: 20.,
            vy: 0.,
            container_path: path.into(),
            owner_window_id: owner,
            age: 0.,
        }
    }

    #[test]
    fn food_access_requires_exact_container_or_connected_windows() {
        let fish = fish_at(0, 100., 100., 10, "/Desktop/a");
        assert!(can_access_food(
            &fish,
            &pellet(1, 120., 100., Some(10), "/Desktop/a"),
            &[10]
        ));
        assert!(!can_access_food(
            &fish,
            &pellet(2, 120., 100., Some(10), "/Desktop/b"),
            &[10]
        ));
        assert!(!can_access_food(
            &fish,
            &pellet(3, 120., 100., Some(11), "/Desktop/b"),
            &[10]
        ));
        assert!(can_access_food(
            &fish,
            &pellet(3, 120., 100., Some(11), "/Desktop/b"),
            &[10, 11]
        ));
        assert!(!can_access_food(
            &fish,
            &pellet(4, 120., 100., None, "/Desktop"),
            &[10, 11]
        ));
        let desktop = fish_at(1, 100., 100., 0, "/Desktop");
        assert!(can_access_food(
            &desktop,
            &pellet(4, 120., 100., None, "/Desktop"),
            &[0]
        ));
        assert!(!can_access_food(
            &desktop,
            &pellet(1, 120., 100., Some(10), "/Desktop/a"),
            &[0]
        ));
    }

    #[test]
    fn unreachable_food_is_ignored_and_reachable_food_is_led() {
        let bounds = Rect {
            x: 0,
            y: 0,
            w: 500,
            h: 500,
        };
        let fish = fish_at(0, 100., 100., 0, "/Desktop");
        let mut food = pellet(1, 130., 130., None, "/Desktop");
        food.vy = -100.;
        let ((target_x, target_y), travel) = food_intercept(&fish, &food, bounds, 30.).unwrap();
        let lead = (travel * 0.6).min(0.5);
        let drift = (1. - (-FOOD_DAMPING * lead).exp()) / FOOD_DAMPING;
        assert!((target_x - (food.x + food.vx * drift)).abs() < 1e-5);
        assert!((target_y - (food.y + food.vy * drift)).abs() < 1e-5);
        food.x = 510.;
        assert!(food_intercept(&fish, &food, bounds, 30.).is_none());
        food.age = 119.95;
        food.x = 130.;
        food.y = 130.;
        assert!(food_remaining_time(&food, bounds) < 0.1);
        assert!(food_intercept(&fish, &food, bounds, 30.).is_none());
    }

    #[test]
    fn nearest_pellet_wins_even_when_other_fish_chase_it() {
        let pool = WindowPool {
            window_id: 0,
            target_path: "/Desktop".into(),
            bounds: Rect {
                x: 0,
                y: 0,
                w: 500,
                h: 500,
            },
            is_minimized: false,
        };
        let mut fish = fish_at(0, 50., 100., 0, "/Desktop");
        let pursuers: Vec<_> = (0..3)
            .map(|index| {
                let mut peer = fish_at(index + 1, 110. + index as f32, 100., 0, "/Desktop");
                peer.state = FishState::SeekFood;
                peer.target_food_id = Some(1);
                peer
            })
            .collect();
        let food = [
            pellet(1, 120., 100., None, "/Desktop"),
            pellet(2, 140., 100., None, "/Desktop"),
        ];
        let species: Vec<Species> =
            serde_json::from_str(include_str!("../../assets/species.json")).unwrap();
        steer(
            &mut fish,
            &species[0],
            &Neighbors {
                fish: &pursuers,
                species: &species,
                food: &food,
                tanks: &[0],
                pools: &[pool],
            },
            Rect {
                x: 0,
                y: 0,
                w: 500,
                h: 500,
            },
            Some((-1000., -1000.)),
            50.,
            260.,
            30.,
            None,
            0.1,
        );
        assert_eq!(fish.target_food_id, Some(1));
        assert_eq!(fish.state, FishState::SeekFood);
    }

    #[test]
    fn smell_radius_includes_boundary_and_ignores_pellets_beyond_it() {
        let pool = WindowPool {
            window_id: 0,
            target_path: "/Desktop".into(),
            bounds: Rect {
                x: 0,
                y: 0,
                w: 1000,
                h: 1000,
            },
            is_minimized: false,
        };
        let species: Vec<Species> =
            serde_json::from_str(include_str!("../../assets/species.json")).unwrap();
        let mut fish = fish_at(0, 100., 100., 0, "/Desktop");
        let far = pellet(1, 361., 100., None, "/Desktop");
        let boundary = pellet(2, 360., 100., None, "/Desktop");
        let far_only = [far.clone()];
        let both = [far, boundary];
        for (food, expected) in [(&far_only[..], None), (&both[..], Some(2))] {
            steer(
                &mut fish,
                &species[0],
                &Neighbors {
                    fish: &[],
                    species: &species,
                    food,
                    tanks: &[0],
                    pools: std::slice::from_ref(&pool),
                },
                pool.bounds,
                None,
                50.,
                260.,
                30.,
                None,
                0.0,
            );
            assert_eq!(fish.target_food_id, expected);
        }
    }

    #[test]
    fn scent_noise_scales_with_distance_and_refreshes_quarterly() {
        let (far, far_ratio) = scent_direction(260., 0., 260., 1.);
        let (near, near_ratio) = scent_direction(26., 0., 260., 1.);
        let (at_food, zero_ratio) = scent_direction(0., 0., 260., 1.);
        assert_eq!((far_ratio, near_ratio, zero_ratio), (1., 0.1, 0.));
        assert!((far.1.atan2(far.0) - 0.65).abs() < 1e-6);
        assert!((near.1.atan2(near.0) - 0.065).abs() < 1e-6);
        assert!(at_food.1.abs() < 1e-6);
        assert_eq!(scent_sample(7, 0.01), scent_sample(7, 0.24));
        assert_ne!(scent_sample(7, 0.24), scent_sample(7, 0.25));
        assert!((-1.0..=1.0).contains(&scent_sample(7, 0.25)));
    }

    #[test]
    fn forage_sprint_speed_rises_as_fish_gets_close() {
        assert!((forage_speed(30., 1.) - 40.5).abs() < 1e-5);
        assert!((forage_speed(30., 0.) - 54.).abs() < 1e-5);

        let pool = WindowPool {
            window_id: 0,
            target_path: "/Desktop".into(),
            bounds: Rect {
                x: 0,
                y: 0,
                w: 1000,
                h: 1000,
            },
            is_minimized: false,
        };
        let species: Vec<Species> =
            serde_json::from_str(include_str!("../../assets/species.json")).unwrap();
        let food = [pellet(1, 350., 100., None, "/Desktop")];
        let mut fish = fish_at(0, 100., 100., 0, "/Desktop");
        for _ in 0..5 {
            let before = fish.vx.hypot(fish.vy);
            steer(
                &mut fish,
                &species[0],
                &Neighbors {
                    fish: &[],
                    species: &species,
                    food: &food,
                    tanks: &[0],
                    pools: std::slice::from_ref(&pool),
                },
                pool.bounds,
                None,
                50.,
                260.,
                30.,
                None,
                0.1,
            );
            assert!(fish.vx.hypot(fish.vy) - before <= 24.01);
        }
        assert_eq!(fish.state, FishState::SeekFood);
        assert!(fish.vx.hypot(fish.vy) > 30.);
    }

    #[test]
    fn turn_limit_carries_momentum_through_a_curved_overshoot() {
        let mut fish = fish_at(0, 100., 100., 0, "/Desktop");
        fish.vx = 54.;
        let mut previous_heading = 0.0_f32;
        let mut saw_sideways_motion = false;
        for tick in 0..12 {
            integrate_steering(&mut fish, (-54., 0.), 240., 0.1);
            let heading = fish.vy.atan2(fish.vx);
            let delta = (heading - previous_heading + std::f32::consts::PI)
                .rem_euclid(std::f32::consts::TAU)
                - std::f32::consts::PI;
            assert!(delta.abs() <= MAX_TURN_RATE * 0.1 + 1e-5);
            if tick == 0 {
                assert!(fish.vx > 0.);
            }
            fish.screen_x += fish.vx * 0.1;
            fish.screen_y += fish.vy * 0.1;
            saw_sideways_motion |= fish.screen_y < 99.;
            previous_heading = heading;
        }
        assert!(saw_sideways_motion);
        assert!(fish.vx < 0.);
    }
    #[test]
    fn radial_food_velocity_varies_and_decelerates_to_rest() {
        use rand::{rngs::StdRng, SeedableRng};
        let mut rng = StdRng::seed_from_u64(42);
        let velocities: Vec<_> = (0..100).map(|_| food_burst_velocity(&mut rng)).collect();
        assert!(velocities
            .iter()
            .all(|(vx, vy)| { (35.0..=185.0).contains(&vx.hypot(*vy)) }));
        assert!(velocities.iter().any(|(vx, vy)| *vx > 0. && *vy > 0.));
        assert!(velocities.iter().any(|(vx, vy)| *vx < 0. && *vy < 0.));
        let speeds: Vec<_> = velocities.iter().map(|(vx, vy)| vx.hypot(*vy)).collect();
        assert!(speeds.iter().copied().fold(f32::INFINITY, f32::min) < 80.);
        assert!(speeds.iter().copied().fold(0., f32::max) > 140.);
        let mut food = Food {
            id: 1,
            x: 100.,
            y: 100.,
            vx: 180.,
            vy: 0.,
            container_path: "/Desktop".into(),
            owner_window_id: None,
            age: 0.,
        };
        update_food(&mut food, 0.1);
        assert!((food.vx - 180. * (-0.45_f32).exp()).abs() < 1e-4);
        assert_eq!(food.y, 100.);
        assert!(food.x > 100.);
        for _ in 0..30 {
            update_food(&mut food, 0.1);
        }
        assert_eq!(food.vx, 0.);
        assert_eq!(food.vy, 0.);
        assert!((food.x - 140.).abs() < 0.1);
    }
    #[test]
    fn connections_are_transitive_but_desktop_is_not_a_bridge() {
        let pool = |id, x| WindowPool {
            window_id: id,
            target_path: "/Desktop".into(),
            bounds: Rect {
                x,
                y: 0,
                w: 100,
                h: 100,
            },
            is_minimized: false,
        };
        let pools = vec![
            pool(0, 0),
            pool(1, 0),
            pool(2, 80),
            pool(3, 160),
            pool(4, 500),
        ];
        assert_eq!(connected_windows(1, &pools), vec![1, 2, 3]);
        assert_eq!(connected_windows(0, &pools), vec![0]);
        assert_eq!(connected_windows(4, &pools), vec![4]);
    }
}
