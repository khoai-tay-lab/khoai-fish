use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

const HALF_LIFE_SECS: f32 = 7.0 * 24.0 * 60.0 * 60.0;
const MAX_ENTRIES: usize = 64;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct UsageScores {
    pub entries: HashMap<String, UsageEntry>,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct UsageEntry {
    pub score: f32,
    pub updated_at: i64,
}

pub fn app_key(class: &str) -> String {
    format!("app:{}", class.trim().to_lowercase())
}

pub fn folder_key(path: &Path) -> String {
    let path = path.to_string_lossy();
    let path = if cfg!(windows) {
        path.to_lowercase()
    } else {
        path.into_owned()
    };
    format!("folder:{path}")
}

pub fn unix_time() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_secs() as i64)
}

fn decayed(entry: UsageEntry, now: i64) -> f32 {
    if !entry.score.is_finite() || entry.score <= 0.0 {
        return 0.0;
    }
    let elapsed = now.saturating_sub(entry.updated_at).max(0) as f32;
    entry.score * 2.0_f32.powf(-elapsed / HALF_LIFE_SECS)
}

impl UsageScores {
    pub fn score(&self, key: &str, now: i64) -> f32 {
        self.entries
            .get(key)
            .map_or(0.0, |entry| decayed(*entry, now))
    }

    pub fn multiplier(&self, key: &str, now: i64) -> f32 {
        1.0 + (self.score(key, now).sqrt() * 0.45).min(3.0)
    }

    pub fn record(&mut self, key: String, now: i64, amount: f32) -> bool {
        if key.ends_with(':') || !amount.is_finite() || amount <= 0.0 {
            return false;
        }
        if self
            .entries
            .get(&key)
            .is_some_and(|entry| entry.updated_at == now)
        {
            return false;
        }
        let score = self.score(&key, now);
        self.entries.insert(
            key,
            UsageEntry {
                score: (score + amount).min(1000.0),
                updated_at: now,
            },
        );
        self.prune(now);
        true
    }

    pub fn prune(&mut self, now: i64) {
        self.entries.retain(|_, entry| decayed(*entry, now) >= 0.02);
        if self.entries.len() <= MAX_ENTRIES {
            return;
        }
        let mut ranked: Vec<_> = self
            .entries
            .iter()
            .map(|(key, entry)| (key.clone(), decayed(*entry, now)))
            .collect();
        ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let keep: std::collections::HashSet<_> = ranked
            .into_iter()
            .take(MAX_ENTRIES)
            .map(|(key, _)| key)
            .collect();
        self.entries.retain(|key, _| keep.contains(key));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_score_halves_and_prunes_to_top_64() {
        let mut usage = UsageScores::default();
        usage.record(app_key("Code"), 100, 8.0);
        assert!((usage.score(&app_key("code"), 100 + HALF_LIFE_SECS as i64) - 4.0).abs() < 0.001);
        for index in 0..80 {
            usage.record(format!("app:item-{index}"), 100, index as f32 + 1.0);
        }
        assert_eq!(usage.entries.len(), 64);
        assert!(usage.entries.contains_key("app:item-79"));
        assert!(!usage.entries.contains_key("app:item-0"));
    }
}
