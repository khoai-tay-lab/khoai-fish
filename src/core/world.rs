use super::{
    circadian, physics,
    types::*,
    usage::{self, UsageScores},
};
use rand::Rng;
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

fn now_epoch() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_secs() as i64)
}

pub const MAX_CONTAINER_DEPTH: u32 = 4;
const OFFSCREEN_TIMEOUT: f32 = 10.;
const SCRIPT_INTERVAL: f32 = 15.;
fn migration_phase(id: usize) -> f32 {
    ((id.wrapping_mul(37) % 1500) as f32) * 0.01
}
const DESKTOP_SPRITE_PADDING: i32 = 48;

fn inset_desktop(rect: Rect) -> Rect {
    let x = DESKTOP_SPRITE_PADDING.min((rect.w - 1).max(0) / 2);
    let y = DESKTOP_SPRITE_PADDING.min((rect.h - 1).max(0) / 2);
    Rect {
        x: rect.x + x,
        y: rect.y + y,
        w: (rect.w - 2 * x).max(1),
        h: (rect.h - 2 * y).max(1),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InteractionTarget {
    Desktop,
    FocusedWindow(u64),
}

#[derive(Default)]
struct OffscreenState {
    unseen_duration: f32,
    last_bounds: Option<Rect>,
}

#[derive(Serialize, Deserialize)]
struct FishResidence {
    id: usize,
    species_id: usize,
    current_container: PathBuf,
    depth: u32,
    #[serde(default)]
    screen_x: Option<f32>,
    #[serde(default)]
    screen_y: Option<f32>,
}

#[derive(Serialize, Deserialize)]
struct PopulationState {
    fish: Vec<FishResidence>,
    #[serde(default)]
    usage_scores: UsageScores,
    #[serde(default)]
    last_visited_unix_secs: HashMap<String, u64>,
}
pub const STARRED_COLLECTION: &str = "starred:///";
pub const RECENT_COLLECTION: &str = "recent:///";
const FEEDING_IDLE_SECONDS: f32 = 1.8;
const FOOD_CLICK_INTERVAL: Duration = Duration::from_millis(350);
const MAX_FOOD_BURST: usize = 5;
const MAX_FOOD_PELLETS: usize = 100;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Portal {
    pub target: PathBuf,
    pub bounds: Rect,
}

pub fn encounter_probability(base: f32, depth: u32, active: bool) -> f32 {
    (circadian::dive_probability(base, depth) * if active { 1. } else { 2. }).clamp(0., 1.)
}

pub fn dive_probability_for_dt(base: f32, depth: u32, active: bool, dt: f32) -> f32 {
    let per_second = encounter_probability(base, depth, active);
    if dt <= 0. {
        0.
    } else {
        1. - (1. - per_second).powf(dt)
    }
}

fn portal_score(from: (f32, f32), to: (f32, f32), weight: f32) -> f32 {
    (to.0 - from.0).hypot(to.1 - from.1) / weight
}

fn segment_hits_circle(from: (f32, f32), to: (f32, f32), center: (f32, f32), radius: f32) -> bool {
    let vx = to.0 - from.0;
    let vy = to.1 - from.1;
    let length2 = vx * vx + vy * vy;
    let t = if length2 > 0. {
        ((center.0 - from.0) * vx + (center.1 - from.1) * vy) / length2
    } else {
        0.
    }
    .clamp(0., 1.);
    (from.0 + vx * t - center.0).hypot(from.1 + vy * t - center.1) <= radius
}

fn open_window_gateway<'a>(
    from: (f32, f32),
    pools: &'a [WindowPool],
    visibility: &HashMap<u64, Vec<Rect>>,
    weights: &HashMap<u64, f32>,
    preferred_window: Option<u64>,
    roll: f32,
) -> Option<(&'a WindowPool, (f32, f32), (f32, f32))> {
    let desktop = visibility.get(&0)?;
    let mut candidates = Vec::new();
    for pool in pools
        .iter()
        .filter(|pool| pool.window_id != 0 && !pool.is_minimized)
    {
        let Some(regions) = visibility.get(&pool.window_id) else {
            continue;
        };
        let rect = pool.bounds;
        if rect.w <= 0 || rect.h <= 0 || regions.is_empty() {
            continue;
        }
        let left = rect.x as f32;
        let right = (rect.x + rect.w - 1) as f32;
        let top = rect.y as f32;
        let bottom = (rect.y + rect.h - 1) as f32;
        let inset_x = 8.0_f32.min((rect.w - 1) as f32 * 0.5);
        let inset_y = 8.0_f32.min((rect.h - 1) as f32 * 0.5);
        let x = from.0.clamp(left + inset_x, right - inset_x);
        let y = from.1.clamp(top + inset_y, bottom - inset_y);
        let mut nearest = None;
        for (inside, outside) in [
            ((left + inset_x, y), (left - 8., y)),
            ((right - inset_x, y), (right + 8., y)),
            ((x, top + inset_y), (x, top - 8.)),
            ((x, bottom - inset_y), (x, bottom + 8.)),
        ] {
            if !regions
                .iter()
                .any(|&region| covers(region, inside.0, inside.1))
                || !desktop
                    .iter()
                    .any(|&region| covers(region, outside.0, outside.1))
            {
                continue;
            }
            let distance = (from.0 - outside.0).hypot(from.1 - outside.1);
            if distance <= 180.0
                && nearest
                    .as_ref()
                    .is_none_or(|(_, _, best_distance)| distance < *best_distance)
            {
                nearest = Some((inside, outside, distance));
            }
        }
        if let Some((inside, outside, distance)) = nearest {
            let weight =
                weights.get(&pool.window_id).copied().unwrap_or(1.0) / (1.0 + distance / 100.0);
            candidates.push((pool, inside, outside, weight));
        }
    }
    if let Some(window_id) = preferred_window {
        if let Some((pool, inside, outside, _)) = candidates
            .iter()
            .find(|candidate| candidate.0.window_id == window_id)
        {
            return Some((pool, *inside, *outside));
        }
    }
    let weights: Vec<_> = candidates.iter().map(|candidate| candidate.3).collect();
    let index = physics::weighted_index(&weights, roll)?;
    let (pool, inside, outside, _) = candidates[index];
    Some((pool, inside, outside))
}

#[cfg(test)]
fn choose_weighted_child(
    parent: &Path,
    folders: &HashSet<PathBuf>,
    weights: &HashMap<PathBuf, f32>,
    roll: f32,
) -> Option<PathBuf> {
    let candidates: Vec<_> = folders.iter().cloned().collect();
    choose_weighted_child_with_bonus(parent, &candidates, weights, 1., roll)
}

fn folder_weight(path: &Path, weights: &HashMap<PathBuf, f32>, preferred_bonus: f32) -> f32 {
    let weight = weights.get(path).copied().unwrap_or(1.);
    if weight > 1. {
        weight * preferred_bonus
    } else {
        weight
    }
}

fn choose_weighted_child_with_bonus(
    parent: &Path,
    candidates: &[PathBuf],
    weights: &HashMap<PathBuf, f32>,
    preferred_bonus: f32,
    roll: f32,
) -> Option<PathBuf> {
    let mut children: Vec<_> = candidates
        .iter()
        .filter(|path| is_visible_child(parent, path))
        .collect();
    children.sort();
    let total: f32 = children
        .iter()
        .map(|path| folder_weight(path, weights, preferred_bonus))
        .sum();
    let mut draw = roll * total;
    for path in children {
        let weight = folder_weight(path, weights, preferred_bonus);
        if draw < weight {
            return Some(path.clone());
        }
        draw -= weight;
    }
    None
}

fn is_visible_child(parent: &Path, path: &Path) -> bool {
    path.parent() == Some(parent)
        && path
            .file_name()
            .is_some_and(|name| !name.to_string_lossy().starts_with('.'))
}

fn has_visible_child(parent: &Path, candidates: &[PathBuf]) -> bool {
    candidates.iter().any(|path| is_visible_child(parent, path))
}

#[cfg(test)]
fn choose_weighted_target(
    targets: &[PathBuf],
    weights: &HashMap<PathBuf, f32>,
    roll: f32,
) -> Option<PathBuf> {
    choose_weighted_target_with_bonus(targets, weights, 1., roll)
}

fn choose_weighted_target_with_bonus(
    targets: &[PathBuf],
    weights: &HashMap<PathBuf, f32>,
    preferred_bonus: f32,
    roll: f32,
) -> Option<PathBuf> {
    let total: f32 = targets
        .iter()
        .map(|target| folder_weight(target, weights, preferred_bonus))
        .sum();
    let mut draw = roll * total;
    for target in targets {
        let weight = folder_weight(target, weights, preferred_bonus);
        if draw < weight {
            return Some(target.clone());
        }
        draw -= weight;
    }
    None
}

fn choose_visible_portal<'a>(
    portals: &'a [Portal],
    regions: &[Rect],
    from: (f32, f32),
    weights: &HashMap<PathBuf, f32>,
    preferred_bonus: f32,
    selected: Option<&Path>,
    roll: f32,
) -> Option<&'a Portal> {
    let candidates: Vec<_> = portals
        .iter()
        .filter(|portal| {
            let (x, y) = portal.bounds.center();
            regions.iter().any(|region| covers(*region, x, y))
        })
        .collect();
    if let Some(path) = selected {
        if let Some(portal) = candidates.iter().find(|portal| portal.target == path) {
            return Some(portal);
        }
    }
    let draws: Vec<_> = candidates
        .iter()
        .map(|portal| {
            let center = portal.bounds.center();
            let distance = (center.0 - from.0).hypot(center.1 - from.1);
            folder_weight(&portal.target, weights, preferred_bonus) / (1.0 + distance / 250.0)
        })
        .collect();
    physics::weighted_index(&draws, roll).map(|index| candidates[index])
}

fn desktop_portals(
    bounds: Rect,
    paths: &[PathBuf],
    positions: &HashMap<PathBuf, (i32, i32)>,
) -> Vec<Portal> {
    paths
        .iter()
        .enumerate()
        .map(|(index, target)| {
            let (x, y) = positions
                .get(target)
                .copied()
                .unwrap_or((48, 48 + index as i32 * 100));
            Portal {
                target: target.clone(),
                bounds: Rect {
                    x: bounds.x + x - 42,
                    y: bounds.y + y - 42,
                    w: 84,
                    h: 84,
                },
            }
        })
        .collect()
}

fn portal_grid(bounds: Rect, paths: &[PathBuf]) -> Vec<Portal> {
    if paths.is_empty() || bounds.w <= 0 || bounds.h <= 0 {
        return Vec::new();
    }
    let width = (bounds.w - 76).max(1);
    let height = (bounds.h - 32).max(1);
    let rows = ((height / 80).max(1) as usize).min(paths.len());
    let cols = paths.len().div_ceil(rows);
    let cell_w = (width as f32 / cols as f32).min(80.);
    let cell_h = (height as f32 / rows as f32).min(80.);
    paths
        .iter()
        .enumerate()
        .map(|(index, target)| Portal {
            target: target.clone(),
            bounds: Rect {
                x: bounds.x + 12.min(bounds.w - 1) + ((index / rows) as f32 * cell_w) as i32,
                y: bounds.y + 16.min(bounds.h - 1) + ((index % rows) as f32 * cell_h) as i32,
                w: (cell_w * 0.7).clamp(1., 56.) as i32,
                h: (cell_h * 0.6).clamp(1., 48.) as i32,
            },
        })
        .collect()
}

// Visible client windows in bottom-to-top stacking order, including occluders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenWindow {
    pub window_id: u64,
    pub bounds: Rect,
    pub is_desktop: bool,
}

pub fn intersection(a: Rect, b: Rect) -> Option<Rect> {
    let x = a.x.max(b.x);
    let y = a.y.max(b.y);
    let right = (a.x + a.w).min(b.x + b.w);
    let bottom = (a.y + a.h).min(b.y + b.h);
    (right > x && bottom > y).then_some(Rect {
        x,
        y,
        w: right - x,
        h: bottom - y,
    })
}

fn subtract(regions: Vec<Rect>, cover: Rect) -> Vec<Rect> {
    let mut result = Vec::new();
    for r in regions {
        let Some(i) = intersection(r, cover) else {
            result.push(r);
            continue;
        };
        for part in [
            Rect {
                x: r.x,
                y: r.y,
                w: r.w,
                h: i.y - r.y,
            },
            Rect {
                x: r.x,
                y: i.y + i.h,
                w: r.w,
                h: r.y + r.h - i.y - i.h,
            },
            Rect {
                x: r.x,
                y: i.y,
                w: i.x - r.x,
                h: i.h,
            },
            Rect {
                x: i.x + i.w,
                y: i.y,
                w: r.x + r.w - i.x - i.w,
                h: i.h,
            },
        ] {
            if part.w > 0 && part.h > 0 {
                result.push(part);
            }
        }
    }
    result
}

fn covers(r: Rect, x: f32, y: f32) -> bool {
    x >= r.x as f32 && x < (r.x + r.w) as f32 && y >= r.y as f32 && y < (r.y + r.h) as f32
}

fn random_point_in_rect(r: Rect, margin: i32, rng: &mut impl Rng) -> (f32, f32) {
    let inset_x = margin.min((r.w - 1).max(0) / 2);
    let inset_y = margin.min((r.h - 1).max(0) / 2);
    let left = (r.x + inset_x) as f32;
    let right = (r.x + r.w - inset_x).max(r.x + inset_x + 1) as f32;
    let top = (r.y + inset_y) as f32;
    let bottom = (r.y + r.h - inset_y).max(r.y + inset_y + 1) as f32;
    (rng.gen_range(left..right), rng.gen_range(top..bottom))
}

fn random_heading(fish: &mut Fish, speed: f32, rng: &mut impl Rng) {
    let angle = rng.gen_range(0.0..std::f32::consts::TAU);
    fish.vx = angle.cos() * speed;
    fish.vy = angle.sin() * speed;
    fish.facing_left = fish.vx < -12.;
}

fn random_desktop_point(
    regions: &[Rect],
    screen: Rect,
    portals: &[Portal],
    rng: &mut impl Rng,
) -> (f32, f32) {
    let allowed = if regions.is_empty() {
        vec![screen]
    } else {
        regions.to_vec()
    };
    let mut allowed: Vec<_> = allowed
        .into_iter()
        .filter_map(|r| intersection(r, screen))
        .collect();
    for portal in portals {
        allowed = subtract(allowed, portal.bounds);
    }
    if allowed.is_empty() {
        return random_point_in_rect(screen, 0, rng);
    }
    let area: i64 = allowed
        .iter()
        .map(|rect| i64::from(rect.w) * i64::from(rect.h))
        .sum();
    if area <= 0 {
        return screen.center();
    }
    let mut draw = rng.gen_range(0..area);
    for rect in allowed {
        let size = i64::from(rect.w) * i64::from(rect.h);
        if draw < size {
            return random_point_in_rect(rect, 0, rng);
        }
        draw -= size;
    }
    unreachable!()
}

fn container_depth(path: &Path, root: &Path, home: Option<&Path>) -> u32 {
    if let Ok(relative) = path.strip_prefix(root) {
        return relative.components().count() as u32;
    }
    if let Some(home) = home {
        if let Ok(relative) = path.strip_prefix(home) {
            return 1 + relative.components().count() as u32;
        }
    }
    path.components().count() as u32
}

fn container_parent(path: &Path, root: &Path, home: Option<&Path>, home_portal: bool) -> PathBuf {
    if path == root {
        return root.to_path_buf();
    }
    if home == Some(path) && home_portal {
        root.to_path_buf()
    } else if home == Some(path) {
        path.to_path_buf()
    } else {
        path.parent().unwrap_or(path).to_path_buf()
    }
}

fn fish_bounds(
    fish: &Fish,
    pools: &[WindowPool],
    offscreen: &HashMap<PathBuf, OffscreenState>,
) -> Rect {
    pools
        .iter()
        .find(|pool| pool.window_id == fish.owner_window_id)
        .map(|pool| pool.bounds)
        .or_else(|| {
            offscreen
                .get(&fish.current_container)
                .and_then(|state| state.last_bounds)
        })
        .unwrap_or(pools[0].bounds)
}

fn eject_overflow(
    fish: &mut Fish,
    shrunk_bounds: Rect,
    pools: &[WindowPool],
    root: &Path,
    home: Option<&Path>,
    home_portal: bool,
) {
    let parent = container_parent(&fish.current_container, root, home, home_portal);
    physics::overflow_impulse(fish, shrunk_bounds);
    if parent == fish.current_container {
        fish.owner_window_id = u64::MAX;
        fish.dormant = true;
        return;
    }
    fish.current_container = parent.clone();
    fish.depth = fish.depth.saturating_sub(1);
    fish.owner_window_id = if parent == root {
        0
    } else {
        pools
            .iter()
            .rev()
            .find(|pool| {
                !pool.is_minimized
                    && pool.target_path == parent
                    && pool.bounds.contains(fish.screen_x, fish.screen_y)
            })
            .map_or(u64::MAX, |pool| pool.window_id)
    };
    fish.dormant = fish.owner_window_id == u64::MAX;
    fish.state = FishState::Evacuate;
    fish.habitat_goal = HabitatGoal::Stay;
    fish.transition_cooldown = 1.;
    fish.last_portal = None;
    fish.target_food_id = None;
}

pub struct World {
    pub fish: Vec<Fish>,
    pub food: Vec<Food>,
    pub bubbles: Vec<Bubble>,
    next_food_id: u64,
    pub feeding_mode: bool,
    pub feeding_timeout: f32,
    last_food_click: Option<Instant>,
    food_click_streak: usize,
    pub active_interaction_target: Option<InteractionTarget>,
    pub pools: Vec<WindowPool>,
    pub species: Vec<Species>,
    pub config: Config,
    pub enable_feeding: bool,
    pub enable_bubbles: bool,
    pub enable_resize_ejection: bool,
    pub containers: Vec<PathBuf>,
    pub portals: HashMap<u64, Vec<Portal>>,
    desktop_icon_positions: HashMap<PathBuf, (i32, i32)>,
    preferred_weights: HashMap<PathBuf, f32>,
    migration_weights: HashMap<PathBuf, f32>,
    window_classes: HashMap<u64, String>,
    window_weights: HashMap<u64, f32>,
    gateway_targets: HashMap<usize, u64>,
    portal_targets: HashMap<usize, PathBuf>,
    last_weight_refresh: i64,
    usage_scores: UsageScores,
    last_visited_unix_secs: HashMap<String, u64>,
    folder_identities: HashMap<PathBuf, String>,
    explicit_folder_identities: HashMap<PathBuf, String>,
    folder_representatives: HashMap<String, PathBuf>,
    activity_initialized: bool,
    usage_dirty: bool,
    prioritize_frequent_targets: bool,
    virtual_home: Option<PathBuf>,
    home_directory: Option<PathBuf>,
    stacking: Option<Vec<ScreenWindow>>,
    visibility: HashMap<u64, Vec<Rect>>,
    offscreen: HashMap<PathBuf, OffscreenState>,
    desktop_unseen_duration: f32,
    desktop_work_rect: Rect,
    saved_containers: Vec<PathBuf>,
    saved_positions: Vec<(f32, f32)>,
}
impl World {
    pub fn new(
        config: Config,
        species: Vec<Species>,
        desktop: PathBuf,
        bounds: Rect,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        Self::new_with_counts(config, species, &[], desktop, bounds)
    }

    pub fn new_with_counts(
        config: Config,
        species: Vec<Species>,
        counts: &[usize],
        desktop: PathBuf,
        bounds: Rect,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        config.validate()?;
        if !counts.is_empty()
            && (counts.len() != species.len() || counts.iter().sum::<usize>() != config.total_fish)
        {
            return Err("Species counts do not match total fish".into());
        }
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
                || s.sprite.is_empty()
                || s.sprite.chars().count() > 12
                || (!s.roles.is_empty() && s.roles.chars().count() != s.sprite.chars().count())
                || !s.visual_scale.is_finite()
                || !(0.5..=2.).contains(&s.visual_scale)
                || s.accent_color.is_some_and(|color| color > 0xffffff)
                || s.eye_color.is_some_and(|color| color > 0xffffff)
                || s.extra_rows.len() > 2
                || s.extra_rows.iter().any(|row| {
                    row.glyphs.chars().count() > 12
                        || (!row.roles.is_empty()
                            && row.roles.chars().count() != row.glyphs.chars().count())
                        || row.offset.unsigned_abs() > 2
                })
                || s.flare_sprite
                    .as_ref()
                    .is_some_and(|sprite| sprite.chars().count() != s.sprite.chars().count())
            {
                return Err("Invalid species definition".into());
            }
        }
        if species
            .iter()
            .all(|species| species.behavior == BehaviorArchetype::PatrolPredator)
        {
            return Err("At least one non-predator species is required".into());
        }
        let mut rng = rand::thread_rng();
        let hour = circadian::current_local_hour();
        let mut predators = 0;
        let fish = (0..config.total_fish)
            .map(|id| {
                let mut s = if counts.is_empty() {
                    &species[id % species.len()]
                } else {
                    let mut slot = id;
                    let mut selected = &species[0];
                    for (index, count) in counts.iter().enumerate() {
                        if slot < *count {
                            selected = &species[index];
                            break;
                        }
                        slot -= count;
                    }
                    selected
                };
                if counts.is_empty() && s.behavior == BehaviorArchetype::PatrolPredator {
                    if predators == 2 {
                        s = species
                            .iter()
                            .find(|species| species.behavior != BehaviorArchetype::PatrolPredator)
                            .unwrap();
                    } else {
                        predators += 1;
                    }
                }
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
                    last_portal: None,
                    decision_timer: rng.gen_range(0.0..circadian::HABITAT_DECISION_INTERVAL),
                    offscreen_migration_timer: -migration_phase(id),
                    facing_left: false,
                    visual_phase: rng.gen_range(0.0..std::f32::consts::TAU),
                    flare_timer: 0.,
                    bubble_timer: rng.gen_range(0.0..12.),
                    habitat_goal: circadian::choose_habitat_goal_with_crowding(
                        circadian::is_species_active(s, hour),
                        0,
                        rng.gen(),
                        1.,
                    ),
                    target_food_id: None,
                    was_active: false,
                    emergence_delay: None,
                    emergence_check_timer: 0.,
                }
            })
            .collect();
        let home_directory = desktop
            .parent()
            .filter(|path| *path != Path::new("/"))
            .map(Path::to_path_buf);
        Ok(Self {
            fish,
            food: vec![],
            bubbles: vec![],
            next_food_id: 0,
            feeding_mode: false,
            feeding_timeout: 0.,
            last_food_click: None,
            food_click_streak: 0,
            active_interaction_target: None,
            pools: vec![WindowPool {
                window_id: 0,
                target_path: desktop.clone(),
                bounds,
                is_minimized: false,
            }],
            species,
            config,
            enable_feeding: true,
            enable_bubbles: true,
            enable_resize_ejection: true,
            containers: vec![],
            portals: HashMap::new(),
            desktop_icon_positions: HashMap::new(),
            preferred_weights: HashMap::new(),
            migration_weights: HashMap::new(),
            window_classes: HashMap::new(),
            window_weights: HashMap::new(),
            gateway_targets: HashMap::new(),
            portal_targets: HashMap::new(),
            last_weight_refresh: 0,
            usage_scores: UsageScores::default(),
            last_visited_unix_secs: HashMap::new(),
            folder_identities: HashMap::from([(
                desktop.clone(),
                usage::canonical_folder_id(&desktop),
            )]),
            explicit_folder_identities: HashMap::new(),
            folder_representatives: HashMap::new(),
            activity_initialized: false,
            usage_dirty: false,
            prioritize_frequent_targets: true,
            virtual_home: None,
            home_directory,
            stacking: None,
            visibility: HashMap::from([(0, vec![bounds])]),
            offscreen: HashMap::new(),
            desktop_unseen_duration: 0.,
            desktop_work_rect: bounds,
            saved_containers: Vec::new(),
            saved_positions: Vec::new(),
        })
    }
    pub fn restore_state(&mut self, path: &Path) -> Result<bool, Box<dyn std::error::Error>> {
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error.into()),
        };
        let Ok(state) = serde_json::from_slice::<PopulationState>(&bytes) else {
            return Ok(false);
        };
        self.usage_scores = state.usage_scores.clone();
        self.last_visited_unix_secs = state.last_visited_unix_secs.clone();
        self.usage_scores.prune(now_epoch());
        self.usage_dirty = false;
        self.refresh_migration_weights();
        if state.fish.len() != self.fish.len()
            || state
                .fish
                .iter()
                .zip(&self.fish)
                .any(|(saved, fish)| saved.id != fish.id || saved.species_id != fish.species_id)
        {
            return Ok(false);
        }
        self.activity_initialized = true;
        let root = self.pools[0].target_path.clone();
        let home = self.home_directory.as_deref();
        let desktop_bounds = self.desktop_swim_rect();
        let desktop_regions = self.visibility.get(&0).map(Vec::as_slice).unwrap_or(&[]);
        let desktop_portals = self.portals.get(&0).map(Vec::as_slice).unwrap_or(&[]);
        let mut rng = rand::thread_rng();
        self.saved_containers = state
            .fish
            .iter()
            .map(|saved| saved.current_container.clone())
            .collect();
        self.saved_positions = state
            .fish
            .iter()
            .map(|saved| {
                (
                    saved.screen_x.unwrap_or(f32::NAN),
                    saved.screen_y.unwrap_or(f32::NAN),
                )
            })
            .collect();
        for (fish, saved) in self.fish.iter_mut().zip(state.fish) {
            let saved_position = saved
                .screen_x
                .zip(saved.screen_y)
                .filter(|(x, y)| x.is_finite() && y.is_finite());
            let valid = saved.current_container == root
                || self.containers.contains(&saved.current_container)
                || self
                    .pools
                    .iter()
                    .any(|pool| pool.target_path == saved.current_container);
            let target = if valid {
                saved.current_container
            } else {
                root.clone()
            };
            fish.current_container = target.clone();
            let depth = container_depth(&target, &root, home);
            fish.depth = if saved.depth == depth {
                saved.depth
            } else {
                depth
            };
            fish.last_portal = None;
            fish.target_food_id = None;
            fish.state = FishState::SwimIdle;
            fish.transition_cooldown = 2.;
            fish.offscreen_migration_timer = -migration_phase(fish.id);
            if target == root {
                fish.owner_window_id = 0;
                fish.dormant = false;
                (fish.screen_x, fish.screen_y) = saved_position
                    .filter(|(x, y)| desktop_bounds.contains(*x, *y))
                    .unwrap_or_else(|| {
                        random_desktop_point(
                            desktop_regions,
                            desktop_bounds,
                            desktop_portals,
                            &mut rng,
                        )
                    });
            } else if let Some(pool) = self.pools.iter().rev().find(|pool| {
                pool.target_path == target
                    && !pool.is_minimized
                    && self
                        .visibility
                        .get(&pool.window_id)
                        .is_some_and(|regions| !regions.is_empty())
            }) {
                fish.owner_window_id = pool.window_id;
                fish.dormant = false;
                (fish.screen_x, fish.screen_y) = saved_position
                    .filter(|(x, y)| pool.bounds.contains(*x, *y))
                    .unwrap_or_else(|| random_point_in_rect(pool.bounds, 12, &mut rng));
            } else {
                fish.owner_window_id = u64::MAX;
                fish.dormant = true;
                let valid_position =
                    saved_position.filter(|(x, y)| desktop_bounds.contains(*x, *y));
                (fish.screen_x, fish.screen_y) = valid_position
                    .unwrap_or_else(|| random_point_in_rect(desktop_bounds, 12, &mut rng));
                self.offscreen.entry(target).or_default().unseen_duration =
                    if valid_position.is_some() {
                        0.
                    } else {
                        OFFSCREEN_TIMEOUT
                    };
            }
            let speed = self
                .species
                .iter()
                .find(|species| species.id == fish.species_id)
                .unwrap()
                .base_speed
                * 25.;
            random_heading(fish, speed, &mut rng);
        }
        self.normalize_fish_aliases();
        Ok(true)
    }

    pub fn save_state_if_changed(
        &mut self,
        path: &Path,
    ) -> Result<bool, Box<dyn std::error::Error>> {
        if self.saved_containers.len() == self.fish.len()
            && self
                .saved_containers
                .iter()
                .zip(&self.fish)
                .all(|(saved, fish)| saved == &fish.current_container)
            && self.saved_positions.len() == self.fish.len()
            && self
                .saved_positions
                .iter()
                .zip(&self.fish)
                .all(|(saved, fish)| *saved == (fish.screen_x, fish.screen_y))
            && !self.usage_dirty
        {
            return Ok(false);
        }
        self.save_state(path)?;
        Ok(true)
    }

    pub fn save_state(&mut self, path: &Path) -> Result<(), Box<dyn std::error::Error>> {
        self.usage_scores.prune(now_epoch());
        let state = self.population_state();
        let bytes = serde_json::to_vec(&state)?;
        Self::write_state_bytes_atomic(path, &bytes)?;
        self.saved_containers = state
            .fish
            .iter()
            .map(|fish| fish.current_container.clone())
            .collect();
        self.saved_positions = self
            .fish
            .iter()
            .map(|fish| (fish.screen_x, fish.screen_y))
            .collect();
        self.usage_dirty = false;
        Ok(())
    }

    fn population_state(&self) -> PopulationState {
        PopulationState {
            fish: self
                .fish
                .iter()
                .map(|fish| FishResidence {
                    id: fish.id,
                    species_id: fish.species_id,
                    current_container: fish.current_container.clone(),
                    depth: fish.depth,
                    screen_x: fish.screen_x.is_finite().then_some(fish.screen_x),
                    screen_y: fish.screen_y.is_finite().then_some(fish.screen_y),
                })
                .collect(),
            usage_scores: self.usage_scores.clone(),
            last_visited_unix_secs: self.last_visited_unix_secs.clone(),
        }
    }

    pub fn state_bytes(&self) -> Result<Vec<u8>, serde_json::Error> {
        serde_json::to_vec(&self.population_state())
    }

    pub fn write_state_bytes_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let temporary = path.with_extension("json.tmp");
        let mut file = fs::File::create(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        super::config::replace(&temporary, path)?;
        Ok(())
    }
    pub fn set_desktop_work_rect(&mut self, rect: Rect) {
        let screen = self.pools[0].bounds;
        let next = intersection(rect, screen).unwrap_or(screen);
        if self.desktop_work_rect == next {
            return;
        }
        self.desktop_work_rect = next;
        let swim = inset_desktop(next);
        for fish in self.fish.iter_mut().filter(|fish| fish.depth == 0) {
            physics::contain(fish, swim);
        }
        self.rebuild_visibility();
    }

    fn desktop_swim_rect(&self) -> Rect {
        inset_desktop(self.desktop_work_rect)
    }
    pub fn set_virtual_home(&mut self, home: Option<PathBuf>) {
        if self.virtual_home != home {
            if let Some(path) = &home {
                self.home_directory = Some(path.clone());
            }
            self.virtual_home = home;
            self.rebuild_portals();
        }
    }
    pub fn set_home_directory(&mut self, home: PathBuf) {
        self.home_directory = Some(home);
    }
    pub fn set_usage_rules(
        &mut self,
        prioritize_frequent_targets: bool,
        _priority_keywords: &[String],
        _ignored_keywords: &[String],
    ) {
        self.prioritize_frequent_targets = prioritize_frequent_targets;
        self.refresh_migration_weights();
    }

    pub fn inherit_usage(&mut self, old: &Self) {
        self.usage_scores = old.usage_scores.clone();
        self.last_visited_unix_secs = old.last_visited_unix_secs.clone();
        self.folder_identities = old.folder_identities.clone();
        self.explicit_folder_identities = old.explicit_folder_identities.clone();
        self.folder_representatives = old.folder_representatives.clone();
        self.usage_dirty = true;
        self.refresh_migration_weights();
    }

    pub fn set_window_classes(&mut self, classes: HashMap<u64, String>) {
        if self.window_classes != classes {
            self.window_classes = classes;
            self.refresh_migration_weights();
        }
    }

    pub fn record_app_usage(&mut self, class: &str, now: i64) {
        if usage::record_visit(
            &mut self.last_visited_unix_secs,
            usage::app_key(class),
            now.max(0) as u64,
        ) {
            self.usage_dirty = true;
        }
        if self.usage_scores.record(usage::app_key(class), now, 1.0) {
            self.usage_dirty = true;
            if now.saturating_sub(self.last_weight_refresh) >= 5 {
                self.refresh_migration_weights();
            }
        }
    }

    pub fn record_folder_usage(&mut self, path: &Path, now: i64) {
        let id = self.folder_id(path);
        if usage::record_visit(&mut self.last_visited_unix_secs, id, now.max(0) as u64) {
            self.usage_dirty = true;
        }
        if self.usage_scores.record(usage::folder_key(path), now, 1.0) {
            self.usage_dirty = true;
            if now.saturating_sub(self.last_weight_refresh) >= 5 {
                self.refresh_migration_weights();
            }
        }
    }

    pub fn refresh_usage_weights(&mut self) {
        self.refresh_migration_weights();
    }

    fn folder_id(&self, path: &Path) -> String {
        self.folder_identities
            .get(path)
            .cloned()
            .unwrap_or_else(|| usage::canonical_folder_id(path))
    }

    pub fn set_folder_identities(&mut self, identities: HashMap<PathBuf, String>) {
        if self.explicit_folder_identities == identities {
            return;
        }
        self.explicit_folder_identities = identities;
        self.rebuild_folder_identities();
        self.refresh_migration_weights();
        self.rebuild_portals();
    }

    fn representative_for(&self, path: &Path) -> PathBuf {
        let id = self.folder_id(path);
        self.folder_representatives
            .get(&id)
            .cloned()
            .unwrap_or_else(|| path.to_path_buf())
    }

    fn rebuild_folder_identities(&mut self) {
        self.folder_identities = self
            .containers
            .iter()
            .map(|path| {
                let id = self
                    .explicit_folder_identities
                    .get(path)
                    .cloned()
                    .unwrap_or_else(|| usage::canonical_folder_id(path));
                (path.clone(), id)
            })
            .collect();
        let root = self.pools[0].target_path.clone();
        self.folder_identities
            .insert(root.clone(), usage::canonical_folder_id(&root));
        self.folder_representatives.clear();
        for path in &self.containers {
            let id = &self.folder_identities[path];
            let replace = self
                .folder_representatives
                .get(id)
                .is_none_or(|existing| !existing.is_dir() && path.is_dir());
            if replace {
                self.folder_representatives.insert(id.clone(), path.clone());
            }
        }
        self.normalize_fish_aliases();
    }

    fn normalize_fish_aliases(&mut self) {
        let root = self.pools[0].target_path.clone();
        let home = self.home_directory.as_deref();
        for fish in &mut self.fish {
            if fish.depth == 0 {
                continue;
            }
            let id = self
                .folder_identities
                .get(&fish.current_container)
                .cloned()
                .unwrap_or_else(|| usage::canonical_folder_id(&fish.current_container));
            if let Some(path) = self.folder_representatives.get(&id) {
                if fish.current_container != *path {
                    fish.current_container = path.clone();
                    fish.depth = container_depth(path, &root, home);
                    if let Some(pool) = self
                        .pools
                        .iter()
                        .rev()
                        .find(|pool| pool.target_path == *path && !pool.is_minimized)
                    {
                        fish.owner_window_id = pool.window_id;
                        fish.dormant = false;
                        physics::place_inside(fish, pool.bounds);
                    } else {
                        fish.owner_window_id = u64::MAX;
                        fish.dormant = true;
                    }
                }
            }
        }
    }

    fn refresh_migration_weights(&mut self) {
        let now = now_epoch().max(0) as u64;
        self.last_weight_refresh = now as i64;
        self.migration_weights.clear();
        for path in &self.containers {
            let id = self.folder_id(path);
            let weight = if self.prioritize_frequent_targets {
                usage::recency_weight(self.last_visited_unix_secs.get(&id).copied(), now)
            } else {
                1.0
            };
            self.migration_weights.insert(path.clone(), weight);
        }
        self.window_weights.clear();
        let root = &self.pools[0].target_path;
        for pool in self.pools.iter().skip(1) {
            let class = self
                .window_classes
                .get(&pool.window_id)
                .map(String::as_str)
                .unwrap_or("");
            let id = if pool.target_path == *root {
                usage::app_key(class)
            } else {
                self.folder_id(&pool.target_path)
            };
            let weight = if self.prioritize_frequent_targets {
                usage::recency_weight(self.last_visited_unix_secs.get(&id).copied(), now)
            } else {
                1.0
            };
            self.window_weights.insert(pool.window_id, weight);
        }
    }

    pub fn set_preferred_folders(&mut self, bookmarks: &[PathBuf], starred: &[PathBuf]) {
        let mut weights = HashMap::new();
        for path in bookmarks {
            weights.insert(path.clone(), 4.);
        }
        for path in starred {
            weights.insert(path.clone(), 5.);
        }
        if self.preferred_weights != weights {
            self.preferred_weights = weights;
            self.refresh_migration_weights();
            self.rebuild_portals();
        }
    }

    pub fn set_containers(&mut self, mut paths: Vec<PathBuf>) {
        let root = &self.pools[0].target_path;
        let home = self.virtual_home.as_deref();
        paths.extend(self.preferred_weights.keys().cloned());
        paths.retain(|p| {
            let desktop_child = p.strip_prefix(root).is_ok_and(|relative| {
                let depth = relative.components().count();
                (1..=MAX_CONTAINER_DEPTH as usize).contains(&depth)
                    && relative
                        .components()
                        .all(|c| matches!(c, std::path::Component::Normal(_)))
            });
            let home_child = !p.starts_with(root)
                && home.is_some_and(|home| {
                    p.strip_prefix(home).is_ok_and(|relative| {
                        relative.components().count() < MAX_CONTAINER_DEPTH as usize
                            && relative
                                .components()
                                .all(|c| matches!(c, std::path::Component::Normal(_)))
                    })
                });
            desktop_child || home_child || self.preferred_weights.contains_key(p)
        });
        if let Some(home) = home {
            paths.push(home.to_path_buf());
        }
        paths.push(STARRED_COLLECTION.into());
        paths.push(RECENT_COLLECTION.into());
        paths.sort();
        paths.dedup();
        if self.containers == paths {
            let previous = self.folder_identities.clone();
            self.rebuild_folder_identities();
            if self.folder_identities != previous {
                self.refresh_migration_weights();
                self.rebuild_portals();
            }
            return;
        }
        let missing: Vec<_> = self
            .containers
            .iter()
            .filter(|p| paths.binary_search(p).is_err())
            .cloned()
            .collect();
        let next_ids: HashSet<_> = paths
            .iter()
            .map(|path| {
                self.explicit_folder_identities
                    .get(path)
                    .cloned()
                    .unwrap_or_else(|| usage::canonical_folder_id(path))
            })
            .collect();
        for path in missing {
            if !next_ids.contains(&self.folder_id(&path)) {
                self.removed(&path);
            }
        }
        self.containers = paths;
        self.rebuild_folder_identities();
        self.refresh_migration_weights();
        let tracked: HashSet<_> = self
            .containers
            .iter()
            .chain(
                self.fish
                    .iter()
                    .filter(|fish| fish.depth > 0)
                    .map(|fish| &fish.current_container),
            )
            .cloned()
            .collect();
        self.offscreen.retain(|path, _| tracked.contains(path));
        for path in tracked {
            if path != self.pools[0].target_path {
                self.offscreen.entry(path).or_default();
            }
        }
        self.desktop_icon_positions
            .retain(|path, _| self.containers.contains(path));
        self.rebuild_portals();
    }

    pub fn set_desktop_icon_positions(&mut self, positions: HashMap<PathBuf, (i32, i32)>) {
        let desktop = &self.pools[0].target_path;
        let positions: HashMap<_, _> = positions
            .into_iter()
            .filter(|(path, _)| {
                path.parent() == Some(desktop.as_path()) && self.containers.contains(path)
                    || self.virtual_home.as_deref() == Some(path.as_path())
            })
            .collect();
        if self.desktop_icon_positions != positions {
            self.desktop_icon_positions = positions;
            self.rebuild_portals();
        }
    }

    fn rebuild_portals(&mut self) {
        self.portals.clear();
        for pool in self.pools.iter().filter(|p| !p.is_minimized) {
            let mut children: Vec<_> = if pool.target_path == Path::new(STARRED_COLLECTION) {
                self.preferred_weights
                    .iter()
                    .filter(|(_, &weight)| weight == 5.)
                    .map(|(path, _)| path.clone())
                    .collect()
            } else {
                self.containers
                    .iter()
                    .filter(|p| is_visible_child(&pool.target_path, p))
                    .cloned()
                    .collect()
            };
            children.sort();
            if pool.window_id == 0 {
                if let Some(home) = &self.virtual_home {
                    children.retain(|path| path != home);
                    children.insert(0, home.clone());
                }
            }
            let mut portals = if pool.window_id == 0 {
                desktop_portals(pool.bounds, &children, &self.desktop_icon_positions)
            } else {
                portal_grid(pool.bounds, &children)
            };
            for portal in &mut portals {
                portal.target = self.representative_for(&portal.target);
            }
            self.portals.insert(pool.window_id, portals);
        }
    }

    pub fn sync_pools(&mut self, mut pools: Vec<WindowPool>, bounds: Rect) {
        for pool in &mut pools {
            if pool.target_path != self.pools[0].target_path {
                pool.target_path = self.representative_for(&pool.target_path);
            }
        }
        if self.pools[0].bounds == bounds && self.pools[1..] == pools {
            return;
        }
        let root = self.pools[0].target_path.clone();
        let home = self.home_directory.clone();
        let home_portal = self.virtual_home.is_some();
        self.pools[0].bounds = bounds;
        for pool in self.pools.iter().skip(1) {
            self.offscreen
                .entry(pool.target_path.clone())
                .or_default()
                .last_bounds = Some(pool.bounds);
        }
        for f in &mut self.fish {
            if f.owner_window_id == 0 {
                continue;
            }
            let old = self
                .pools
                .iter()
                .find(|p| p.window_id == f.owner_window_id && p.target_path == f.current_container);
            let available =
                |p: &&WindowPool| p.target_path == f.current_container && !p.is_minimized;
            let new = pools
                .iter()
                .filter(available)
                .find(|p| p.window_id == f.owner_window_id)
                .or_else(|| pools.iter().rev().find(available));
            if let Some(new) = new {
                if !f.dormant && f.owner_window_id == new.window_id && old.is_some() {
                    if let Some(old) = old {
                        let resized = old.bounds.w != new.bounds.w || old.bounds.h != new.bounds.h;
                        if resized && self.enable_resize_ejection {
                            if old.bounds.contains(f.screen_x, f.screen_y)
                                && !new.bounds.contains(f.screen_x, f.screen_y)
                            {
                                eject_overflow(
                                    f,
                                    new.bounds,
                                    &pools,
                                    &root,
                                    home.as_deref(),
                                    home_portal,
                                );
                                continue;
                            }
                        } else {
                            f.screen_x += (new.bounds.x - old.bounds.x) as f32;
                            f.screen_y += (new.bounds.y - old.bounds.y) as f32;
                        }
                    }
                } else {
                    if f.owner_window_id != u64::MAX || !new.bounds.contains(f.screen_x, f.screen_y)
                    {
                        physics::place_inside(f, new.bounds);
                    }
                    f.transition_cooldown = 2.;
                    f.last_portal = None;
                    f.target_food_id = None;
                }
                f.owner_window_id = new.window_id;
                f.dormant = false;
            } else {
                f.dormant = true;
                f.target_food_id = None;
            }
        }
        self.food.retain_mut(|food| {
            let Some(id) = food.owner_window_id else {
                return true;
            };
            let Some(next) = pools.iter().find(|pool| {
                pool.window_id == id
                    && pool.target_path == food.container_path
                    && !pool.is_minimized
            }) else {
                return false;
            };
            if let Some(old) = self.pools.iter().find(|pool| pool.window_id == id) {
                food.x += (next.bounds.x - old.bounds.x) as f32;
                food.y += (next.bounds.y - old.bounds.y) as f32;
            }
            true
        });
        self.pools.truncate(1);
        self.pools.append(&mut pools);
        self.refresh_migration_weights();
        self.rebuild_visibility();
        self.rebuild_portals();
        self.normalize_fish_aliases();
        self.mark_hidden_fish_dormant();
    }
    pub fn sync_visibility(&mut self, windows: &[ScreenWindow]) {
        if self.stacking.as_deref() == Some(windows) {
            return;
        }
        self.stacking = Some(windows.to_vec());
        self.rebuild_visibility();
        self.mark_hidden_fish_dormant();
    }

    fn rebuild_visibility(&mut self) {
        let fallback: Vec<_> = self
            .pools
            .iter()
            .filter(|p| p.window_id != 0 && !p.is_minimized)
            .map(|p| ScreenWindow {
                window_id: p.window_id,
                bounds: p.bounds,
                is_desktop: false,
            })
            .collect();
        let stack = self.stacking.as_deref().unwrap_or(&fallback);
        let screen = self.pools[0].bounds;
        self.visibility.clear();
        for pool in self.pools.iter().filter(|p| !p.is_minimized) {
            let mut regions = Vec::new();
            let above = if pool.window_id == 0 {
                // Multiple desktop surfaces can cover separate monitors.
                for desktop in stack.iter().filter(|w| w.is_desktop) {
                    if let Some(r) = intersection(self.desktop_work_rect, desktop.bounds) {
                        let mut addition = vec![r];
                        for &old in &regions {
                            addition = subtract(addition, old);
                        }
                        regions.extend(addition);
                    }
                }
                if !stack.iter().any(|w| w.is_desktop) {
                    regions.push(self.desktop_work_rect);
                }
                stack
            } else {
                let Some(index) = stack.iter().position(|w| w.window_id == pool.window_id) else {
                    continue;
                };
                regions.extend(intersection(screen, pool.bounds));
                &stack[index + 1..]
            };
            for window in above.iter().filter(|w| !w.is_desktop) {
                regions = subtract(regions, window.bounds);
            }
            self.visibility.insert(pool.window_id, regions);
        }
    }

    fn mark_hidden_fish_dormant(&mut self) {
        if self.desktop_unseen_duration >= OFFSCREEN_TIMEOUT {
            for fish in self.fish.iter_mut().filter(|fish| fish.depth == 0) {
                fish.dormant = true;
                fish.target_food_id = None;
            }
        }
        let visible: HashMap<_, _> = self
            .pools
            .iter()
            .filter(|pool| {
                pool.window_id != 0
                    && !pool.is_minimized
                    && !self.visible_regions(pool.window_id).is_empty()
            })
            .map(|pool| (pool.window_id, pool.target_path.as_path()))
            .collect();
        for fish in self.fish.iter_mut().filter(|fish| fish.depth > 0) {
            if visible.get(&fish.owner_window_id).copied() != Some(fish.current_container.as_path())
            {
                fish.dormant = true;
                fish.target_food_id = None;
            }
        }
    }

    pub fn visible_regions(&self, owner: u64) -> &[Rect] {
        self.visibility
            .get(&owner)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub fn fish_visible_regions(&self, fish: &Fish) -> &[Rect] {
        if fish.dormant {
            return &[];
        }
        if fish.depth == 0 {
            return if fish.owner_window_id == 0
                && fish.current_container == self.pools[0].target_path
            {
                self.visible_regions(0)
            } else {
                &[]
            };
        }
        let Some(pool) = self.pools.iter().find(|pool| {
            pool.window_id == fish.owner_window_id
                && pool.target_path == fish.current_container
                && !pool.is_minimized
        }) else {
            return &[];
        };
        self.visible_regions(pool.window_id)
    }

    pub fn needs_active_frame(&self) -> bool {
        self.fish
            .iter()
            .any(|fish| !self.fish_visible_regions(fish).is_empty())
    }

    pub fn desktop_closed_portals(&self) -> Vec<PathBuf> {
        let mut targets: Vec<_> = self
            .portals
            .get(&0)
            .into_iter()
            .flatten()
            .map(|portal| portal.target.clone())
            .collect();
        targets.extend(
            self.preferred_weights
                .keys()
                .filter(|path| {
                    path.as_path() != self.pools[0].target_path.as_path()
                        && self.containers.contains(*path)
                })
                .cloned(),
        );
        targets.sort();
        targets.dedup();
        targets
    }

    fn reset_feeding_mode(&mut self) {
        self.feeding_mode = false;
        self.feeding_timeout = 0.;
        self.last_food_click = None;
        self.food_click_streak = 0;
    }

    fn background_pool(&self, x: f32, y: f32) -> Option<u64> {
        if !x.is_finite() || !y.is_finite() {
            return None;
        }
        let pool = self.pools.iter().rev().find(|pool| {
            !pool.is_minimized
                && self
                    .visible_regions(pool.window_id)
                    .iter()
                    .any(|&region| covers(region, x, y))
        })?;
        if self
            .portals
            .get(&pool.window_id)
            .is_some_and(|portals| portals.iter().any(|portal| portal.bounds.contains(x, y)))
        {
            return None;
        }
        Some(pool.window_id)
    }

    fn interaction_target_for(
        &self,
        focused_window: Option<u64>,
        cursor: (f32, f32),
    ) -> Option<InteractionTarget> {
        let pool = self.background_pool(cursor.0, cursor.1)?;
        match focused_window {
            Some(id) if id == pool && id != 0 => Some(InteractionTarget::FocusedWindow(id)),
            Some(id)
                if pool == 0
                    && self.stacking.as_ref().is_some_and(|windows| {
                        windows
                            .iter()
                            .any(|window| window.window_id == id && window.is_desktop)
                    }) =>
            {
                Some(InteractionTarget::Desktop)
            }
            None if pool == 0 => Some(InteractionTarget::Desktop),
            _ => None,
        }
    }

    pub fn set_active_interaction(&mut self, focused_window: Option<u64>, cursor: (f32, f32)) {
        let target = self.interaction_target_for(focused_window, cursor);
        if target != self.active_interaction_target || target.is_none() {
            self.reset_feeding_mode();
        }
        self.active_interaction_target = target;
    }

    pub fn handle_click(&mut self, x: f32, y: f32, _time: u32) {
        self.handle_click_at(x, y, Instant::now());
    }

    fn handle_click_at(&mut self, x: f32, y: f32, now: Instant) {
        let clicked = self.background_pool(x, y);
        let eligible = match self.active_interaction_target {
            Some(InteractionTarget::Desktop) => clicked == Some(0),
            Some(InteractionTarget::FocusedWindow(id)) => clicked == Some(id),
            None => false,
        };
        if !eligible || !self.enable_feeding {
            self.reset_feeding_mode();
            return;
        }
        self.food_click_streak = if self
            .last_food_click
            .is_some_and(|last| now.saturating_duration_since(last) <= FOOD_CLICK_INTERVAL)
        {
            (self.food_click_streak + 1).min(MAX_FOOD_BURST)
        } else {
            1
        };
        self.last_food_click = Some(now);
        self.feeding_mode = self.food_click_streak > 1;
        self.feeding_timeout = FEEDING_IDLE_SECONDS;
        for _ in 0..self.food_click_streak {
            self.feed(x, y);
        }
    }

    pub fn advance_feeding(&mut self, elapsed: f32) {
        if self.feeding_timeout > 0. {
            self.feeding_timeout = (self.feeding_timeout - elapsed.max(0.)).max(0.);
            if self.feeding_timeout == 0. {
                self.reset_feeding_mode();
            }
        }
    }

    pub fn feed(&mut self, x: f32, y: f32) {
        if !self.enable_feeding {
            return;
        }
        if let Some(p) = self.pools.iter().rev().find(|p| {
            !p.is_minimized
                && self
                    .visible_regions(p.window_id)
                    .iter()
                    .any(|&r| covers(r, x, y))
        }) {
            let mut rng = rand::thread_rng();
            let (vx, vy) = physics::food_burst_velocity(&mut rng);
            while self.food.len() >= MAX_FOOD_PELLETS {
                self.food.remove(0);
            }
            self.food.push(Food {
                id: self.next_food_id,
                x,
                y,
                vx,
                vy,
                container_path: p.target_path.clone(),
                owner_window_id: (p.window_id != 0).then_some(p.window_id),
                age: 0.,
            });
            self.next_food_id = self.next_food_id.wrapping_add(1);
        }
    }

    fn advance_food(&mut self, dt: f32) {
        let pools = &self.pools;
        self.food.retain_mut(|food| {
            physics::update_food(food, dt);
            if food.age >= physics::FOOD_LIFETIME {
                return false;
            }
            let Some(bounds) = physics::food_bounds(food, pools) else {
                return false;
            };
            let left = bounds.x as f32 + 3.;
            let right = (bounds.x + bounds.w) as f32 - 3.;
            let top = bounds.y as f32 + 3.;
            let bottom = (bounds.y + bounds.h) as f32 - 3.;
            if right < left {
                food.x = bounds.center().0;
                food.vx = 0.;
            } else if food.x < left || food.x > right {
                food.x = food.x.clamp(left, right);
                food.vx = 0.;
            }
            if bottom < top {
                food.y = bounds.center().1;
                food.vy = 0.;
            } else if food.y < top || food.y > bottom {
                food.y = food.y.clamp(top, bottom);
                food.vy = 0.;
            }
            true
        });
    }
    #[cfg(test)]
    fn move_to(f: &mut Fish, path: &Path, pools: &[WindowPool], root: &Path) {
        Self::move_to_with_home(f, path, pools, root, None);
    }
    fn move_to_with_home(
        f: &mut Fish,
        path: &Path,
        pools: &[WindowPool],
        root: &Path,
        home: Option<&Path>,
    ) {
        f.current_container = path.to_path_buf();
        f.depth = container_depth(path, root, home);
        if let Some(p) = pools.iter().rev().find(|p| {
            p.target_path == path && !p.is_minimized && (path != root || p.window_id == 0)
        }) {
            f.owner_window_id = p.window_id;
            f.dormant = false;
            physics::place_inside(f, p.bounds);
        } else {
            f.owner_window_id = u64::MAX;
            f.dormant = true;
        }
        f.transition_cooldown = 2.;
        f.last_portal = None;
        f.target_food_id = None;
    }
    fn emerge_at_parent_portal(f: &mut Fish, child: &Path, portals: &HashMap<u64, Vec<Portal>>) {
        if f.dormant {
            return;
        }
        if let Some(portal) = portals
            .get(&f.owner_window_id)
            .and_then(|portals| portals.iter().find(|portal| portal.target == child))
        {
            (f.screen_x, f.screen_y) = portal.bounds.center();
            f.last_portal = Some(child.to_path_buf());
            f.state = FishState::Evacuate;
            f.vx = if f.id & 1 == 0 { -45. } else { 45. };
            f.vy = -35.;
        }
    }
    pub fn opened(&mut self, path: &Path) {
        let root = self.pools[0].target_path.clone();
        let home = self.home_directory.as_deref();
        let home_portal = self.virtual_home.is_some();
        for f in &mut self.fish {
            if f.current_container == path && path != root {
                let parent = container_parent(path, &root, home, home_portal);
                Self::move_to_with_home(f, &parent, &self.pools, &root, home);
                if !f.dormant {
                    if let Some(portal) = self
                        .portals
                        .get(&f.owner_window_id)
                        .and_then(|portals| portals.iter().find(|p| p.target == path))
                    {
                        (f.screen_x, f.screen_y) = portal.bounds.center();
                        f.last_portal = Some(path.to_path_buf());
                    }
                }
                f.state = FishState::Evacuate;
                f.vx = if f.id % 2 == 0 { -100. } else { 100. };
                f.vy = -100.;
            }
        }
    }
    pub fn removed(&mut self, path: &Path) {
        let root = self.pools[0].target_path.clone();
        let home = self.home_directory.as_deref();
        let home_portal = self.virtual_home.is_some();
        self.pools
            .retain(|p| p.window_id == 0 || !p.target_path.starts_with(path));
        for f in &mut self.fish {
            if !f.current_container.starts_with(path) {
                continue;
            }
            let mut parent = f.current_container.clone();
            while parent.starts_with(path) && parent != root {
                let next = container_parent(&parent, &root, home, home_portal);
                if next == parent {
                    break;
                }
                parent = next;
            }
            Self::move_to_with_home(f, &parent, &self.pools, &root, home);
            f.state = FishState::Evacuate;
            f.vy = -80.;
        }
        self.containers.retain(|p| !p.starts_with(path));
        self.rebuild_portals();
        self.rebuild_visibility();
    }

    fn advance_offscreen(&mut self, dt: f32, hour: u32, rng: &mut impl Rng) {
        let root = self.pools[0].target_path.clone();
        let desktop_swim_rect = self.desktop_swim_rect();
        for fish in self.fish.iter().filter(|fish| fish.depth > 0) {
            if !self.offscreen.contains_key(&fish.current_container) {
                self.offscreen
                    .entry(fish.current_container.clone())
                    .or_default();
            }
        }
        for pool in self.pools.iter().filter(|pool| pool.window_id != 0) {
            self.offscreen
                .entry(pool.target_path.clone())
                .or_default()
                .last_bounds = Some(pool.bounds);
        }
        let visible_pools: HashMap<_, _> = self
            .pools
            .iter()
            .filter(|pool| {
                pool.window_id != 0
                    && !pool.is_minimized
                    && !self.visible_regions(pool.window_id).is_empty()
            })
            .map(|pool| (pool.target_path.clone(), pool.clone()))
            .collect();
        let visible_owners: HashMap<_, _> = self
            .pools
            .iter()
            .filter(|pool| {
                pool.window_id != 0
                    && !pool.is_minimized
                    && !self.visible_regions(pool.window_id).is_empty()
            })
            .map(|pool| (pool.window_id, pool.target_path.as_path()))
            .collect();
        let mut hydrate = Vec::new();
        let mut script_elapsed = HashMap::<PathBuf, f32>::new();
        let desktop_regions = self.visibility.get(&0).map(Vec::as_slice).unwrap_or(&[]);
        let desktop_portals = self.portals.get(&0).map(Vec::as_slice).unwrap_or(&[]);
        let desktop_was_asleep = self.desktop_unseen_duration >= OFFSCREEN_TIMEOUT;
        if !desktop_regions.is_empty() {
            self.desktop_unseen_duration = 0.;
            if desktop_was_asleep {
                for fish in self.fish.iter_mut().filter(|fish| fish.depth == 0) {
                    (fish.screen_x, fish.screen_y) =
                        random_desktop_point(&[], desktop_swim_rect, desktop_portals, rng);
                    let speed = self
                        .species
                        .iter()
                        .find(|species| species.id == fish.species_id)
                        .unwrap()
                        .base_speed
                        * 25.;
                    random_heading(fish, speed, rng);
                    fish.owner_window_id = 0;
                    fish.dormant = false;
                    fish.state = FishState::SwimIdle;
                    fish.habitat_goal = HabitatGoal::Stay;
                    fish.target_food_id = None;
                    fish.last_portal = None;
                    fish.transition_cooldown = 2.;
                }
            }
        } else {
            let prior = self.desktop_unseen_duration;
            self.desktop_unseen_duration += dt.max(0.);
            script_elapsed.insert(
                root.clone(),
                (self.desktop_unseen_duration - OFFSCREEN_TIMEOUT).max(0.)
                    - (prior - OFFSCREEN_TIMEOUT).max(0.),
            );
        }
        for (path, state) in &mut self.offscreen {
            if path == &root {
                continue;
            }
            if let Some(pool) = visible_pools.get(path) {
                if state.unseen_duration >= OFFSCREEN_TIMEOUT {
                    hydrate.push(pool.clone());
                }
                state.unseen_duration = 0.;
                state.last_bounds = Some(pool.bounds);
            } else {
                let prior = state.unseen_duration;
                state.unseen_duration += dt.max(0.);
                if state.unseen_duration >= OFFSCREEN_TIMEOUT {
                    script_elapsed.insert(
                        path.clone(),
                        (state.unseen_duration - OFFSCREEN_TIMEOUT).max(0.)
                            - (prior - OFFSCREEN_TIMEOUT).max(0.),
                    );
                }
            }
        }
        for fish in &mut self.fish {
            fish.dormant = if fish.depth == 0 {
                self.desktop_unseen_duration >= OFFSCREEN_TIMEOUT
            } else {
                visible_owners.get(&fish.owner_window_id).copied()
                    != Some(fish.current_container.as_path())
            };
        }
        for pool in hydrate {
            for fish in self
                .fish
                .iter_mut()
                .filter(|fish| fish.current_container == pool.target_path)
            {
                (fish.screen_x, fish.screen_y) = random_point_in_rect(pool.bounds, 12, rng);
                let speed = self
                    .species
                    .iter()
                    .find(|species| species.id == fish.species_id)
                    .unwrap()
                    .base_speed
                    * 25.;
                random_heading(fish, speed, rng);
                fish.owner_window_id = pool.window_id;
                fish.dormant = false;
                fish.state = FishState::SwimIdle;
                fish.habitat_goal = HabitatGoal::Stay;
                fish.target_food_id = None;
                fish.transition_cooldown = 2.;
            }
        }
        let mut due = Vec::new();
        for (index, fish) in self.fish.iter_mut().enumerate() {
            let asleep = if fish.depth == 0 {
                self.desktop_unseen_duration >= OFFSCREEN_TIMEOUT
            } else {
                self.offscreen
                    .get(&fish.current_container)
                    .is_some_and(|state| state.unseen_duration >= OFFSCREEN_TIMEOUT)
            };
            if !asleep || !fish.dormant {
                fish.offscreen_migration_timer = -migration_phase(fish.id);
                continue;
            }
            fish.offscreen_migration_timer += script_elapsed
                .get(&fish.current_container)
                .copied()
                .unwrap_or(0.);
            if fish.offscreen_migration_timer >= SCRIPT_INTERVAL {
                fish.offscreen_migration_timer -= SCRIPT_INTERVAL;
                due.push(index);
            }
        }
        if due.is_empty() {
            return;
        }
        let populations =
            self.fish
                .iter()
                .fold(HashMap::<String, usize>::new(), |mut counts, fish| {
                    *counts
                        .entry(self.folder_id(&fish.current_container))
                        .or_default() += 1;
                    counts
                });
        let closed_portals = if due.iter().any(|&index| self.fish[index].depth == 0) {
            self.desktop_closed_portals()
        } else {
            Vec::new()
        };
        for index in due {
            let path = self.fish[index].current_container.clone();
            let fish = &self.fish[index];
            let species = self
                .species
                .iter()
                .find(|species| species.id == fish.species_id)
                .unwrap();
            let active = circadian::is_species_active(species, hour);
            let preferred_bonus = physics::behavior_profile(species.behavior).preferred_weight;
            let target = if path == root {
                let chance = if active {
                    physics::ACTIVE_DESKTOP_ENTRY_PROBABILITY
                } else {
                    0.70
                };
                (rng.gen::<f32>() < chance)
                    .then(|| {
                        choose_weighted_target_with_bonus(
                            &closed_portals,
                            &self.migration_weights,
                            preferred_bonus,
                            rng.gen(),
                        )
                    })
                    .flatten()
            } else {
                let count = populations
                    .get(&self.folder_id(&path))
                    .copied()
                    .unwrap_or(0);
                let crowding = circadian::crowding_factor(count, fish.depth);
                let has_children =
                    fish.depth < MAX_CONTAINER_DEPTH && has_visible_child(&path, &self.containers);
                let home_hub = self.home_directory.as_deref() == Some(path.as_path());
                let goal = circadian::choose_habitat_goal_for_container(
                    active,
                    fish.depth,
                    rng.gen(),
                    if home_hub {
                        circadian::home_spillover_factor(count)
                    } else {
                        crowding
                    },
                    has_children,
                    home_hub,
                );
                match goal {
                    HabitatGoal::AscendToDesktop => Some(container_parent(
                        &path,
                        &root,
                        self.home_directory.as_deref(),
                        self.virtual_home.is_some(),
                    )),
                    HabitatGoal::DiveToChild if has_children => choose_weighted_child_with_bonus(
                        &path,
                        &self.containers,
                        &self.migration_weights,
                        preferred_bonus,
                        rng.gen(),
                    ),
                    _ => None,
                }
            };
            let Some(target) = target.filter(|target| target != &path) else {
                continue;
            };
            let fish = &mut self.fish[index];
            if target == root && self.desktop_unseen_duration >= OFFSCREEN_TIMEOUT {
                fish.current_container = root.clone();
                fish.depth = 0;
                fish.owner_window_id = 0;
                fish.dormant = true;
                fish.transition_cooldown = 2.;
                fish.last_portal = None;
                fish.target_food_id = None;
            } else {
                Self::move_to_with_home(
                    fish,
                    &target,
                    &self.pools,
                    &root,
                    self.home_directory.as_deref(),
                );
            }
            fish.offscreen_migration_timer = -migration_phase(fish.id);
            fish.state = FishState::SwimIdle;
            fish.habitat_goal = HabitatGoal::Stay;
            if target == root {
                fish.dormant = self.desktop_unseen_duration >= OFFSCREEN_TIMEOUT;
                if !fish.dormant {
                    (fish.screen_x, fish.screen_y) =
                        random_desktop_point(&[], desktop_swim_rect, desktop_portals, rng);
                }
            } else if let Some(pool) = visible_pools.get(&target) {
                (fish.screen_x, fish.screen_y) = random_point_in_rect(pool.bounds, 12, rng);
                fish.owner_window_id = pool.window_id;
                fish.dormant = false;
            } else {
                fish.dormant = true;
            }
            let speed = self
                .species
                .iter()
                .find(|species| species.id == fish.species_id)
                .unwrap()
                .base_speed
                * 25.;
            random_heading(fish, speed, rng);
        }
    }

    pub fn step(&mut self, dt: f32, hour: u32, cursor: (f32, f32)) {
        self.step_with_rng(dt, hour, cursor, &mut rand::thread_rng());
    }

    fn schedule_active_emergence(&mut self, dt: f32, hour: u32, rng: &mut impl Rng) {
        let mut due = Vec::new();
        for (index, fish) in self.fish.iter_mut().enumerate() {
            let active = self
                .species
                .iter()
                .find(|species| species.id == fish.species_id)
                .is_some_and(|species| circadian::is_species_active(species, hour));
            let entering = self.activity_initialized && active && !fish.was_active;
            fish.was_active = active;
            if !active {
                fish.emergence_delay = None;
                fish.emergence_check_timer = 0.;
                continue;
            }
            if fish.depth == 0 {
                if entering {
                    fish.habitat_goal = HabitatGoal::Stay;
                    fish.decision_timer = 0.;
                }
                fish.emergence_delay = None;
                fish.emergence_check_timer = 0.;
                continue;
            }
            fish.emergence_check_timer += dt.max(0.);
            if entering || fish.emergence_check_timer >= circadian::HABITAT_DECISION_INTERVAL {
                fish.emergence_check_timer = 0.;
                if fish.emergence_delay.is_none()
                    && physics::should_emerge_on_active_check(rng.gen())
                {
                    fish.emergence_delay = Some(rng.gen_range(0.0..2.0));
                }
            }
            if let Some(delay) = &mut fish.emergence_delay {
                *delay -= dt.max(0.);
                if *delay <= 0. {
                    due.push(index);
                }
            }
        }
        self.activity_initialized = true;
        let root = self.pools[0].target_path.clone();
        for index in due {
            let old = self.fish[index].current_container.clone();
            let portal = self
                .portals
                .get(&0)
                .into_iter()
                .flatten()
                .filter(|portal| old.starts_with(&portal.target))
                .max_by_key(|portal| portal.target.as_os_str().len())
                .map(|portal| portal.bounds.center());
            let fish = &mut self.fish[index];
            Self::move_to_with_home(
                fish,
                &root,
                &self.pools,
                &root,
                self.home_directory.as_deref(),
            );
            if let Some(point) = portal {
                (fish.screen_x, fish.screen_y) = point;
            }
            fish.habitat_goal = HabitatGoal::Stay;
            fish.decision_timer = 0.;
            fish.emergence_delay = None;
            fish.emergence_check_timer = 0.;
            fish.state = FishState::Evacuate;
            fish.vx = if fish.id & 1 == 0 { -65. } else { 65. };
            fish.vy = -45.;
        }
    }

    fn step_with_rng(&mut self, dt: f32, hour: u32, cursor: (f32, f32), rng: &mut impl Rng) {
        self.schedule_active_emergence(dt, hour, rng);
        self.advance_offscreen(dt, hour, rng);
        for bubble in &mut self.bubbles {
            bubble.age += dt.max(0.);
            bubble.screen_y -= 18. * dt.max(0.);
        }
        self.bubbles.retain(|bubble| bubble.age < 2.4);
        if self.fish.iter().all(|fish| fish.dormant) {
            self.advance_food(dt);
            return;
        }
        let root = self.pools[0].target_path.clone();
        let desktop_swim_rect = self.desktop_swim_rect();
        let home = self.home_directory.as_deref();
        let home_portal = self.virtual_home.is_some();
        let peers = self.fish.clone();
        let identities = &self.folder_identities;
        let identity = |path: &Path| {
            identities
                .get(path)
                .cloned()
                .unwrap_or_else(|| usage::canonical_folder_id(path))
        };
        let mut populations = HashMap::<String, usize>::new();
        for peer in &peers {
            *populations
                .entry(identity(&peer.current_container))
                .or_default() += 1;
        }
        for f in &mut self.fish {
            if (f.depth == 0 && self.desktop_unseen_duration >= OFFSCREEN_TIMEOUT)
                || (f.depth > 0
                    && self
                        .offscreen
                        .get(&f.current_container)
                        .is_some_and(|state| state.unseen_duration >= OFFSCREEN_TIMEOUT))
            {
                continue;
            }
            f.transition_cooldown = (f.transition_cooldown - dt).max(0.);
            if f.state == FishState::Evacuate && f.transition_cooldown == 0. {
                f.state = FishState::SwimIdle;
            }
            let s = self.species.iter().find(|s| s.id == f.species_id).unwrap();
            let profile = physics::behavior_profile(s.behavior);
            let active = circadian::is_species_active(s, hour);
            let count = populations
                .get(&identity(&f.current_container))
                .copied()
                .unwrap_or(0);
            let crowding = circadian::crowding_factor(count, f.depth);
            f.decision_timer += dt.max(0.) * circadian::decision_tick_rate(crowding);
            let decision_due = f.decision_timer >= circadian::HABITAT_DECISION_INTERVAL;
            if decision_due {
                f.decision_timer = 0.;
                let has_children = f.depth < MAX_CONTAINER_DEPTH
                    && has_visible_child(&f.current_container, &self.containers);
                let home_hub =
                    self.home_directory.as_deref() == Some(f.current_container.as_path());
                f.habitat_goal = circadian::choose_habitat_goal_for_container(
                    active,
                    f.depth,
                    rng.gen(),
                    if home_hub {
                        circadian::home_spillover_factor(count)
                    } else {
                        crowding
                    },
                    has_children,
                    home_hub,
                );
            }
            if f.habitat_goal != HabitatGoal::DiveToChild {
                self.gateway_targets.remove(&f.id);
                self.portal_targets.remove(&f.id);
            }
            if f.dormant {
                self.portal_targets.remove(&f.id);
                if f.habitat_goal == HabitatGoal::AscendToDesktop
                    && f.depth > 0
                    && f.transition_cooldown == 0.
                {
                    let child = f.current_container.clone();
                    let parent = container_parent(&f.current_container, &root, home, home_portal);
                    if parent == f.current_container {
                        continue;
                    }
                    Self::move_to_with_home(f, &parent, &self.pools, &root, home);
                    Self::emerge_at_parent_portal(f, &child, &self.portals);
                    if f.depth == 0 {
                        f.habitat_goal = HabitatGoal::Stay;
                    }
                } else if decision_due
                    && f.habitat_goal == HabitatGoal::DiveToChild
                    && f.depth < MAX_CONTAINER_DEPTH
                {
                    if let Some(child) = choose_weighted_child_with_bonus(
                        &f.current_container,
                        &self.containers,
                        &self.migration_weights,
                        profile.preferred_weight,
                        rng.gen(),
                    ) {
                        Self::move_to_with_home(f, &child, &self.pools, &root, home);
                        f.habitat_goal = HabitatGoal::Stay;
                    }
                }
                continue;
            }
            let tank_bounds = if f.depth == 0 {
                desktop_swim_rect
            } else {
                fish_bounds(f, &self.pools, &self.offscreen)
            };
            let portal_target = if f.habitat_goal == HabitatGoal::DiveToChild {
                self.portals
                    .get(&f.owner_window_id)
                    .zip(self.visibility.get(&f.owner_window_id))
                    .and_then(|(portals, regions)| {
                        choose_visible_portal(
                            portals,
                            regions,
                            (f.screen_x, f.screen_y),
                            &self.migration_weights,
                            profile.preferred_weight,
                            self.portal_targets.get(&f.id).map(PathBuf::as_path),
                            rng.gen(),
                        )
                    })
            } else {
                None
            };
            if let Some(portal) = portal_target {
                self.portal_targets.insert(f.id, portal.target.clone());
            } else {
                self.portal_targets.remove(&f.id);
            }
            let gateway = if f.depth == 0 && f.habitat_goal == HabitatGoal::DiveToChild {
                let gateway = open_window_gateway(
                    (f.screen_x, f.screen_y),
                    &self.pools,
                    &self.visibility,
                    &self.window_weights,
                    self.gateway_targets.get(&f.id).copied(),
                    rng.gen(),
                );
                if let Some((pool, _, _)) = gateway {
                    self.gateway_targets.insert(f.id, pool.window_id);
                }
                gateway
            } else {
                None
            };
            if f.habitat_goal == HabitatGoal::AscendToDesktop
                && f.owner_window_id != 0
                && f.transition_cooldown == 0.
                && f.state != FishState::Evacuate
            {
                physics::steer_to_exit(f, tank_bounds, dt);
            }
            let attraction =
                if f.habitat_goal == HabitatGoal::AscendToDesktop && f.owner_window_id != 0 {
                    let (x, y) = physics::exit_target(f, tank_bounds);
                    Some((x, y, 1.))
                } else if f.habitat_goal == HabitatGoal::DiveToChild && f.owner_window_id == 0 {
                    let icon = portal_target.map(|portal| {
                        let center = portal.bounds.center();
                        let weight = folder_weight(
                            &portal.target,
                            &self.migration_weights,
                            profile.preferred_weight,
                        );
                        (center.0, center.1, weight.max(1.))
                    });
                    let window = gateway.map(|(pool, inside, _)| {
                        (
                            inside.0,
                            inside.1,
                            2.0 * self
                                .window_weights
                                .get(&pool.window_id)
                                .copied()
                                .unwrap_or(1.0)
                                .max(1.),
                        )
                    });
                    icon.into_iter().chain(window).min_by(|a, b| {
                        portal_score((f.screen_x, f.screen_y), (a.0, a.1), a.2)
                            .total_cmp(&portal_score((f.screen_x, f.screen_y), (b.0, b.1), b.2))
                    })
                } else if f.habitat_goal == HabitatGoal::DiveToChild {
                    portal_target.map(|portal| {
                        let center = portal.bounds.center();
                        let weight = folder_weight(
                            &portal.target,
                            &self.migration_weights,
                            profile.preferred_weight,
                        );
                        (center.0, center.1, weight.max(1.))
                    })
                } else if s.behavior == BehaviorArchetype::BottomDweller
                    && f.habitat_goal == HabitatGoal::Stay
                {
                    self.portals
                        .get(&f.owner_window_id)
                        .into_iter()
                        .flatten()
                        .map(|portal| {
                            (
                                portal.bounds.center().0,
                                (portal.bounds.y + portal.bounds.h + 8) as f32,
                            )
                        })
                        .min_by(|a, b| {
                            (a.0 - f.screen_x)
                                .hypot(a.1 - f.screen_y)
                                .total_cmp(&(b.0 - f.screen_x).hypot(b.1 - f.screen_y))
                        })
                        .filter(|&(x, y)| (x - f.screen_x).hypot(y - f.screen_y) < 150.)
                        .map(|(x, y)| (x, y, 0.18))
                } else {
                    None
                };
            let connected = physics::connected_windows(f.owner_window_id, &self.pools);
            let focused_cursor = match self.active_interaction_target {
                Some(InteractionTarget::Desktop) if f.depth == 0 && f.owner_window_id == 0 => {
                    Some(cursor)
                }
                Some(InteractionTarget::FocusedWindow(id)) if f.owner_window_id == id => {
                    Some(cursor)
                }
                _ => None,
            };
            let previous = (f.screen_x, f.screen_y);
            physics::steer(
                f,
                s,
                &physics::Neighbors {
                    fish: &peers,
                    species: &self.species,
                    food: &self.food,
                    tanks: &connected,
                    pools: &self.pools,
                },
                tank_bounds,
                focused_cursor,
                self.config.cursor_flee_radius,
                s.food_smell_radius.unwrap_or(self.config.food_smell_radius),
                s.base_speed * 25.,
                attraction,
                dt,
            );
            f.bubble_timer += dt.max(0.);
            if f.bubble_timer >= 10. {
                f.bubble_timer = 0.;
                if self.enable_bubbles && self.bubbles.len() < 48 && rng.gen::<f32>() < 0.3 {
                    self.bubbles.push(Bubble {
                        screen_x: f.screen_x,
                        screen_y: f.screen_y - 8.,
                        age: 0.,
                        owner_window_id: f.owner_window_id,
                        current_container: f.current_container.clone(),
                    });
                }
            }
            if let Some((pool, inside, outside)) = gateway {
                if f.depth == 0
                    && f.habitat_goal == HabitatGoal::DiveToChild
                    && f.transition_cooldown == 0.
                    && !pool.bounds.contains(previous.0, previous.1)
                    && pool.bounds.contains(f.screen_x, f.screen_y)
                    && (previous.0 - outside.0).hypot(previous.1 - outside.1) <= 24.
                    && (f.screen_x - inside.0).hypot(f.screen_y - inside.1) <= 32.
                {
                    f.current_container = pool.target_path.clone();
                    f.depth = container_depth(&pool.target_path, &root, home);
                    f.owner_window_id = pool.window_id;
                    f.dormant = false;
                    f.habitat_goal = HabitatGoal::Stay;
                    f.transition_cooldown = 2.;
                    f.last_portal = None;
                    f.target_food_id = None;
                    physics::contain(f, pool.bounds);
                    continue;
                }
            }
            let owner_before_transfer = f.owner_window_id;
            transfer_owner_with_home(f, &self.pools, &root, home);
            let tank_bounds = fish_bounds(f, &self.pools, &self.offscreen);
            if f.depth > 0
                && f.owner_window_id == owner_before_transfer
                && !tank_bounds.contains(previous.0, previous.1)
            {
                eject_overflow(f, tank_bounds, &self.pools, &root, home, home_portal);
                continue;
            }
            if f.depth == 0 {
                physics::contain(f, desktop_swim_rect);
            } else {
                physics::reflect_if_inside(f, tank_bounds, previous);
                let screen = self.pools[0].bounds;
                physics::reflect_if_inside(f, screen, previous);
            }
            let exposed = self
                .visibility
                .get(&f.owner_window_id)
                .is_some_and(|regions| regions.iter().any(|&r| covers(r, f.screen_x, f.screen_y)));
            let portal = self.portals.get(&f.owner_window_id).and_then(|portals| {
                portals.iter().find(|p| {
                    if f.depth == 0 {
                        segment_hits_circle(
                            previous,
                            (f.screen_x, f.screen_y),
                            p.bounds.center(),
                            48.,
                        )
                    } else {
                        p.bounds.contains(f.screen_x, f.screen_y)
                    }
                })
            });
            if f.last_portal.as_ref() != portal.map(|p| &p.target) {
                f.last_portal = None;
            }
            if f.transition_cooldown == 0. && exposed {
                if let Some(portal) = portal.filter(|p| {
                    f.habitat_goal == HabitatGoal::DiveToChild
                        && f.last_portal.as_ref() != Some(&p.target)
                }) {
                    if f.depth < MAX_CONTAINER_DEPTH
                        && rng.gen::<f32>()
                            < dive_probability_for_dt(
                                if home == Some(portal.target.as_path()) {
                                    self.config.base_dive_probability.max(0.85)
                                } else {
                                    self.config.base_dive_probability
                                } * folder_weight(
                                    &portal.target,
                                    &self.migration_weights,
                                    profile.preferred_weight,
                                ),
                                f.depth,
                                active,
                                dt,
                            )
                    {
                        Self::move_to_with_home(f, &portal.target, &self.pools, &root, home);
                        f.habitat_goal = HabitatGoal::Stay;
                        continue;
                    }
                }
                if f.habitat_goal == HabitatGoal::AscendToDesktop
                    && f.owner_window_id != 0
                    && physics::at_exit(f, tank_bounds)
                {
                    let child = f.current_container.clone();
                    let parent = container_parent(&child, &root, home, home_portal);
                    if parent == child {
                        continue;
                    }
                    Self::move_to_with_home(f, &parent, &self.pools, &root, home);
                    Self::emerge_at_parent_portal(f, &child, &self.portals);
                    if f.depth == 0 {
                        f.habitat_goal = HabitatGoal::Stay;
                    }
                    continue;
                }
            }
            self.food.retain(|p| {
                !physics::can_access_food(f, p, &connected)
                    || (p.x - f.screen_x).hypot(p.y - f.screen_y) > 14.
            });
        }
        self.normalize_fish_aliases();
        self.mark_hidden_fish_dormant();
        self.advance_food(dt);
    }
}

#[cfg(test)]
pub fn transfer_owner(f: &mut Fish, pools: &[WindowPool], root: &Path) {
    transfer_owner_with_home(f, pools, root, None);
}

fn transfer_owner_with_home(f: &mut Fish, pools: &[WindowPool], root: &Path, home: Option<&Path>) {
    // Desktop is a separate tank, never a bridge between disjoint windows.
    if f.owner_window_id == 0 {
        return;
    }
    let connected = physics::connected_windows(f.owner_window_id, pools);
    if let Some(next) = pools
        .iter()
        .filter(|p| {
            p.window_id != 0
                && !p.is_minimized
                && connected.contains(&p.window_id)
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
        if f.owner_window_id != next.window_id {
            f.last_portal = None;
            f.target_food_id = None;
        }
        f.owner_window_id = next.window_id;
        f.current_container = next.target_path.clone();
        f.depth = container_depth(&next.target_path, root, home);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn atomic_population_state_restores_folders_and_missing_paths_fall_back() {
        let base = std::env::temp_dir().join(format!(
            "khoai-fish-state-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let desktop = base.join("Desktop");
        let folder = desktop.join("Folder");
        let state_path = base.join("state/state.json");
        fs::create_dir_all(&folder).unwrap();
        let make_world = || {
            World::new(
                serde_json::from_str(include_str!("../../assets/config.json")).unwrap(),
                serde_json::from_str(include_str!("../../assets/species.json")).unwrap(),
                desktop.clone(),
                Rect {
                    x: 0,
                    y: 0,
                    w: 1000,
                    h: 700,
                },
            )
            .unwrap()
        };
        let mut original = make_world();
        original.set_containers(vec![folder.clone()]);
        World::move_to_with_home(
            &mut original.fish[0],
            &folder,
            &original.pools,
            &desktop,
            None,
        );
        original.fish[0].screen_x = 150.0;
        original.fish[0].screen_y = 100.0;
        assert!(original.save_state_if_changed(&state_path).unwrap());
        assert!(!original.save_state_if_changed(&state_path).unwrap());
        original.fish[0].screen_x += 1.0;
        assert!(original.save_state_if_changed(&state_path).unwrap());
        assert!(!original.save_state_if_changed(&state_path).unwrap());
        original.fish[0].screen_x = 150.0;
        assert!(original.save_state_if_changed(&state_path).unwrap());
        original.record_app_usage("Code", usage::unix_time());
        assert!(original.save_state_if_changed(&state_path).unwrap());
        assert!(!state_path.with_extension("json.tmp").exists());
        let saved: serde_json::Value =
            serde_json::from_slice(&fs::read(&state_path).unwrap()).unwrap();
        assert_eq!(
            saved["fish"][0]["current_container"],
            folder.to_str().unwrap()
        );
        assert!(saved["fish"][0]["screen_x"].is_number());
        assert!(saved["usage_scores"]["entries"]["app:code"]["score"].is_number());
        assert!(saved["last_visited_unix_secs"]["app:code"].is_u64());
        let mut unscanned = make_world();
        assert!(unscanned.restore_state(&state_path).unwrap());
        assert_eq!(unscanned.fish[0].current_container, desktop);
        let mut restored = make_world();
        restored.set_containers(vec![folder.clone()]);
        assert!(restored.restore_state(&state_path).unwrap());
        assert!(restored.usage_scores.score("app:code", usage::unix_time()) > 0.0);
        assert!(restored.last_visited_unix_secs.contains_key("app:code"));
        assert_eq!(restored.fish[0].current_container, folder);
        assert_eq!(restored.fish[0].depth, 1);
        assert!(restored.fish[0].dormant);
        let window = WindowPool {
            window_id: 42,
            target_path: folder.clone(),
            bounds: Rect {
                x: 100,
                y: 80,
                w: 400,
                h: 300,
            },
            is_minimized: false,
        };
        restored.sync_pools(vec![window.clone()], restored.pools[0].bounds);
        restored.advance_offscreen(0., 12, &mut rand::rngs::mock::StepRng::new(0, 0));
        assert!(!restored.fish[0].dormant);
        assert_eq!(restored.fish[0].owner_window_id, 42);
        assert!(window
            .bounds
            .contains(restored.fish[0].screen_x, restored.fish[0].screen_y));
        assert_eq!(restored.fish[0].screen_x, 150.0);
        assert_eq!(restored.fish[0].screen_y, 100.0);
        fs::remove_dir_all(&folder).unwrap();
        let mut missing = make_world();
        assert!(missing.restore_state(&state_path).unwrap());
        assert_eq!(missing.fish[0].current_container, desktop);
        assert_eq!(missing.fish[0].depth, 0);
        assert!(missing.save_state_if_changed(&state_path).unwrap());
        let mut positioned = make_world();
        positioned.fish[0].screen_x = 250.0;
        positioned.fish[0].screen_y = 180.0;
        positioned.save_state(&state_path).unwrap();
        let mut resumed = make_world();
        assert!(resumed.restore_state(&state_path).unwrap());
        assert_eq!(resumed.fish[0].screen_x, 250.0);
        assert_eq!(resumed.fish[0].screen_y, 180.0);
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn missing_startup_containers_keep_every_saved_fish() {
        let path = std::env::temp_dir().join(format!(
            "khoai-fish-missing-containers-{}-{:?}.json",
            std::process::id(),
            std::thread::current().id()
        ));
        let mut saved = world();
        let identities: Vec<_> = saved
            .fish
            .iter()
            .map(|fish| (fish.id, fish.species_id))
            .collect();
        for fish in &mut saved.fish {
            fish.current_container = PathBuf::from(format!("/Desktop/missing-{}", fish.id));
            fish.depth = 1;
        }
        saved.save_state(&path).unwrap();
        let mut restored = world();
        restored.set_containers(Vec::new());
        assert!(restored.restore_state(&path).unwrap());
        assert_eq!(restored.fish.len(), identities.len());
        assert_eq!(
            restored
                .fish
                .iter()
                .map(|fish| (fish.id, fish.species_id))
                .collect::<Vec<_>>(),
            identities
        );
        assert!(restored.fish.iter().all(|fish| {
            fish.current_container == Path::new("/Desktop")
                && fish.depth == 0
                && fish.owner_window_id == 0
                && !fish.dormant
                && fish.screen_x.is_finite()
                && fish.screen_y.is_finite()
        }));
        fs::remove_file(path).unwrap();
    }
    #[test]
    fn dormant_off_desktop_fish_ascend_through_real_parents_one_at_a_time() {
        use rand::rngs::mock::StepRng;
        let mut w = world();
        w.fish.truncate(2);
        let home = PathBuf::from("/home/test");
        let projects = home.join("projects");
        let sub = projects.join("sub");
        w.set_virtual_home(Some(home.clone()));
        w.set_containers(vec![projects.clone(), sub.clone()]);
        for fish in &mut w.fish {
            World::move_to_with_home(fish, &sub, &w.pools, Path::new("/Desktop"), Some(&home));
            assert_eq!(fish.depth, 3);
        }
        let mut rng = StepRng::new(0, 0);
        w.advance_offscreen(10., 12, &mut rng);
        assert!(w.fish.iter().all(|fish| fish.current_container == sub));
        w.advance_offscreen(15., 12, &mut rng);
        assert_eq!(w.fish[0].current_container, projects);
        assert_eq!(w.fish[0].depth, 2);
        assert_eq!(w.fish[1].current_container, sub);
        w.advance_offscreen(15., 12, &mut rng);
        assert_eq!(w.fish[0].current_container, home);
        assert_eq!(w.fish[0].depth, 1);
        w.set_virtual_home(None);
        w.advance_offscreen(15., 12, &mut rng);
        assert_eq!(w.fish[0].current_container, home);
        w.set_virtual_home(Some(home.clone()));
        w.sync_visibility(&[ScreenWindow {
            window_id: 99,
            bounds: w.pools[0].bounds,
            is_desktop: false,
        }]);
        let hidden_position = (w.fish[0].screen_x, w.fish[0].screen_y);
        w.advance_offscreen(15., 12, &mut rng);
        assert_eq!(w.fish[0].current_container, Path::new("/Desktop"));
        assert_eq!(w.fish[0].depth, 0);
        assert!(w.fish[0].dormant);
        assert_eq!((w.fish[0].screen_x, w.fish[0].screen_y), hidden_position);
        w.sync_visibility(&[]);
        w.advance_offscreen(0., 12, &mut rng);
        let icon = w.portals[&0]
            .iter()
            .find(|portal| portal.target == home)
            .unwrap()
            .bounds
            .center();
        assert!((w.fish[0].screen_x - icon.0).hypot(w.fish[0].screen_y - icon.1) > 18.);
    }
    #[test]
    fn desktop_wake_scatters_all_fish_across_work_area_away_from_home() {
        use rand::{rngs::StdRng, SeedableRng};
        let mut w = world();
        let home = PathBuf::from("/home/test");
        w.set_virtual_home(Some(home.clone()));
        w.set_desktop_work_rect(Rect {
            x: 0,
            y: 0,
            w: 1000,
            h: 650,
        });
        let icon = w.portals[&0]
            .iter()
            .find(|portal| portal.target == home)
            .unwrap()
            .bounds;
        for fish in &mut w.fish {
            (fish.screen_x, fish.screen_y) = icon.center();
            fish.last_portal = Some(home.clone());
        }
        let screen = w.pools[0].bounds;
        w.sync_visibility(&[ScreenWindow {
            window_id: 99,
            bounds: screen,
            is_desktop: false,
        }]);
        let mut rng = StdRng::seed_from_u64(84);
        w.advance_offscreen(10., 12, &mut rng);
        assert!(w.fish.iter().all(|fish| fish.dormant));
        w.sync_visibility(&[ScreenWindow {
            window_id: 99,
            bounds: Rect { w: 900, ..screen },
            is_desktop: false,
        }]);
        w.advance_offscreen(0., 12, &mut rng);
        assert_eq!(w.desktop_unseen_duration, 0.);
        let swim = w.desktop_swim_rect();
        assert!(w.fish.iter().all(|fish| fish.depth == 0
            && !fish.dormant
            && swim.contains(fish.screen_x, fish.screen_y)
            && !covers(icon, fish.screen_x, fish.screen_y)
            && fish.vx.hypot(fish.vy) > 0.));
        assert!(w.fish.iter().any(|fish| fish.screen_x < 300.));
        assert!(w.fish.iter().any(|fish| fish.screen_x > 700.));
        assert!(w.fish.iter().any(|fish| fish.screen_y < 200.));
        assert!(w.fish.iter().any(|fish| fish.screen_y > 450.));
    }
    #[test]
    fn desktop_fish_bounce_inside_padded_workarea() {
        let mut w = quiet_world();
        w.fish.truncate(1);
        w.set_desktop_work_rect(Rect {
            x: 0,
            y: 0,
            w: 1000,
            h: 650,
        });
        let fish = &mut w.fish[0];
        fish.screen_x = 500.;
        fish.screen_y = 599.;
        fish.vx = 0.;
        fish.vy = 50.;
        fish.habitat_goal = HabitatGoal::Stay;
        w.step(0.2, 12, (-1000., -1000.));
        assert!(w.fish[0].screen_y <= 602.);
        assert!(w.fish[0].vy <= 0.);
    }
    #[test]
    fn preferred_portals_outweigh_nearer_ordinary_folders() {
        let mut w = world();
        let bookmark = PathBuf::from("/Desktop/bookmark");
        let starred = PathBuf::from("/Desktop/starred");
        w.set_preferred_folders(&[bookmark.clone(), starred.clone()], &[starred.clone()]);
        w.set_containers(vec![
            "/Desktop/ordinary".into(),
            bookmark.clone(),
            starred.clone(),
        ]);
        assert_eq!(w.preferred_weights[&bookmark], 4.);
        assert_eq!(w.preferred_weights[&starred], 5.);
        assert_eq!(
            w.preferred_weights.get(Path::new("/Desktop/ordinary")),
            None
        );
        assert!(portal_score((0., 0.), (100., 0.), 4.) < portal_score((0., 0.), (40., 0.), 1.));
        assert!(portal_score((0., 0.), (100., 0.), 5.) < portal_score((0., 0.), (100., 0.), 4.));
        assert!(
            dive_probability_for_dt(0.35 * 4., 1, true, 0.1)
                > dive_probability_for_dt(0.35, 1, true, 0.1)
        );
        let parent = Path::new("/Desktop");
        let folders = HashSet::from([
            PathBuf::from("/Desktop/ordinary"),
            bookmark.clone(),
            starred.clone(),
        ]);
        let mut counts = HashMap::<PathBuf, usize>::new();
        for index in 0..10_000 {
            let child = choose_weighted_child(
                parent,
                &folders,
                &w.preferred_weights,
                (index as f32 + 0.5) / 10_000.,
            )
            .unwrap();
            *counts.entry(child).or_default() += 1;
        }
        assert!((counts[&starred] as i32 - 5_000).abs() <= 1);
        assert!((counts[&bookmark] as i32 - 4_000).abs() <= 1);
        assert!((counts[Path::new("/Desktop/ordinary")] as i32 - 1_000).abs() <= 1);
    }

    #[test]
    fn recent_visits_weight_folders_and_app_windows() {
        let mut world = world();
        let code = PathBuf::from("/Desktop/code");
        let ordinary = PathBuf::from("/Desktop/ordinary");
        let ignored = PathBuf::from("/Desktop/cache");
        world.set_containers(vec![code.clone(), ordinary.clone(), ignored.clone()]);
        world.set_usage_rules(true, &[], &[]);
        let ordinary_before = world.migration_weights[&ordinary];
        world.record_folder_usage(&ordinary, usage::unix_time() - 600);
        world.refresh_usage_weights();
        assert!(world.migration_weights[&ordinary] > ordinary_before);
        world.record_folder_usage(&code, usage::unix_time());
        world.refresh_usage_weights();
        assert!(world.migration_weights[&code] > world.migration_weights[&ordinary]);
        assert!(world.migration_weights[&ignored] < world.migration_weights[&ordinary]);
        world.sync_pools(
            vec![WindowPool {
                window_id: 9,
                target_path: PathBuf::from("/Desktop"),
                bounds: Rect {
                    x: 200,
                    y: 100,
                    w: 300,
                    h: 300,
                },
                is_minimized: false,
            }],
            world.pools[0].bounds,
        );
        world.set_window_classes(HashMap::from([(9, "code".into())]));
        world.record_app_usage("code", usage::unix_time());
        world.refresh_usage_weights();
        assert!(world.window_weights[&9] > world.migration_weights[&ordinary]);
        world.set_usage_rules(false, &[], &[]);
        assert_eq!(
            world.migration_weights[&code],
            world.migration_weights[&ordinary]
        );
    }

    #[test]
    fn folder_aliases_share_a_habitat_and_focus_keeps_residents() {
        let mut world = world();
        let first = PathBuf::from("/Desktop/Folder");
        let shortcut = PathBuf::from("/Desktop/Folder.desktop");
        world.set_containers(vec![first.clone(), shortcut.clone()]);
        world.set_folder_identities(HashMap::from([
            (first.clone(), "folder:/home/user/Folder".into()),
            (shortcut.clone(), "folder:/home/user/Folder".into()),
        ]));
        assert_eq!(world.folder_id(&first), world.folder_id(&shortcut));
        assert!(world.portals[&0]
            .iter()
            .all(|portal| portal.target == first));
        world.fish[0].current_container = shortcut;
        world.fish[0].depth = 1;
        world.normalize_fish_aliases();
        assert_eq!(world.fish[0].current_container, first);
        let bounds = Rect {
            x: 100,
            y: 100,
            w: 400,
            h: 300,
        };
        world.sync_pools(
            vec![WindowPool {
                window_id: 9,
                target_path: PathBuf::from("/home/user/Folder"),
                bounds,
                is_minimized: false,
            }],
            world.pools[0].bounds,
        );
        assert_eq!(world.pools[1].target_path, first);
        world.fish[0].owner_window_id = 9;
        world.fish[0].dormant = false;
        world.set_active_interaction(Some(0), (500.0, 500.0));
        assert_eq!(world.fish[0].current_container, first);
        assert_eq!(world.fish[0].owner_window_id, 9);
    }

    #[test]
    fn active_hour_entry_emerges_about_ninety_percent_from_folders() {
        use rand::{rngs::StdRng, SeedableRng};
        let mut world = world();
        let folder = PathBuf::from("/Desktop/Folder");
        world.set_containers(vec![folder.clone()]);
        let species_id = world.fish[0].species_id;
        let species = world
            .species
            .iter_mut()
            .find(|species| species.id == species_id)
            .unwrap();
        species.active_start_hour = 9;
        species.active_end_hour = 17;
        let template = world.fish[0].clone();
        world.fish = (0..1000)
            .map(|id| {
                let mut fish = template.clone();
                fish.id = id;
                fish.current_container = folder.clone();
                fish.depth = 1;
                fish.dormant = true;
                fish.owner_window_id = u64::MAX;
                fish.was_active = false;
                fish
            })
            .collect();
        let mut rng = StdRng::seed_from_u64(7);
        world.schedule_active_emergence(0., 8, &mut rng);
        assert!(world.fish.iter().all(|fish| fish.depth == 1));
        world.schedule_active_emergence(0., 9, &mut rng);
        world.schedule_active_emergence(2., 9, &mut rng);
        let emerged = world.fish.iter().filter(|fish| fish.depth == 0).count();
        assert!((860..=940).contains(&emerged), "emerged={emerged}");
        world.schedule_active_emergence(300., 9, &mut rng);
        let after_check = world.fish.iter().filter(|fish| fish.depth == 0).count();
        assert!(after_check > emerged);
    }

    #[test]
    fn open_window_gateway_uses_weights_and_keeps_a_chosen_target() {
        let pools = vec![
            WindowPool {
                window_id: 1,
                target_path: "/Desktop/ordinary".into(),
                bounds: Rect {
                    x: 100,
                    y: 100,
                    w: 100,
                    h: 100,
                },
                is_minimized: false,
            },
            WindowPool {
                window_id: 2,
                target_path: "/Desktop/frequent".into(),
                bounds: Rect {
                    x: 240,
                    y: 100,
                    w: 100,
                    h: 100,
                },
                is_minimized: false,
            },
        ];
        let visibility = HashMap::from([
            (
                0,
                vec![Rect {
                    x: 0,
                    y: 0,
                    w: 1000,
                    h: 700,
                }],
            ),
            (1, vec![pools[0].bounds]),
            (2, vec![pools[1].bounds]),
        ]);
        let weights = HashMap::from([(1, 1.0), (2, 9.0)]);
        assert_eq!(
            open_window_gateway((220.0, 150.0), &pools, &visibility, &weights, None, 0.05)
                .unwrap()
                .0
                .window_id,
            1
        );
        assert_eq!(
            open_window_gateway((220.0, 150.0), &pools, &visibility, &weights, None, 0.5)
                .unwrap()
                .0
                .window_id,
            2
        );
        assert_eq!(
            open_window_gateway((220.0, 150.0), &pools, &visibility, &weights, Some(1), 0.5)
                .unwrap()
                .0
                .window_id,
            1
        );
    }

    #[test]
    fn visible_portal_selection_uses_weights_and_keeps_a_chosen_target() {
        let portals = vec![
            Portal {
                target: "/Desktop/ordinary".into(),
                bounds: Rect {
                    x: 100,
                    y: 100,
                    w: 40,
                    h: 40,
                },
            },
            Portal {
                target: "/Desktop/frequent".into(),
                bounds: Rect {
                    x: 260,
                    y: 100,
                    w: 40,
                    h: 40,
                },
            },
        ];
        let regions = [Rect {
            x: 0,
            y: 0,
            w: 1000,
            h: 700,
        }];
        let weights = HashMap::from([
            (portals[0].target.clone(), 1.0),
            (portals[1].target.clone(), 9.0),
        ]);
        let select = |selected: Option<&Path>, roll| {
            choose_visible_portal(
                &portals,
                &regions,
                (200.0, 120.0),
                &weights,
                1.0,
                selected,
                roll,
            )
            .unwrap()
            .target
            .clone()
        };
        assert_eq!(select(None, 0.05), portals[0].target);
        assert_eq!(select(None, 0.5), portals[1].target);
        assert_eq!(select(Some(&portals[0].target), 0.5), portals[0].target);
    }

    #[test]
    fn crowded_container_advances_each_fish_timer_faster() {
        let mut w = world();
        let folder = PathBuf::from("/Desktop/crowded");
        for fish in w.fish.iter_mut().take(24) {
            fish.current_container = folder.clone();
            fish.depth = 1;
            fish.dormant = true;
            fish.decision_timer = 0.;
        }
        w.step(1., 12, (-1000., -1000.));
        assert!((w.fish[0].decision_timer - 4.).abs() < 0.001);
        assert!((w.fish[24].decision_timer - 1.).abs() < 0.001);
    }

    #[test]
    fn home_spills_into_visible_children_over_repeated_five_minute_periods() {
        use rand::{rngs::StdRng, SeedableRng};

        let mut w = world();
        assert_eq!(w.fish.len(), 75);
        let home = PathBuf::from("/home/test");
        let children: Vec<_> = [
            "projects",
            "Documents",
            "Downloads",
            "Pictures",
            "Videos",
            "Unity",
            "notes.txt",
            ".cache",
        ]
        .into_iter()
        .map(|name| home.join(name))
        .collect();
        w.set_virtual_home(Some(home.clone()));
        w.set_preferred_folders(&[home.join("projects")], &[home.join("Videos")]);
        w.set_containers(children.clone());
        assert!(has_visible_child(&home, &w.containers));
        for fish in &mut w.fish {
            fish.current_container = home.clone();
            fish.depth = 1;
            fish.owner_window_id = u64::MAX;
            fish.dormant = true;
            fish.offscreen_migration_timer = -migration_phase(fish.id);
        }
        w.sync_visibility(&[ScreenWindow {
            window_id: 99,
            bounds: w.pools[0].bounds,
            is_desktop: false,
        }]);
        let mut rng = StdRng::seed_from_u64(42);
        w.advance_offscreen(10., 23, &mut rng);
        for period in 0..4 {
            let hour = if period % 2 == 0 { 23 } else { 12 };
            for _ in 0..300 {
                w.advance_offscreen(1., hour, &mut rng);
            }
            let in_home = w
                .fish
                .iter()
                .filter(|fish| fish.current_container == home)
                .count();
            assert!(
                in_home < w.fish.len() / 2,
                "Home held {in_home} fish after period {period}"
            );
            assert!(w
                .fish
                .iter()
                .all(|fish| fish.current_container != children[7]));
        }
        assert!(w
            .fish
            .iter()
            .any(|fish| fish.current_container == home.join("notes.txt")));
        let bounds = Rect {
            x: 100,
            y: 100,
            w: 600,
            h: 400,
        };
        w.sync_pools(
            vec![WindowPool {
                window_id: 77,
                target_path: home.clone(),
                bounds,
                is_minimized: false,
            }],
            w.pools[0].bounds,
        );
        assert!(w.portals[&77]
            .iter()
            .any(|portal| portal.target == home.join("notes.txt")));
        assert!(w.portals[&77]
            .iter()
            .all(|portal| portal.target != home.join(".cache")));
    }
    fn world() -> World {
        let mut world = World::new(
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
        .unwrap();
        for fish in &mut world.fish {
            fish.decision_timer = 0.;
            fish.habitat_goal = HabitatGoal::Stay;
        }
        world
    }
    #[test]
    fn predator_population_is_capped_at_two() {
        let world = world();
        let count = world
            .fish
            .iter()
            .filter(|fish| {
                world.species.iter().any(|species| {
                    species.id == fish.species_id
                        && species.behavior == BehaviorArchetype::PatrolPredator
                })
            })
            .count();
        assert_eq!(count, 2);
    }
    fn quiet_world() -> World {
        let mut w = world();
        for f in &mut w.fish[1..] {
            f.dormant = true;
        }
        w
    }

    #[test]
    fn fully_covered_desktop_sleeps_and_scattered_fish_wake_on_exposure() {
        use rand::rngs::mock::StepRng;
        let mut w = world();
        w.fish.truncate(1);
        let screen = w.pools[0].bounds;
        let ding = ScreenWindow {
            window_id: 98,
            bounds: screen,
            is_desktop: true,
        };
        let cover = ScreenWindow {
            window_id: 99,
            bounds: screen,
            is_desktop: false,
        };
        w.sync_visibility(&[ding.clone()]);
        w.advance_offscreen(20., 12, &mut StepRng::new(0, 0));
        assert_eq!(w.desktop_unseen_duration, 0.);
        w.sync_visibility(&[ding.clone(), cover.clone()]);
        assert!(w.visible_regions(0).is_empty());
        assert!(!w.needs_active_frame());
        w.advance_offscreen(9.9, 12, &mut StepRng::new(0, 0));
        assert!(!w.fish[0].dormant);
        w.sync_visibility(&[
            ding.clone(),
            ScreenWindow {
                bounds: Rect {
                    w: screen.w - 1,
                    ..screen
                },
                ..cover.clone()
            },
        ]);
        w.advance_offscreen(0.1, 12, &mut StepRng::new(0, 0));
        assert_eq!(w.desktop_unseen_duration, 0.);
        assert!(w.needs_active_frame());
        w.sync_visibility(&[ding.clone(), cover]);
        w.advance_offscreen(9.9, 12, &mut StepRng::new(0, 0));
        assert!(!w.fish[0].dormant);
        let old_position = (w.fish[0].screen_x, w.fish[0].screen_y);
        w.step_with_rng(0.1, 12, (-1000., -1000.), &mut StepRng::new(0, 0));
        assert!(w.fish[0].dormant);
        assert!(!w.needs_active_frame());
        assert_eq!((w.fish[0].screen_x, w.fish[0].screen_y), old_position);
        let decision_timer = w.fish[0].decision_timer;
        w.step_with_rng(0.5, 12, (-1000., -1000.), &mut StepRng::new(0, 0));
        assert_eq!(w.fish[0].decision_timer, decision_timer);
        assert_eq!((w.fish[0].screen_x, w.fish[0].screen_y), old_position);
        w.sync_visibility(&[ding]);
        w.advance_offscreen(0., 12, &mut StepRng::new(0, 0));
        assert_eq!(w.desktop_unseen_duration, 0.);
        assert!(!w.fish[0].dormant);
        assert!(w.needs_active_frame());
        assert_ne!((w.fish[0].screen_x, w.fish[0].screen_y), old_position);
        assert!(w
            .visible_regions(0)
            .iter()
            .any(|&region| { covers(region, w.fish[0].screen_x, w.fish[0].screen_y) }));
        assert!(w.fish[0].vx.hypot(w.fish[0].vy) > 0.);
    }

    #[test]
    fn hidden_desktop_script_can_dive_into_a_file_portal() {
        use rand::rngs::mock::StepRng;
        let mut w = world();
        w.fish.truncate(1);
        let file = PathBuf::from("/Desktop/note.txt");
        w.set_containers(vec![file.clone()]);
        w.config.base_dive_probability = 1.;
        w.sync_visibility(&[ScreenWindow {
            window_id: 99,
            bounds: w.pools[0].bounds,
            is_desktop: false,
        }]);
        w.advance_offscreen(10., 23, &mut StepRng::new(0, 0));
        assert!(w.fish[0].dormant);
        w.advance_offscreen(14.9, 23, &mut StepRng::new(0, 0));
        assert_eq!(w.fish[0].depth, 0);
        w.advance_offscreen(0.1, 23, &mut StepRng::new(0, 0));
        assert_eq!(w.fish[0].current_container, file);
        assert_eq!(w.fish[0].depth, 1);
        assert!(w.fish[0].dormant);
    }

    #[test]
    fn desktop_script_portals_use_bookmark_and_star_weights() {
        let ordinary = PathBuf::from("/Desktop/ordinary");
        let bookmark = PathBuf::from("/Desktop/bookmark");
        let starred = PathBuf::from("/Desktop/starred");
        let targets = [ordinary.clone(), bookmark.clone(), starred.clone()];
        let weights = HashMap::from([(bookmark.clone(), 4.), (starred.clone(), 5.)]);
        assert_eq!(
            choose_weighted_target(&targets, &weights, 0.05),
            Some(ordinary)
        );
        assert_eq!(
            choose_weighted_target_with_bonus(&targets, &weights, 2., 0.08),
            Some(bookmark.clone())
        );
        assert_eq!(
            choose_weighted_target(&targets, &weights, 0.2),
            Some(bookmark)
        );
        assert_eq!(
            choose_weighted_target(&targets, &weights, 0.7),
            Some(starred)
        );
    }

    #[test]
    fn desktop_closed_portals_include_icons_home_and_preferred_folders() {
        let mut w = world();
        let home = PathBuf::from("/home/test");
        let bookmark = home.join("Projects");
        let starred = home.join("StarredFolder");
        w.set_virtual_home(Some(home.clone()));
        w.set_preferred_folders(&[bookmark.clone()], &[starred.clone()]);
        w.set_containers(vec!["/Desktop/HoCa".into(), "/Desktop/note.txt".into()]);
        let targets = w.desktop_closed_portals();
        for path in [
            Path::new("/Desktop/HoCa"),
            Path::new("/Desktop/note.txt"),
            home.as_path(),
            bookmark.as_path(),
            starred.as_path(),
        ] {
            assert!(targets.iter().any(|target| target == path));
        }
        assert_eq!(targets.len(), 5);
        assert_eq!(w.portals[&0].len(), 3);
    }

    #[test]
    fn fifty_desktop_fish_migrate_during_forty_seconds_of_occlusion() {
        use rand::{rngs::StdRng, SeedableRng};
        let mut w = world();
        w.fish.truncate(50);
        let bookmark = PathBuf::from("/home/test/Projects");
        let starred = PathBuf::from("/home/test/StarredFolder");
        w.set_virtual_home(Some(PathBuf::from("/home/test")));
        w.set_preferred_folders(&[bookmark], &[starred]);
        w.set_containers(vec!["/Desktop/HoCa".into(), "/Desktop/note.txt".into()]);
        let targets = w.desktop_closed_portals();
        w.sync_visibility(&[ScreenWindow {
            window_id: 99,
            bounds: w.pools[0].bounds,
            is_desktop: false,
        }]);
        let mut rng = StdRng::seed_from_u64(42);
        w.advance_offscreen(10., 12, &mut rng);
        w.advance_offscreen(15., 12, &mut rng);
        w.advance_offscreen(15., 12, &mut rng);
        let migrated: Vec<_> = w.fish.iter().filter(|fish| fish.depth >= 1).collect();
        assert!(migrated.len() >= 5, "migrated {} fish", migrated.len());
        assert!(migrated
            .iter()
            .all(|fish| targets.contains(&fish.current_container)));
    }

    #[test]
    fn visible_desktop_fish_can_reach_an_edge_file_portal() {
        use rand::rngs::mock::StepRng;
        let mut w = world();
        w.fish.truncate(1);
        let file = PathBuf::from("/Desktop/note.txt");
        w.set_containers(vec![file.clone()]);
        w.set_desktop_icon_positions(HashMap::from([(file.clone(), (980, 300))]));
        w.config.base_dive_probability = 1.;
        let fish = &mut w.fish[0];
        (fish.screen_x, fish.screen_y) = (900., 300.);
        (fish.vx, fish.vy) = (0., 0.);
        fish.habitat_goal = HabitatGoal::DiveToChild;
        for _ in 0..60 {
            w.step_with_rng(0.05, 12, (-1000., -1000.), &mut StepRng::new(0, 0));
            if w.fish[0].depth > 0 {
                break;
            }
        }
        assert_eq!(w.fish[0].current_container, file);
    }

    #[test]
    fn desktop_icon_dive_uses_a_forty_eight_pixel_contact_radius() {
        use rand::rngs::mock::StepRng;
        let mut w = world();
        w.fish.truncate(1);
        let folder = PathBuf::from("/Desktop/HoCa");
        w.set_containers(vec![folder.clone()]);
        w.set_desktop_icon_positions(HashMap::from([(folder.clone(), (400, 300))]));
        w.config.base_dive_probability = 1.;
        let fish = &mut w.fish[0];
        (fish.screen_x, fish.screen_y) = (447., 300.);
        (fish.vx, fish.vy) = (0., 0.);
        fish.habitat_goal = HabitatGoal::DiveToChild;
        w.step_with_rng(0.05, 12, (-1000., -1000.), &mut StepRng::new(0, 0));
        assert_eq!(w.fish[0].current_container, folder);
    }

    #[test]
    fn desktop_fish_crosses_an_open_folder_border_without_rendering_in_another_pool() {
        use rand::rngs::mock::StepRng;
        let mut w = world();
        w.fish.truncate(1);
        w.set_containers(vec!["/Desktop/HoCa".into(), "/Desktop/Other".into()]);
        let folder = pool(10, "/Desktop/HoCa", 100);
        let other = pool(11, "/Desktop/Other", 500);
        w.sync_pools(vec![folder.clone(), other.clone()], w.pools[0].bounds);
        w.sync_visibility(&[
            ScreenWindow {
                window_id: 10,
                bounds: folder.bounds,
                is_desktop: false,
            },
            ScreenWindow {
                window_id: 11,
                bounds: other.bounds,
                is_desktop: false,
            },
        ]);
        let fish = &mut w.fish[0];
        (fish.screen_x, fish.screen_y) = (90., 250.);
        (fish.vx, fish.vy) = (30., 0.);
        fish.habitat_goal = HabitatGoal::DiveToChild;
        fish.transition_cooldown = 0.;
        w.config.base_dive_probability = 0.;
        for _ in 0..100 {
            w.step_with_rng(0.05, 12, (-1000., -1000.), &mut StepRng::new(0, 0));
            if w.fish[0].depth > 0 {
                break;
            }
        }
        assert_eq!(w.fish[0].current_container, folder.target_path);
        assert_eq!(w.fish[0].owner_window_id, folder.window_id);
        assert_eq!(w.fish[0].depth, 1);
        assert!(folder
            .bounds
            .contains(w.fish[0].screen_x, w.fish[0].screen_y));
        assert!(w.fish_visible_regions(&w.fish[0]).iter().all(|region| {
            intersection(*region, other.bounds).is_none()
                && intersection(*region, folder.bounds) == Some(*region)
        }));
        w.fish[0].owner_window_id = other.window_id;
        assert!(w.fish_visible_regions(&w.fish[0]).is_empty());
        w.advance_offscreen(0., 12, &mut StepRng::new(0, 0));
        assert!(w.fish[0].dormant);
    }

    #[test]
    fn covered_folder_sleeps_after_ten_seconds_and_rehydrates_when_exposed() {
        use rand::rngs::mock::StepRng;
        let mut w = world();
        w.fish.truncate(2);
        let path = Path::new("/Desktop/covered");
        w.set_containers(vec![path.to_path_buf()]);
        let folder = pool(10, "/Desktop/covered", 100);
        World::move_to(&mut w.fish[0], path, &w.pools, Path::new("/Desktop"));
        w.sync_pools(vec![folder.clone()], w.pools[0].bounds);
        w.sync_visibility(&[
            ScreenWindow {
                window_id: 10,
                bounds: folder.bounds,
                is_desktop: false,
            },
            ScreenWindow {
                window_id: 99,
                bounds: folder.bounds,
                is_desktop: false,
            },
        ]);
        assert!(w.visible_regions(10).is_empty());
        w.advance_offscreen(9.9, 12, &mut StepRng::new(0, 0));
        assert!(w.fish[0].dormant);
        let old_position = (w.fish[0].screen_x, w.fish[0].screen_y);
        w.step_with_rng(0.1, 12, (-1000., -1000.), &mut StepRng::new(0, 0));
        assert!(w.fish[0].dormant);
        assert_eq!((w.fish[0].screen_x, w.fish[0].screen_y), old_position);
        assert!(!w.fish[1].dormant);
        w.sync_visibility(&[ScreenWindow {
            window_id: 10,
            bounds: folder.bounds,
            is_desktop: false,
        }]);
        w.advance_offscreen(0., 12, &mut StepRng::new(0, 0));
        assert_eq!(w.offscreen[path].unseen_duration, 0.);
        assert!(!w.fish[0].dormant);
        assert_eq!(w.fish[0].owner_window_id, 10);
        assert!(w.fish[0].screen_x >= (folder.bounds.x + 12) as f32);
        assert!(w.fish[0].screen_y >= (folder.bounds.y + 12) as f32);
        assert!(folder
            .bounds
            .contains(w.fish[0].screen_x, w.fish[0].screen_y));
        assert!(w.fish[0].vx.hypot(w.fish[0].vy) > 0.);
    }

    #[test]
    fn pointer_avoidance_and_feeding_follow_only_the_focused_surface() {
        use rand::rngs::mock::StepRng;
        let mut w = world();
        w.fish.truncate(2);
        let folder = pool(10, "/Desktop/folder", 100);
        w.sync_pools(vec![folder], w.pools[0].bounds);
        World::move_to(
            &mut w.fish[1],
            Path::new("/Desktop/folder"),
            &w.pools,
            Path::new("/Desktop"),
        );
        (w.fish[0].screen_x, w.fish[0].screen_y) = (200., 200.);
        (w.fish[1].screen_x, w.fish[1].screen_y) = (200., 200.);
        w.set_active_interaction(Some(10), (200., 200.));
        assert_eq!(
            w.active_interaction_target,
            Some(InteractionTarget::FocusedWindow(10))
        );
        w.step_with_rng(0., 12, (200., 200.), &mut StepRng::new(0, 0));
        assert_ne!(w.fish[0].state, FishState::FleeCursor);
        assert_eq!(w.fish[1].state, FishState::FleeCursor);
        w.handle_click(200., 200., 1000);
        w.handle_click(200., 200., 1200);
        assert_eq!(w.food.len(), 3);
        assert!(w.food.iter().all(|food| food.owner_window_id == Some(10)));
        w.set_active_interaction(Some(99), (500., 500.));
        assert_eq!(w.active_interaction_target, None);
        assert!(!w.feeding_mode);
        w.handle_click(500., 500., 1300);
        assert_eq!(w.food.len(), 3);
        (w.fish[0].screen_x, w.fish[0].screen_y) = (500., 500.);
        w.set_active_interaction(None, (500., 500.));
        w.step_with_rng(0., 12, (500., 500.), &mut StepRng::new(0, 0));
        assert_eq!(w.fish[0].state, FishState::FleeCursor);
        assert_ne!(w.fish[1].state, FishState::FleeCursor);
        let before = w.food.len();
        w.handle_click(500., 500., 1400);
        w.handle_click(500., 500., 1600);
        assert_eq!(w.food.len(), before + 3);
        assert_eq!(w.food.last().unwrap().owner_window_id, None);
    }

    fn pool(id: u64, path: &str, x: i32) -> WindowPool {
        WindowPool {
            window_id: id,
            target_path: path.into(),
            bounds: Rect {
                x,
                y: 100,
                w: 300,
                h: 300,
            },
            is_minimized: false,
        }
    }

    #[test]
    fn shrinking_a_folder_ejects_trimmed_fish_without_moving_their_screen_position() {
        let mut w = world();
        w.fish.truncate(2);
        let folder = pool(10, "/Desktop/HoCa", 100);
        w.sync_pools(vec![folder.clone()], w.pools[0].bounds);
        for fish in &mut w.fish {
            fish.current_container = folder.target_path.clone();
            fish.depth = 1;
            fish.owner_window_id = folder.window_id;
            fish.dormant = false;
            fish.state = FishState::SwimIdle;
        }
        (w.fish[0].screen_x, w.fish[0].screen_y) = (350., 250.);
        (w.fish[1].screen_x, w.fish[1].screen_y) = (150., 250.);
        (w.fish[0].vx, w.fish[0].vy) = (10., 0.);
        let mut smaller = folder.clone();
        smaller.bounds.w = 200;
        w.sync_pools(vec![smaller], w.pools[0].bounds);
        assert_eq!(w.fish[0].current_container, w.pools[0].target_path);
        assert_eq!(w.fish[0].depth, 0);
        assert_eq!(w.fish[0].owner_window_id, 0);
        assert_eq!((w.fish[0].screen_x, w.fish[0].screen_y), (350., 250.));
        assert_eq!(w.fish[0].state, FishState::Evacuate);
        assert!(w.fish[0].vx > 0.);
        assert_eq!(w.fish[1].current_container, folder.target_path);
        assert_eq!(w.fish[1].owner_window_id, folder.window_id);
        assert_eq!((w.fish[1].screen_x, w.fish[1].screen_y), (150., 250.));
    }

    #[test]
    fn shrinking_a_nested_folder_ejects_into_its_open_parent() {
        let mut w = world();
        w.fish.truncate(1);
        let parent = WindowPool {
            window_id: 10,
            target_path: "/Desktop/a".into(),
            bounds: Rect {
                x: 100,
                y: 100,
                w: 600,
                h: 500,
            },
            is_minimized: false,
        };
        let child = WindowPool {
            window_id: 11,
            target_path: "/Desktop/a/b".into(),
            bounds: Rect {
                x: 300,
                y: 200,
                w: 300,
                h: 300,
            },
            is_minimized: false,
        };
        w.sync_pools(vec![parent.clone(), child.clone()], w.pools[0].bounds);
        let fish = &mut w.fish[0];
        fish.current_container = child.target_path.clone();
        fish.depth = 2;
        fish.owner_window_id = child.window_id;
        fish.dormant = false;
        (fish.screen_x, fish.screen_y) = (550., 300.);
        let mut smaller = child;
        smaller.bounds.w = 200;
        w.sync_pools(vec![parent.clone(), smaller], w.pools[0].bounds);
        assert_eq!(w.fish[0].current_container, parent.target_path);
        assert_eq!(w.fish[0].depth, 1);
        assert_eq!(w.fish[0].owner_window_id, parent.window_id);
        assert_eq!((w.fish[0].screen_x, w.fish[0].screen_y), (550., 300.));
        assert!(w.fish[0].vx > 0.);
    }

    #[test]
    fn shrinking_a_nested_folder_with_no_open_parent_keeps_the_fish_dormant() {
        let mut w = world();
        w.fish.truncate(1);
        let child = pool(11, "/Desktop/a/b", 300);
        w.sync_pools(vec![child.clone()], w.pools[0].bounds);
        let fish = &mut w.fish[0];
        fish.current_container = child.target_path.clone();
        fish.depth = 2;
        fish.owner_window_id = child.window_id;
        fish.dormant = false;
        (fish.screen_x, fish.screen_y) = (550., 250.);
        let mut smaller = child;
        smaller.bounds.w = 200;
        w.sync_pools(vec![smaller], w.pools[0].bounds);
        assert_eq!(w.fish[0].current_container, Path::new("/Desktop/a"));
        assert_eq!(w.fish[0].depth, 1);
        assert_eq!(w.fish[0].owner_window_id, u64::MAX);
        assert!(w.fish[0].dormant);
        assert_eq!((w.fish[0].screen_x, w.fish[0].screen_y), (550., 250.));
    }

    #[test]
    fn dragging_the_left_border_inward_ejects_without_translating_the_fish() {
        let mut w = world();
        w.fish.truncate(1);
        let folder = pool(10, "/Desktop/HoCa", 100);
        w.sync_pools(vec![folder.clone()], w.pools[0].bounds);
        let fish = &mut w.fish[0];
        fish.current_container = folder.target_path.clone();
        fish.depth = 1;
        fish.owner_window_id = folder.window_id;
        fish.dormant = false;
        (fish.screen_x, fish.screen_y) = (120., 250.);
        let mut smaller = folder;
        smaller.bounds.x = 150;
        smaller.bounds.w = 250;
        w.sync_pools(vec![smaller], w.pools[0].bounds);
        assert_eq!(w.fish[0].depth, 0);
        assert_eq!((w.fish[0].screen_x, w.fish[0].screen_y), (120., 250.));
        assert!(w.fish[0].vx < 0.);
    }

    #[test]
    fn portal_layout_and_probability_are_deterministic() {
        let mut w = quiet_world();
        w.set_containers(vec![
            "/Desktop/z".into(),
            "/Desktop/a".into(),
            "/Desktop/a/b/c/d/e".into(),
        ]);
        let first = w.portals[&0].clone();
        assert_eq!(first[0].target, Path::new("/Desktop/a"));
        assert_eq!(first.len(), 2);
        w.set_containers(vec!["/Desktop/a".into(), "/Desktop/z".into()]);
        assert_eq!(w.portals[&0], first);
        for d in 0..=4 {
            assert!(
                (encounter_probability(0.4, d, true) - 0.4 * 0.5_f32.powi(d as i32)).abs() < 1e-6
            );
            assert!(
                (encounter_probability(0.4, d, false) - 0.8 * 0.5_f32.powi(d as i32)).abs() < 1e-6
            );
        }
        assert_eq!(encounter_probability(0.8, 0, false), 1.);
    }

    #[test]
    fn gio_positions_move_desktop_portals_and_fallback_stays_in_left_column() {
        let mut w = quiet_world();
        let folder = PathBuf::from("/Desktop/HoCa");
        let other = PathBuf::from("/Desktop/Other");
        w.set_containers(vec![other.clone(), folder.clone()]);
        w.set_desktop_icon_positions(HashMap::from([(folder.clone(), (420, 250))]));
        assert_eq!(
            w.portals[&0][0].bounds,
            Rect {
                x: 378,
                y: 208,
                w: 84,
                h: 84
            }
        );
        assert_eq!(
            w.portals[&0][1].bounds,
            Rect {
                x: 6,
                y: 106,
                w: 84,
                h: 84
            }
        );
        w.set_desktop_icon_positions(HashMap::from([(folder, (700, 500))]));
        assert_eq!(
            w.portals[&0][0].bounds,
            Rect {
                x: 658,
                y: 458,
                w: 84,
                h: 84
            }
        );
    }

    #[test]
    fn overlapping_probability_is_scaled_by_elapsed_time() {
        assert_eq!(dive_probability_for_dt(0.4, 0, true, 0.), 0.);
        assert!((dive_probability_for_dt(0.4, 0, true, 1.) - 0.4).abs() < 1e-6);
        let frame = dive_probability_for_dt(0.4, 0, true, 1. / 30.);
        assert!((1. - (1. - frame).powi(30) - 0.4).abs() < 1e-5);
        assert!((dive_probability_for_dt(0.4, 1, false, 1.) - 0.4).abs() < 1e-6);
    }

    #[test]
    fn decision_timer_changes_goals_and_stay_blocks_daytime_dives() {
        use rand::rngs::mock::StepRng;
        let mut w = quiet_world();
        w.set_containers(vec!["/Desktop/folder".into()]);
        w.config.base_dive_probability = 1.;
        let center = w.portals[&0][0].bounds.center();
        let fish = &mut w.fish[0];
        (fish.screen_x, fish.screen_y) = center;
        fish.vx = 0.;
        fish.vy = 0.;
        fish.decision_timer = 299.8;
        w.step_with_rng(0.1, 12, (-1000., -1000.), &mut StepRng::new(0, 0));
        assert_eq!(w.fish[0].habitat_goal, HabitatGoal::Stay);
        assert_eq!(w.fish[0].depth, 0);
        w.step_with_rng(0.1, 12, (-1000., -1000.), &mut StepRng::new(0, 0));
        assert_eq!(w.fish[0].habitat_goal, HabitatGoal::Stay);
        assert_eq!(w.fish[0].decision_timer, 0.);
        assert_eq!(w.fish[0].depth, 0);
        w.fish[0].decision_timer = 299.9;
        w.step_with_rng(0.1, 23, (-1000., -1000.), &mut StepRng::new(0, 0));
        assert_eq!(w.fish[0].current_container, Path::new("/Desktop/folder"));
        assert_eq!(w.fish[0].habitat_goal, HabitatGoal::Stay);
        w.fish[0].decision_timer = 299.9;
        w.step_with_rng(0.1, 12, (-1000., -1000.), &mut StepRng::new(0, 0));
        assert_eq!(w.fish[0].habitat_goal, HabitatGoal::Stay);
        assert_eq!(w.fish[0].depth, 0);
    }

    #[test]
    fn background_clicks_feed_and_icon_or_app_click_resets_mode() {
        let mut w = quiet_world();
        w.set_containers(vec!["/Desktop/icon".into()]);
        w.set_active_interaction(None, (500., 500.));
        let start = Instant::now();
        w.handle_click_at(500., 500., start);
        assert_eq!(w.food.len(), 1);
        assert!(!w.feeding_mode);
        w.handle_click_at(505., 505., start + Duration::from_millis(300));
        assert!(w.feeding_mode);
        assert_eq!(w.food.len(), 3);
        assert!(w
            .food
            .iter()
            .all(|food| { (35.0..=185.0).contains(&food.vx.hypot(food.vy)) }));
        w.handle_click_at(550., 550., start + Duration::from_millis(400));
        assert_eq!(w.food.len(), 6);
        w.handle_click_at(48., 48., start + Duration::from_millis(500));
        assert!(!w.feeding_mode);
        assert_eq!(w.food.len(), 6);
        w.handle_click_at(500., 500., start + Duration::from_millis(600));
        w.handle_click_at(500., 500., start + Duration::from_millis(1001));
        assert!(!w.feeding_mode);
        w.handle_click_at(500., 500., start + Duration::from_millis(1200));
        assert!(w.feeding_mode);
        w.sync_visibility(&[ScreenWindow {
            window_id: 99,
            bounds: Rect {
                x: 450,
                y: 450,
                w: 100,
                h: 100,
            },
            is_desktop: false,
        }]);
        w.set_active_interaction(None, (500., 500.));
        w.handle_click_at(500., 500., start + Duration::from_millis(1300));
        assert!(!w.feeding_mode);
        w.sync_visibility(&[]);
        w.set_active_interaction(None, (500., 500.));
        w.handle_click_at(500., 500., start + Duration::from_millis(1400));
        w.handle_click_at(500., 500., start + Duration::from_millis(1600));
        assert!(w.feeding_mode);
        w.advance_feeding(1.9);
        assert!(!w.feeding_mode);
        assert_eq!(w.feeding_timeout, 0.);
    }

    #[test]
    fn slow_and_rapid_clicks_scale_from_one_to_five_pellets() {
        let mut world = quiet_world();
        world.set_active_interaction(None, (500., 500.));
        let start = Instant::now();
        for (index, expected) in [1, 3, 6, 10, 15, 20].into_iter().enumerate() {
            world.handle_click_at(
                500.,
                500.,
                start + Duration::from_millis(index as u64 * 200),
            );
            assert_eq!(world.food.len(), expected);
        }
        world.handle_click_at(500., 500., start + Duration::from_millis(1351));
        assert_eq!(world.food.len(), 21);
        assert!(!world.feeding_mode);
    }

    #[test]
    fn food_cap_evicts_oldest_and_pellets_expire_after_120_seconds() {
        let mut world = quiet_world();
        world.fish.clear();
        for _ in 0..105 {
            world.feed(500., 500.);
        }
        assert_eq!(world.food.len(), MAX_FOOD_PELLETS);
        assert_eq!(world.food.first().unwrap().id, 5);
        assert_eq!(world.food.last().unwrap().id, 104);
        world.food[0].age = 119.99;
        world.step_with_rng(
            0.02,
            12,
            (-1000., -1000.),
            &mut rand::rngs::mock::StepRng::new(0, 0),
        );
        assert_eq!(world.food.len(), 99);
        assert_eq!(world.food.first().unwrap().id, 6);
    }

    #[test]
    fn file_manager_background_clicks_exclude_known_item_portals() {
        let mut w = quiet_world();
        w.set_containers(vec![
            "/Desktop/folder".into(),
            "/Desktop/folder/item".into(),
        ]);
        let manager = pool(10, "/Desktop/folder", 100);
        w.sync_pools(vec![manager], w.pools[0].bounds);
        assert_eq!(w.background_pool(300., 300.), Some(10));
        let icon = w.portals[&10][0].bounds.center();
        assert_eq!(w.background_pool(icon.0, icon.1), None);
        w.set_active_interaction(Some(10), (300., 300.));
        w.handle_click(300., 300., 1000);
        w.handle_click(300., 300., 1200);
        assert_eq!(w.food.len(), 3);
        assert!(w.food.iter().all(|food| food.owner_window_id == Some(10)));
        w.handle_click(icon.0, icon.1, 1300);
        assert!(!w.feeding_mode);
        assert_eq!(w.food.len(), 3);
    }

    #[test]
    fn folder_food_tracks_its_window_and_stops_at_the_edge_or_close() {
        let mut w = quiet_world();
        let mut folder = pool(10, "/Desktop/folder", 100);
        w.sync_pools(vec![folder.clone()], w.pools[0].bounds);
        w.feed(150., 200.);
        w.feed(50., 50.);
        assert_eq!(w.food[0].container_path, Path::new("/Desktop/folder"));
        assert_eq!(w.food[0].owner_window_id, Some(10));
        assert_eq!(w.food[1].container_path, Path::new("/Desktop"));
        assert_eq!(w.food[1].owner_window_id, None);
        let old_x = w.food[0].x;
        folder.bounds.x += 50;
        w.sync_pools(vec![folder.clone()], w.pools[0].bounds);
        assert_eq!(w.food[0].x, old_x + 50.);
        w.food[0].y = (folder.bounds.y + folder.bounds.h - 1) as f32;
        w.food[0].vy = 100.;
        w.step_with_rng(
            0.1,
            12,
            (-1000., -1000.),
            &mut rand::rngs::mock::StepRng::new(0, 0),
        );
        assert!(w.food.iter().any(|food| {
            food.owner_window_id == Some(10)
                && food.y <= (folder.bounds.y + folder.bounds.h) as f32 - 3.
                && food.vy == 0.
        }));
        w.feed(200., 200.);
        assert!(w.food.iter().any(|food| food.owner_window_id == Some(10)));
        w.sync_pools(vec![], w.pools[0].bounds);
        assert!(w.food.iter().all(|food| food.owner_window_id.is_none()));
    }

    #[test]
    fn fish_cannot_eat_food_from_another_container_at_the_same_position() {
        let mut w = quiet_world();
        w.sync_pools(vec![pool(10, "/Desktop/folder", 100)], w.pools[0].bounds);
        w.feed(150., 200.);
        (w.fish[0].screen_x, w.fish[0].screen_y) = (150., 200.);
        w.step_with_rng(
            0.,
            12,
            (-1000., -1000.),
            &mut rand::rngs::mock::StepRng::new(0, 0),
        );
        assert_eq!(w.food.len(), 1);
        w.fish[0].owner_window_id = 10;
        w.fish[0].current_container = "/Desktop/folder".into();
        w.fish[0].depth = 1;
        w.step_with_rng(
            0.,
            12,
            (-1000., -1000.),
            &mut rand::rngs::mock::StepRng::new(0, 0),
        );
        assert!(w.food.is_empty());
    }

    #[test]
    fn virtual_home_portal_wakes_dives_and_exits_to_desktop() {
        use rand::rngs::mock::StepRng;
        let mut w = quiet_world();
        let home = PathBuf::from("/home/test");
        let child = home.join("Projects");
        w.set_virtual_home(Some(home.clone()));
        w.set_containers(vec![child.clone()]);
        assert_eq!(w.portals[&0][0].target, home);
        assert_eq!(w.portals[&0][0].bounds.center(), (48., 48.));
        w.set_desktop_icon_positions(HashMap::from([(home.clone(), (400, 300))]));
        assert_eq!(w.portals[&0][0].bounds.center(), (400., 300.));
        for fish in &mut w.fish[1..] {
            fish.dormant = true;
        }
        w.config.base_dive_probability = 1.;
        let fish = &mut w.fish[0];
        (fish.screen_x, fish.screen_y) = (400., 300.);
        fish.vx = 0.;
        fish.vy = 0.;
        fish.habitat_goal = HabitatGoal::DiveToChild;
        w.step_with_rng(0.1, 12, (-1000., -1000.), &mut StepRng::new(0, 0));
        assert_eq!(w.fish[0].current_container, home);
        assert_eq!(w.fish[0].depth, 1);
        assert!(w.fish[0].dormant);
        w.fish[0].transition_cooldown = 0.;
        w.step_with_rng(0.1, 12, (-1000., -1000.), &mut StepRng::new(0, 0));
        assert_eq!(w.fish[0].current_container, home);
        let pool = WindowPool {
            window_id: 42,
            target_path: home.clone(),
            bounds: Rect {
                x: 100,
                y: 100,
                w: 500,
                h: 400,
            },
            is_minimized: false,
        };
        w.sync_pools(vec![pool.clone()], w.pools[0].bounds);
        assert_eq!(w.fish[0].owner_window_id, 42);
        assert!(!w.fish[0].dormant);
        assert_eq!(w.portals[&42][0].target, child);
        let center = w.portals[&42][0].bounds.center();
        let fish = &mut w.fish[0];
        (fish.screen_x, fish.screen_y) = center;
        fish.transition_cooldown = 0.;
        fish.vx = 0.;
        fish.vy = 0.;
        fish.habitat_goal = HabitatGoal::DiveToChild;
        w.step_with_rng(0.1, 12, (-1000., -1000.), &mut StepRng::new(0, 0));
        assert_eq!(w.fish[0].current_container, child);
        assert_eq!(w.fish[0].depth, 2);
        World::move_to_with_home(
            &mut w.fish[0],
            &home,
            &w.pools,
            Path::new("/Desktop"),
            Some(&home),
        );
        let fish = &mut w.fish[0];
        (fish.screen_x, fish.screen_y) = (pool.bounds.x as f32 + 12., pool.bounds.y as f32 + 12.);
        fish.transition_cooldown = 0.;
        fish.vx = 0.;
        fish.vy = 0.;
        fish.habitat_goal = HabitatGoal::AscendToDesktop;
        w.step_with_rng(0.1, 12, (-1000., -1000.), &mut StepRng::new(0, 0));
        assert_eq!(w.fish[0].current_container, Path::new("/Desktop"));
        assert_eq!(w.fish[0].depth, 0);
    }

    #[test]
    fn a_real_closed_folder_attracts_a_nearby_desktop_fish() {
        let root =
            std::env::temp_dir().join(format!("khoai-fish-attraction-{}", std::process::id()));
        let folder = root.join("HoCa");
        std::fs::create_dir_all(&folder).unwrap();
        let config: Config =
            serde_json::from_str(include_str!("../../assets/config.json")).unwrap();
        let species: Vec<Species> =
            serde_json::from_str(include_str!("../../assets/species.json")).unwrap();
        let mut w = World::new(
            config,
            species,
            root.clone(),
            Rect {
                x: 0,
                y: 0,
                w: 1000,
                h: 700,
            },
        )
        .unwrap();
        w.set_containers(vec![folder.clone()]);
        w.set_desktop_icon_positions(HashMap::from([(folder, (400, 300))]));
        for f in &mut w.fish[1..] {
            f.dormant = true;
        }
        let f = &mut w.fish[0];
        f.screen_x = 300.;
        f.screen_y = 300.;
        f.vx = 0.;
        f.vy = 0.;
        f.decision_timer = 0.;
        f.habitat_goal = HabitatGoal::DiveToChild;
        w.config.base_dive_probability = 0.;
        w.step_with_rng(
            0.1,
            12,
            (-1000., -1000.),
            &mut rand::rngs::mock::StepRng::new(0, 0),
        );
        assert!(w.fish[0].vx > 0.);
        assert_eq!(w.fish[0].current_container, root);
        let mut entered = false;
        for _ in 0..40 {
            w.step_with_rng(
                0.1,
                12,
                (-1000., -1000.),
                &mut rand::rngs::mock::StepRng::new(0, 0),
            );
            entered |= w.portals[&0][0]
                .bounds
                .contains(w.fish[0].screen_x, w.fish[0].screen_y);
        }
        assert!(
            entered,
            "attraction must carry a fish through the icon hitbox"
        );
        std::fs::remove_dir_all(w.pools[0].target_path.clone()).unwrap();
    }

    #[test]
    fn active_fish_retries_while_overlapping_a_portal() {
        use rand::rngs::mock::StepRng;
        let mut w = quiet_world();
        w.set_containers(vec!["/Desktop/folder".into()]);
        let position = w.portals[&0][0].bounds.center();
        (w.fish[0].screen_x, w.fish[0].screen_y) = position;
        w.fish[0].habitat_goal = HabitatGoal::DiveToChild;
        w.step_with_rng(0.1, 12, (-1000., -1000.), &mut StepRng::new(u64::MAX, 0));
        assert_eq!(w.fish[0].depth, 0);
        w.config.base_dive_probability = 1.;
        w.step_with_rng(0.1, 12, (-1000., -1000.), &mut StepRng::new(0, 0));
        assert_eq!(w.fish[0].current_container, Path::new("/Desktop/folder"));
        assert_eq!(w.fish[0].depth, 1);
        assert!(w.fish[0].dormant);
        assert_eq!(w.fish.len(), w.config.total_fish);
    }

    #[test]
    fn folder_wakeup_minimize_reopen_and_nested_portals_preserve_population() {
        use rand::rngs::mock::StepRng;
        let mut w = quiet_world();
        w.set_containers(vec!["/Desktop/a".into(), "/Desktop/a/b".into()]);
        World::move_to(
            &mut w.fish[0],
            Path::new("/Desktop/a"),
            &w.pools,
            Path::new("/Desktop"),
        );
        let mut a = pool(10, "/Desktop/a", 100);
        w.sync_pools(vec![a.clone()], w.pools[0].bounds);
        assert!(!w.fish[0].dormant);
        assert!(a.bounds.contains(w.fish[0].screen_x, w.fish[0].screen_y));
        a.is_minimized = true;
        w.sync_pools(vec![a.clone()], w.pools[0].bounds);
        assert!(w.fish[0].dormant);
        w.advance_offscreen(10., 12, &mut StepRng::new(0, 0));
        assert!(w.fish[0].dormant);
        assert_eq!(w.fish[0].current_container, a.target_path);
        a.is_minimized = false;
        w.sync_pools(vec![a.clone()], w.pools[0].bounds);
        w.advance_offscreen(0., 12, &mut StepRng::new(0, 0));
        assert!(!w.fish[0].dormant);
        let child = w.portals[&10][0].bounds.center();
        (w.fish[0].screen_x, w.fish[0].screen_y) = child;
        w.fish[0].transition_cooldown = 0.;
        w.fish[0].habitat_goal = HabitatGoal::DiveToChild;
        w.step_with_rng(0.1, 12, (-1000., -1000.), &mut StepRng::new(0, 0));
        assert_eq!(w.fish[0].current_container, Path::new("/Desktop/a/b"));
        assert_eq!(w.fish[0].depth, 2);
        assert!(w.fish[0].dormant);
        let b = pool(11, "/Desktop/a/b", 600);
        w.sync_pools(vec![a.clone(), b.clone()], w.pools[0].bounds);
        w.advance_offscreen(0., 12, &mut StepRng::new(0, 0));
        w.fish[0].screen_x = (b.bounds.x + 12) as f32;
        w.fish[0].screen_y = (b.bounds.y + 12) as f32;
        w.fish[0].transition_cooldown = 0.;
        w.fish[0].habitat_goal = HabitatGoal::AscendToDesktop;
        w.step_with_rng(0., 12, (-1000., -1000.), &mut StepRng::new(0, 0));
        assert_eq!(w.fish[0].depth, 1);
        assert_eq!(w.fish[0].owner_window_id, 10);
        w.sync_pools(vec![], w.pools[0].bounds);
        assert!(w.fish[0].dormant);
        assert_eq!(w.fish.len(), w.config.total_fish);
    }

    #[test]
    fn file_evacuation_moves_exactly_one_level_even_if_parent_is_closed() {
        let mut w = quiet_world();
        w.set_containers(vec!["/Desktop/a".into(), "/Desktop/a/file.txt".into()]);
        for f in &mut w.fish[..3] {
            World::move_to(
                f,
                Path::new("/Desktop/a/file.txt"),
                &w.pools,
                Path::new("/Desktop"),
            );
        }
        w.opened(Path::new("/Desktop/a/file.txt"));
        for f in &w.fish[..3] {
            assert_eq!(f.current_container, Path::new("/Desktop/a"));
            assert_eq!(f.depth, 1);
            assert!(f.dormant);
            assert_eq!(f.state, FishState::Evacuate);
            assert!(f.vx.hypot(f.vy) > 100.);
        }
        let a = pool(10, "/Desktop/a", 100);
        w.sync_pools(vec![a.clone()], w.pools[0].bounds);
        for f in &w.fish[..3] {
            assert!(!f.dormant);
            assert!(a.bounds.contains(f.screen_x, f.screen_y));
        }
        assert_eq!(w.fish.len(), w.config.total_fish);
        for (id, f) in w.fish.iter().enumerate() {
            assert_eq!(f.id, id);
        }
    }

    #[test]
    fn overlapping_chain_transfers_ownership_and_splits_without_changing_counts() {
        let mut w = world();
        let a = pool(10, "/Desktop/a", 0);
        let b = pool(11, "/Desktop/b", 200);
        let mut c = pool(12, "/Desktop/c", 400);
        w.sync_pools(vec![a.clone(), b.clone(), c.clone()], w.pools[0].bounds);
        for (i, f) in w.fish.iter_mut().enumerate() {
            f.owner_window_id = 10;
            f.depth = 1;
            f.current_container = a.target_path.clone();
            f.screen_x = if i % 2 == 0 { 50. } else { 550. };
            f.screen_y = 200.;
            transfer_owner(f, &w.pools, Path::new("/Desktop"));
        }
        let before: Vec<_> = w.fish.iter().map(|f| f.owner_window_id).collect();
        assert!(before.contains(&10));
        assert!(before.contains(&12));
        c.bounds.x = 700;
        w.sync_pools(vec![a, b, c], w.pools[0].bounds);
        for f in &mut w.fish {
            transfer_owner(f, &w.pools, Path::new("/Desktop"));
        }
        assert_eq!(
            w.fish.iter().map(|f| f.owner_window_id).collect::<Vec<_>>(),
            before
        );
    }

    #[test]
    fn occlusion_blocks_desktop_and_only_higher_windows_block_pools() {
        let mut w = world();
        let pool = WindowPool {
            window_id: 10,
            target_path: "/Desktop/folder".into(),
            bounds: Rect {
                x: 100,
                y: 136,
                w: 400,
                h: 264,
            },
            is_minimized: false,
        };
        w.sync_pools(vec![pool.clone()], w.pools[0].bounds);
        let desktop = ScreenWindow {
            window_id: 1,
            bounds: w.pools[0].bounds,
            is_desktop: true,
        };
        let folder = ScreenWindow {
            window_id: 10,
            bounds: Rect {
                x: 100,
                y: 100,
                w: 400,
                h: 300,
            },
            is_desktop: false,
        };
        let editor = ScreenWindow {
            window_id: 20,
            bounds: Rect {
                x: 300,
                y: 100,
                w: 300,
                h: 300,
            },
            is_desktop: false,
        };
        w.sync_visibility(&[desktop.clone(), folder.clone(), editor.clone()]);
        assert!(w
            .visible_regions(0)
            .iter()
            .all(|r| !r.overlaps(&editor.bounds) && !r.overlaps(&folder.bounds)));
        assert_eq!(
            w.visible_regions(10),
            &[Rect {
                x: 100,
                y: 136,
                w: 200,
                h: 264
            }]
        );
        w.feed(350., 200.); // Covered by the editor.
        w.feed(150., 120.); // File manager toolbar.
        assert!(w.food.is_empty());
        w.feed(150., 200.);
        assert_eq!(w.food.last().unwrap().owner_window_id, Some(10));
        w.feed(50., 50.);
        assert_eq!(w.food.last().unwrap().owner_window_id, None);
        w.sync_visibility(&[desktop, editor, folder]);
        assert_eq!(w.visible_regions(10), &[pool.bounds]);
        w.feed(350., 200.);
        assert_eq!(w.food.last().unwrap().owner_window_id, Some(10));
        // Hiding/minimizing the manager removes it from the visible snapshot.
        w.sync_pools(vec![], w.pools[0].bounds);
        w.sync_visibility(&[]);
        assert!(w.visible_regions(10).is_empty());
        w.feed(150., 200.);
        assert_eq!(w.food.last().unwrap().owner_window_id, None);
    }

    #[test]
    fn visibility_preserves_only_exposed_tanks_and_depth_zero_stays_on_wallpaper() {
        let mut w = world();
        let pane = Rect {
            x: 100,
            y: 136,
            w: 300,
            h: 200,
        };
        w.sync_pools(
            vec![WindowPool {
                window_id: 10,
                target_path: "/Desktop/folder".into(),
                bounds: pane,
                is_minimized: false,
            }],
            w.pools[0].bounds,
        );
        let lower_app = ScreenWindow {
            window_id: 20,
            bounds: Rect {
                x: 50,
                y: 50,
                w: 400,
                h: 400,
            },
            is_desktop: false,
        };
        let manager = ScreenWindow {
            window_id: 10,
            bounds: Rect {
                x: 100,
                y: 100,
                w: 300,
                h: 236,
            },
            is_desktop: false,
        };
        let upper_app = ScreenWindow {
            window_id: 30,
            bounds: Rect {
                x: 250,
                y: 100,
                w: 200,
                h: 300,
            },
            is_desktop: false,
        };
        w.sync_visibility(&[lower_app, manager, upper_app]);
        assert!(!w.visible_regions(10).iter().any(|&r| covers(r, 300., 200.)));
        assert!(!w.visible_regions(10).iter().any(|&r| covers(r, 150., 110.)));
        assert!(w.visible_regions(10).iter().any(|&r| covers(r, 150., 200.)));
        assert!(w.visible_regions(0).iter().any(|&r| covers(r, 10., 10.)));
        w.fish[0].owner_window_id = 0;
        w.fish[0].depth = 0;
        assert!(!w
            .fish_visible_regions(&w.fish[0])
            .iter()
            .any(|&r| covers(r, 150., 200.)));
        w.fish[0].owner_window_id = 10;
        w.fish[0].depth = 1;
        w.fish[0].current_container = "/Desktop/folder".into();
        w.fish[0].dormant = false;
        assert!(w
            .fish_visible_regions(&w.fish[0])
            .iter()
            .any(|&r| covers(r, 150., 200.)));
    }

    #[test]
    fn rectangle_subtraction_preserves_only_exposed_pixels() {
        let base = Rect {
            x: 0,
            y: 0,
            w: 10,
            h: 10,
        };
        let cover = Rect {
            x: 3,
            y: 2,
            w: 4,
            h: 5,
        };
        let regions = subtract(vec![base], cover);
        assert_eq!(regions.iter().map(|r| r.w * r.h).sum::<i32>(), 80);
        for x in 0..10 {
            for y in 0..10 {
                let count = regions
                    .iter()
                    .filter(|&&r| covers(r, x as f32, y as f32))
                    .count();
                assert_eq!(count, usize::from(!covers(cover, x as f32, y as f32)));
            }
        }
        assert!(subtract(vec![base], base).is_empty());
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
        use rand::rngs::mock::StepRng;
        let mut w = world();
        w.set_containers(vec!["/Desktop/a".into(), "/Desktop/a/b".into()]);
        World::move_to(
            &mut w.fish[0],
            Path::new("/Desktop/a/b"),
            &w.pools,
            Path::new("/Desktop"),
        );
        let child = Path::new("/Desktop/a/b");
        w.offscreen.get_mut(child).unwrap().unseen_duration = OFFSCREEN_TIMEOUT;
        w.fish[0].offscreen_migration_timer = SCRIPT_INTERVAL - 0.05;
        w.step_with_rng(0.1, 12, (-1000., -1000.), &mut StepRng::new(0, 0));
        assert_eq!(w.fish[0].depth, 1);
        assert!(w.fish[0].dormant);
        let parent = Path::new("/Desktop/a");
        w.offscreen.get_mut(parent).unwrap().unseen_duration = OFFSCREEN_TIMEOUT;
        w.fish[0].offscreen_migration_timer = SCRIPT_INTERVAL - 0.05;
        w.step_with_rng(0.1, 12, (-1000., -1000.), &mut StepRng::new(0, 0));
        assert_eq!(w.fish[0].depth, 0);
        assert!(!w.fish[0].dormant);
        assert_eq!(w.fish.len(), w.config.total_fish);
    }
}
