use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

const HALF_LIFE_SECS: f32 = 7.0 * 24.0 * 60.0 * 60.0;
const MAX_ENTRIES: usize = 64;
pub const RECENCY_HALF_LIFE_SECS: f32 = 1800.0;
pub const RECENCY_FLOOR_WEIGHT: f32 = 0.1;

pub fn recency_weight(last_visited: Option<u64>, now: u64) -> f32 {
    let Some(last_visited) = last_visited else {
        return RECENCY_FLOOR_WEIGHT;
    };
    let elapsed = now.saturating_sub(last_visited) as f32;
    RECENCY_FLOOR_WEIGHT + (1.0 - RECENCY_FLOOR_WEIGHT) / (1.0 + elapsed / RECENCY_HALF_LIFE_SECS)
}

pub fn record_visit(visits: &mut HashMap<String, u64>, id: String, now: u64) -> bool {
    if id.is_empty() || id.ends_with(':') || visits.get(&id).is_some_and(|last| *last == now) {
        return false;
    }
    visits.insert(id, now);
    if visits.len() > MAX_ENTRIES {
        let mut ranked: Vec<_> = visits
            .iter()
            .map(|(key, value)| (key.clone(), *value))
            .collect();
        ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        visits.retain(|key, _| ranked[..MAX_ENTRIES].iter().any(|(kept, _)| kept == key));
    }
    true
}

#[cfg(target_os = "linux")]
fn percent_decode(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut output = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let hex = bytes.get(index + 1..index + 3)?;
            let value = u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok()?;
            output.push(value);
            index += 3;
        } else {
            output.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(output).ok()
}

#[cfg(target_os = "linux")]
fn desktop_target(path: &Path) -> Option<PathBuf> {
    if path
        .extension()
        .is_none_or(|extension| extension != "desktop")
    {
        return None;
    }
    let contents = fs::read_to_string(path).ok()?;
    for line in contents.lines() {
        let line = line.trim();
        let raw = line
            .strip_prefix("URL=")
            .or_else(|| line.strip_prefix("Exec="));
        let Some(raw) = raw else { continue };
        let target = if let Some(uri) = raw.strip_prefix("file://") {
            let Some(decoded) = percent_decode(uri) else {
                continue;
            };
            decoded
        } else if line.starts_with("Exec=") {
            let mut words = Vec::new();
            let mut word = String::new();
            let mut quote = None;
            for ch in raw.chars() {
                if quote == Some(ch) {
                    quote = None;
                } else if quote.is_none() && (ch == '\'' || ch == '"') {
                    quote = Some(ch);
                } else if quote.is_none() && ch.is_whitespace() {
                    if !word.is_empty() {
                        words.push(std::mem::take(&mut word));
                    }
                } else {
                    word.push(ch);
                }
            }
            if !word.is_empty() {
                words.push(word);
            }
            words.into_iter().rev().find(|part| part.starts_with('/'))?
        } else {
            raw.to_owned()
        };
        let target = PathBuf::from(target);
        if target.is_dir() {
            return fs::canonicalize(target).ok();
        }
    }
    None
}

pub fn folder_target(path: &Path) -> Option<PathBuf> {
    if path.is_dir() {
        return fs::canonicalize(path).ok();
    }
    #[cfg(target_os = "linux")]
    {
        desktop_target(path)
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

pub fn sanitize_windows_desktop_label(label: &str) -> String {
    label
        .chars()
        .filter(|ch| {
            !ch.is_control()
                && !matches!(
                    ch,
                    '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}'
                )
        })
        .collect::<String>()
        .trim()
        .to_owned()
}

fn windows_path_id(path: &Path) -> String {
    let value = path.to_string_lossy().replace('/', "\\");
    let value = if let Some(unc) = value.strip_prefix("\\\\?\\UNC\\") {
        format!("\\\\{unc}")
    } else if let Some(local) = value.strip_prefix("\\\\?\\") {
        local.to_owned()
    } else {
        value
    };
    let trimmed = value.trim_end_matches('\\');
    let value = if trimmed.is_empty() || trimmed.ends_with(':') {
        value.as_str()
    } else {
        trimmed
    };
    format!("folder:{}", value.to_lowercase())
}

fn windows_profile_id(profile: &Path) -> String {
    windows_path_id(profile)
}

pub fn windows_shell_kind(
    label: &str,
    profile: Option<&Path>,
    username: Option<&str>,
) -> Option<&'static str> {
    let label = sanitize_windows_desktop_label(label);
    if ["This PC", "Computer", "My Computer"]
        .iter()
        .any(|name| name.eq_ignore_ascii_case(&label))
    {
        return Some("this_pc");
    }
    let profile_name = profile.and_then(|path| {
        path.to_string_lossy()
            .trim_end_matches(['/', '\\'])
            .rsplit(['/', '\\'])
            .next()
            .map(str::to_owned)
    });
    if username.is_some_and(|name| name.eq_ignore_ascii_case(&label))
        || profile_name.is_some_and(|name| name.eq_ignore_ascii_case(&label))
    {
        return Some("user_profile");
    }
    if label.eq_ignore_ascii_case("Network") {
        return Some("network");
    }
    if label.eq_ignore_ascii_case("Recycle Bin") {
        return Some("recycle_bin");
    }
    None
}

pub fn windows_shell_label_id(
    label: &str,
    profile: Option<&Path>,
    username: Option<&str>,
) -> Option<String> {
    let kind = windows_shell_kind(label, profile, username)?;
    if kind == "user_profile" {
        return Some(profile.map_or_else(
            || "folder:shell:user_profile".to_owned(),
            windows_profile_id,
        ));
    }
    Some(format!("folder:shell:{kind}"))
}

pub fn canonical_folder_id(path: &Path) -> String {
    #[cfg(target_os = "windows")]
    if let Some(kind) = path
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_prefix("khoai-fish-shell-"))
    {
        if ["this_pc", "user_profile", "network", "recycle_bin"].contains(&kind) {
            if kind == "user_profile" {
                let profile = std::env::var_os("USERPROFILE").map(|path| {
                    let path = PathBuf::from(path);
                    fs::canonicalize(&path).unwrap_or(path)
                });
                return profile.as_deref().map_or_else(
                    || "folder:shell:user_profile".to_owned(),
                    windows_profile_id,
                );
            }
            return format!("folder:shell:{kind}");
        }
    }
    let resolved = folder_target(path).unwrap_or_else(|| path.to_path_buf());
    #[cfg(target_os = "windows")]
    return windows_path_id(&resolved);
    #[cfg(not(target_os = "windows"))]
    {
        let value = resolved.to_string_lossy();
        let value = value.trim_end_matches(['/', '\\']);
        let value = if value.is_empty() || (cfg!(windows) && value.ends_with(':')) {
            resolved.to_string_lossy().into_owned()
        } else {
            value.to_owned()
        };
        format!("folder:{value}")
    }
}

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
    canonical_folder_id(path)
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
    fn windows_desktop_shell_labels_use_canonical_folder_ids() {
        let profile = Path::new(r"C:\Users\ADMIN");
        assert_eq!(
            sanitize_windows_desktop_label("\u{200e}\u{202a}This PC\u{202c}\u{feff}"),
            "This PC"
        );
        assert_eq!(
            windows_shell_label_id("\u{200e}This PC", Some(profile), Some("ADMIN")),
            Some("folder:shell:this_pc".to_owned())
        );
        assert_eq!(
            windows_shell_label_id("\u{200e}ADMIN", Some(profile), Some("ADMIN")),
            Some(r"folder:c:\users\admin".to_owned())
        );
        assert_eq!(
            windows_shell_label_id("admin", Some(profile), Some("someone-else")),
            Some(r"folder:c:\users\admin".to_owned())
        );
        assert_eq!(
            windows_path_id(Path::new(r"\\?\C:\Users\ADMIN")),
            r"folder:c:\users\admin"
        );
        assert_eq!(
            windows_shell_label_id("\u{200f}Network", Some(profile), Some("ADMIN")),
            Some("folder:shell:network".to_owned())
        );
        assert_eq!(
            windows_shell_label_id("Microsoft Word 2010", Some(profile), Some("ADMIN")),
            None
        );
    }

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

    #[test]
    fn recency_weight_decays_to_the_floor() {
        assert!((recency_weight(None, 100) - 0.1).abs() < 1e-6);
        assert!((recency_weight(Some(100), 100) - 1.0).abs() < 1e-6);
        assert!((recency_weight(Some(100), 1900) - 0.55).abs() < 1e-6);
        assert!(recency_weight(Some(100), 100_000) < 0.12);
        let mut visits = HashMap::new();
        for index in 0..80 {
            record_visit(&mut visits, format!("folder:{index}"), index);
        }
        assert_eq!(visits.len(), 64);
        assert!(!visits.contains_key("folder:0"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn canonical_folder_id_unifies_symlink_and_desktop_link() {
        use std::os::unix::fs::symlink;
        let root = std::env::temp_dir().join(format!(
            "khoai-fish-alias-{}-{}",
            std::process::id(),
            unix_time()
        ));
        let folder = root.join("My Folder");
        fs::create_dir_all(&folder).unwrap();
        let alias = root.join("Alias");
        symlink(&folder, &alias).unwrap();
        let shortcut = root.join("Folder.desktop");
        fs::write(
            &shortcut,
            format!(
                "[Desktop Entry]\nType=Link\nURL=file://{}\n",
                folder.display().to_string().replace(' ', "%20")
            ),
        )
        .unwrap();
        assert_eq!(canonical_folder_id(&folder), canonical_folder_id(&alias));
        assert_eq!(canonical_folder_id(&folder), canonical_folder_id(&shortcut));
        fs::remove_dir_all(root).unwrap();
    }
}
