use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use crate::config;
use crate::game::{Game, Platform};
use crate::igdb;
use crate::sgdb;

pub fn normalise_slug(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut last_dash = true;
    for c in s.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
            last_dash = false;
        } else if (c == ' ' || c == '-' || c == '_') && !last_dash {
            out.push('-');
            last_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

/// Extract a 16- or 17-hex-character Switch / Switch 2 Title ID from "[0100...]" or "[0400...]" in a filename.
fn extract_title_id(filename: &str) -> Option<String> {
    let bytes = filename.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'[' {
            if let Some(rel_end) = bytes[i + 1..].iter().position(|&b| b == b']') {
                let candidate = &filename[i + 1..i + 1 + rel_end];
                if (candidate.len() == 16 || candidate.len() == 17)
                    && candidate.chars().all(|c| c.is_ascii_hexdigit())
                {
                    return Some(candidate.to_ascii_lowercase());
                }
            }
        }
        i += 1;
    }
    None
}

/// Clean a ROM filename into a human-readable game title.
fn clean_rom_title(stem: &str) -> String {
    let mut out = String::with_capacity(stem.len());
    let mut depth_sq = 0i32;
    let mut depth_par = 0i32;
    for c in stem.chars() {
        match c {
            '[' => depth_sq += 1,
            ']' => depth_sq = (depth_sq - 1).max(0),
            '(' => depth_par += 1,
            ')' => depth_par = (depth_par - 1).max(0),
            _ if depth_sq == 0 && depth_par == 0 => out.push(c),
            _ => {}
        }
    }
    let trimmed = out.trim();
    let normalized = if !trimmed.contains(' ') && (trimmed.contains('.') || trimmed.contains('_')) {
        trimmed.replace(['.', '_'], " ")
    } else {
        trimmed.to_string()
    };
    let joined = normalized
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    joined
        .replace("Ocarina of TIme", "Ocarina of Time")
        .replace("The Legend of Zelda Ocarina of Time", "The Legend of Zelda: Ocarina of Time")
        .replace(
            "The Legend of Zelda Tears of the Kingdom",
            "The Legend of Zelda: Tears of the Kingdom",
        )
}

fn collect_roms(dir: &Path, allowed_exts: &[String], depth: usize, out: &mut Vec<PathBuf>) {
    if depth > 4 || !dir.is_dir() {
        return;
    }
    if let Some(name) = dir.file_name().and_then(|n| n.to_str()) {
        let low = name.to_ascii_lowercase();
        if matches!(low.as_str(), "dlc" | "patches" | "firmware" | "keys" | "updates") {
            return;
        }
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_roms(&path, allowed_exts, depth + 1, out);
        } else if path.is_file() {
            let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
                continue;
            };
            let ext_low = ext.to_ascii_lowercase();
            if allowed_exts.iter().any(|a| a == &ext_low) {
                out.push(path);
            }
        }
    }
}

pub fn import_games() -> Vec<Game> {
    let qt_cfg_path = config::lichii_config_dir().join("qt-config.ini");
    let mut game_dirs: Vec<PathBuf> = Vec::new();
    let allowed_exts: Vec<String> = vec![
        "nsp".to_string(),
        "xci".to_string(),
        "nup".to_string(),
        "pfs0".to_string(),
        "nca".to_string(),
        "nro".to_string(),
        "nso".to_string(),
    ];

    if let Ok(content) = fs::read_to_string(&qt_cfg_path) {
        for line in content.lines() {
            let line = line.trim();
            if line.starts_with("Paths\\gamedirs\\") && line.contains("\\path=") {
                if let Some((_, val)) = line.split_once('=') {
                    let val = val.trim();
                    if val != "SDMC" && val != "UserNAND" && val != "SysNAND" {
                        let p = PathBuf::from(val);
                        if p.is_dir() && !game_dirs.contains(&p) {
                            game_dirs.push(p);
                        }
                    }
                }
            }
        }
    }

    let default_dir = config::lichii_default_games_dir();
    if default_dir.is_dir() && !game_dirs.contains(&default_dir) {
        game_dirs.push(default_dir);
    }

    if game_dirs.is_empty() {
        return Vec::new();
    }

    let mut rom_files = Vec::new();
    for dir in &game_dirs {
        collect_roms(dir, &allowed_exts, 0, &mut rom_files);
    }
    rom_files.sort();

    let mut games_by_slug: HashMap<String, Game> = HashMap::new();

    for rom_path in rom_files {
        let Some(fname) = rom_path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let fname_low = fname.to_ascii_lowercase();
        if fname_low.contains("[upd]") || fname_low.contains("[dlc]") {
            continue;
        }

        let tid = extract_title_id(fname);
        if let Some(ref id) = tid {
            if !id.ends_with("000") {
                continue;
            }
        }

        let stem = rom_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(fname);

        let name = clean_rom_title(stem);
        if name.is_empty() {
            continue;
        }

        let slug = normalise_slug(&name);
        if slug.is_empty() {
            continue;
        }

        let mtime = fs::metadata(&rom_path)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0);

        let art_path = {
            let p = sgdb::cache_path(&slug);
            if p.exists() {
                Some(p)
            } else {
                None
            }
        };
        let year = igdb::get_cached_metadata(&slug).and_then(|m| m.release_year);

        games_by_slug.entry(slug.clone()).or_insert(Game {
            slug,
            name,
            platform: Platform::Lichii,
            steam_appid: None,
            is_shortcut: false,
            lutris_id: None,
            lutris_slug: None,
            runner: "lichii".to_string(),
            art_path,
            install_dir: Some(rom_path),
            playtime_minutes: 0,
            last_played: mtime as i64,
            year,
            multiplayer_note: None,
            launch_via_lutris: false,
            lutris_launch_id: None,
            mtime,
        });
    }

    games_by_slug.into_values().collect()
}
