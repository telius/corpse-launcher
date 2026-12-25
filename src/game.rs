use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::config;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Platform {
    Steam,
    Lutris,
    Battlenet,
    Gog,
    Epic,
    Lichii,
    Recomp,
}

impl Platform {
    pub fn as_str(&self) -> &'static str {
        match self {
            Platform::Steam => "steam",
            Platform::Lutris => "lutris",
            Platform::Battlenet => "battlenet",
            Platform::Gog => "gog",
            Platform::Epic => "epic",
            Platform::Lichii => "lichii",
            Platform::Recomp => "recomp",
        }
    }

    pub fn display_label(&self) -> &'static str {
        match self {
            Platform::Steam => "Steam",
            Platform::Lutris => "Lutris",
            Platform::Battlenet => "Battle.net",
            Platform::Gog => "GOG",
            Platform::Epic => "Epic",
            Platform::Lichii => "Lichii",
            Platform::Recomp => "Recomp",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Game {
    pub slug: String,
    pub name: String,
    pub platform: Platform,

    // Steam-specific
    pub steam_appid: Option<String>,
    pub is_shortcut: bool,

    // Lutris-specific
    pub lutris_id: Option<i64>,
    pub lutris_slug: Option<String>,
    pub runner: String,

    // Art
    pub art_path: Option<PathBuf>,

    // Metadata
    pub install_dir: Option<PathBuf>,
    pub playtime_minutes: i64,
    pub last_played: i64,
    pub year: Option<i64>,
    pub multiplayer_note: Option<String>,

    // Launch override
    pub launch_via_lutris: bool,
    pub lutris_launch_id: Option<i64>,

    // Dedup priority
    pub mtime: f64,
}

impl Game {
    pub fn display_platform_label(&self) -> &'static str {
        self.platform.display_label()
    }

    pub fn playtime_str(&self) -> String {
        if !config::get_bool("general", "show_playtime") || self.playtime_minutes <= 0 {
            return String::new();
        }
        let h = self.playtime_minutes / 60;
        let m = self.playtime_minutes % 60;
        if h > 0 {
            format!("{}h {}m", h, m)
        } else {
            format!("{}m", m)
        }
    }

    pub fn last_played_str(&self) -> String {
        if self.last_played <= 0 {
            return String::new();
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or(Duration::ZERO)
            .as_secs() as i64;
        let diff = now - self.last_played;
        if diff < 0 {
            return String::new();
        }
        if diff < 3600 {
            "Just now".to_string()
        } else if diff < 86400 {
            "Today".to_string()
        } else if diff < 172_800 {
            "Yesterday".to_string()
        } else if diff < 86400 * 14 {
            format!("{}d ago", diff / 86400)
        } else if diff < 86400 * 60 {
            format!("{}w ago", diff / (86400 * 7))
        } else if diff < 86400 * 365 {
            format!("{}mo ago", diff / (86400 * 30))
        } else {
            format!("{}y ago", diff / (86400 * 365))
        }
    }
}
