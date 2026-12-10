use super::types::Species;
use chrono::{Local, Timelike};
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
}
