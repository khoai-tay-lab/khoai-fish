use super::types::*;
pub const FOOD_LIFETIME: f32 = 20.;
const FOOD_GRAVITY: f32 = 190.;
const FORAGE_SPEED_MULTIPLIER: f32 = 1.85;

pub struct Neighbors<'a> {
    pub fish: &'a [Fish],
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

pub fn food_remaining_time(food: &Food, bounds: Rect) -> f32 {
    let lifetime = (FOOD_LIFETIME - food.age).max(0.);
    let distance = (bounds.y + bounds.h) as f32 - food.y;
    if lifetime == 0. || distance <= 0. {
        return 0.;
    }
    let to_bottom =
        (-food.vy + (food.vy * food.vy + 2. * FOOD_GRAVITY * distance).sqrt()) / FOOD_GRAVITY;
    lifetime.min(to_bottom)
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
    Some(((food.x + food.vx * lead, food.y + food.vy * lead), travel))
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
    neighbors: &Neighbors<'_>,
    cursor: Option<(f32, f32)>,
    radius: f32,
    speed: f32,
    attraction: Option<(f32, f32, f32)>,
    dt: f32,
) {
    if f.state == FishState::Evacuate {
        f.target_food_id = None;
        f.screen_x += f.vx * dt;
        f.screen_y += f.vy * dt;
        let decay = (-0.6 * dt).exp();
        f.vx *= decay;
        f.vy *= decay;
        return;
    }
    let (mut ax, mut ay, mut cx, mut cy, mut vx, mut vy, mut n) = (0., 0., 0., 0., 0., 0., 0.);
    for p in neighbors
        .fish
        .iter()
        .filter(|p| !p.dormant && p.id != f.id && neighbors.tanks.contains(&p.owner_window_id))
    {
        let dx = f.screen_x - p.screen_x;
        let dy = f.screen_y - p.screen_y;
        let d2 = dx * dx + dy * dy;
        if d2 < 10000. {
            cx += p.screen_x;
            cy += p.screen_y;
            vx += p.vx;
            vy += p.vy;
            n += 1.;
            if d2 < 900. {
                ax += dx / d2.max(1.) * 900.;
                ay += dy / d2.max(1.) * 900.;
            }
        }
    }
    if n > 0. {
        ax += (cx / n - f.screen_x) * 0.15 + (vx / n - f.vx) * 0.5;
        ay += (cy / n - f.screen_y) * 0.15 + (vy / n - f.vy) * 0.5;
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
        (dx, dy, dx * dx + dy * dy < radius * radius)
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
                    let (point, travel) = food_intercept(f, food, bounds, speed)?;
                    let distance = (food.x - f.screen_x).hypot(food.y - f.screen_y);
                    let competitors = neighbors
                        .fish
                        .iter()
                        .filter(|peer| {
                            !peer.dormant
                                && peer.state == FishState::SeekFood
                                && neighbors.tanks.contains(&peer.owner_window_id)
                                && peer.target_food_id == Some(food.id)
                                && (food.x - peer.screen_x).hypot(food.y - peer.screen_y) < distance
                        })
                        .take(3)
                        .count();
                    (competitors < 3).then_some((food, point, travel, competitors))
                })
                .min_by(|a, b| a.3.cmp(&b.3).then_with(|| a.2.total_cmp(&b.2)))
        })
        .flatten();
    f.target_food_id = if fleeing {
        None
    } else {
        target.map(|(food, _, _, _)| food.id)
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
            speed * 8.
        } else {
            dx * 8.
        };
        ay += dy * 8.;
    } else if let Some((_, (target_x, target_y), _, _)) = target {
        ax += (target_x - f.screen_x) * 3.;
        ay += (target_y - f.screen_y) * 3.;
    }
    f.vx += ax * dt;
    f.vy += ay * dt;
    let length = f.vx.hypot(f.vy).max(0.001);
    let cap = speed
        * match f.state {
            FishState::SwimIdle => 1.,
            FishState::SeekFood => FORAGE_SPEED_MULTIPLIER,
            _ => 2.,
        };
    let desired = length.clamp(speed * 0.4, cap);
    f.vx = f.vx / length * desired;
    f.vy = f.vy / length * desired;
    if !fleeing && target.is_none() {
        if let Some((x, y, weight)) = attraction {
            let dx = x - f.screen_x;
            let dy = y - f.screen_y;
            let distance = dx.hypot(dy);
            if distance > 1. {
                let blend = 1. - (-5. * weight * dt).exp();
                f.vx += (dx / distance * speed - f.vx) * blend;
                f.vy += (dy / distance * speed - f.vy) * blend;
            }
        }
    }
    f.screen_x += f.vx * dt;
    f.screen_y += f.vy * dt;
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
    food.vx *= 0.96;
    food.vy += FOOD_GRAVITY * dt;
    food.x += food.vx * dt;
    food.y += food.vy * dt;
    food.age += dt;
}

pub fn at_exit(f: &Fish, r: Rect) -> bool {
    let (x, y) = exit_target(f, r);
    (f.screen_x - x).hypot(f.screen_y - y) <= 18.
}

#[cfg(test)]
mod tests {
    use super::*;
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
            offscreen_migration_timer: 0.,
            habitat_goal: HabitatGoal::Stay,
            target_food_id: None,
        }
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
        assert!((target_x - (food.x + food.vx * lead)).abs() < 1e-5);
        assert!((target_y - (food.y + food.vy * lead)).abs() < 1e-5);
        food.x = 480.;
        food.y = 480.;
        food.vy = 120.;
        assert!(food_remaining_time(&food, bounds) < 0.2);
        assert!(food_intercept(&fish, &food, bounds, 30.).is_none());
        food.age = 19.95;
        food.y = 130.;
        assert!(food_intercept(&fish, &food, bounds, 30.).is_none());
    }

    #[test]
    fn three_closer_pursuers_redirect_fish_to_another_pellet() {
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
        steer(
            &mut fish,
            &Neighbors {
                fish: &pursuers,
                food: &food,
                tanks: &[0],
                pools: &[pool],
            },
            Some((-1000., -1000.)),
            50.,
            30.,
            None,
            0.1,
        );
        assert_eq!(fish.target_food_id, Some(2));
        assert_eq!(fish.state, FishState::SeekFood);
    }
    #[test]
    fn food_launch_rises_then_falls_with_drag() {
        let mut food = Food {
            id: 1,
            x: 100.,
            y: 100.,
            vx: 50.,
            vy: -150.,
            container_path: "/Desktop".into(),
            owner_window_id: None,
            age: 0.,
        };
        update_food(&mut food, 0.1);
        assert!((food.vx - 48.).abs() < 1e-5);
        assert!((food.vy + 131.).abs() < 1e-5);
        assert!(food.x > 100. && food.y < 100.);
        for _ in 0..20 {
            update_food(&mut food, 0.1);
        }
        assert!(food.vy > 0.);
        assert!(food.vx < 48.);
        assert!(food.y > 100.);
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
