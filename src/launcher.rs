use std::collections::{HashMap, HashSet};
use std::fs;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::config;
use crate::game::{Game, Platform};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunningInfo {
    pub con_id: i64,
    pub workspace: String,
    pub pid: i32,
}

#[derive(Clone, Debug)]
struct SwayWindow {
    con_id: i64,
    workspace: String,
    pid: i32,
    name_low: String,
    app_id_low: String,
    class_low: String,
}

fn games_root() -> PathBuf {
    config::home_dir().join("Games")
}

fn dual_wow_clients(slug: &str) -> Option<(i64, PathBuf, i64, PathBuf)> {
    let root = games_root();
    match slug {
        "world-of-warcraft-2" => Some((
            8,
            root.join("World of Warcraft/_retail_"),
            24,
            root.join("World of Warcraft 2/_retail_"),
        )),
        "world-of-warcraft-forever-2" => Some((
            18,
            root.join("World of Warcraft/_forever_"),
            23,
            root.join("World of Warcraft 2/_forever_"),
        )),
        _ => None,
    }
}

fn can_launch(game: &Game) -> bool {
    if dual_wow_clients(&game.slug).is_some() {
        return true;
    }
    if game.platform == Platform::Lichii && game.install_dir.is_some() {
        return true;
    }
    if game.launch_via_lutris && (game.lutris_launch_id.is_some() || game.lutris_slug.is_some()) {
        return true;
    }
    if game.platform == Platform::Steam && game.steam_appid.is_some() {
        return true;
    }
    false
}

fn switch_to_game_workspace() {
    let _ = Command::new("swaymsg")
        .arg("bar mode invisible bar-0; workspace --no-auto-back-and-forth 5")
        .output();
}

pub fn focus_running(info: &RunningInfo) {
    let ws = info.workspace.clone();
    let con_id = info.con_id;
    thread::spawn(move || {
        let cmd = if ws == "5" {
            format!(
                "bar mode invisible bar-0; workspace --no-auto-back-and-forth 5; [con_id={}] focus",
                con_id
            )
        } else {
            format!(
                "workspace --no-auto-back-and-forth {}; [con_id={}] focus",
                ws, con_id
            )
        };
        let _ = Command::new("swaymsg").arg(cmd).output();
    });
}

pub fn stop_running(info: &RunningInfo) {
    let con_id = info.con_id;
    thread::spawn(move || {
        let _ = Command::new("swaymsg")
            .arg(format!("[con_id={}] kill", con_id))
            .output();
    });
}

/// Validates and launches a game completely off the UI thread.
/// Returns `Ok(())` when a launch is scheduled, or `Err(reason)` if no launch method exists.
pub fn launch(game: &Game) -> Result<(), String> {
    if !can_launch(game) {
        let msg = format!("No launch method for '{}'", game.name);
        println!("[launch] {}", msg);
        return Err(msg);
    }

    println!(
        "[launch] Launching '{}' (platform={}, via_lutris={}, lutris_id={:?})",
        game.name,
        game.platform.as_str(),
        game.launch_via_lutris,
        game.lutris_launch_id
    );

    let g = game.clone();
    thread::spawn(move || {
        switch_to_game_workspace();

        if let Some((c1_id, c1_dir, c2_id, c2_dir)) = dual_wow_clients(&g.slug) {
            launch_dual_wow(
                c1_id,
                &c1_dir.to_string_lossy(),
                c2_id,
                &c2_dir.to_string_lossy(),
            );
            return;
        }

        if let Some(ref dir) = g.install_dir {
            let dir_str = dir.to_string_lossy();
            if dir_str.contains("World of Warcraft") {
                if ensure_ready_or_running(&dir_str) {
                    println!(
                        "[launch] WoW already running for {} — switched to ws5 without duplicating.",
                        dir_str
                    );
                    return;
                }
            }
        }

        if g.platform == Platform::Lichii {
            if let Some(ref rom_path) = g.install_dir {
                launch_lichii(&rom_path.to_string_lossy());
                return;
            }
        }
        if g.launch_via_lutris {
            if let Some(lid) = g.lutris_launch_id {
                launch_lutris_id(lid);
                return;
            }
        }
        if g.platform == Platform::Steam {
            if let Some(ref appid) = g.steam_appid {
                launch_steam(appid);
                return;
            }
        }
        if g.launch_via_lutris {
            if let Some(ref lslug) = g.lutris_slug {
                launch_lutris_slug(lslug);
            }
        }
    });

    Ok(())
}

pub fn launch_gta6_vodka() -> Result<(), String> {
    let exe = config::home_dir().join(".local/bin/launch-gta6");
    if !exe.is_file() {
        let msg = format!("VODKA launcher not found: {}", exe.display());
        println!("[launch] {}", msg);
        return Err(msg);
    }

    println!("[launch] Launching 'Grand Theft Auto VI (VODKA)' via {}", exe.display());
    thread::spawn(move || {
        switch_to_game_workspace();
        unsafe {
            let _ = Command::new(&exe)
                .pre_exec(|| {
                    libc::setsid();
                    Ok(())
                })
                .spawn();
        }
    });

    Ok(())
}

fn collect_sway_windows() -> Vec<SwayWindow> {
    let Ok(out) = Command::new("swaymsg").args(["-t", "get_tree"]).output() else {
        return Vec::new();
    };
    if !out.status.success() || out.stdout.is_empty() {
        return Vec::new();
    }
    let Ok(tree) = serde_json::from_slice::<serde_json::Value>(&out.stdout) else {
        return Vec::new();
    };

    let mut windows = Vec::new();
    let mut stack: Vec<(&serde_json::Value, String)> = vec![(&tree, String::new())];
    while let Some((node, cur_ws)) = stack.pop() {
        let ntype = node.get("type").and_then(|v| v.as_str()).unwrap_or("");
        let ws = if ntype == "workspace" {
            node.get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string()
        } else {
            cur_ws
        };

        if matches!(ntype, "con" | "floating_con") {
            if let (Some(con_id), Some(pid)) = (
                node.get("id").and_then(|v| v.as_i64()),
                node.get("pid").and_then(|v| v.as_i64()),
            ) {
                let name_low = node
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_lowercase();
                let app_id_low = node
                    .get("app_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_lowercase();
                let class_low = node
                    .get("window_properties")
                    .and_then(|p| p.get("class"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_lowercase();
                if app_id_low != "corpse-launcher" && !ws.starts_with("__") {
                    windows.push(SwayWindow {
                        con_id,
                        workspace: ws.clone(),
                        pid: pid as i32,
                        name_low,
                        app_id_low,
                        class_low,
                    });
                }
            }
        }

        if let Some(arr) = node.get("nodes").and_then(|v| v.as_array()) {
            for c in arr {
                stack.push((c, ws.clone()));
            }
        }
        if let Some(arr) = node.get("floating_nodes").and_then(|v| v.as_array()) {
            for c in arr {
                stack.push((c, ws.clone()));
            }
        }
    }
    windows
}

fn norm_match_tokens(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn proc_cmdline(pid: i32) -> String {
    fs::read(format!("/proc/{}/cmdline", pid))
        .map(|raw| {
            raw.into_iter()
                .map(|b| if b == 0 { ' ' } else { b as char })
                .collect()
        })
        .unwrap_or_default()
}

/// Inspects live Sway windows and returns a map of `game.slug -> RunningInfo`.
/// Intended to be called on a background thread.
pub fn detect_running_games(games: &[Game]) -> HashMap<String, RunningInfo> {
    let windows = collect_sway_windows();
    let mut running = HashMap::new();
    if windows.is_empty() {
        return running;
    }

    // Cache cmdlines only for WoW windows if present
    let mut cmd_cache: HashMap<i32, String> = HashMap::new();

    for g in games {
        let g_norm = norm_match_tokens(&g.name);
        for w in &windows {
            let mut matched = false;

            // 1. Official Steam AppID match (`steam_app_<id>`)
            if let Some(ref appid) = g.steam_appid {
                if !g.is_shortcut && !appid.is_empty() {
                    let tag = format!("steam_app_{}", appid);
                    if w.app_id_low == tag || w.class_low == tag {
                        matched = true;
                    }
                }
            }

            // 2. World of Warcraft client matching
            if !matched && g.slug.contains("world-of-warcraft") {
                let is_wow_win = w.name_low.contains("world of warcraft")
                    || w.app_id_low.contains("wow.exe")
                    || w.class_low.contains("wow.exe");
                if is_wow_win {
                    let cmd = cmd_cache
                        .entry(w.pid)
                        .or_insert_with(|| proc_cmdline(w.pid).to_lowercase());
                    if g.slug.contains("forever") {
                        matched = cmd.contains("_forever_");
                    } else {
                        matched = !cmd.contains("_forever_");
                    }
                }
            }

            // 3. Lichii / Switch emulator window match
            if !matched && g.platform == Platform::Lichii {
                let is_emu = w.app_id_low.contains("lichii")
                    || w.app_id_low.contains("eden")
                    || w.app_id_low.contains("citron")
                    || w.app_id_low.contains("yuzu")
                    || w.app_id_low.contains("ryujinx")
                    || w.class_low.contains("lichii")
                    || w.name_low.contains("lichii");
                if is_emu {
                    let w_norm = norm_match_tokens(&w.name_low);
                    if (!g_norm.is_empty() && w_norm.contains(&g_norm))
                        || g_norm
                            .split_whitespace()
                            .filter(|t| t.len() >= 4)
                            .take(2)
                            .all(|tok| w_norm.contains(tok))
                    {
                        matched = true;
                    }
                }
            }

            // 3b. PengVIn / VODKA / Grand Theft Auto VI window match
            if !matched && g.slug == "grand-theft-auto-vi" {
                if w.app_id_low == "pengvin-title"
                    || w.class_low == "pengvin-title"
                    || w.app_id_low == "pengvin"
                    || w.class_low == "vodka.exe"
                    || w.app_id_low == "vodka.exe"
                    || (w.name_low.contains("americas") && w.name_low.contains("vodka"))
                {
                    matched = true;
                }
            }

            // 4. Generic ws5 game window match by normalized title
            if !matched && w.workspace == "5" && g_norm.len() >= 4 {
                let w_norm = norm_match_tokens(&w.name_low);
                if !w_norm.is_empty() && (w_norm.contains(&g_norm) || g_norm.contains(&w_norm)) {
                    matched = true;
                }
            }

            if matched {
                running.insert(
                    g.slug.clone(),
                    RunningInfo {
                        con_id: w.con_id,
                        workspace: w.workspace.clone(),
                        pid: w.pid,
                    },
                );
                break;
            }
        }
    }

    running
}

fn launch_dual_wow(c1_id: i64, c1_dir: &str, c2_id: i64, c2_dir: &str) {
    let sync_bin = config::home_dir().join("bin").join("wowf-dual-sync");
    if sync_bin.exists() {
        let _ = Command::new(&sync_bin).status();
    }

    let c1_running = ensure_ready_or_running(c1_dir);
    let c2_running = ensure_ready_or_running(c2_dir);

    if !c1_running {
        println!(
            "[launch] Starting WoW Client 1 (lutris id={}, dir={})",
            c1_id, c1_dir
        );
        launch_lutris_id(c1_id);
        if !c2_running {
            wait_for_wow_process(c1_dir, 8.0);
        }
    }

    if !c2_running {
        println!(
            "[launch] Starting WoW Client 2 (lutris id={}, dir={})",
            c2_id, c2_dir
        );
        launch_lutris_id(c2_id);
    }
}

fn get_sway_wow_pids() -> Option<HashSet<i32>> {
    let windows = collect_sway_windows();
    let mut pids = HashSet::new();
    for w in windows {
        if w.name_low.contains("world of warcraft")
            || w.app_id_low.contains("wow.exe")
            || w.class_low.contains("wow.exe")
        {
            pids.insert(w.pid);
        }
    }
    Some(pids)
}

fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_secs_f64()
}

fn proc_age(pid: i32, now: f64) -> f64 {
    fs::metadata(format!("/proc/{}", pid))
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| now - d.as_secs_f64())
        .unwrap_or(999.0)
}

fn is_wow_exe_cmd(low: &str) -> bool {
    low.contains("wow.exe")
        && !low.contains("umu")
        && !low.contains("proton")
        && !low.contains("lutris")
        && !low.contains("pv-adverb")
        && !low.contains("srt-bwrap")
}

fn matches_install_dir(
    cmdline: &str,
    cwd: &str,
    install_dir: &str,
    win_dir_d: &str,
    win_dir_c: &str,
) -> bool {
    cmdline.contains(install_dir)
        || cmdline.contains(win_dir_d)
        || cmdline.contains(win_dir_c)
        || cwd == install_dir
}

fn has_live_wow(install_dir: &str) -> bool {
    let my_pid = std::process::id() as i32;
    let sway_pids = get_sway_wow_pids();
    let now = now_secs();
    let games_prefix = format!("{}/", games_root().to_string_lossy());
    let win_dir_d = install_dir
        .replace(&games_prefix, "D:\\")
        .replace('/', "\\");
    let win_dir_c = install_dir
        .replace(&games_prefix, "C:\\")
        .replace('/', "\\");

    let Ok(entries) = fs::read_dir("/proc") else {
        return false;
    };
    for entry in entries.flatten() {
        let fname = entry.file_name();
        let Some(s) = fname.to_str() else { continue };
        let Ok(pid) = s.parse::<i32>() else { continue };
        if pid == my_pid {
            continue;
        }
        let cmdline = proc_cmdline(pid);
        if cmdline.is_empty() {
            continue;
        }
        let low = cmdline.to_lowercase();
        if is_wow_exe_cmd(&low) {
            let cwd = fs::read_link(format!("/proc/{}/cwd", pid))
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default();
            if matches_install_dir(&cmdline, &cwd, install_dir, &win_dir_d, &win_dir_c) {
                let age = proc_age(pid, now);
                if sway_pids.as_ref().map(|sp| sp.contains(&pid)).unwrap_or(true) || age < 20.0 {
                    return true;
                }
            }
        }
    }
    false
}

fn wait_for_wow_process(install_dir: &str, timeout: f64) {
    thread::sleep(Duration::from_millis(1500));
    let rem = (timeout - 1.5).max(0.0);
    let deadline = Instant::now() + Duration::from_secs_f64(rem);
    while Instant::now() < deadline {
        if has_live_wow(install_dir) {
            thread::sleep(Duration::from_millis(500));
            return;
        }
        thread::sleep(Duration::from_millis(250));
    }
}

fn bytes_contains(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty()
        && haystack
            .windows(needle.len())
            .any(|window| window == needle)
}

fn ensure_ready_or_running(install_dir: &str) -> bool {
    let mut has_live = false;
    let mut stale_pids = Vec::new();
    let mut had_lutris_wrapper = false;
    let my_pid = std::process::id() as i32;
    let sway_pids = get_sway_wow_pids();
    let now = now_secs();
    let root = games_root();
    let games_prefix = format!("{}/", root.to_string_lossy());
    let win_dir_d = install_dir
        .replace(&games_prefix, "D:\\")
        .replace('/', "\\");
    let win_dir_c = install_dir
        .replace(&games_prefix, "C:\\")
        .replace('/', "\\");

    let pfx_base = if install_dir.contains("World of Warcraft 2") {
        root.join("battlenet2")
    } else {
        root.join("battlenet1")
    };
    let pfx_str = pfx_base.to_string_lossy();
    let pfx_tags: Vec<Vec<u8>> = vec![
        format!("WINEPREFIX={}\0", pfx_str).into_bytes(),
        format!("WINEPREFIX={}/pfx\0", pfx_str).into_bytes(),
        format!("WINEPREFIX={}/pfx/\0", pfx_str).into_bytes(),
        format!("STEAM_COMPAT_DATA_PATH={}\0", pfx_str).into_bytes(),
    ];

    if let Ok(entries) = fs::read_dir("/proc") {
        for entry in entries.flatten() {
            let fname = entry.file_name();
            let Some(s) = fname.to_str() else { continue };
            let Ok(pid) = s.parse::<i32>() else { continue };
            if pid == my_pid {
                continue;
            }
            let cmdline = proc_cmdline(pid);
            if cmdline.is_empty() {
                continue;
            }
            if cmdline.contains("/usr/bin/lutris") && !cmdline.contains("lutris-wrapper") {
                continue;
            }
            let cwd = fs::read_link(format!("/proc/{}/cwd", pid))
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default();
            let env_bytes = fs::read(format!("/proc/{}/environ", pid)).unwrap_or_default();

            let dir_match =
                matches_install_dir(&cmdline, &cwd, install_dir, &win_dir_d, &win_dir_c);
            let matches = dir_match
                || pfx_tags
                    .iter()
                    .any(|tag| bytes_contains(&env_bytes, tag.as_slice()));

            if matches {
                let low = cmdline.to_lowercase();
                if is_wow_exe_cmd(&low) {
                    let age = proc_age(pid, now);
                    let is_windowed_or_starting = sway_pids
                        .as_ref()
                        .map(|sp| sp.contains(&pid))
                        .unwrap_or(true)
                        || age < 20.0;
                    if dir_match && is_windowed_or_starting {
                        has_live = true;
                    } else {
                        stale_pids.push(pid);
                    }
                } else {
                    if low.contains("lutris-wrapper") {
                        had_lutris_wrapper = true;
                    }
                    stale_pids.push(pid);
                }
            }
        }
    }

    if !has_live && !stale_pids.is_empty() {
        for pid in stale_pids {
            unsafe {
                libc::kill(pid, libc::SIGKILL);
            }
        }
        if had_lutris_wrapper {
            thread::sleep(Duration::from_millis(2100));
        }
    }
    has_live
}

fn spawn_detached(prog: &str, arg: &str) {
    unsafe {
        let _ = Command::new(prog)
            .arg(arg)
            .pre_exec(|| {
                libc::setsid();
                Ok(())
            })
            .spawn();
    }
}

fn launch_steam(appid: &str) {
    spawn_detached("steam", &format!("steam://rungameid/{}", appid));
}

fn launch_lutris_id(lutris_id: i64) {
    spawn_detached("lutris", &format!("lutris:rungameid/{}", lutris_id));
}

fn launch_lutris_slug(slug: &str) {
    spawn_detached("lutris", &format!("lutris:rungame/{}", slug));
}

fn launch_lichii(rom_path: &str) {
    let local_bin = config::home_dir().join("bin").join("lichii.AppImage");
    let lichii_bin = if local_bin.exists() {
        local_bin.to_string_lossy().into_owned()
    } else {
        "lichii".to_string()
    };
    unsafe {
        let _ = Command::new(&lichii_bin)
            .args(["-f", "-g", rom_path])
            .pre_exec(|| {
                libc::setsid();
                Ok(())
            })
            .spawn();
    }
}
