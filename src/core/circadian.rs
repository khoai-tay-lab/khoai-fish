use super::types::{HabitatGoal, Species};
use chrono::{Local, Timelike};
pub const HABITAT_DECISION_INTERVAL: f32 = 300.;
pub const SOFT_CONTAINER_CAPACITY: usize = 12;
pub fn current_local_hour() -> u32 {
    Local::now().hour()
}
pub fn is_species_active(s: &Species, hour: u32) -> bool {
    match s.active_start_hour.cmp(&s.active_end_hour) {
        std::cmp::Ordering::Less => hour >= s.active_start_hour && hour < s.active_end_hour,
        std::cmp::Ordering::Greater => hour >= s.active_start_hour || hour < s.active_end_hour,
        std::cmp::Ordering::Equal => true,
    }
}
pub fn dive_probability(base: f32, depth: u32) -> f32 {
    base * 0.5_f32.powf(depth as f32)
}

pub fn crowding_factor(count: usize, depth: u32) -> f32 {
    if depth == 0 || count <= SOFT_CONTAINER_CAPACITY {
        1.
    } else {
        ((count as f32 / SOFT_CONTAINER_CAPACITY as f32).powi(2)).min(5.)
    }
}

pub fn decision_tick_rate(crowding: f32) -> f32 {
    crowding.clamp(1., 4.)
}

pub fn ascent_probability(active: bool, depth: u32) -> f32 {
    if depth == 0 {
        return 0.;
    }
    let (base, cap) = if active {
        (0.70_f32, 0.92_f32)
    } else {
        (0.20, 0.60)
    };
    (base + 0.12 * depth.saturating_sub(1) as f32).min(cap)
}

pub fn choose_habitat_goal_with_crowding(
    active: bool,
    depth: u32,
    roll: f32,
    crowding: f32,
) -> HabitatGoal {
    match (active, depth == 0) {
        (true, true) => {
            if roll < 0.8 {
                HabitatGoal::Stay
            } else {
                HabitatGoal::DiveToChild
            }
        }
        (true, false) => {
            let base = ascent_probability(active, depth);
            let ascend = base * crowding.max(1.);
            let stay = (1. - base) * 0.5;
            let dive = (1. - base) * 0.5 * crowding.max(1.);
            let total = ascend + stay + dive;
            let draw = roll * total;
            if draw < ascend {
                HabitatGoal::AscendToDesktop
            } else if draw < ascend + stay {
                HabitatGoal::Stay
            } else {
                HabitatGoal::DiveToChild
            }
        }
        (false, true) => {
            if roll < 0.85 {
                HabitatGoal::DiveToChild
            } else {
                HabitatGoal::Stay
            }
        }
        (false, false) => {
            let base = ascent_probability(active, depth);
            let ascend = base * crowding.max(1.);
            let stay = (1. - base) * 0.85;
            let dive = (1. - base) * 0.15 * crowding.max(1.);
            let total = ascend + stay + dive;
            let draw = roll * total;
            if draw < ascend {
                HabitatGoal::AscendToDesktop
            } else if draw < ascend + stay {
                HabitatGoal::Stay
            } else {
                HabitatGoal::DiveToChild
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn depth_decay() {
        for d in 0..20 {
            assert!((dive_probability(0.4, d) - 0.4 / 2_f32.powi(d as i32)).abs() < 1e-7);
        }
        assert_eq!(dive_probability(0.4, u32::MAX), 0.);
    }
    #[test]
    fn parent_ascent_scales_with_depth_and_crowding() {
        assert_eq!(ascent_probability(true, 0), 0.);
        for (depth, active, idle) in [
            (1, 0.70, 0.20),
            (2, 0.82, 0.32),
            (3, 0.92, 0.44),
            (5, 0.92, 0.60),
        ] {
            assert!((ascent_probability(true, depth) - active).abs() < 1e-6);
            assert!((ascent_probability(false, depth) - idle).abs() < 1e-6);
        }
        assert_eq!(
            choose_habitat_goal_with_crowding(false, 1, 0.19, 1.),
            HabitatGoal::AscendToDesktop
        );
        assert_eq!(
            choose_habitat_goal_with_crowding(false, 1, 0.21, 1.),
            HabitatGoal::Stay
        );
        assert_eq!(
            choose_habitat_goal_with_crowding(false, 3, 0.50, 4.),
            HabitatGoal::AscendToDesktop
        );
    }
    #[test]
    fn hours_wrap() {
        let mut s: Species =
            serde_json::from_str::<Vec<Species>>(include_str!("../../assets/species.json"))
                .unwrap()
                .remove(0);
        s.active_start_hour = 20;
        s.active_end_hour = 5;
        for h in 0..24 {
            assert_eq!(is_species_active(&s, h), !(5..20).contains(&h));
        }
        s.active_start_hour = 6;
        s.active_end_hour = 18;
        assert!(is_species_active(&s, 6));
        assert!(!is_species_active(&s, 18));
    }

    #[test]
    fn five_minute_goals_match_active_emergence_and_inactive_shelter() {
        let species: Species =
            serde_json::from_str::<Vec<Species>>(include_str!("../../assets/species.json"))
                .unwrap()
                .remove(0);
        assert_eq!(HABITAT_DECISION_INTERVAL, 300.);
        let active = is_species_active(&species, 12);
        let inactive = is_species_active(&species, 23);
        assert!(active);
        assert!(!inactive);
        let rolls = (0..10_000).map(|i| (i as f32 + 0.5) / 10_000.);
        assert_eq!(
            rolls
                .clone()
                .filter(
                    |&roll| choose_habitat_goal_with_crowding(active, 2, roll, 1.)
                        == HabitatGoal::AscendToDesktop
                )
                .count(),
            8_200
        );
        assert_eq!(
            rolls
                .clone()
                .filter(
                    |&roll| choose_habitat_goal_with_crowding(active, 0, roll, 1.)
                        == HabitatGoal::Stay
                )
                .count(),
            8_000
        );
        assert_eq!(
            rolls
                .clone()
                .filter(
                    |&roll| choose_habitat_goal_with_crowding(inactive, 0, roll, 1.)
                        == HabitatGoal::DiveToChild
                )
                .count(),
            8_500
        );
        assert_eq!(
            rolls
                .filter(
                    |&roll| choose_habitat_goal_with_crowding(inactive, 2, roll, 1.)
                        == HabitatGoal::Stay
                )
                .count(),
            5_780
        );
    }

    #[test]
    fn crowding_accelerates_decisions_and_increases_dispersal() {
        assert_eq!(crowding_factor(12, 2), 1.);
        assert_eq!(crowding_factor(24, 2), 4.);
        assert_eq!(crowding_factor(120, 2), 5.);
        assert_eq!(crowding_factor(120, 0), 1.);
        assert_eq!(decision_tick_rate(5.), 4.);
        let rolls = (0..10_000).map(|i| (i as f32 + 0.5) / 10_000.);
        let migrants = |crowding| {
            rolls
                .clone()
                .filter(|&roll| {
                    choose_habitat_goal_with_crowding(false, 2, roll, crowding) != HabitatGoal::Stay
                })
                .count()
        };
        assert_eq!(migrants(1.), 4_220);
        assert!(migrants(4.) > 6_000);
        assert!(rolls.clone().any(|roll| {
            choose_habitat_goal_with_crowding(false, 2, roll, 4.) == HabitatGoal::AscendToDesktop
        }));
    }
}
