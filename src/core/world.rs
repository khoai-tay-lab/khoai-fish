use super::{circadian, physics, types::*};
use rand::Rng;
use std::path::{Path, PathBuf};

pub struct World {
    pub fish: Vec<Fish>,
    pub food: Vec<Food>,
    pub pools: Vec<WindowPool>,
    pub species: Vec<Species>,
    pub config: Config,
    pub containers: Vec<PathBuf>,
}
impl World {
    pub fn new(
        config: Config,
        species: Vec<Species>,
        desktop: PathBuf,
        bounds: Rect,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        config.validate()?;
        if species.is_empty() {
            return Err("No species defined".into());
        }
        let mut ids = std::collections::HashSet::new();
        for s in &species {
            if !ids.insert(s.id)
                || s.name.is_empty()
                || !s.base_speed.is_finite()
                || s.base_speed <= 0.
                || s.active_start_hour > 23
                || s.active_end_hour > 23
                || s.color > 0xffffff
                || [
                    &s.sprite_right,
                    &s.sprite_left,
                    &s.sprite_up,
                    &s.sprite_down,
                ]
                .iter()
                .any(|s| s.is_empty() || s.len() > 10 || !s.bytes().all(|b| (32..127).contains(&b)))
            {
                return Err("Invalid species definition".into());
            }
        }
        let mut rng = rand::thread_rng();
        let fish = (0..config.total_fish)
            .map(|id| {
                let s = &species[id % species.len()];
                let (x, y) = bounds.center();
                Fish {
                    id,
                    species_id: s.id,
                    screen_x: x + rng.gen_range(-100.0..100.0),
                    screen_y: y + rng.gen_range(-100.0..100.0),
                    vx: s.base_speed * 25.,
                    vy: rng.gen_range(-15.0..15.0),
                    state: FishState::SwimIdle,
                    owner_window_id: 0,
                    current_container: desktop.clone(),
                    depth: 0,
                    dormant: false,
                    transition_cooldown: 0.,
                }
            })
            .collect();
        Ok(Self {
            fish,
            food: vec![],
            pools: vec![WindowPool {
                window_id: 0,
                target_path: desktop,
                bounds,
                is_minimized: false,
            }],
            species,
            config,
            containers: vec![],
        })
    }
    pub fn sync_pools(&mut self, mut pools: Vec<WindowPool>, bounds: Rect) {
        self.pools[0].bounds = bounds;
        for f in &mut self.fish {
            if f.owner_window_id == 0 {
                continue;
            }
            let old = self.pools.iter().find(|p| p.window_id == f.owner_window_id);
            if let Some(new) = pools.iter().find(|p| {
                (p.window_id == f.owner_window_id
                    || (f.dormant && p.target_path == f.current_container))
                    && !p.is_minimized
            }) {
                if let Some(old) = old {
                    f.screen_x += (new.bounds.x - old.bounds.x) as f32;
                    f.screen_y += (new.bounds.y - old.bounds.y) as f32;
                }
                f.owner_window_id = new.window_id;
                f.dormant = false;
                physics::contain(f, new.bounds);
            } else {
                f.dormant = true;
            }
        }
        self.pools.truncate(1);
        self.pools.append(&mut pools);
    }
    pub fn feed(&mut self, x: f32, y: f32) {
        if self.food.len() >= 256 {
            return;
        }
        if let Some(p) = self
            .pools
            .iter()
            .rev()
            .find(|p| !p.is_minimized && p.bounds.contains(x, y))
        {
            self.food.push(Food {
                x,
                y,
                vy: 18.,
                owner_window_id: p.window_id,
                age: 0.,
            });
        }
    }
    fn move_to(f: &mut Fish, path: &Path, pools: &[WindowPool], root: &Path) {
        f.current_container = path.to_path_buf();
        f.depth = path
            .strip_prefix(root)
            .map(|p| p.components().count() as u32)
            .unwrap_or(0);
        if let Some(p) = pools
            .iter()
            .find(|p| p.target_path == path && !p.is_minimized)
        {
            f.owner_window_id = p.window_id;
            f.dormant = false;
            physics::contain(f, p.bounds);
        } else {
            f.owner_window_id = u64::MAX;
            f.dormant = true;
        }
        f.transition_cooldown = 2.;
    }
    pub fn opened(&mut self, path: &Path) {
        let root = self.pools[0].target_path.clone();
        for f in &mut self.fish {
            if f.current_container == path && path != root {
                Self::move_to(f, path.parent().unwrap_or(&root), &self.pools, &root);
                // Evacuation always reaches a visible ancestor.
                while f.dormant {
                    let parent = f.current_container.parent().unwrap_or(&root).to_path_buf();
                    Self::move_to(f, &parent, &self.pools, &root);
                }
                f.state = FishState::Evacuate;
                f.vx *= 2.;
                f.vy = -80.;
            }
        }
    }
    pub fn removed(&mut self, path: &Path) {
        let root = self.pools[0].target_path.clone();
        self.pools
            .retain(|p| p.window_id == 0 || !p.target_path.starts_with(path));
        for f in &mut self.fish {
            if !f.current_container.starts_with(path) {
                continue;
            }
            let mut parent = f.current_container.clone();
            while parent.starts_with(path) && parent != root {
                parent = parent.parent().unwrap_or(&root).to_path_buf();
            }
            Self::move_to(f, &parent, &self.pools, &root);
            while f.dormant {
                parent = f.current_container.parent().unwrap_or(&root).to_path_buf();
                Self::move_to(f, &parent, &self.pools, &root);
            }
            f.state = FishState::Evacuate;
            f.vy = -80.;
        }
        self.containers.retain(|p| !p.starts_with(path));
    }
    pub fn step(&mut self, dt: f32, hour: u32, cursor: (f32, f32)) {
        let root = self.pools[0].target_path.clone();
        let peers = self.fish.clone();
        let mut rng = rand::thread_rng();
        for f in &mut self.fish {
            f.transition_cooldown = (f.transition_cooldown - dt).max(0.);
            if f.state == FishState::Evacuate && f.transition_cooldown == 0. {
                f.state = FishState::SwimIdle;
            }
            let s = self.species.iter().find(|s| s.id == f.species_id).unwrap();
            let active = circadian::is_species_active(s, hour);
            if f.transition_cooldown == 0. {
                if active && f.depth > 0 {
                    let tank = self.pools.iter().find(|p| p.window_id == f.owner_window_id);
                    let at_portal = tank
                        .map(|p| {
                            f.screen_x <= p.bounds.x as f32 + 15.
                                && (f.screen_y - p.bounds.center().1).abs() < 25.
                        })
                        .unwrap_or(true);
                    if f.dormant || at_portal {
                        let parent = f.current_container.parent().unwrap_or(&root).to_path_buf();
                        Self::move_to(f, &parent, &self.pools, &root);
                    } else if let Some(p) = tank {
                        f.vx = -s.base_speed * 25.;
                        f.vy = (p.bounds.center().1 - f.screen_y).clamp(-40., 40.);
                    }
                } else if !active {
                    // Closed containers use a bottom-edge portal; X11 does not expose icon geometry.
                    let children: Vec<_> = self
                        .containers
                        .iter()
                        .filter(|p| p.parent() == Some(f.current_container.as_path()))
                        .collect();
                    if !children.is_empty() {
                        let child = children[rng.gen_range(0..children.len())];
                        let encountered = f.dormant
                            || self
                                .pools
                                .iter()
                                .find(|p| p.target_path == **child)
                                .map(|p| p.bounds.contains(f.screen_x, f.screen_y))
                                .unwrap_or_else(|| {
                                    let r = self
                                        .pools
                                        .iter()
                                        .find(|p| p.window_id == f.owner_window_id)
                                        .unwrap_or(&self.pools[0])
                                        .bounds;
                                    f.screen_y >= (r.y + r.h - 25) as f32
                                });
                        if encountered {
                            f.transition_cooldown = 2.;
                            if rng.gen::<f32>()
                                < circadian::dive_probability(
                                    self.config.base_dive_probability,
                                    f.depth,
                                )
                            {
                                Self::move_to(f, child, &self.pools, &root);
                            }
                        }
                    }
                }
            }
            if f.dormant {
                continue;
            }
            physics::steer(
                f,
                &peers,
                &self.food,
                cursor,
                self.config.cursor_flee_radius,
                s.base_speed * 25.,
                dt,
            );
            transfer_owner(f, &self.pools, &root);
            let p = self
                .pools
                .iter()
                .find(|p| p.window_id == f.owner_window_id)
                .unwrap_or(&self.pools[0]);
            physics::contain(f, p.bounds);
            let r = self.pools[0].bounds;
            physics::contain(
                f,
                Rect {
                    x: r.x,
                    y: r.y + 13,
                    w: (r.w - 64).max(0),
                    h: (r.h - 16).max(0),
                },
            );
            self.food.retain(|p| {
                p.owner_window_id != f.owner_window_id
                    || (p.x - f.screen_x).hypot(p.y - f.screen_y) > 14.
            });
        }
        for p in &mut self.food {
            p.y += p.vy * dt;
            p.age += dt;
        }
        self.food.retain(|f| {
            f.age < 20.
                && self.pools.iter().any(|p| {
                    p.window_id == f.owner_window_id
                        && !p.is_minimized
                        && p.bounds.contains(f.x, f.y)
                })
        });
    }
}
pub fn transfer_owner(f: &mut Fish, pools: &[WindowPool], root: &Path) {
    // Desktop is a separate tank, never a bridge between disjoint windows.
    if f.owner_window_id == 0 {
        return;
    }
    let Some(owner) = pools.iter().find(|p| p.window_id == f.owner_window_id) else {
        return;
    };
    if let Some(next) = pools
        .iter()
        .filter(|p| {
            p.window_id != 0
                && !p.is_minimized
                && p.bounds.overlaps(&owner.bounds)
                && p.bounds.contains(f.screen_x, f.screen_y)
        })
        .min_by(|a, b| {
            let distance = |p: &WindowPool| {
                let (x, y) = p.bounds.center();
                (x - f.screen_x).powi(2) + (y - f.screen_y).powi(2)
            };
            distance(a).total_cmp(&distance(b))
        })
    {
        f.owner_window_id = next.window_id;
        f.current_container = next.target_path.clone();
        f.depth = next
            .target_path
            .strip_prefix(root)
            .map(|p| p.components().count() as u32)
            .unwrap_or(0);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn world() -> World {
        World::new(
            serde_json::from_str(include_str!("../../assets/config.json")).unwrap(),
            serde_json::from_str(include_str!("../../assets/species.json")).unwrap(),
            "/Desktop".into(),
            Rect {
                x: 0,
                y: 0,
                w: 1000,
                h: 700,
            },
        )
        .unwrap()
    }
    #[test]
    fn overlap_and_split() {
        let mut w = world();
        let a = WindowPool {
            window_id: 1,
            target_path: "/Desktop/a".into(),
            bounds: Rect {
                x: 0,
                y: 0,
                w: 300,
                h: 300,
            },
            is_minimized: false,
        };
        let mut b = WindowPool {
            window_id: 2,
            target_path: "/Desktop/b".into(),
            bounds: Rect {
                x: 200,
                y: 0,
                w: 300,
                h: 300,
            },
            is_minimized: false,
        };
        w.sync_pools(vec![a.clone(), b.clone()], w.pools[0].bounds);
        let f = &mut w.fish[0];
        f.owner_window_id = 1;
        f.screen_x = 290.;
        f.screen_y = 100.;
        transfer_owner(f, &w.pools, Path::new("/Desktop"));
        assert_eq!(f.owner_window_id, 2);
        b.bounds.x = 600;
        w.sync_pools(vec![a, b], w.pools[0].bounds);
        assert_eq!(w.fish[0].owner_window_id, 2);
        assert_eq!(w.fish[0].screen_x, 690.);
        transfer_owner(&mut w.fish[0], &w.pools, Path::new("/Desktop"));
        assert_eq!(w.fish[0].owner_window_id, 2);
    }
    #[test]
    fn persistent_and_contained() {
        let mut w = world();
        let count = w.fish.len();
        for _ in 0..100 {
            w.step(1. / 30., 12, (-1000., -1000.));
        }
        assert_eq!(w.fish.len(), count);
        for (id, f) in w.fish.iter().enumerate() {
            assert_eq!(f.id, id);
            assert!(w.pools[0].bounds.contains(f.screen_x, f.screen_y));
        }
    }
    #[test]
    fn evacuation_and_feeding() {
        let mut w = world();
        w.fish[0].current_container = "/Desktop/file".into();
        w.fish[0].dormant = true;
        w.fish[0].depth = 1;
        w.opened(Path::new("/Desktop/file"));
        assert!(!w.fish[0].dormant);
        assert_eq!(w.fish[0].state, FishState::Evacuate);
        assert_eq!(w.fish[0].depth, 0);
        w.feed(w.fish[0].screen_x, w.fish[0].screen_y);
        w.step(0., 12, (-1000., -1000.));
        assert!(w.food.is_empty());
    }
    #[test]
    fn closed_folder_wakes_and_deleted_tree_evacuates() {
        let mut w = world();
        let folder = PathBuf::from("/Desktop/a/b");
        World::move_to(&mut w.fish[0], &folder, &w.pools, Path::new("/Desktop"));
        assert!(w.fish[0].dormant);
        let pool = WindowPool {
            window_id: 9,
            target_path: folder,
            bounds: Rect {
                x: 100,
                y: 100,
                w: 300,
                h: 300,
            },
            is_minimized: false,
        };
        w.sync_pools(vec![pool], w.pools[0].bounds);
        assert!(!w.fish[0].dormant);
        assert_eq!(w.fish[0].owner_window_id, 9);
        w.removed(Path::new("/Desktop/a"));
        assert_eq!(w.fish[0].current_container, Path::new("/Desktop"));
        assert_eq!(w.fish[0].owner_window_id, 0);
        assert!(!w.fish[0].dormant);
    }
    #[test]
    fn active_dormant_fish_ascends_without_duplication() {
        let mut w = world();
        World::move_to(
            &mut w.fish[0],
            Path::new("/Desktop/a/b"),
            &w.pools,
            Path::new("/Desktop"),
        );
        w.fish[0].transition_cooldown = 0.;
        w.step(0.1, 12, (-1000., -1000.));
        assert_eq!(w.fish[0].depth, 1);
        assert!(w.fish[0].dormant);
        w.step(2.1, 12, (-1000., -1000.));
        assert_eq!(w.fish[0].depth, 0);
        assert!(!w.fish[0].dormant);
        assert_eq!(w.fish.len(), w.config.total_fish);
    }
}
