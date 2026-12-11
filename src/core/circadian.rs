use super::types::{HabitatGoal, Species};
use chrono::{Local, Timelike};
pub const HABITAT_DECISION_INTERVAL: f32 = 300.;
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

pub fn choose_habitat_goal(active: bool, depth: u32, roll: f32) -> HabitatGoal {
    match (active, depth == 0) {
        (true, true) => {
            if roll < 0.8 {
                HabitatGoal::Stay
            } else {
                HabitatGoal::DiveToChild
            }
        }
        (true, false) => {
            if roll < 0.8 {
                HabitatGoal::AscendToDesktop
            } else if roll < 0.9 {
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
            if roll < 0.85 {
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
            rolls.clone()
                .filter(|&roll| choose_habitat_goal(active, 2, roll)
                    == HabitatGoal::AscendToDesktop)
                .count(),
            8_000
        );
        assert_eq!(
            rolls
                .clone()
                .filter(|&roll| choose_habitat_goal(active, 0, roll) == HabitatGoal::Stay)
                .count(),
            8_000
        );
        assert_eq!(
            rolls
                .clone()
                .filter(|&roll| choose_habitat_goal(inactive, 0, roll) == HabitatGoal::DiveToChild)
                .count(),
            8_500
        );
        assert_eq!(
            rolls
                .filter(|&roll| choose_habitat_goal(inactive, 2, roll) == HabitatGoal::Stay)
                .count(),
            8_500
        );
    }
}
