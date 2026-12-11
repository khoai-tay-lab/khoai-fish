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
            let ascend = 0.8 * crowding;
            let dive = 0.1 * crowding;
            let total = ascend + 0.1 + dive;
            let draw = roll * total;
            if draw < ascend {
                HabitatGoal::AscendToDesktop
            } else if draw < ascend + 0.1 {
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
            let ascend = 0.15 * (crowding - 1.).max(0.);
            let dive = 0.15 * crowding;
            let total = ascend + 0.85 + dive;
            let draw = roll * total;
            if draw < ascend {
                HabitatGoal::AscendToDesktop
            } else if draw < ascend + 0.85 {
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
            8_000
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
            8_500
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
        assert_eq!(migrants(1.), 1_500);
        assert!(migrants(4.) > 5_000);
        assert!(rolls.clone().any(|roll| {
            choose_habitat_goal_with_crowding(false, 2, roll, 4.) == HabitatGoal::AscendToDesktop
        }));
    }
}
