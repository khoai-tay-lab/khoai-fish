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
    base * 0.85_f32.powi(depth.min(100) as i32).max(0.45)
}

pub fn crowding_factor(count: usize, depth: u32) -> f32 {
    if depth == 0 || count <= SOFT_CONTAINER_CAPACITY {
        1.
    } else {
        ((count as f32 / SOFT_CONTAINER_CAPACITY as f32).powi(2)).min(5.)
    }
}

pub fn home_spillover_factor(count: usize) -> f32 {
    if count <= SOFT_CONTAINER_CAPACITY {
        1.
    } else {
        (count as f32 / SOFT_CONTAINER_CAPACITY as f32).powi(2)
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
    choose_habitat_goal_for_container(active, depth, roll, crowding, true, false)
}

pub fn choose_habitat_goal_for_container(
    active: bool,
    depth: u32,
    roll: f32,
    crowding: f32,
    has_children: bool,
    home_hub: bool,
) -> HabitatGoal {
    match (active, depth == 0) {
        (true, true) => {
            if roll < 0.9 {
                HabitatGoal::Stay
            } else {
                HabitatGoal::DiveToChild
            }
        }
        (true, false) => {
            let pressure = crowding.max(1.);
            let ascend = ascent_probability(active, depth) * if home_hub { 1. } else { pressure };
            let stay = 0.45;
            let dive = if has_children {
                0.20 * 0.85_f32
                    .powi(depth.saturating_sub(1).min(100) as i32)
                    .max(0.45)
                    * pressure
            } else {
                0.
            };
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
            let pressure = crowding.max(1.);
            let ascend = ascent_probability(active, depth) * if home_hub { 1. } else { pressure };
            let stay = 0.60;
            let dive = if has_children {
                0.35 * 0.85_f32
                    .powi(depth.saturating_sub(1).min(100) as i32)
                    .max(0.45)
                    * pressure
            } else {
                0.
            };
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
            assert!(
                (dive_probability(0.4, d) - 0.4 * 0.85_f32.powi(d as i32).max(0.45)).abs() < 1e-7
            );
        }
        assert!((dive_probability(0.4, u32::MAX) - 0.18).abs() < 1e-7);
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
            choose_habitat_goal_with_crowding(false, 1, 0.17, 1.),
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
        assert!((5_000..6_500).contains(
            &rolls
                .clone()
                .filter(|&roll| {
                    choose_habitat_goal_with_crowding(active, 2, roll, 1.)
                        == HabitatGoal::AscendToDesktop
                })
                .count()
        ));
        assert_eq!(
            rolls
                .clone()
                .filter(|&roll| {
                    choose_habitat_goal_with_crowding(active, 0, roll, 1.) == HabitatGoal::Stay
                })
                .count(),
            9_000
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
        assert!((4_500..6_500).contains(
            &rolls
                .filter(|&roll| {
                    choose_habitat_goal_with_crowding(inactive, 2, roll, 1.) == HabitatGoal::Stay
                })
                .count()
        ));
    }

    #[test]
    fn crowding_accelerates_decisions_and_increases_dispersal() {
        assert_eq!(crowding_factor(12, 2), 1.);
        assert_eq!(crowding_factor(24, 2), 4.);
        assert_eq!(crowding_factor(120, 2), 5.);
        assert_eq!(crowding_factor(120, 0), 1.);
        assert_eq!(home_spillover_factor(12), 1.);
        assert_eq!(home_spillover_factor(24), 4.);
        assert_eq!(home_spillover_factor(48), 16.);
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
        assert!((4_500..6_000).contains(&migrants(1.)));
        assert!(migrants(4.) > 6_000);
        assert!(rolls.clone().any(|roll| {
            choose_habitat_goal_with_crowding(false, 2, roll, 4.) == HabitatGoal::AscendToDesktop
        }));
        let dive_count = |crowding| {
            rolls
                .clone()
                .filter(|&roll| {
                    choose_habitat_goal_for_container(false, 1, roll, crowding, true, true)
                        == HabitatGoal::DiveToChild
                })
                .count()
        };
        assert!(dive_count(4.) > dive_count(1.) * 2);
        assert!(rolls.clone().all(|roll| {
            choose_habitat_goal_for_container(false, 1, roll, 4., false, true)
                != HabitatGoal::DiveToChild
        }));
    }

    #[test]
    fn home_five_minute_decisions_keep_all_three_choices() {
        for active in [true, false] {
            let mut counts = [0; 3];
            for index in 0..10_000 {
                let roll = (index as f32 + 0.5) / 10_000.;
                match choose_habitat_goal_for_container(active, 1, roll, 1., true, true) {
                    HabitatGoal::Stay => counts[0] += 1,
                    HabitatGoal::DiveToChild => counts[1] += 1,
                    HabitatGoal::AscendToDesktop => counts[2] += 1,
                    HabitatGoal::ExitToParent => unreachable!(),
                }
            }
            assert!(counts.iter().all(|&count| count > 1_000));
            if !active {
                assert!(counts[0] > counts[2]);
                assert!(counts[1] > counts[2]);
            }
        }
    }
}
