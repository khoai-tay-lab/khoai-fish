use super::types::*;
pub struct Neighbors<'a> {
    pub fish: &'a [Fish],
    pub food: &'a [Food],
    pub tanks: &'a [u64],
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
    cursor: (f32, f32),
    radius: f32,
    speed: f32,
    attraction: Option<(f32, f32)>,
    dt: f32,
) {
    if f.state == FishState::Evacuate {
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
    if let Some((x, y)) = attraction {
        let dx = x - f.screen_x;
        let dy = y - f.screen_y;
        let distance = dx.hypot(dy).max(1.);
        ax += dx / distance * speed * 1.5;
        ay += dy / distance * speed * 1.5;
    }
    let dx = f.screen_x - cursor.0;
    let dy = f.screen_y - cursor.1;
    let fleeing = dx * dx + dy * dy < radius * radius;
    let target = (f.habitat_goal == HabitatGoal::Stay)
        .then(|| {
            neighbors
                .food
                .iter()
                .filter(|p| neighbors.tanks.contains(&p.owner_window_id))
                .min_by(|a, b| {
                    ((a.x - f.screen_x).powi(2) + (a.y - f.screen_y).powi(2))
                        .total_cmp(&((b.x - f.screen_x).powi(2) + (b.y - f.screen_y).powi(2)))
                })
        })
        .flatten();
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
    } else if let Some(p) = target {
        ax += (p.x - f.screen_x) * 3.;
        ay += (p.y - f.screen_y) * 3.;
    }
    f.vx += ax * dt;
    f.vy += ay * dt;
    let length = f.vx.hypot(f.vy).max(0.001);
    let cap = speed
        * if f.state == FishState::SwimIdle {
            1.
        } else {
            2.
        };
    let desired = length.clamp(speed * 0.4, cap);
    f.vx = f.vx / length * desired;
    f.vy = f.vy / length * desired;
    if !fleeing && target.is_none() {
        if let Some((x, y)) = attraction {
            let dx = x - f.screen_x;
            let dy = y - f.screen_y;
            let distance = dx.hypot(dy);
            if distance > 1. {
                let blend = 1. - (-5. * dt).exp();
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

pub fn place_inside(f: &mut Fish, r: Rect) {
    let seed = (f.id as u64).wrapping_mul(2654435761);
    let fx = 0.2 + (seed % 601) as f32 / 1000.;
    let fy = 0.2 + ((seed / 601) % 601) as f32 / 1000.;
    f.screen_x = r.x as f32 + (r.w - 60).max(0) as f32 * fx;
    f.screen_y = r.y as f32 + 13_f32.min(r.h as f32) + (r.h - 17).max(0) as f32 * fy;
}

pub fn exit_target(f: &Fish, r: Rect) -> (f32, f32) {
    let left = (r.x as f32, r.center().1);
    let top = (r.center().0, r.y as f32);
    if (f.screen_x - left.0).hypot(f.screen_y - left.1)
        <= (f.screen_x - top.0).hypot(f.screen_y - top.1)
    {
        left
    } else {
        top
    }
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
    food.vy += 190. * dt;
    food.x += food.vx * dt;
    food.y += food.vy * dt;
    food.age += dt;
}

pub fn at_exit(f: &Fish, r: Rect) -> bool {
    (f.screen_x <= r.x as f32 + 12. && (f.screen_y - r.center().1).abs() <= 24.)
        || (f.screen_y <= r.y as f32 + 12. && (f.screen_x - r.center().0).abs() <= 24.)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn food_launch_rises_then_falls_with_drag() {
        let mut food = Food {
            x: 100.,
            y: 100.,
            vx: 50.,
            vy: -150.,
            owner_window_id: 0,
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
