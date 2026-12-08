use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex};

use crate::config;

fn hidden_file() -> PathBuf {
    config::config_dir().join("hidden.txt")
}

fn unhidden_file() -> PathBuf {
    config::config_dir().join("unhidden.txt")
}

fn favorites_file() -> PathBuf {
    config::config_dir().join("favorites.txt")
}

fn load_set(path: PathBuf) -> HashSet<String> {
    let mut set = HashSet::new();
    if path.exists() {
        if let Ok(txt) = fs::read_to_string(&path) {
            for line in txt.lines() {
                let s = line.trim();
                if !s.is_empty() {
                    set.insert(s.to_string());
                }
            }
        }
    }
    set
}

fn save_set(path: PathBuf, set: &HashSet<String>, label: &str) {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let mut sorted: Vec<&str> = set.iter().map(|s| s.as_str()).collect();
    sorted.sort_unstable();
    let body = if sorted.is_empty() {
        String::new()
    } else {
        format!("{}\n", sorted.join("\n"))
    };
    if let Err(e) = fs::write(&path, body) {
        eprintln!("[{}] Could not save list: {}", label, e);
    }
}

static HIDDEN: LazyLock<Mutex<HashSet<String>>> =
    LazyLock::new(|| Mutex::new(load_set(hidden_file())));
static MANUALLY_UNHIDDEN: LazyLock<Mutex<HashSet<String>>> =
    LazyLock::new(|| Mutex::new(load_set(unhidden_file())));
static FAVORITES: LazyLock<Mutex<HashSet<String>>> =
    LazyLock::new(|| Mutex::new(load_set(favorites_file())));

pub fn is_hidden(slug: &str) -> bool {
    HIDDEN
        .lock()
        .map(|s| s.contains(slug))
        .unwrap_or(false)
}

pub fn was_manually_unhidden(slug: &str) -> bool {
    MANUALLY_UNHIDDEN
        .lock()
        .map(|s| s.contains(slug))
        .unwrap_or(false)
}

pub fn hide(slug: &str) {
    if let Ok(mut set) = HIDDEN.lock() {
        set.insert(slug.to_string());
        save_set(hidden_file(), &set, "hidden");
        println!("[hidden] Hidden: {}", slug);
    }
    if let Ok(mut uh) = MANUALLY_UNHIDDEN.lock() {
        if uh.remove(slug) {
            save_set(unhidden_file(), &uh, "unhidden");
        }
    }
}

pub fn unhide(slug: &str) {
    if let Ok(mut set) = HIDDEN.lock() {
        set.remove(slug);
        save_set(hidden_file(), &set, "hidden");
        println!("[hidden] Unhidden: {}", slug);
    }
    if let Ok(mut uh) = MANUALLY_UNHIDDEN.lock() {
        uh.insert(slug.to_string());
        save_set(unhidden_file(), &uh, "unhidden");
    }
}

pub fn toggle(slug: &str) -> bool {
    if is_hidden(slug) {
        unhide(slug);
        false
    } else {
        hide(slug);
        true
    }
}

pub fn is_favorite(slug: &str) -> bool {
    FAVORITES
        .lock()
        .map(|s| s.contains(slug))
        .unwrap_or(false)
}

pub fn has_any_favorites() -> bool {
    FAVORITES.lock().map(|s| !s.is_empty()).unwrap_or(false)
}

pub fn toggle_favorite(slug: &str) -> bool {
    if let Ok(mut set) = FAVORITES.lock() {
        let now_fav = if set.contains(slug) {
            set.remove(slug);
            false
        } else {
            set.insert(slug.to_string());
            true
        };
        save_set(favorites_file(), &set, "favorites");
        return now_fav;
    }
    false
}
