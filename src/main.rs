mod art;
mod audio;
mod config;
mod game;
mod hidden;
mod igdb;
mod input;
mod launcher;
mod library;
mod lichii;
mod lutris;
mod sgdb;
mod steam;
mod ui;
mod vdf;

use std::collections::HashMap;
use std::env;
use std::f64::consts::PI;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use sdl2::image::InitFlag;
use sdl2::pixels::Color;
use sdl2::rect::Rect;
use sdl2::render::{BlendMode, Canvas};
use sdl2::ttf::Sdl2TtfContext;
use sdl2::video::Window;

use crate::art::ArtCache;
use crate::audio::SoundSystem;
use crate::config::ConfigVal;
use crate::game::Game;
use crate::input::{Action, InputHandler};
use crate::launcher::RunningInfo;
use crate::library::SortMode;
use crate::ui::{
    build_filter_tabs, DetailsOverlay, DetailsResult, FilterTab, FontCache, FooterBar, Grid,
    IconCache, KeybindsClick, KeybindsOverlay, Sidebar, SidebarClick, TopBar, TopBarClick,
};

static STOP_REQUESTED: AtomicBool = AtomicBool::new(false);

extern "C" fn sig_handler(_signum: libc::c_int) {
    STOP_REQUESTED.store(true, Ordering::SeqCst);
}

fn setup_env_and_signals() {
    unsafe {
        libc::signal(libc::SIGTERM, sig_handler as *const () as libc::sighandler_t);
        libc::signal(libc::SIGINT, sig_handler as *const () as libc::sighandler_t);
    }

    if env::var_os("SDL_VIDEODRIVER").is_none() {
        if env::var_os("WAYLAND_DISPLAY").is_some() {
            env::set_var("SDL_VIDEODRIVER", "wayland");
        } else if env::var_os("DISPLAY").is_some() {
            env::set_var("SDL_VIDEODRIVER", "x11");
        }
    }

    if env::var_os("SDL_RENDER_DRIVER").is_none() {
        env::set_var("SDL_RENDER_DRIVER", "opengl");
    }
    if env::var_os("SDL_JOYSTICK_HIDAPI_PS5").is_none() {
        env::set_var("SDL_JOYSTICK_HIDAPI_PS5", "1");
    }
    if env::var_os("SDL_JOYSTICK_HIDAPI_PS5_RUMBLE").is_none() {
        env::set_var("SDL_JOYSTICK_HIDAPI_PS5_RUMBLE", "1");
    }
    if env::var_os("SDL_VIDEO_ALLOW_SCREENSAVER").is_none() {
        env::set_var("SDL_VIDEO_ALLOW_SCREENSAVER", "0");
    }
    if env::var_os("SDL_VIDEO_WAYLAND_WMCLASS").is_none() {
        env::set_var("SDL_VIDEO_WAYLAND_WMCLASS", "corpse-launcher");
    }
    if env::var_os("SDL_APP_ID").is_none() {
        env::set_var("SDL_APP_ID", "corpse-launcher");
    }
    if env::var_os("SDL_RENDER_SCALE_QUALITY").is_none() {
        env::set_var("SDL_RENDER_SCALE_QUALITY", "linear");
    }
}

fn sidebar_w(win_w: u32) -> u32 {
    ((win_w as f64 * 0.21) as u32).clamp(240, 400)
}

fn dry_run() {
    config::init();
    let games = library::load(false);
    let line = "─".repeat(60);
    println!("\n{}", line);
    println!("  corpse-launcher — dry run  ({} games)", games.len());
    println!("{}", line);
    for g in &games {
        let via = if g.launch_via_lutris { " [Lutris]" } else { "" };
        let has_art = if g.art_path.is_some() { " [art]" } else { "" };
        let hid = if hidden::is_hidden(&g.slug) {
            " [hidden]"
        } else {
            ""
        };
        let fav = if hidden::is_favorite(&g.slug) {
            " [fav]"
        } else {
            ""
        };
        println!(
            "  {:<40} {:<10}{}{}{}{}",
            g.name,
            g.platform.as_str(),
            via,
            has_art,
            hid,
            fav
        );
    }
    println!("{}\n", line);
}

fn draw_loading<'ttf>(
    canvas: &mut Canvas<Window>,
    tc: &sdl2::render::TextureCreator<sdl2::video::WindowContext>,
    fonts: &mut FontCache<'ttf>,
    win_size: (u32, u32),
    msg: &str,
) {
    let (w, h) = win_size;
    canvas.set_blend_mode(BlendMode::Blend);
    canvas.set_draw_color(Color::RGBA(0, 0, 0, 175));
    let _ = canvas.fill_rect(Rect::new(0, 0, w, h));

    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_secs_f64();
    let dots = ".".repeat(((secs * 2.0) as usize) % 4);
    let full = format!("{}{}", msg, dots);
    let fh = fonts.height(24, true);
    let _ = fonts.draw_text(
        canvas,
        tc,
        24,
        true,
        &full,
        Color::RGB(config::CYAN.0, config::CYAN.1, config::CYAN.2),
        (w as i32) / 2,
        (h as i32) / 2 - fh / 2,
        true,
    );
}

fn draw_status<'ttf>(
    canvas: &mut Canvas<Window>,
    tc: &sdl2::render::TextureCreator<sdl2::video::WindowContext>,
    fonts: &mut FontCache<'ttf>,
    win_size: (u32, u32),
    footer_visible: bool,
    msg: &str,
) {
    let (_, sh) = win_size;
    let Ok((tw, th)) = fonts.size_of(13, true, msg) else {
        return;
    };
    let pad_x = 12;
    let pad_y = 7;
    let w = tw + (pad_x as u32) * 2;
    let h = th + (pad_y as u32) * 2;
    let x = 16;
    let bottom_pad = if footer_visible {
        (FooterBar::HEIGHT as i32) + 10
    } else {
        14
    };
    let y = (sh as i32) - bottom_pad - (h as i32);
    let rect = Rect::new(x, y, w, h);

    canvas.set_blend_mode(BlendMode::Blend);
    canvas.set_draw_color(Color::RGBA(
        config::BG_PANEL.0,
        config::BG_PANEL.1,
        config::BG_PANEL.2,
        235,
    ));
    let _ = canvas.fill_rect(rect);

    canvas.set_draw_color(Color::RGB(
        config::BORDER_BG.0,
        config::BORDER_BG.1,
        config::BORDER_BG.2,
    ));
    let _ = canvas.draw_rect(rect);

    let _ = fonts.draw_text(
        canvas,
        tc,
        13,
        true,
        msg,
        Color::RGB(config::CYAN.0, config::CYAN.1, config::CYAN.2),
        x + pad_x,
        y + pad_y,
        false,
    );
}

struct App<'ttf> {
    video: sdl2::VideoSubsystem,
    fonts: FontCache<'ttf>,
    canvas: Canvas<Window>,
    tc: sdl2::render::TextureCreator<sdl2::video::WindowContext>,
    event_pump: sdl2::EventPump,
    input: InputHandler,
    sounds: SoundSystem,
    art_cache: ArtCache,
    icons: IconCache,

    target_fps: u32,
    running: bool,

    all_games: Vec<Game>,
    pending_games: Arc<Mutex<Option<Vec<Game>>>>,
    loading: bool,
    status: String,
    status_clear_at: Option<Instant>,
    show_hidden: bool,
    show_bars: bool,
    filter_tabs: Vec<FilterTab>,
    active_filter: FilterTab,
    sort_mode: SortMode,
    search_query: String,
    needs_draw: bool,
    win_size: (u32, u32),

    running_games: HashMap<String, RunningInfo>,
    pending_running: Arc<Mutex<Option<HashMap<String, RunningInfo>>>>,
    running_poll_inflight: Arc<AtomicBool>,
    last_running_poll: Instant,

    launching_slug: Option<String>,
    launching_until: Option<Instant>,
    launch_cooldown_until: Option<Instant>,

    top_bar: TopBar,
    footer_bar: FooterBar,
    grid: Grid,
    sidebar: Sidebar,
    details: DetailsOverlay,
    keybinds: KeybindsOverlay,

    idle_time: f64,
    active_mouse_pos: (i32, i32),
    shift_x: i32,
    shift_y: i32,
    start_instant: Instant,
}

impl<'ttf> App<'ttf> {
    fn new(sdl: &sdl2::Sdl, ttf: &'ttf Sdl2TtfContext) -> Result<Self, String> {
        config::init();

        let video = sdl.video()?;
        let audio_sub = sdl.audio().ok();
        let _ = sdl2::hint::set("SDL_JOYSTICK_ALLOW_BACKGROUND_EVENTS", "0");
        let gc_sub = sdl.game_controller().ok();
        let event_pump = sdl.event_pump()?;

        let (w, h) = config::window_size();
        let window = video
            .window("☠  corpse-launcher", w, h)
            .resizable()
            .opengl()
            .build()
            .map_err(|e| e.to_string())?;

        let mut canvas_builder = window.into_canvas().accelerated();
        if config::get_bool("general", "vsync") {
            canvas_builder = canvas_builder.present_vsync();
        }
        let canvas = canvas_builder.build().map_err(|e| e.to_string())?;
        let tc = canvas.texture_creator();

        let win_size = canvas.output_size().unwrap_or((w, h));
        let sw = sidebar_w(win_size.0);
        let main_w = win_size.0.saturating_sub(sw);
        let show_bars = config::get_bool("ui", "show_bars");
        let top_h = if show_bars { TopBar::HEIGHT } else { 0 };
        let foot_h = if show_bars { FooterBar::HEIGHT } else { 0 };
        let grid_h = win_size.1.saturating_sub(top_h + foot_h);

        let top_bar = TopBar::new(Rect::new(0, 0, main_w, TopBar::HEIGHT));
        let grid = Grid::new(Vec::new(), Rect::new(0, top_h as i32, main_w, grid_h));
        let footer_bar = FooterBar::new(Rect::new(
            0,
            win_size.1.saturating_sub(FooterBar::HEIGHT) as i32,
            main_w,
            FooterBar::HEIGHT,
        ));
        let sidebar = Sidebar::new(Rect::new(main_w as i32, 0, sw, win_size.1));
        let details = DetailsOverlay::new(win_size);
        let keybinds = KeybindsOverlay::new(win_size);
        let input = InputHandler::new(gc_sub);
        let sounds = SoundSystem::new(audio_sub.as_ref());

        let pending_games: Arc<Mutex<Option<Vec<Game>>>> = Arc::new(Mutex::new(None));
        {
            let pg = Arc::clone(&pending_games);
            thread::spawn(move || {
                let loaded = library::load(false);
                if let Ok(mut guard) = pg.lock() {
                    *guard = Some(loaded);
                }
            });
        }

        Ok(Self {
            video,
            fonts: FontCache::new(ttf),
            canvas,
            tc,
            event_pump,
            input,
            sounds,
            art_cache: ArtCache::new(),
            icons: IconCache::new(),
            target_fps: config::get_int("general", "fps").max(15) as u32,
            running: true,
            all_games: Vec::new(),
            pending_games,
            loading: true,
            status: "Loading library...".to_string(),
            status_clear_at: None,
            show_hidden: false,
            show_bars,
            filter_tabs: vec![FilterTab::All],
            active_filter: FilterTab::All,
            sort_mode: SortMode::from_config(),
            search_query: String::new(),
            needs_draw: true,
            win_size,
            running_games: HashMap::new(),
            pending_running: Arc::new(Mutex::new(None)),
            running_poll_inflight: Arc::new(AtomicBool::new(false)),
            last_running_poll: Instant::now() - Duration::from_secs(10),
            launching_slug: None,
            launching_until: None,
            launch_cooldown_until: None,
            top_bar,
            footer_bar,
            grid,
            sidebar,
            details,
            keybinds,
            idle_time: 0.0,
            active_mouse_pos: (0, 0),
            shift_x: 0,
            shift_y: 0,
            start_instant: Instant::now(),
        })
    }

    fn top_bar_visible(&self) -> bool {
        self.show_bars
            || self.input.search_active
            || !self.search_query.is_empty()
            || self.show_hidden
            || self.active_filter != FilterTab::All
    }

    fn footer_bar_visible(&self) -> bool {
        self.show_bars || self.input.search_active
    }

    fn toggle_bars(&mut self) {
        self.show_bars = !self.show_bars;
        config::set_val("ui", "show_bars", ConfigVal::Bool(self.show_bars));
        self.layout();
    }

    fn set_search_active(&mut self, active: bool) {
        if self.input.search_active == active {
            return;
        }
        self.input.search_active = active;
        if active {
            self.video.text_input().start();
        } else {
            self.video.text_input().stop();
        }
        self.layout();
    }

    fn visible_games(&self) -> Vec<Game> {
        let q = self.search_query.trim().to_lowercase();
        let mut list: Vec<Game> = self
            .all_games
            .iter()
            .filter(|g| {
                let is_hid = hidden::is_hidden(&g.slug);
                if self.show_hidden != is_hid {
                    return false;
                }
                match self.active_filter {
                    FilterTab::All => {}
                    FilterTab::Favorites => {
                        if !hidden::is_favorite(&g.slug) {
                            return false;
                        }
                    }
                    FilterTab::Recent => {
                        if g.last_played <= 0 {
                            return false;
                        }
                    }
                    FilterTab::Platform(p) => {
                        if g.platform != p {
                            return false;
                        }
                    }
                }
                if !q.is_empty() {
                    let name_hit = g.name.to_lowercase().contains(&q);
                    let plat_hit = g.display_platform_label().to_lowercase().contains(&q);
                    let meta_hit = igdb::get_cached_metadata(&g.slug)
                        .map(|m| {
                            m.genres.iter().any(|x| x.to_lowercase().contains(&q))
                                || m.companies.iter().any(|x| x.to_lowercase().contains(&q))
                        })
                        .unwrap_or(false);
                    if !name_hit && !plat_hit && !meta_hit {
                        return false;
                    }
                }
                true
            })
            .cloned()
            .collect();

        if self.active_filter == FilterTab::Recent {
            library::sort_games_by(&mut list, SortMode::LastPlayed);
        } else {
            library::sort_games_by(&mut list, self.sort_mode);
        }
        list
    }

    fn empty_grid_message(&self) -> String {
        if self.loading {
            return "Loading library...".to_string();
        }
        if !self.search_query.trim().is_empty() {
            return format!("No games matching \"{}\"", self.search_query.trim());
        }
        if self.show_hidden {
            return "No hidden games".to_string();
        }
        match self.active_filter {
            FilterTab::Favorites => "No favorites yet — press B or R3 to favorite".to_string(),
            FilterTab::Recent => "No recently played games yet".to_string(),
            FilterTab::Platform(p) => format!("No {} games found", p.display_label()),
            FilterTab::All => "No games found".to_string(),
        }
    }

    fn refresh_grid(&mut self) {
        self.filter_tabs = build_filter_tabs(&self.all_games);
        if !self.filter_tabs.contains(&self.active_filter) {
            self.active_filter = FilterTab::All;
        }
        self.layout();
        let vis = self.visible_games();
        self.grid.set_games(vis);
        self.sidebar.set_game(self.grid.selected_game().cloned());
        self.needs_draw = true;
    }

    fn trigger_quiet_library_refresh(&mut self) {
        library::invalidate();
        let pg = Arc::clone(&self.pending_games);
        thread::spawn(move || {
            let loaded = library::load(true);
            if let Ok(mut guard) = pg.lock() {
                *guard = Some(loaded);
            }
        });
    }

    fn spawn_running_poll(&mut self) {
        if self.all_games.is_empty() || self.running_poll_inflight.swap(true, Ordering::SeqCst) {
            return;
        }
        self.last_running_poll = Instant::now();
        let games_snapshot = self.all_games.clone();
        let out_slot = Arc::clone(&self.pending_running);
        let inflight = Arc::clone(&self.running_poll_inflight);
        thread::spawn(move || {
            let detected = launcher::detect_running_games(&games_snapshot);
            if let Ok(mut guard) = out_slot.lock() {
                *guard = Some(detected);
            }
            inflight.store(false, Ordering::SeqCst);
        });
    }

    fn layout(&mut self) {
        let (w, h) = self.win_size;
        let sw = sidebar_w(w);
        let main_w = w.saturating_sub(sw);
        let top_h = if self.top_bar_visible() {
            TopBar::HEIGHT
        } else {
            0
        };
        let foot_h = if self.footer_bar_visible() {
            FooterBar::HEIGHT
        } else {
            0
        };
        let grid_h = h.saturating_sub(top_h + foot_h);

        self.top_bar.resize(Rect::new(0, 0, main_w, TopBar::HEIGHT));
        self.grid
            .resize(Rect::new(0, top_h as i32, main_w, grid_h));
        self.footer_bar.resize(Rect::new(
            0,
            h.saturating_sub(FooterBar::HEIGHT) as i32,
            main_w,
            FooterBar::HEIGHT,
        ));
        self.sidebar
            .resize(Rect::new(main_w as i32, 0, sw, h));
        self.details.resize(w, h);
        self.keybinds.resize(w, h);
        self.needs_draw = true;
    }

    fn do_launch_or_focus(&mut self, game: &Game) {
        if let Some(info) = self.running_games.get(&game.slug).cloned() {
            self.sounds.play_details_confirm();
            self.input.suppress_focus_briefly(400);
            launcher::focus_running(&info);
            self.set_timed_status(format!("Focusing {}...", game.name));
            return;
        }

        if let Some(until) = self.launch_cooldown_until {
            if Instant::now() < until {
                return;
            }
        }

        match launcher::launch(game) {
            Ok(()) => {
                self.launch_cooldown_until = Some(Instant::now() + Duration::from_millis(1500));
                self.launching_slug = Some(game.slug.clone());
                self.launching_until = Some(Instant::now() + Duration::from_secs(3));
                self.input.suppress_focus_briefly(450);
                self.sounds.play_launch();
                self.set_timed_status(format!("Launching {}...", game.name));
            }
            Err(err) => {
                self.sounds.play_back();
                self.set_timed_status(err);
            }
        }
    }

    fn cycle_filter(&mut self, delta: i32) {
        if self.filter_tabs.len() <= 1 {
            return;
        }
        let cur = self
            .filter_tabs
            .iter()
            .position(|&t| t == self.active_filter)
            .unwrap_or(0) as i32;
        let next = (cur + delta).rem_euclid(self.filter_tabs.len() as i32) as usize;
        self.active_filter = self.filter_tabs[next];
        self.sounds.play_toggle();
        self.refresh_grid();
    }

    fn cycle_sort(&mut self) {
        self.sort_mode = self.sort_mode.next();
        config::set_val(
            "general",
            "sort_by",
            ConfigVal::Str(self.sort_mode.as_str().to_string()),
        );
        self.sounds.play_toggle();
        self.refresh_grid();
        self.set_timed_status(format!("Sort: {}", self.sort_mode.display_label()));
    }

    fn set_timed_status(&mut self, msg: String) {
        self.status = msg;
        self.status_clear_at = Some(Instant::now() + Duration::from_secs(2));
        self.needs_draw = true;
    }

    fn apply_details_result(&mut self, res: DetailsResult) {
        match res {
            DetailsResult::None => {}
            DetailsResult::Close => {
                self.details.close();
                self.sounds.play_back();
            }
            DetailsResult::Launch(g) => {
                self.details.close();
                self.do_launch_or_focus(&g);
            }
            DetailsResult::LaunchVodka(g) => {
                self.details.close();
                if let Some(info) = self.running_games.get(&g.slug).cloned() {
                    self.sounds.play_details_confirm();
                    self.input.suppress_focus_briefly(400);
                    launcher::focus_running(&info);
                    self.set_timed_status(format!("Focusing {}...", g.name));
                    return;
                }
                if let Some(until) = self.launch_cooldown_until {
                    if Instant::now() < until {
                        return;
                    }
                }
                match launcher::launch_gta6_vodka() {
                    Ok(()) => {
                        self.launch_cooldown_until =
                            Some(Instant::now() + Duration::from_millis(1500));
                        self.launching_slug = Some(g.slug.clone());
                        self.launching_until = Some(Instant::now() + Duration::from_secs(3));
                        self.input.suppress_focus_briefly(450);
                        self.sounds.play_launch();
                        self.set_timed_status("Launching Grand Theft Auto VI (VODKA)...".to_string());
                    }
                    Err(err) => {
                        self.sounds.play_back();
                        self.set_timed_status(err);
                    }
                }
            }
            DetailsResult::FocusRunning(info) => {
                self.details.close();
                self.sounds.play_details_confirm();
                self.input.suppress_focus_briefly(400);
                launcher::focus_running(&info);
            }
            DetailsResult::StopRunning(info, name) => {
                self.details.close();
                self.sounds.play_back();
                launcher::stop_running(&info);
                self.set_timed_status(format!("Stopping {}...", name));
                self.last_running_poll = Instant::now() - Duration::from_secs(2);
            }
            DetailsResult::Toast(msg, should_close) => {
                self.sounds.play_toggle();
                if should_close {
                    self.details.close();
                }
                self.refresh_grid();
                self.set_timed_status(msg);
            }
        }
    }

    fn handle_action(&mut self, action: Action) {
        if action == Action::FocusGained {
            self.idle_time = 0.0;
            self.needs_draw = true;
            self.spawn_running_poll();
            return;
        }
        if action == Action::FocusLost {
            self.set_search_active(false);
            return;
        }

        if action != Action::MouseHover {
            self.needs_draw = true;
        }

        // Keybinds overlay absorbs input when open
        if self.keybinds.is_open() {
            match action {
                Action::Help | Action::Back | Action::Quit | Action::MouseRightClick => {
                    self.keybinds.close();
                    self.sounds.play_back();
                }
                Action::TogglePixelshift => {
                    self.keybinds.toggle_pixel_shift();
                    self.sounds.play_toggle();
                }
                Action::ToggleFps => {
                    self.keybinds
                        .toggle_fps(&mut self.canvas, &mut self.target_fps);
                    self.sounds.play_toggle();
                }
                Action::ToggleAnimations => {
                    self.keybinds.toggle_animations(&mut self.grid);
                    self.sounds.play_toggle();
                }
                Action::ToggleMute => {
                    self.sounds.toggle_mute();
                }
                Action::ToggleBars => {
                    self.toggle_bars();
                    self.sounds.play_toggle();
                }
                Action::MouseHover => {
                    let (mx, my) = self.input.mouse_pos;
                    if self.keybinds.hover_at(mx, my) {
                        self.needs_draw = true;
                    }
                }
                Action::MouseClick | Action::MouseDoubleClick => {
                    let (mx, my) = self.input.mouse_pos;
                    match self.keybinds.handle_click(mx, my) {
                        KeybindsClick::Close => {
                            self.keybinds.close();
                            self.sounds.play_back();
                        }
                        KeybindsClick::TogglePixelShift => {
                            self.keybinds.toggle_pixel_shift();
                            self.sounds.play_toggle();
                        }
                        KeybindsClick::ToggleFps => {
                            self.keybinds
                                .toggle_fps(&mut self.canvas, &mut self.target_fps);
                            self.sounds.play_toggle();
                        }
                        KeybindsClick::ToggleAnimations => {
                            self.keybinds.toggle_animations(&mut self.grid);
                            self.sounds.play_toggle();
                        }
                        KeybindsClick::ToggleMute => {
                            self.sounds.toggle_mute();
                        }
                        KeybindsClick::ToggleBars => {
                            self.toggle_bars();
                            self.sounds.play_toggle();
                        }
                        KeybindsClick::None => {}
                    }
                }
                _ => {}
            }
            return;
        }

        // HELP toggles keybinds overlay from anywhere (unless typing search)
        if action == Action::Help && !self.input.search_active {
            self.keybinds.toggle();
            self.sounds.play_toggle();
            return;
        }

        // Details overlay absorbs input when open
        if self.details.is_open() {
            let is_running = self
                .details
                .game
                .as_ref()
                .map(|g| self.running_games.contains_key(&g.slug))
                .unwrap_or(false);
            match action {
                Action::NavUp => {
                    self.details.handle_up(is_running);
                    self.sounds.play_nav();
                }
                Action::NavDown => {
                    self.details.handle_down(is_running);
                    self.sounds.play_nav();
                }
                Action::Confirm => {
                    let res = self.details.handle_confirm(&self.running_games);
                    self.apply_details_result(res);
                }
                Action::MouseHover => {
                    let (mx, my) = self.input.mouse_pos;
                    if self.details.hover_at(mx, my) {
                        self.needs_draw = true;
                    }
                }
                Action::MouseClick | Action::MouseDoubleClick => {
                    let (mx, my) = self.input.mouse_pos;
                    let res = self.details.handle_click(mx, my, &self.running_games);
                    self.apply_details_result(res);
                }
                Action::Back | Action::Details | Action::Quit | Action::MouseRightClick => {
                    self.details.close();
                    self.sounds.play_back();
                }
                _ => {}
            }
            return;
        }

        // Search input handling
        if self.input.search_active {
            match action {
                Action::TextInput(txt) => {
                    self.search_query.push_str(&txt);
                    self.refresh_grid();
                    return;
                }
                Action::TextBackspace => {
                    self.search_query.pop();
                    self.refresh_grid();
                    return;
                }
                Action::Back => {
                    if !self.search_query.is_empty() {
                        self.search_query.clear();
                        self.refresh_grid();
                    }
                    self.set_search_active(false);
                    self.sounds.play_back();
                    return;
                }
                Action::Confirm => {
                    self.set_search_active(false);
                    self.sounds.play_toggle();
                    return;
                }
                _ => {}
            }
        }

        // Normal grid navigation & actions
        let prev = self.grid.selected;

        match action {
            Action::Quit => {
                self.running = false;
            }
            Action::StartSearch => {
                self.set_search_active(true);
                self.sounds.play_toggle();
            }
            Action::Back => {
                if !self.search_query.is_empty() {
                    self.search_query.clear();
                    self.refresh_grid();
                    self.sounds.play_back();
                } else if self.show_hidden {
                    self.show_hidden = false;
                    self.refresh_grid();
                    self.sounds.play_back();
                } else if self.active_filter != FilterTab::All {
                    self.active_filter = FilterTab::All;
                    self.refresh_grid();
                    self.sounds.play_back();
                } else {
                    self.sounds.play_back();
                }
            }
            Action::Confirm => {
                if let Some(g) = self.grid.selected_game().cloned() {
                    self.do_launch_or_focus(&g);
                }
            }
            Action::Details => {
                if let Some(g) = self.grid.selected_game().cloned() {
                    self.details.open(g);
                    self.sounds.play_toggle();
                }
            }
            Action::ToggleFavorite => {
                if let Some(g) = self.grid.selected_game().cloned() {
                    let now_fav = hidden::toggle_favorite(&g.slug);
                    self.sounds.play_toggle();
                    self.refresh_grid();
                    self.set_timed_status(format!(
                        "{}: {}",
                        if now_fav { "Favorited" } else { "Unfavorited" },
                        g.name
                    ));
                }
            }
            Action::Hide => {
                if let Some(g) = self.grid.selected_game().cloned() {
                    let now_hidden = hidden::toggle(&g.slug);
                    self.sounds.play_toggle();
                    self.refresh_grid();
                    self.set_timed_status(format!(
                        "{}: {}",
                        if now_hidden { "Hidden" } else { "Unhidden" },
                        g.name
                    ));
                }
            }
            Action::ShowHidden => {
                self.show_hidden = !self.show_hidden;
                self.sounds.play_toggle();
                self.refresh_grid();
            }
            Action::FilterPrev => self.cycle_filter(-1),
            Action::FilterNext => self.cycle_filter(1),
            Action::CycleSort => self.cycle_sort(),
            Action::ToggleFps => {
                self.keybinds
                    .toggle_fps(&mut self.canvas, &mut self.target_fps);
                self.sounds.play_toggle();
                let lbl = if config::get_bool("general", "vsync") {
                    "FPS Limit: VSYNC".to_string()
                } else {
                    format!("FPS Limit: {} FPS", self.target_fps)
                };
                self.set_timed_status(lbl);
            }
            Action::ToggleAnimations => {
                self.keybinds.toggle_animations(&mut self.grid);
                self.sounds.play_toggle();
                self.set_timed_status(format!(
                    "Animations: {}",
                    if config::get_bool("ui", "animations") {
                        "ON"
                    } else {
                        "OFF"
                    }
                ));
            }
            Action::TogglePixelshift => {
                self.keybinds.toggle_pixel_shift();
                self.sounds.play_toggle();
                self.set_timed_status(format!(
                    "Pixel Shift: {}",
                    if self.keybinds.pixel_shift_enabled {
                        "ON"
                    } else {
                        "OFF"
                    }
                ));
            }
            Action::ToggleMute => {
                let muted = self.sounds.toggle_mute();
                self.set_timed_status(format!("Sound: {}", if muted { "OFF" } else { "ON" }));
            }
            Action::ToggleBars => {
                self.toggle_bars();
                self.sounds.play_toggle();
                self.set_timed_status(format!(
                    "Top & Bottom Bars: {}",
                    if self.show_bars { "ON" } else { "OFF" }
                ));
            }
            Action::NavUp => {
                self.grid.move_sel(0, -1);
                self.sounds.play_nav();
            }
            Action::NavDown => {
                self.grid.move_sel(0, 1);
                self.sounds.play_nav();
            }
            Action::NavLeft => {
                self.grid.move_sel(-1, 0);
                self.sounds.play_nav();
            }
            Action::NavRight => {
                self.grid.move_sel(1, 0);
                self.sounds.play_nav();
            }
            Action::NavHome => {
                self.grid.jump_home();
                self.sounds.play_nav();
            }
            Action::NavEnd => {
                self.grid.jump_end();
                self.sounds.play_nav();
            }
            Action::PageLeft => {
                self.grid.page(-1);
                self.sounds.play_nav();
            }
            Action::PageRight => {
                self.grid.page(1);
                self.sounds.play_nav();
            }
            Action::ScrollUp => {
                self.grid.scroll_wheel(-1);
            }
            Action::ScrollDown => {
                self.grid.scroll_wheel(1);
            }
            Action::MouseClick => {
                let (mx, my) = self.input.mouse_pos;
                if self.top_bar_visible() {
                    match self.top_bar.handle_click(mx, my) {
                        TopBarClick::Filter(tab) => {
                            self.set_search_active(false);
                            self.active_filter = tab;
                            self.sounds.play_toggle();
                            self.refresh_grid();
                            return;
                        }
                        TopBarClick::CycleSort => {
                            self.set_search_active(false);
                            self.cycle_sort();
                            return;
                        }
                        TopBarClick::ToggleHidden => {
                            self.set_search_active(false);
                            self.show_hidden = !self.show_hidden;
                            self.sounds.play_toggle();
                            self.refresh_grid();
                            return;
                        }
                        TopBarClick::FocusSearch => {
                            self.set_search_active(true);
                            self.sounds.play_toggle();
                            return;
                        }
                        TopBarClick::ClearSearch => {
                            self.search_query.clear();
                            self.set_search_active(false);
                            self.refresh_grid();
                            self.sounds.play_back();
                            return;
                        }
                        TopBarClick::None => {
                            self.set_search_active(false);
                        }
                    }
                } else {
                    self.set_search_active(false);
                }

                match self.sidebar.handle_click(mx, my) {
                    SidebarClick::Link => return,
                    SidebarClick::LaunchOrFocus => {
                        if let Some(g) = self.grid.selected_game().cloned() {
                            self.do_launch_or_focus(&g);
                        }
                        return;
                    }
                    SidebarClick::Details => {
                        if let Some(g) = self.grid.selected_game().cloned() {
                            self.details.open(g);
                            self.sounds.play_toggle();
                        }
                        return;
                    }
                    SidebarClick::Help => {
                        self.keybinds.toggle();
                        self.sounds.play_toggle();
                        return;
                    }
                    SidebarClick::None => {}
                }

                // Single click selects the game (matches Keybinds & prevents misclicks!)
                if let Some(idx) = self.grid.hover_at(mx, my) {
                    if idx != self.grid.selected {
                        self.grid.select_index(idx);
                        self.sounds.play_nav();
                    }
                }
            }
            Action::MouseDoubleClick => {
                let (mx, my) = self.input.mouse_pos;
                if let Some(idx) = self.grid.hover_at(mx, my) {
                    self.grid.select_index(idx);
                    if let Some(g) = self.grid.selected_game().cloned() {
                        self.sidebar.set_game(Some(g.clone()));
                        self.do_launch_or_focus(&g);
                    }
                }
            }
            Action::MouseHover => {
                let (mx, my) = self.input.mouse_pos;
                if self.top_bar_visible() && self.top_bar.hover_at(mx, my) {
                    self.needs_draw = true;
                }
                if self.sidebar.hover_at(mx, my) {
                    self.needs_draw = true;
                }
                if let Some(idx) = self.grid.hover_at(mx, my) {
                    if idx != self.grid.selected {
                        self.grid.select_index(idx);
                        self.sidebar.set_game(self.grid.selected_game().cloned());
                        self.needs_draw = true;
                    }
                }
            }
            Action::MouseRightClick => {
                let (mx, my) = self.input.mouse_pos;
                if let Some(idx) = self.grid.hover_at(mx, my) {
                    self.grid.select_index(idx);
                    let g = self.grid.selected_game().cloned();
                    self.sidebar.set_game(g.clone());
                    if let Some(game) = g {
                        self.details.open(game);
                        self.sounds.play_toggle();
                    }
                }
            }
            Action::Refresh => {
                self.loading = true;
                self.status = "Refreshing library...".to_string();
                self.status_clear_at = None;
                self.trigger_quiet_library_refresh();
            }
            _ => {}
        }

        if self.grid.selected != prev {
            self.sidebar.set_game(self.grid.selected_game().cloned());
        }
    }

    fn run(&mut self) {
        let mut last_frame = Instant::now();

        while self.running && !STOP_REQUESTED.load(Ordering::SeqCst) {
            let now = Instant::now();
            let raw_dt = now.duration_since(last_frame).as_secs_f64();
            last_frame = now;
            let dt = raw_dt.min(0.05);

            // Poll events without SDL_WaitEventTimeout's 1000 Hz internal busy-sleep
            let window_focused = self.canvas.window().has_input_focus();
            let actions = self.input.poll(&mut self.event_pump, window_focused, dt, 0);
            self.sounds.update();

            // Resize detection
            if let Ok(cur_size) = self.canvas.output_size() {
                if cur_size != self.win_size && cur_size.0 > 0 && cur_size.1 > 0 {
                    self.win_size = cur_size;
                    self.layout();
                }
            }

            // Check pending library load
            let maybe_loaded = self
                .pending_games
                .lock()
                .ok()
                .and_then(|mut g| g.take());
            if let Some(games) = maybe_loaded {
                self.all_games = games;
                if self.loading {
                    self.loading = false;
                    self.status.clear();
                }
                self.refresh_grid();
                self.spawn_running_poll();
            }

            // Periodic running-games poll (every 2.5s while focused, or every 5s when unfocused if a game was running)
            let poll_interval = if self.input.has_focus {
                Duration::from_millis(2500)
            } else if !self.running_games.is_empty() {
                Duration::from_secs(5)
            } else {
                Duration::from_secs(15)
            };
            if self.last_running_poll.elapsed() >= poll_interval {
                self.spawn_running_poll();
            }

            let maybe_running = self
                .pending_running
                .lock()
                .ok()
                .and_then(|mut r| r.take());
            if let Some(new_running) = maybe_running {
                let had_running = !self.running_games.is_empty();
                let exited_any = self
                    .running_games
                    .keys()
                    .any(|slug| !new_running.contains_key(slug));
                if new_running != self.running_games {
                    self.running_games = new_running;
                    self.needs_draw = true;
                }
                // Auto-refresh library metadata/playtime when a running game exits
                if had_running && exited_any {
                    self.trigger_quiet_library_refresh();
                }
            }

            // Clear launching indicator once timer expires or game is detected running
            if let Some(ref lslug) = self.launching_slug {
                let expired = self
                    .launching_until
                    .map(|t| Instant::now() >= t)
                    .unwrap_or(true);
                if expired || self.running_games.contains_key(lslug) {
                    self.launching_slug = None;
                    self.launching_until = None;
                    self.needs_draw = true;
                }
            }

            // Check timed status expiry
            if let Some(clear_at) = self.status_clear_at {
                if Instant::now() >= clear_at {
                    self.status.clear();
                    self.status_clear_at = None;
                    self.needs_draw = true;
                }
            }

            // Check async art decodes, SGDB updates, art toasts, and IGDB updates
            if self.art_cache.process_pending(&self.tc) {
                self.needs_draw = true;
            }
            if igdb::take_updates() {
                self.needs_draw = true;
            }
            if let Some(toast) = art::take_toast() {
                self.set_timed_status(toast);
            }

            // Inactivity OLED Autodimmer (gently dims after 30s WITHOUT nuking texture cache!)
            let mouse_pos = self.input.mouse_pos;
            let dx = mouse_pos.0 - self.active_mouse_pos.0;
            let dy = mouse_pos.1 - self.active_mouse_pos.1;
            let mouse_moved = (dx * dx + dy * dy) > 64;

            let was_dimmed = self.idle_time > 30.0;
            if !actions.is_empty() || mouse_moved {
                self.idle_time = 0.0;
                self.active_mouse_pos = mouse_pos;
                if was_dimmed {
                    self.needs_draw = true;
                }
            } else if self.input.has_focus {
                self.idle_time += raw_dt.min(0.6);
            }

            let dim_fade_active = self.idle_time > 30.0 && self.idle_time < 32.0;
            let is_dimmed = self.idle_time > 30.0;

            // OLED Orbit / Pixel Shift
            if self.keybinds.pixel_shift_enabled {
                let t = self.start_instant.elapsed().as_secs_f64();
                let theta = (t / 180.0) * 2.0 * PI;
                let new_sx = (theta.cos() * 2.0) as i32;
                let new_sy = (theta.sin() * 2.0) as i32;
                if new_sx != self.shift_x || new_sy != self.shift_y {
                    self.shift_x = new_sx;
                    self.shift_y = new_sy;
                    self.needs_draw = true;
                }
            } else {
                self.shift_x = 0;
                self.shift_y = 0;
            }

            for act in actions {
                self.handle_action(act);
            }

            let grid_dirty = self.grid.update(dt);
            let sidebar_dirty = self.sidebar.update(dt);
            self.details.update(dt, &self.running_games);

            let anim_sidebar = !self.sidebar.alpha_tw.done || sidebar_dirty;
            let anim_details = self.details.is_open() && !self.details.alpha_tw.done;
            let anim_scroll = (self.grid.scroll_y - self.grid.target_y).abs() > 0.5;
            let anim_scale = !self.grid.sel_scale_tw.done;

            let is_animating = anim_sidebar
                || anim_details
                || anim_scroll
                || anim_scale
                || self.loading
                || dim_fade_active
                || self.input.has_active_repeat();

            let needs_render = self.needs_draw || grid_dirty || is_animating;

            if needs_render {
                self.canvas
                    .set_draw_color(Color::RGB(config::BG.0, config::BG.1, config::BG.2));
                self.canvas.clear();

                let (sx, sy) = if self.keybinds.pixel_shift_enabled {
                    (self.shift_x, self.shift_y)
                } else {
                    (0, 0)
                };

                let show_top = self.top_bar_visible();
                let show_foot = self.footer_bar_visible();

                if show_top {
                    self.top_bar.draw(
                        &mut self.canvas,
                        &self.tc,
                        &mut self.fonts,
                        &self.filter_tabs,
                        self.active_filter,
                        self.sort_mode,
                        self.show_hidden,
                        self.input.search_active,
                        &self.search_query,
                        self.grid.games.len(),
                        self.input.mouse_pos,
                        sx,
                        sy,
                    );
                }

                let empty_msg = self.empty_grid_message();
                self.grid.draw(
                    &mut self.canvas,
                    &self.tc,
                    &mut self.fonts,
                    &mut self.art_cache,
                    &self.running_games,
                    self.launching_slug.as_deref(),
                    &empty_msg,
                    sx,
                    sy,
                );

                if show_foot {
                    let sel_running = self
                        .grid
                        .selected_game()
                        .map(|g| self.running_games.contains_key(&g.slug))
                        .unwrap_or(false);
                    self.footer_bar.draw(
                        &mut self.canvas,
                        &self.tc,
                        &mut self.fonts,
                        &mut self.icons,
                        self.input.last_input_gamepad,
                        self.input.search_active,
                        sel_running,
                        sx,
                        sy,
                    );
                }

                self.sidebar.draw(
                    &mut self.canvas,
                    &self.tc,
                    &mut self.fonts,
                    &mut self.art_cache,
                    &self.running_games,
                    self.input.mouse_pos,
                    sx,
                    sy,
                );

                self.details.draw(
                    &mut self.canvas,
                    &self.tc,
                    &mut self.fonts,
                    &mut self.art_cache,
                    &mut self.icons,
                    &self.running_games,
                    self.input.last_input_gamepad,
                    sx,
                    sy,
                );

                self.keybinds.draw(
                    &mut self.canvas,
                    &self.tc,
                    &mut self.fonts,
                    &mut self.icons,
                    self.sounds.muted,
                    self.input.mouse_pos,
                    sx,
                    sy,
                );

                if self.loading {
                    draw_loading(
                        &mut self.canvas,
                        &self.tc,
                        &mut self.fonts,
                        self.win_size,
                        &self.status,
                    );
                } else if !self.status.is_empty() {
                    draw_status(
                        &mut self.canvas,
                        &self.tc,
                        &mut self.fonts,
                        self.win_size,
                        show_foot,
                        &self.status,
                    );
                }

                if is_dimmed {
                    let dim_alpha =
                        (((self.idle_time - 30.0) * 90.0) as i32).clamp(0, 180) as u8;
                    self.canvas.set_blend_mode(BlendMode::Blend);
                    self.canvas.set_draw_color(Color::RGBA(0, 0, 0, dim_alpha));
                    let _ = self
                        .canvas
                        .fill_rect(Rect::new(0, 0, self.win_size.0, self.win_size.1));
                }

                self.canvas.present();
                self.needs_draw = false;
            }

            let target_sleep = if is_animating {
                Duration::from_secs_f64(1.0 / (self.target_fps.max(15) as f64))
            } else if self.input.has_focus || self.input.mouse_in_window {
                Duration::from_millis(16)
            } else {
                Duration::from_millis(120)
            };
            let elapsed = now.elapsed();
            if elapsed < target_sleep {
                thread::sleep(target_sleep - elapsed);
            }
        }
    }
}

fn main() {
    setup_env_and_signals();

    if env::args().any(|a| a == "--dry-run") {
        dry_run();
        return;
    }

    let sdl = sdl2::init().expect("Failed to initialize SDL2");
    let _image = sdl2::image::init(InitFlag::PNG | InitFlag::JPG | InitFlag::WEBP)
        .expect("Failed to initialize SDL2_image");
    let ttf = sdl2::ttf::init().expect("Failed to initialize SDL2_ttf");

    let mut app = App::new(&sdl, &ttf).expect("Failed to initialize corpse-launcher App");
    app.run();
}
