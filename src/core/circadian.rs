use crate::core::types::Species;
use chrono::{Local, Timelike};

// Get current local hour (0-23)
pub fn current_local_hour() -> u32 {
    Local::now().hour()
}

// Check if the current hour falls within the species' active schedule
pub fn is_species_active(species: &Species, hour: u32) -> bool {
    if species.active_start_hour <= species.active_end_hour {
        hour >= species.active_start_hour && hour < species.active_end_hour
    } else {
        // Handle overnight schedules (e.g., 20:00 to 05:00)
        hour >= species.active_start_hour || hour < species.active_end_hour
    }
}

// Calculate probability of diving into a subfolder at depth d (halved per level)
pub fn dive_probability(base_prob: f32, depth: u32) -> f32 {
    base_prob * 0.5_f32.powi(depth as i32)
}