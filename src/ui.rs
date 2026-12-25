use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;

use sdl2::image::LoadSurface;
use sdl2::pixels::Color;
use sdl2::rect::Rect;
use sdl2::render::{BlendMode, Canvas, Texture, TextureCreator};
use sdl2::surface::Surface;
use sdl2::ttf::{Font, Sdl2TtfContext};
use sdl2::video::{Window, WindowContext};

use crate::art::{self, ArtCache, OwnedTexture};
use crate::config::{self, ConfigVal};
use crate::game::{Game, Platform};
use crate::hidden;
use crate::igdb;
use crate::launcher::RunningInfo;
use crate::library::SortMode;

const REGULAR_FONTS: &[&str] = &[
    "/usr/share/fonts/TTF/Roboto-Regular.ttf",
    "/usr/share/fonts/noto/NotoSans-Regular.ttf",
    "/usr/share/fonts/liberation/LiberationSans-Regular.ttf",
    "/usr/share/fonts/TTF/DejaVuSans.ttf",
    "/usr/share/fonts/gnu-free/FreeSans.otf",
];

const BOLD_FONTS: &[&str] = &[
    "/usr/share/fonts/TTF/Roboto-Bold.ttf",
    "/usr/share/fonts/noto/NotoSans-Bold.ttf",
    "/usr/share/fonts/liberation/LiberationSans-Bold.ttf",
    "/usr/share/fonts/TTF/DejaVuSans-Bold.ttf",
    "/usr/share/fonts/gnu-free/FreeSansBold.otf",
];

fn resolve_font_path(candidates: &[&'static str]) -> &'static str {
    for &path in candidates {
        if Path::new(path).exists() {
            return path;
        }
    }
    for &path in REGULAR_FONTS {
        if Path::new(path).exists() {
            return path;
        }
    }
    panic!("No usable system TrueType/OpenType font found");
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct TextCacheKey {
    text: String,
    size: u16,
    bold: bool,
    r: u8,
    g: u8,
    b: u8,
}

pub struct FontCache<'ttf> {
    ttf: &'ttf Sdl2TtfContext,
    reg_path: &'static str,
    bold_path: &'static str,
    fonts: HashMap<(u16, bool), Font<'ttf, 'static>>,
    text_textures: HashMap<TextCacheKey, (OwnedTexture, u32, u32)>,
}

impl<'ttf> FontCache<'ttf> {
    pub fn new(ttf: &'ttf Sdl2TtfContext) -> Self {
        Self {
            ttf,
            reg_path: resolve_font_path(REGULAR_FONTS),
            bold_path: resolve_font_path(BOLD_FONTS),
            fonts: HashMap::new(),
            text_textures: HashMap::new(),
        }
    }

    pub fn get_font(&mut self, size: u16, bold: bool) -> &Font<'ttf, 'static> {
        let key = (size, bold);
        if !self.fonts.contains_key(&key) {
            let path = if bold { self.bold_path } else { self.reg_path };
            let font = self
                .ttf
                .load_font(path, size)
                .expect("Failed to load resolved system font");
            self.fonts.insert(key, font);
        }
        self.fonts.get(&key).unwrap()
    }

    pub fn height(&mut self, size: u16, bold: bool) -> i32 {
        self.get_font(size, bold).height()
    }

    pub fn size_of(&mut self, size: u16, bold: bool, text: &str) -> Result<(u32, u32), String> {
        self.get_font(size, bold)
            .size_of(text)
            .map_err(|e| e.to_string())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_text(
        &mut self,
        canvas: &mut Canvas<Window>,
        tc: &TextureCreator<WindowContext>,
        size: u16,
        bold: bool,
        text: &str,
        color: Color,
        x: i32,
        y: i32,
        center_x: bool,
    ) -> Option<(u32, u32)> {
        if text.is_empty() {
            return Some((0, self.height(size, bold).max(1) as u32));
        }

        if self.text_textures.len() > 768 {
            self.text_textures.clear();
        }

        let key = TextCacheKey {
            text: text.to_string(),
            size,
            bold,
            r: color.r,
            g: color.g,
            b: color.b,
        };

        if !self.text_textures.contains_key(&key) {
            let font = self.get_font(size, bold);
            let surf = font
                .render(text)
                .blended(Color::RGB(color.r, color.g, color.b))
                .ok()?;
            let w = surf.width();
            let h = surf.height();
            let mut tex = tc.create_texture_from_surface(&surf).ok()?;
            tex.set_blend_mode(BlendMode::Blend);
            self.text_textures
                .insert(key.clone(), (OwnedTexture(tex), w, h));
        }

        let (owned, w, h) = self.text_textures.get_mut(&key)?;
        owned.0.set_alpha_mod(color.a);
        let draw_x = if center_x { x - (*w as i32) / 2 } else { x };
        let _ = canvas.copy(&owned.0, None, Some(Rect::new(draw_x, y, *w, *h)));
        owned.0.set_alpha_mod(255);
        Some((*w, *h))
    }
}

// ---------------------------------------------------------------------------
// Easing & Tween
// ---------------------------------------------------------------------------

pub fn ease_out_cubic(t: f64) -> f64 {
    1.0 - (1.0 - t).powi(3)
}

pub fn lerp(current: f64, target: f64, speed: f64, dt: f64) -> f64 {
    if !config::get_bool("ui", "animations") {
        return target;
    }
    let diff = target - current;
    if diff.abs() < 0.5 {
        return target;
    }
    current + diff * (speed * dt).min(1.0)
}

#[derive(Clone, Debug)]
pub struct Tween {
    start: f64,
    end: f64,
    duration: f64,
    elapsed: f64,
    pub value: f64,
    pub done: bool,
}

impl Tween {
    pub fn new(start: f64, end: f64, duration: f64) -> Self {
        Self {
            start,
            end,
            duration: duration.max(0.001),
            elapsed: 0.0,
            value: start,
            done: false,
        }
    }

    pub fn update(&mut self, dt: f64) {
        if self.done {
            return;
        }
        if !config::get_bool("ui", "animations") {
            self.value = self.end;
            self.done = true;
            return;
        }
        self.elapsed += dt;
        let t = (self.elapsed / self.duration).min(1.0);
        self.value = self.start + (self.end - self.start) * ease_out_cubic(t);
        if t >= 1.0 {
            self.value = self.end;
            self.done = true;
        }
    }

    pub fn reset(&mut self, start: f64, end: f64, duration: Option<f64>) {
        self.start = start;
        self.end = end;
        if let Some(d) = duration {
            self.duration = d.max(0.001);
        }
        self.elapsed = 0.0;
        self.value = start;
        self.done = false;
    }
}

// ---------------------------------------------------------------------------
// Text & Drawing Helpers
// ---------------------------------------------------------------------------

pub fn truncate_ellipsis(text: &str, font: &Font, max_w: u32) -> String {
    if font.size_of(text).map(|(w, _)| w <= max_w).unwrap_or(true) {
        return text.to_string();
    }
    let mut chars: Vec<char> = text.chars().collect();
    while !chars.is_empty() {
        chars.pop();
        let candidate: String = chars.iter().collect::<String>().trim_end().to_string() + "...";
        if font
            .size_of(&candidate)
            .map(|(w, _)| w <= max_w)
            .unwrap_or(true)
        {
            return candidate;
        }
    }
    "...".to_string()
}

pub fn wrap_text(text: &str, font: &Font, max_w: u32) -> Vec<String> {
    let mut lines = Vec::new();
    let mut cur = String::new();
    for w in text.split_whitespace() {
        let test = if cur.is_empty() {
            w.to_string()
        } else {
            format!("{} {}", cur, w)
        };
        let fits = font.size_of(&test).map(|(tw, _)| tw <= max_w).unwrap_or(true);
        if fits {
            cur = test;
        } else {
            if !cur.is_empty() {
                lines.push(cur);
            }
            cur = w.to_string();
        }
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    lines
}

pub fn wrap_text_clamped(text: &str, font: &Font, max_w: u32, max_lines: usize) -> Vec<String> {
    if max_lines == 0 {
        return Vec::new();
    }
    let mut lines = wrap_text(text, font, max_w);
    if lines.len() > max_lines {
        lines.truncate(max_lines);
        if let Some(last) = lines.last_mut() {
            *last = truncate_ellipsis(&format!("{}...", last), font, max_w);
        }
    } else if let Some(last) = lines.last_mut() {
        *last = truncate_ellipsis(last, font, max_w);
    }
    lines
}

fn colour_for_platform(p: Platform) -> (u8, u8, u8) {
    match p {
        Platform::Steam => config::BADGE_STEAM,
        Platform::Lutris => config::BADGE_LUTRIS,
        Platform::Battlenet => config::BADGE_BN,
        Platform::Lichii => config::BADGE_LICHII,
        Platform::Recomp => config::BADGE_RECOMP,
        Platform::Gog => config::BADGE_GOG,
        Platform::Epic => config::BADGE_EPIC,
    }
}

// ---------------------------------------------------------------------------
// Filter Tabs
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilterTab {
    All,
    Favorites,
    Recent,
    Platform(Platform),
}

impl FilterTab {
    pub fn label(&self) -> &'static str {
        match self {
            FilterTab::All => "All",
            FilterTab::Favorites => "Favorites",
            FilterTab::Recent => "Recent",
            FilterTab::Platform(p) => p.display_label(),
        }
    }
}

pub fn build_filter_tabs(all_games: &[Game]) -> Vec<FilterTab> {
    let mut tabs = vec![FilterTab::All];
    if hidden::has_any_favorites() {
        tabs.push(FilterTab::Favorites);
    }
    if all_games.iter().any(|g| g.last_played > 0) {
        tabs.push(FilterTab::Recent);
    }
    let mut present: HashSet<Platform> = HashSet::new();
    for g in all_games {
        present.insert(g.platform);
    }
    for p in [
        Platform::Steam,
        Platform::Battlenet,
        Platform::Lutris,
        Platform::Lichii,
        Platform::Recomp,
        Platform::Gog,
        Platform::Epic,
    ] {
        if present.contains(&p) {
            tabs.push(FilterTab::Platform(p));
        }
    }
    tabs
}

// ---------------------------------------------------------------------------
// PS5 Controller Icon Cache
// ---------------------------------------------------------------------------

fn icon_dir() -> PathBuf {
    config::home_dir()
        .join("projects")
        .join("PS5 Button Icons and Controls")
        .join("Buttons Outline")
        .join("White")
        .join("256w")
}

fn icon_filename(name: &str) -> Option<&'static str> {
    match name {
        "cross" => Some("Cross.png"),
        "circle" => Some("Circle.png"),
        "triangle" => Some("Triangle.png"),
        "square" => Some("Square.png"),
        "l1" => Some("L1.png"),
        "r1" => Some("R1.png"),
        "l2" => Some("L2.png"),
        "r2" => Some("R2.png"),
        "options" => Some("Options.png"),
        "create" => Some("Create.png"),
        "touchpad" => Some("Touch Pad Press.png"),
        "dpad" => Some("D-Pad.png"),
        "dpad_up" => Some("D-Pad Up.png"),
        "dpad_down" => Some("D-Pad Down.png"),
        "dpad_left" => Some("D-Pad Left.png"),
        "dpad_right" => Some("D-Pad Right.png"),
        "lstick" => Some("Left Stick.png"),
        _ => None,
    }
}

pub struct IconCache {
    textures: HashMap<String, OwnedTexture>,
}

impl IconCache {
    pub fn new() -> Self {
        Self {
            textures: HashMap::new(),
        }
    }

    pub fn get(&mut self, tc: &TextureCreator<WindowContext>, name: &str) -> Option<&mut Texture> {
        if self.textures.contains_key(name) {
            return self.textures.get_mut(name).map(|t| &mut t.0);
        }
        let fname = icon_filename(name)?;
        let path = icon_dir().join(fname);
        if !path.exists() {
            return None;
        }
        let surf = Surface::from_file(&path).ok()?;
        let mut tex = tc.create_texture_from_surface(&surf).ok()?;
        tex.set_blend_mode(BlendMode::Blend);
        self.textures.insert(name.to_string(), OwnedTexture(tex));
        self.textures.get_mut(name).map(|t| &mut t.0)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_hint<'ttf>(
        &mut self,
        canvas: &mut Canvas<Window>,
        tc: &TextureCreator<WindowContext>,
        fonts: &mut FontCache<'ttf>,
        x: i32,
        y: i32,
        icon_name: &str,
        label: &str,
        font_pt: u16,
        font_bold: bool,
        icon_size: u32,
        colour: Color,
        gap: i32,
    ) -> i32 {
        let mut cx = x;
        let fh = fonts.height(font_pt, font_bold);
        if let Some(tex) = self.get(tc, icon_name) {
            let iy = y + (fh - icon_size as i32) / 2;
            tex.set_alpha_mod(colour.a);
            let _ = canvas.copy(tex, None, Some(Rect::new(cx, iy, icon_size, icon_size)));
            tex.set_alpha_mod(255);
            cx += icon_size as i32 + gap;
        }
        if let Ok((tw, th)) = fonts.size_of(font_pt, font_bold, label) {
            let ty = y + (fh - th as i32) / 2 + 1;
            let _ = fonts.draw_text(canvas, tc, font_pt, font_bold, label, colour, cx, ty, false);
            cx += tw as i32;
        }
        cx
    }
}

// ---------------------------------------------------------------------------
// Top Bar (Filters, Search, Sort, Hidden Indicator)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TopBarClick {
    None,
    Filter(FilterTab),
    CycleSort,
    ToggleHidden,
    FocusSearch,
    ClearSearch,
}

pub struct TopBar {
    pub rect: Rect,
    tab_rects: Vec<(Rect, FilterTab)>,
    sort_rect: Option<Rect>,
    hidden_rect: Option<Rect>,
    search_rect: Option<Rect>,
    clear_search_rect: Option<Rect>,
    hovered_idx: i32,
}

impl TopBar {
    pub const HEIGHT: u32 = 46;

    pub fn new(rect: Rect) -> Self {
        Self {
            rect,
            tab_rects: Vec::new(),
            sort_rect: None,
            hidden_rect: None,
            search_rect: None,
            clear_search_rect: None,
            hovered_idx: -1,
        }
    }

    pub fn resize(&mut self, rect: Rect) {
        self.rect = rect;
    }

    pub fn hover_at(&mut self, mx: i32, my: i32) -> bool {
        let mut idx = -1;
        for (i, (r, _)) in self.tab_rects.iter().enumerate() {
            if r.contains_point((mx, my)) {
                idx = i as i32;
                break;
            }
        }
        if idx == -1 && self.sort_rect.map(|r| r.contains_point((mx, my))).unwrap_or(false) {
            idx = 100;
        } else if idx == -1
            && self
                .hidden_rect
                .map(|r| r.contains_point((mx, my)))
                .unwrap_or(false)
        {
            idx = 101;
        } else if idx == -1
            && self
                .search_rect
                .map(|r| r.contains_point((mx, my)))
                .unwrap_or(false)
        {
            idx = 102;
        }
        if idx != self.hovered_idx {
            self.hovered_idx = idx;
            true
        } else {
            false
        }
    }

    pub fn handle_click(&self, mx: i32, my: i32) -> TopBarClick {
        if !self.rect.contains_point((mx, my)) {
            return TopBarClick::None;
        }
        if self
            .clear_search_rect
            .map(|r| r.contains_point((mx, my)))
            .unwrap_or(false)
        {
            return TopBarClick::ClearSearch;
        }
        if self
            .search_rect
            .map(|r| r.contains_point((mx, my)))
            .unwrap_or(false)
        {
            return TopBarClick::FocusSearch;
        }
        if self
            .sort_rect
            .map(|r| r.contains_point((mx, my)))
            .unwrap_or(false)
        {
            return TopBarClick::CycleSort;
        }
        if self
            .hidden_rect
            .map(|r| r.contains_point((mx, my)))
            .unwrap_or(false)
        {
            return TopBarClick::ToggleHidden;
        }
        for (r, tab) in &self.tab_rects {
            if r.contains_point((mx, my)) {
                return TopBarClick::Filter(*tab);
            }
        }
        TopBarClick::None
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw<'ttf>(
        &mut self,
        canvas: &mut Canvas<Window>,
        tc: &TextureCreator<WindowContext>,
        fonts: &mut FontCache<'ttf>,
        tabs: &[FilterTab],
        active_tab: FilterTab,
        sort_mode: SortMode,
        show_hidden: bool,
        search_active: bool,
        search_query: &str,
        visible_count: usize,
        mouse_pos: (i32, i32),
        shift_x: i32,
        shift_y: i32,
    ) {
        self.tab_rects.clear();
        self.sort_rect = None;
        self.hidden_rect = None;
        self.search_rect = None;
        self.clear_search_rect = None;

        let rx = self.rect.x() + shift_x;
        let ry = self.rect.y() + shift_y;
        let rw = self.rect.width() as i32;
        let rh = self.rect.height() as i32;

        canvas.set_blend_mode(BlendMode::Blend);
        canvas.set_draw_color(Color::RGB(config::BG.0, config::BG.1, config::BG.2));
        let _ = canvas.fill_rect(Rect::new(rx, ry, rw as u32, rh as u32));

        // Bottom hairline divider
        canvas.set_draw_color(Color::RGB(
            config::BORDER_BG.0,
            config::BORDER_BG.1,
            config::BORDER_BG.2,
        ));
        let _ = canvas.draw_line((rx + 14, ry + rh - 1), (rx + rw - 14, ry + rh - 1));

        let pill_pt: u16 = 13;
        let pill_h = 28i32;
        let pill_y = ry + (rh - pill_h) / 2;
        let (mx, my) = mouse_pos;

        // Right-anchored controls first so we know max x for left filter tabs
        let mut right_x = rx + rw - 16;

        // Search box
        let search_w = if rw > 1200 { 240 } else { 180 };
        right_x -= search_w;
        let srect = Rect::new(right_x, pill_y, search_w as u32, pill_h as u32);
        self.search_rect = Some(srect);

        let s_hovered = srect.contains_point((mx, my));
        let bg_c = if search_active || s_hovered {
            config::BG_ELEVATED
        } else {
            config::BG_CARD
        };
        canvas.set_draw_color(Color::RGB(bg_c.0, bg_c.1, bg_c.2));
        let _ = canvas.fill_rect(srect);

        canvas.set_draw_color(Color::RGB(
            config::BORDER_BG.0,
            config::BORDER_BG.1,
            config::BORDER_BG.2,
        ));
        let _ = canvas.draw_rect(srect);

        let fh = fonts.height(pill_pt, false);
        let text_y = pill_y + (pill_h - fh) / 2;

        let search_display = if search_query.is_empty() {
            if search_active {
                "Type to filter...".to_string()
            } else {
                format!("/  Search ({})", visible_count)
            }
        } else if search_active {
            format!("{}|", search_query)
        } else {
            search_query.to_string()
        };
        let search_max_w = (search_w - 30).max(40) as u32;
        let trimmed_search = {
            let f = fonts.get_font(pill_pt, false);
            truncate_ellipsis(&search_display, f, search_max_w)
        };
        let s_col = if search_query.is_empty() && !search_active {
            config::GREY_DIM
        } else {
            config::WHITE
        };
        let _ = fonts.draw_text(
            canvas,
            tc,
            pill_pt,
            false,
            &trimmed_search,
            Color::RGB(s_col.0, s_col.1, s_col.2),
            right_x + 10,
            text_y,
            false,
        );

        if !search_query.is_empty() {
            let crect = Rect::new(right_x + search_w - 24, pill_y + 2, 22, (pill_h - 4) as u32);
            self.clear_search_rect = Some(crect);
            let c_col = if crect.contains_point((mx, my)) {
                config::CYAN
            } else {
                config::GREY
            };
            let _ = fonts.draw_text(
                canvas,
                tc,
                pill_pt,
                true,
                "x",
                Color::RGB(c_col.0, c_col.1, c_col.2),
                crect.x() + 11,
                text_y,
                true,
            );
        }

        right_x -= 10;

        // Sort pill
        let sort_lbl = format!("Sort: {}", sort_mode.display_label());
        let sort_tw = fonts
            .size_of(pill_pt, true, &sort_lbl)
            .map(|(w, _)| w as i32)
            .unwrap_or(90);
        let sort_w = sort_tw + 20;
        right_x -= sort_w;
        let sort_rect = Rect::new(right_x, pill_y, sort_w as u32, pill_h as u32);
        self.sort_rect = Some(sort_rect);
        let sort_hov = sort_rect.contains_point((mx, my));
        canvas.set_draw_color(Color::RGB(
            if sort_hov {
                config::BG_ELEVATED.0
            } else {
                config::BG_CARD.0
            },
            if sort_hov {
                config::BG_ELEVATED.1
            } else {
                config::BG_CARD.1
            },
            if sort_hov {
                config::BG_ELEVATED.2
            } else {
                config::BG_CARD.2
            },
        ));
        let _ = canvas.fill_rect(sort_rect);
        canvas.set_draw_color(Color::RGB(
            config::BORDER_BG.0,
            config::BORDER_BG.1,
            config::BORDER_BG.2,
        ));
        let _ = canvas.draw_rect(sort_rect);
        let stc = if sort_hov {
            config::CYAN
        } else {
            config::GREY
        };
        let _ = fonts.draw_text(
            canvas,
            tc,
            pill_pt,
            true,
            &sort_lbl,
            Color::RGB(stc.0, stc.1, stc.2),
            right_x + 10,
            text_y,
            false,
        );

        right_x -= 10;

        // Persistent HIDDEN VIEW pill when viewing hidden games
        if show_hidden {
            let h_lbl = "HIDDEN VIEW";
            let h_tw = fonts
                .size_of(pill_pt, true, h_lbl)
                .map(|(w, _)| w as i32)
                .unwrap_or(92);
            let h_w = h_tw + 20;
            right_x -= h_w;
            let h_rect = Rect::new(right_x, pill_y, h_w as u32, pill_h as u32);
            self.hidden_rect = Some(h_rect);
            canvas.set_draw_color(Color::RGBA(
                config::MAGENTA.0,
                config::MAGENTA.1,
                config::MAGENTA.2,
                38,
            ));
            let _ = canvas.fill_rect(h_rect);
            canvas.set_draw_color(Color::RGB(
                config::BORDER_BG.0,
                config::BORDER_BG.1,
                config::BORDER_BG.2,
            ));
            let _ = canvas.draw_rect(h_rect);
            let _ = fonts.draw_text(
                canvas,
                tc,
                pill_pt,
                true,
                h_lbl,
                Color::RGB(config::MAGENTA.0, config::MAGENTA.1, config::MAGENTA.2),
                right_x + 10,
                text_y,
                false,
            );
            right_x -= 10;
        }

        // Left-aligned filter tabs
        let mut x = rx + 16;
        for &tab in tabs {
            let lbl = tab.label();
            let tw = fonts
                .size_of(pill_pt, true, lbl)
                .map(|(w, _)| w as i32)
                .unwrap_or(48);
            let pw = tw + 22;
            if x + pw > right_x - 8 {
                break;
            }
            let r = Rect::new(x, pill_y, pw as u32, pill_h as u32);
            let active = tab == active_tab;
            let hovered = r.contains_point((mx, my));

            if active {
                canvas.set_draw_color(Color::RGBA(config::CYAN.0, config::CYAN.1, config::CYAN.2, 28));
                let _ = canvas.fill_rect(r);
                canvas.set_draw_color(Color::RGB(
                    config::BORDER_BG.0,
                    config::BORDER_BG.1,
                    config::BORDER_BG.2,
                ));
                let _ = canvas.draw_rect(r);
            } else if hovered {
                canvas.set_draw_color(Color::RGB(
                    config::BG_ELEVATED.0,
                    config::BG_ELEVATED.1,
                    config::BG_ELEVATED.2,
                ));
                let _ = canvas.fill_rect(r);
                canvas.set_draw_color(Color::RGB(
                    config::BORDER_BG.0,
                    config::BORDER_BG.1,
                    config::BORDER_BG.2,
                ));
                let _ = canvas.draw_rect(r);
            } else {
                canvas.set_draw_color(Color::RGB(
                    config::BG_CARD.0,
                    config::BG_CARD.1,
                    config::BG_CARD.2,
                ));
                let _ = canvas.fill_rect(r);
                canvas.set_draw_color(Color::RGB(
                    config::BORDER_BG.0,
                    config::BORDER_BG.1,
                    config::BORDER_BG.2,
                ));
                let _ = canvas.draw_rect(r);
            }

            let tc_col = if active {
                config::CYAN
            } else if hovered {
                config::WHITE
            } else {
                config::GREY
            };
            let _ = fonts.draw_text(
                canvas,
                tc,
                pill_pt,
                active,
                lbl,
                Color::RGB(tc_col.0, tc_col.1, tc_col.2),
                x + 11,
                text_y,
                false,
            );
            self.tab_rects.push((r, tab));
            x += pw + 8;
        }
    }
}

// ---------------------------------------------------------------------------
// Bottom Prompt Bar (Context-Sensitive PS5 / Keyboard Hints)
// ---------------------------------------------------------------------------

pub struct FooterBar {
    pub rect: Rect,
}

impl FooterBar {
    pub const HEIGHT: u32 = 34;

    pub fn new(rect: Rect) -> Self {
        Self { rect }
    }

    pub fn resize(&mut self, rect: Rect) {
        self.rect = rect;
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw<'ttf>(
        &self,
        canvas: &mut Canvas<Window>,
        tc: &TextureCreator<WindowContext>,
        fonts: &mut FontCache<'ttf>,
        icons: &mut IconCache,
        gamepad_mode: bool,
        search_active: bool,
        selected_is_running: bool,
        shift_x: i32,
        shift_y: i32,
    ) {
        let rx = self.rect.x() + shift_x;
        let ry = self.rect.y() + shift_y;
        let rw = self.rect.width() as i32;
        let rh = self.rect.height() as i32;

        canvas.set_blend_mode(BlendMode::Blend);
        canvas.set_draw_color(Color::RGB(config::BG.0, config::BG.1, config::BG.2));
        let _ = canvas.fill_rect(Rect::new(rx, ry, rw as u32, rh as u32));

        canvas.set_draw_color(Color::RGB(
            config::BORDER_BG.0,
            config::BORDER_BG.1,
            config::BORDER_BG.2,
        ));
        let _ = canvas.draw_line((rx + 14, ry), (rx + rw - 14, ry));

        let pt: u16 = 12;
        let fh = fonts.height(pt, false);
        let ty = ry + (rh - fh) / 2;
        let mut cx = rx + 18;
        let max_x = rx + rw - 18;

        let launch_lbl = if selected_is_running {
            "Focus"
        } else {
            "Launch"
        };

        if search_active {
            let items = [
                ("Type", "Filter"),
                ("Enter", "Select"),
                ("Esc", "Clear search"),
            ];
            for (k, v) in items {
                cx = Self::draw_kb_pill(canvas, tc, fonts, cx, ty, pt, k, v, max_x);
                if cx >= max_x {
                    break;
                }
            }
            return;
        }

        if gamepad_mode {
            let items = [
                ("cross", launch_lbl),
                ("triangle", "Details"),
                ("square", "Hide"),
                ("l1", "Filter"),
                ("r1", ""),
                ("l2", "Page"),
                ("create", "Hidden"),
                ("options", "Refresh"),
                ("touchpad", "Help"),
            ];
            for (ic, lbl) in items {
                if cx + 64 > max_x {
                    break;
                }
                if lbl.is_empty() {
                    if let Some(tex) = icons.get(tc, ic) {
                        let iy = ty + (fh - 16) / 2;
                        tex.set_alpha_mod(230);
                        let _ = canvas.copy(tex, None, Some(Rect::new(cx - 10, iy, 16, 16)));
                        tex.set_alpha_mod(255);
                        cx += 18;
                    }
                    continue;
                }
                cx = icons.draw_hint(
                    canvas,
                    tc,
                    fonts,
                    cx,
                    ty,
                    ic,
                    lbl,
                    pt,
                    false,
                    16,
                    Color::RGB(config::GREY.0, config::GREY.1, config::GREY.2),
                    6,
                );
                cx += 18;
            }
        } else {
            let items = [
                ("Enter", launch_lbl),
                ("I", "Details"),
                ("B", "Favorite"),
                ("H", "Hide"),
                ("[ / ]", "Filter"),
                ("O", "Sort"),
                ("/", "Search"),
                ("Tab", "Hidden"),
                ("F1", "Help"),
            ];
            for (k, v) in items {
                cx = Self::draw_kb_pill(canvas, tc, fonts, cx, ty, pt, k, v, max_x);
                if cx >= max_x {
                    break;
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_kb_pill<'ttf>(
        canvas: &mut Canvas<Window>,
        tc: &TextureCreator<WindowContext>,
        fonts: &mut FontCache<'ttf>,
        x: i32,
        y: i32,
        pt: u16,
        key: &str,
        label: &str,
        max_x: i32,
    ) -> i32 {
        let kw = fonts
            .size_of(pt, true, key)
            .map(|(w, _)| w as i32)
            .unwrap_or(20);
        let lw = fonts
            .size_of(pt, false, label)
            .map(|(w, _)| w as i32)
            .unwrap_or(40);
        let pill_w = kw + 10;
        let total = pill_w + 6 + lw + 16;
        if x + total > max_x {
            return max_x;
        }
        let fh = fonts.height(pt, false);
        let prect = Rect::new(x, y - 2, pill_w as u32, (fh + 4) as u32);
        canvas.set_draw_color(Color::RGB(
            config::BG_ELEVATED.0,
            config::BG_ELEVATED.1,
            config::BG_ELEVATED.2,
        ));
        let _ = canvas.fill_rect(prect);
        canvas.set_draw_color(Color::RGB(
            config::BORDER_BG.0,
            config::BORDER_BG.1,
            config::BORDER_BG.2,
        ));
        let _ = canvas.draw_rect(prect);

        let _ = fonts.draw_text(
            canvas,
            tc,
            pt,
            true,
            key,
            Color::RGB(config::CYAN.0, config::CYAN.1, config::CYAN.2),
            x + 5,
            y,
            false,
        );
        let _ = fonts.draw_text(
            canvas,
            tc,
            pt,
            false,
            label,
            Color::RGB(config::GREY.0, config::GREY.1, config::GREY.2),
            x + pill_w + 6,
            y,
            false,
        );
        x + total
    }
}

// ---------------------------------------------------------------------------
// Grid
// ---------------------------------------------------------------------------

pub struct Grid {
    pub games: Vec<Game>,
    pub rect: Rect,
    pub selected: usize,
    pub scroll_y: f64,
    pub target_y: f64,
    pub dirty: bool,
    pub sel_scale_tw: Tween,
    anim_speed: f64,
}

impl Grid {
    const TARGET_CARD_W: i32 = 190;
    const MIN_COLS: i32 = 2;
    const MAX_COLS: i32 = 8;

    pub fn new(games: Vec<Game>, rect: Rect) -> Self {
        let mut tw = Tween::new(1.06, 1.06, 0.12);
        tw.done = true;
        Self {
            games,
            rect,
            selected: 0,
            scroll_y: 0.0,
            target_y: 0.0,
            dirty: true,
            sel_scale_tw: tw,
            anim_speed: config::get_float("ui", "animation_speed").max(8.0),
        }
    }

    pub fn gap(&self) -> i32 {
        config::grid_gap()
    }

    pub fn cols(&self) -> i32 {
        let gap = self.gap();
        let avail = (self.rect.width() as i32) - gap;
        let c = avail / (Self::TARGET_CARD_W + gap);
        c.clamp(Self::MIN_COLS, Self::MAX_COLS)
    }

    pub fn card_w(&self) -> i32 {
        let cols = self.cols();
        let gap = self.gap();
        let avail = (self.rect.width() as i32) - gap * (cols + 1);
        (avail / cols).max(80)
    }

    pub fn card_h(&self) -> i32 {
        self.card_w() * 900 / 600
    }

    pub fn rows(&self) -> i32 {
        let cols = self.cols();
        let total = self.games.len() as i32;
        ((total + cols - 1) / cols).max(1)
    }

    pub fn total_height(&self) -> i32 {
        let gap = self.gap();
        self.rows() * (self.card_h() + gap) + gap
    }

    fn h_offset(&self) -> i32 {
        let cols = self.cols();
        let gap = self.gap();
        let used = cols * self.card_w() + (cols + 1) * gap;
        (((self.rect.width() as i32) - used) / 2).max(0)
    }

    fn v_offset(&self) -> i32 {
        let th = self.total_height();
        let rh = self.rect.height() as i32;
        if th < rh {
            ((rh - th) / 2).max(0)
        } else {
            0
        }
    }

    fn row_offset(&self, row: i32) -> i32 {
        let total = self.games.len() as i32;
        if total <= 0 {
            return 0;
        }
        let cols = self.cols();
        let last_row = (total - 1) / cols;
        let rem = total % cols;
        if row == last_row && rem != 0 {
            ((cols - rem) * (self.card_w() + self.gap())) / 2
        } else {
            0
        }
    }

    fn card_rect(&self, index: usize) -> Rect {
        let cols = self.cols();
        let gap = self.gap();
        let cw = self.card_w();
        let ch = self.card_h();
        let idx = index as i32;
        let row = idx / cols;
        let col = idx % cols;
        let x = self.rect.x() + self.h_offset() + gap + self.row_offset(row) + col * (cw + gap);
        let y = self.v_offset() + gap + row * (ch + gap);
        Rect::new(x, y, cw as u32, ch as u32)
    }

    pub fn select_index(&mut self, idx: usize) {
        if idx < self.games.len() && idx != self.selected {
            self.selected = idx;
            self.sel_scale_tw.reset(1.0, 1.06, Some(0.12));
            self.ensure_visible();
            self.dirty = true;
        }
    }

    pub fn move_sel(&mut self, dx: i32, dy: i32) {
        let total = self.games.len() as i32;
        if total <= 0 {
            return;
        }
        let cols = self.cols();
        let sel = self.selected as i32;
        let cur_row = sel / cols;

        let new_idx = if dx != 0 {
            let row_start = cur_row * cols;
            let row_end = total.min(row_start + cols);
            let row_len = (row_end - row_start).max(1);
            let col_in_row = sel - row_start;
            let new_col = (col_in_row + dx).rem_euclid(row_len);
            row_start + new_col
        } else if dy != 0 {
            // Match visually closest X-center on target row so centered partial rows never jump diagonally
            let num_rows = self.rows();
            let target_row = (cur_row + dy).rem_euclid(num_rows);
            let row_start = target_row * cols;
            let row_end = total.min(row_start + cols);
            let cur_r = self.card_rect(self.selected);
            let cur_cx = cur_r.x() + (cur_r.width() as i32) / 2;

            let mut best = row_start;
            let mut best_dist = i32::MAX;
            for cand in row_start..row_end {
                let cr = self.card_rect(cand as usize);
                let cx = cr.x() + (cr.width() as i32) / 2;
                let dist = (cx - cur_cx).abs();
                if dist < best_dist {
                    best_dist = dist;
                    best = cand;
                }
            }
            best
        } else {
            sel
        };

        if new_idx as usize != self.selected {
            self.selected = new_idx as usize;
            self.sel_scale_tw.reset(1.0, 1.06, Some(0.12));
            self.ensure_visible();
            self.dirty = true;
        }
    }

    pub fn jump_home(&mut self) {
        if !self.games.is_empty() {
            self.select_index(0);
        }
    }

    pub fn jump_end(&mut self) {
        if !self.games.is_empty() {
            self.select_index(self.games.len() - 1);
        }
    }

    pub fn page(&mut self, direction: i32) {
        if self.games.is_empty() {
            return;
        }
        let old = self.selected;
        let visible_rows = ((self.rect.height() as i32) / (self.card_h() + self.gap())).max(1);
        let target = (self.selected as i32 + direction * self.cols() * visible_rows)
            .clamp(0, self.games.len() as i32 - 1);
        self.selected = target as usize;
        if self.selected != old {
            self.sel_scale_tw.reset(1.0, 1.06, Some(0.12));
            self.ensure_visible();
            self.dirty = true;
        }
    }

    pub fn scroll_wheel(&mut self, direction: i32) {
        let step = (config::get_int("ui", "scroll_speed").clamp(2, 24) * 12) as f64;
        self.scroll_by((direction as f64) * step);
    }

    pub fn scroll_by(&mut self, amount: f64) {
        self.target_y += amount;
        let max_scroll = ((self.total_height() - self.rect.height() as i32).max(0)) as f64;
        self.target_y = self.target_y.clamp(0.0, max_scroll);
        self.dirty = true;
    }

    pub fn hover_at(&self, mx: i32, my: i32) -> Option<usize> {
        if !self.rect.contains_point((mx, my)) {
            return None;
        }
        let total = self.games.len() as i32;
        if total == 0 {
            return None;
        }
        let gap = self.gap();
        let cols = self.cols();
        let col_w = self.card_w() + gap;
        let row_h = self.card_h() + gap;

        let rel_y = my - self.rect.y() - self.v_offset() - gap + (self.scroll_y as i32);
        if rel_y < 0 {
            return None;
        }
        let row = rel_y / row_h;
        if row < 0 || row >= self.rows() {
            return None;
        }

        let row_off = self.row_offset(row);
        let rel_x = mx - self.rect.x() - self.h_offset() - gap - row_off;
        if rel_x < 0 {
            return None;
        }
        let col = rel_x / col_w;

        let last_row = (total - 1) / cols;
        let rem = total % cols;
        let max_col = if row == last_row && rem != 0 { rem } else { cols };
        if col < 0 || col >= max_col {
            return None;
        }

        let idx = (row * cols + col) as usize;
        if idx >= self.games.len() {
            return None;
        }

        let mut cr = self.card_rect(idx);
        let sy = cr.y() - (self.scroll_y as i32) + self.rect.y();
        cr.set_y(sy);
        if cr.contains_point((mx, my)) {
            Some(idx)
        } else {
            None
        }
    }

    fn ensure_visible(&mut self) {
        if self.games.is_empty() {
            self.target_y = 0.0;
            return;
        }
        let r = self.card_rect(self.selected);
        let gap = self.gap() as f64;
        let ry = r.y() as f64;
        let ch = self.card_h() as f64;
        let rh = self.rect.height() as f64;

        if ry - self.target_y < gap {
            self.target_y = ry - gap;
        }
        if ry + ch - self.target_y > rh - gap {
            self.target_y = ry + ch - rh + gap;
        }
        let max_scroll = ((self.total_height() - self.rect.height() as i32).max(0)) as f64;
        self.target_y = self.target_y.clamp(0.0, max_scroll);
    }

    pub fn set_games(&mut self, games: Vec<Game>) {
        let prev_slug = self.games.get(self.selected).map(|g| g.slug.clone());

        self.games = games;
        let mut new_idx = 0;
        if let Some(slug) = prev_slug {
            if let Some(pos) = self.games.iter().position(|g| g.slug == slug) {
                new_idx = pos;
            }
        }
        if self.games.is_empty() {
            self.selected = 0;
        } else {
            self.selected = new_idx.min(self.games.len() - 1);
        }
        self.ensure_visible();
        self.dirty = true;
    }

    pub fn resize(&mut self, rect: Rect) {
        self.rect = rect;
        self.ensure_visible();
        self.dirty = true;
    }

    pub fn selected_game(&self) -> Option<&Game> {
        self.games.get(self.selected)
    }

    pub fn update(&mut self, dt: f64) -> bool {
        let old_scroll = self.scroll_y;
        self.scroll_y = lerp(self.scroll_y, self.target_y, self.anim_speed, dt);
        if (self.scroll_y - old_scroll).abs() > 0.5 {
            self.dirty = true;
        }
        let old_scale = self.sel_scale_tw.value;
        self.sel_scale_tw.update(dt);
        if (self.sel_scale_tw.value - old_scale).abs() > 0.0005 {
            self.dirty = true;
        }
        self.dirty
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw<'ttf>(
        &mut self,
        canvas: &mut Canvas<Window>,
        tc: &TextureCreator<WindowContext>,
        fonts: &mut FontCache<'ttf>,
        art_cache: &mut ArtCache,
        running_games: &HashMap<String, RunningInfo>,
        launching_slug: Option<&str>,
        empty_message: &str,
        shift_x: i32,
        shift_y: i32,
    ) {
        if self.games.is_empty() {
            let _ = fonts.draw_text(
                canvas,
                tc,
                22,
                false,
                empty_message,
                Color::RGB(config::GREY.0, config::GREY.1, config::GREY.2),
                self.rect.x() + (self.rect.width() as i32) / 2 + shift_x,
                self.rect.y() + (self.rect.height() as i32) / 2 - 12 + shift_y,
                true,
            );
            self.dirty = false;
            return;
        }

        let cw = self.card_w();
        let ch = self.card_h();
        let scroll = self.scroll_y as i32;

        let title_pt = (cw / 14).max(11) as u16;
        let badge_pt = (cw / 18).max(10) as u16;

        let clip = Rect::new(
            self.rect.x() + 1 + shift_x,
            self.rect.y() + 1 + shift_y,
            (self.rect.width() as i32 - 2).max(1) as u32,
            (self.rect.height() as i32 - 2).max(1) as u32,
        );
        canvas.set_clip_rect(Some(clip));

        let view_top = self.rect.y() + shift_y;
        let view_bottom = view_top + (self.rect.height() as i32);

        // Pass 1: draw visible unselected cards
        for (idx, game) in self.games.iter().enumerate() {
            if idx == self.selected {
                continue;
            }
            let local = self.card_rect(idx);
            let sx = local.x() + shift_x;
            let sy = local.y() - scroll + self.rect.y() + shift_y;

            if sy + ch < view_top {
                continue;
            }
            if sy > view_bottom {
                break;
            }

            Self::draw_card(
                canvas,
                tc,
                fonts,
                title_pt,
                badge_pt,
                art_cache,
                game,
                Rect::new(sx, sy, cw as u32, ch as u32),
                false,
                1.0,
                running_games.contains_key(&game.slug),
                hidden::is_favorite(&game.slug),
                launching_slug == Some(game.slug.as_str()),
            );
        }

        // Pass 2: draw selected card on top so its zoom and glow are never overlapped
        if let Some(sel_game) = self.games.get(self.selected) {
            let local = self.card_rect(self.selected);
            let sx = local.x() + shift_x;
            let sy = local.y() - scroll + self.rect.y() + shift_y;
            if sy + ch >= view_top && sy <= view_bottom {
                let scale = self.sel_scale_tw.value.clamp(1.0, 1.06);
                Self::draw_card(
                    canvas,
                    tc,
                    fonts,
                    title_pt,
                    badge_pt,
                    art_cache,
                    sel_game,
                    Rect::new(sx, sy, cw as u32, ch as u32),
                    true,
                    scale,
                    running_games.contains_key(&sel_game.slug),
                    hidden::is_favorite(&sel_game.slug),
                    launching_slug == Some(sel_game.slug.as_str()),
                );
            }
        }

        canvas.set_clip_rect(None);
        self.dirty = false;
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_card<'ttf>(
        canvas: &mut Canvas<Window>,
        tc: &TextureCreator<WindowContext>,
        fonts: &mut FontCache<'ttf>,
        title_pt: u16,
        badge_pt: u16,
        art_cache: &mut ArtCache,
        game: &Game,
        rect: Rect,
        selected: bool,
        scale: f64,
        is_running: bool,
        is_favorite: bool,
        is_launching: bool,
    ) {
        let cw = rect.width() as i32;
        let ch = rect.height() as i32;
        canvas.set_blend_mode(BlendMode::Blend);

        let (draw_rect, padding) = if selected {
            let nw = ((cw as f64) * scale) as i32;
            let nh = ((ch as f64) * scale) as i32;
            let dr = Rect::new(
                rect.x() - (nw - cw) / 2,
                rect.y() - (nh - ch) / 2,
                nw as u32,
                nh as u32,
            );

            // Outer glow (green when running, violet otherwise)
            let glow = if is_running {
                config::GREEN
            } else {
                config::VIOLET_DARK
            };
            for i in [10, 7, 4, 2] {
                let gr = Rect::new(
                    dr.x() - i / 2,
                    dr.y() - i / 2,
                    (dr.width() as i32 + i) as u32,
                    (dr.height() as i32 + i) as u32,
                );
                let alpha = (48.0 * (1.0 - (i as f32) / 12.0)) as u8;
                canvas.set_draw_color(Color::RGBA(glow.0, glow.1, glow.2, alpha));
                let _ = canvas.fill_rect(gr);
            }
            (dr, (nw / 28).max(4))
        } else {
            (rect, (cw / 28).max(4))
        };

        // Card container background (pure black — never lighter than cover art)
        canvas.set_draw_color(Color::RGB(config::BG.0, config::BG.1, config::BG.2));
        let _ = canvas.fill_rect(draw_rect);

        let art_rect = Rect::new(
            draw_rect.x() + padding,
            draw_rect.y() + padding,
            (draw_rect.width() as i32 - padding * 2).max(1) as u32,
            (draw_rect.height() as i32 - padding * 2).max(1) as u32,
        );

        if let Some((tex, tw, th)) = art_cache.get_or_load_texture(tc, game) {
            tex.set_alpha_mod(255);
            let src = art::aspect_fill_src_rect(tw, th, art_rect.width(), art_rect.height());
            let _ = canvas.copy(tex, Some(src), Some(art_rect));
        } else {
            art::draw_placeholder(canvas, tc, fonts, title_pt, badge_pt, game, art_rect, 255);
        }

        // Subtle dim on unselected cards
        if !selected {
            canvas.set_draw_color(Color::RGBA(0, 0, 0, 82));
            let _ = canvas.fill_rect(draw_rect);
        }

        // Running pill (top-left)
        if is_running {
            let lbl = "RUNNING";
            if let Ok((tw, th)) = fonts.size_of(10, true, lbl) {
                let pr = Rect::new(art_rect.x() + 6, art_rect.y() + 6, tw + 12, th + 6);
                canvas.set_draw_color(Color::RGBA(0, 0, 0, 215));
                let _ = canvas.fill_rect(pr);
                canvas.set_draw_color(Color::RGB(
                    config::BORDER_BG.0,
                    config::BORDER_BG.1,
                    config::BORDER_BG.2,
                ));
                let _ = canvas.draw_rect(pr);
                let _ = fonts.draw_text(
                    canvas,
                    tc,
                    10,
                    true,
                    lbl,
                    Color::RGB(config::GREEN.0, config::GREEN.1, config::GREEN.2),
                    pr.x() + 6,
                    pr.y() + 3,
                    false,
                );
            }
        }

        // Favorite badge (top-right)
        if is_favorite {
            let lbl = "FAV";
            if let Ok((tw, th)) = fonts.size_of(10, true, lbl) {
                let pw = tw + 10;
                let pr = Rect::new(
                    art_rect.x() + art_rect.width() as i32 - pw as i32 - 6,
                    art_rect.y() + 6,
                    pw,
                    th + 6,
                );
                canvas.set_draw_color(Color::RGBA(0, 0, 0, 215));
                let _ = canvas.fill_rect(pr);
                canvas.set_draw_color(Color::RGB(
                    config::BORDER_BG.0,
                    config::BORDER_BG.1,
                    config::BORDER_BG.2,
                ));
                let _ = canvas.draw_rect(pr);
                let _ = fonts.draw_text(
                    canvas,
                    tc,
                    10,
                    true,
                    lbl,
                    Color::RGB(config::GOLD.0, config::GOLD.1, config::GOLD.2),
                    pr.x() + 5,
                    pr.y() + 3,
                    false,
                );
            }
        }

        // Launching pill (bottom banner)
        if is_launching {
            let lbl = "LAUNCHING...";
            let bh = 26u32;
            let br = Rect::new(
                art_rect.x(),
                art_rect.y() + art_rect.height() as i32 - bh as i32,
                art_rect.width(),
                bh,
            );
            canvas.set_draw_color(Color::RGBA(0, 0, 0, 225));
            let _ = canvas.fill_rect(br);
            let _ = fonts.draw_text(
                canvas,
                tc,
                11,
                true,
                lbl,
                Color::RGB(config::CYAN.0, config::CYAN.1, config::CYAN.2),
                br.x() + (br.width() as i32) / 2,
                br.y() + 6,
                true,
            );
        }

        // Pure black border
        canvas.set_draw_color(Color::RGB(
            config::BORDER_BG.0,
            config::BORDER_BG.1,
            config::BORDER_BG.2,
        ));
        let _ = canvas.draw_rect(draw_rect);
    }
}

// ---------------------------------------------------------------------------
// Sidebar
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SidebarClick {
    None,
    Link,
    LaunchOrFocus,
    Details,
    Help,
}

pub struct Sidebar {
    pub rect: Rect,
    game: Option<Game>,
    prev_game: Option<Game>,
    pub alpha_tw: Tween,
    alpha: f64,
    clicked_url: Option<String>,
    hovered_url: Option<String>,
    click_timer: f64,
    link_rects: Vec<(Rect, String)>,
    play_btn_rect: Option<Rect>,
    details_btn_rect: Option<Rect>,
    help_btn_rect: Option<Rect>,
    hovered_btn: u8,
}

impl Sidebar {
    pub fn new(rect: Rect) -> Self {
        Self {
            rect,
            game: None,
            prev_game: None,
            alpha_tw: Tween::new(0.0, 255.0, 0.20),
            alpha: 255.0,
            clicked_url: None,
            hovered_url: None,
            click_timer: 0.0,
            link_rects: Vec::new(),
            play_btn_rect: None,
            details_btn_rect: None,
            help_btn_rect: None,
            hovered_btn: 0,
        }
    }

    pub fn set_game(&mut self, game: Option<Game>) {
        let same = match (&self.game, &game) {
            (Some(a), Some(b)) => a.slug == b.slug,
            (None, None) => true,
            _ => false,
        };
        if same {
            self.game = game;
            return;
        }
        if self.game.is_some() {
            self.prev_game = self.game.take();
        }
        self.game = game;
        self.alpha_tw.reset(0.0, 255.0, Some(0.18));
    }

    pub fn resize(&mut self, rect: Rect) {
        self.rect = rect;
    }

    pub fn update(&mut self, dt: f64) -> bool {
        let prev_alpha = self.alpha;
        self.alpha_tw.update(dt);
        self.alpha = self.alpha_tw.value;

        let mut changed = (self.alpha - prev_alpha).abs() > 0.5;
        if self.click_timer > 0.0 {
            self.click_timer = (self.click_timer - dt).max(0.0);
            changed = true;
            if self.click_timer <= 0.0 {
                self.clicked_url = None;
            }
        }
        changed
    }

    pub fn hover_at(&mut self, mx: i32, my: i32) -> bool {
        let new_hover = self
            .link_rects
            .iter()
            .find(|(r, _)| r.contains_point((mx, my)))
            .map(|(_, u)| u.clone());
        let new_btn = if self
            .play_btn_rect
            .map(|r| r.contains_point((mx, my)))
            .unwrap_or(false)
        {
            1
        } else if self
            .details_btn_rect
            .map(|r| r.contains_point((mx, my)))
            .unwrap_or(false)
        {
            2
        } else if self
            .help_btn_rect
            .map(|r| r.contains_point((mx, my)))
            .unwrap_or(false)
        {
            3
        } else {
            0
        };

        let changed = new_hover != self.hovered_url || new_btn != self.hovered_btn;
        self.hovered_url = new_hover;
        self.hovered_btn = new_btn;
        changed
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw<'ttf>(
        &mut self,
        canvas: &mut Canvas<Window>,
        tc: &TextureCreator<WindowContext>,
        fonts: &mut FontCache<'ttf>,
        art_cache: &mut ArtCache,
        running_games: &HashMap<String, RunningInfo>,
        mouse_pos: (i32, i32),
        shift_x: i32,
        shift_y: i32,
    ) {
        self.link_rects.clear();
        self.play_btn_rect = None;
        self.details_btn_rect = None;
        self.help_btn_rect = None;

        let w = (self.rect.width() as i32).max(1);
        let h = self.rect.height() as i32;
        let rx = self.rect.x() + shift_x;
        let ry = self.rect.y() + shift_y;

        canvas.set_blend_mode(BlendMode::Blend);

        // Solid panel background (never flashes black during cross-fades!)
        canvas.set_draw_color(Color::RGB(
            config::BG_PANEL.0,
            config::BG_PANEL.1,
            config::BG_PANEL.2,
        ));
        let _ = canvas.fill_rect(Rect::new(rx, ry, w as u32, h as u32));

        // Left separator
        canvas.set_draw_color(Color::RGB(
            config::BORDER_BG.0,
            config::BORDER_BG.1,
            config::BORDER_BG.2,
        ));
        let _ = canvas.draw_line((rx, ry), (rx, ry + h));

        let Some(ref game) = self.game else {
            return;
        };

        let pad = 16i32;
        let inner_w = (w - pad * 2).max(40);
        let title_pt = (w / 15).clamp(16, 24) as u16;
        let meta_pt = (w / 24).clamp(12, 15) as u16;
        let hint_pt = (w / 26).clamp(11, 13) as u16;
        let badge_pt = (w / 30).clamp(10, 12) as u16;

        let text_alpha = self.alpha.clamp(0.0, 255.0) as u8;
        let is_running = running_games.contains_key(&game.slug);
        let is_fav = hidden::is_favorite(&game.slug);
        let is_hid = hidden::is_hidden(&game.slug);
        let (mx, my) = mouse_pos;

        let mut y = ry + 14;

        // ── Cover Art (Cross-fading, aspect-fill, height capped so metadata breathes) ──
        let max_art_h = ((h as f64) * 0.40) as i32;
        let mut art_w = inner_w;
        let mut art_h = art_w * 900 / 600;
        if art_h > max_art_h && max_art_h > 120 {
            art_h = max_art_h;
            art_w = (art_h * 600 / 900).min(inner_w);
        }
        let art_x = rx + (w - art_w) / 2;
        let art_rect = Rect::new(art_x, y, art_w as u32, art_h as u32);
        let blend_factor = (self.alpha / 255.0).clamp(0.0, 1.0);

        if let Some(ref prev) = self.prev_game {
            if blend_factor < 1.0 {
                let prev_alpha = ((1.0 - blend_factor) * 255.0) as u8;
                if let Some((tex, tw, th)) = art_cache.get_or_load_texture(tc, prev) {
                    tex.set_alpha_mod(prev_alpha);
                    let src = art::aspect_fill_src_rect(tw, th, art_rect.width(), art_rect.height());
                    let _ = canvas.copy(tex, Some(src), Some(art_rect));
                    tex.set_alpha_mod(255);
                } else {
                    art::draw_placeholder(
                        canvas, tc, fonts, title_pt, badge_pt, prev, art_rect, prev_alpha,
                    );
                }
            }
        }

        let curr_alpha = (blend_factor * 255.0) as u8;
        if let Some((tex, tw, th)) = art_cache.get_or_load_texture(tc, game) {
            tex.set_alpha_mod(curr_alpha);
            let src = art::aspect_fill_src_rect(tw, th, art_rect.width(), art_rect.height());
            let _ = canvas.copy(tex, Some(src), Some(art_rect));
            tex.set_alpha_mod(255);
        } else {
            art::draw_placeholder(
                canvas, tc, fonts, title_pt, badge_pt, game, art_rect, curr_alpha,
            );
        }

        canvas.set_draw_color(Color::RGB(
            config::BORDER_BG.0,
            config::BORDER_BG.1,
            config::BORDER_BG.2,
        ));
        let _ = canvas.draw_rect(art_rect);
        y += art_h + 14;

        // ── Badges Row (Platform + Running + Favorite + Hidden) ──────────────
        let mut bx = rx + pad;
        let mut badge_h = 0i32;

        let plat_label = game.display_platform_label().to_uppercase();
        if let Ok((tw, th)) = fonts.size_of(badge_pt, true, &plat_label) {
            let bc = colour_for_platform(game.platform);
            let bw = tw + 12;
            let bh = th + 6;
            canvas.set_draw_color(Color::RGBA(bc.0, bc.1, bc.2, text_alpha));
            let _ = canvas.fill_rect(Rect::new(bx, y, bw, bh));
            let _ = fonts.draw_text(
                canvas,
                tc,
                badge_pt,
                true,
                &plat_label,
                Color::RGBA(0, 0, 0, text_alpha),
                bx + 6,
                y + 3,
                false,
            );
            bx += bw as i32 + 6;
            badge_h = badge_h.max(bh as i32);
        }

        if game.multiplayer_note.is_some() {
            if let Ok((tw, th)) = fonts.size_of(badge_pt, true, "MULTIPLAYER") {
                let bw = tw + 12;
                let bh = th + 6;
                if bx + bw as i32 <= rx + w - pad {
                    canvas.set_draw_color(Color::RGBA(
                        config::CYAN.0,
                        config::CYAN.1,
                        config::CYAN.2,
                        text_alpha,
                    ));
                    let _ = canvas.fill_rect(Rect::new(bx, y, bw, bh));
                    let _ = fonts.draw_text(
                        canvas,
                        tc,
                        badge_pt,
                        true,
                        "MULTIPLAYER",
                        Color::RGBA(0, 0, 0, text_alpha),
                        bx + 6,
                        y + 3,
                        false,
                    );
                    bx += bw as i32 + 6;
                    badge_h = badge_h.max(bh as i32);
                }
            }
        }

        if is_running {
            if let Ok((tw, th)) = fonts.size_of(badge_pt, true, "RUNNING") {
                let bw = tw + 12;
                let bh = th + 6;
                canvas.set_draw_color(Color::RGBA(config::GREEN.0, config::GREEN.1, config::GREEN.2, text_alpha));
                let _ = canvas.fill_rect(Rect::new(bx, y, bw, bh));
                let _ = fonts.draw_text(
                    canvas,
                    tc,
                    badge_pt,
                    true,
                    "RUNNING",
                    Color::RGBA(0, 0, 0, text_alpha),
                    bx + 6,
                    y + 3,
                    false,
                );
                bx += bw as i32 + 6;
                badge_h = badge_h.max(bh as i32);
            }
        }

        if is_fav {
            if let Ok((tw, th)) = fonts.size_of(badge_pt, true, "FAV") {
                let bw = tw + 10;
                let bh = th + 6;
                if bx + bw as i32 <= rx + w - pad {
                    canvas.set_draw_color(Color::RGBA(config::GOLD.0, config::GOLD.1, config::GOLD.2, text_alpha));
                    let _ = canvas.fill_rect(Rect::new(bx, y, bw, bh));
                    let _ = fonts.draw_text(
                        canvas,
                        tc,
                        badge_pt,
                        true,
                        "FAV",
                        Color::RGBA(0, 0, 0, text_alpha),
                        bx + 5,
                        y + 3,
                        false,
                    );
                    bx += bw as i32 + 6;
                    badge_h = badge_h.max(bh as i32);
                }
            }
        }

        if is_hid {
            if let Ok((tw, th)) = fonts.size_of(badge_pt, true, "HIDDEN") {
                let bw = tw + 10;
                let bh = th + 6;
                if bx + bw as i32 <= rx + w - pad {
                    canvas.set_draw_color(Color::RGBA(
                        config::MAGENTA.0,
                        config::MAGENTA.1,
                        config::MAGENTA.2,
                        text_alpha,
                    ));
                    let _ = canvas.fill_rect(Rect::new(bx, y, bw, bh));
                    let _ = fonts.draw_text(
                        canvas,
                        tc,
                        badge_pt,
                        true,
                        "HIDDEN",
                        Color::RGBA(0, 0, 0, text_alpha),
                        bx + 5,
                        y + 3,
                        false,
                    );
                    badge_h = badge_h.max(bh as i32);
                }
            }
        }

        if badge_h > 0 {
            y += badge_h + 10;
        }

        // ── Title (clamped to 2 lines with ellipsis) ─────────────────────────
        let title_lines = {
            let tf = fonts.get_font(title_pt, true);
            wrap_text_clamped(&game.name, tf, inner_w as u32, 2)
        };
        for line in &title_lines {
            if let Some((_, th)) = fonts.draw_text(
                canvas,
                tc,
                title_pt,
                true,
                line,
                Color::RGBA(
                    config::WHITE.0,
                    config::WHITE.1,
                    config::WHITE.2,
                    text_alpha,
                ),
                rx + pad,
                y,
                false,
            ) {
                y += th as i32 + 2;
            }
        }
        y += 10;

        // ── Action Buttons (Play / Focus + Details) ──────────────────────────
        let btn_h = 34i32;
        let det_w = 88i32;
        let play_w = (inner_w - det_w - 8).max(90);
        let play_rect = Rect::new(rx + pad, y, play_w as u32, btn_h as u32);
        let det_rect = Rect::new(rx + pad + play_w + 8, y, det_w as u32, btn_h as u32);
        self.play_btn_rect = Some(play_rect);
        self.details_btn_rect = Some(det_rect);

        let play_hov = play_rect.contains_point((mx, my));
        let accent = if is_running {
            config::GREEN
        } else {
            config::CYAN
        };
        canvas.set_draw_color(Color::RGBA(
            accent.0,
            accent.1,
            accent.2,
            if play_hov { 52 } else { 28 },
        ));
        let _ = canvas.fill_rect(play_rect);
        canvas.set_draw_color(Color::RGB(
            config::BORDER_BG.0,
            config::BORDER_BG.1,
            config::BORDER_BG.2,
        ));
        let _ = canvas.draw_rect(play_rect);
        let play_lbl = if is_running { "Focus Game" } else { "Launch" };
        let b_fh = fonts.height(meta_pt, true);
        let _ = fonts.draw_text(
            canvas,
            tc,
            meta_pt,
            true,
            play_lbl,
            Color::RGB(accent.0, accent.1, accent.2),
            play_rect.x() + (play_w / 2),
            play_rect.y() + (btn_h - b_fh) / 2,
            true,
        );

        let det_hov = det_rect.contains_point((mx, my));
        canvas.set_draw_color(Color::RGB(
            if det_hov {
                config::BG_ELEVATED.0
            } else {
                config::BG_CARD.0
            },
            if det_hov {
                config::BG_ELEVATED.1
            } else {
                config::BG_CARD.1
            },
            if det_hov {
                config::BG_ELEVATED.2
            } else {
                config::BG_CARD.2
            },
        ));
        let _ = canvas.fill_rect(det_rect);
        canvas.set_draw_color(Color::RGB(
            config::BORDER_BG.0,
            config::BORDER_BG.1,
            config::BORDER_BG.2,
        ));
        let _ = canvas.draw_rect(det_rect);
        let det_tc = if det_hov {
            config::WHITE
        } else {
            config::GREY
        };
        let _ = fonts.draw_text(
            canvas,
            tc,
            meta_pt,
            true,
            "Details",
            Color::RGB(det_tc.0, det_tc.1, det_tc.2),
            det_rect.x() + (det_w / 2),
            det_rect.y() + (btn_h - b_fh) / 2,
            true,
        );
        y += btn_h + 14;

        // Precompute bottom links block so metadata never overlaps it
        let links = Self::build_links(game);
        let f1_h = fonts.height(hint_pt, false) + 12;
        let link_spacing = 24;
        let links_total_h = if links.is_empty() {
            0
        } else {
            (links.len() as i32) * link_spacing + 14
        };
        let footer_top_y = ry + h - f1_h - 10;
        let links_top_y = footer_top_y - links_total_h;
        let meta_max_y = links_top_y - 10;

        // ── Multiplayer Note ─────────────────────────────────────────────────
        if let Some(ref mp_note) = game.multiplayer_note {
            if y + fonts.height(meta_pt, false) <= meta_max_y {
                let mp_lines = {
                    let mf = fonts.get_font(hint_pt, false);
                    wrap_text_clamped(mp_note, mf, inner_w as u32, 2)
                };
                for line in &mp_lines {
                    if y + fonts.height(hint_pt, false) > meta_max_y {
                        break;
                    }
                    if let Some((_, th)) = fonts.draw_text(
                        canvas,
                        tc,
                        hint_pt,
                        false,
                        line,
                        Color::RGBA(
                            config::BADGE_RECOMP.0,
                            config::BADGE_RECOMP.1,
                            config::BADGE_RECOMP.2,
                            text_alpha,
                        ),
                        rx + pad,
                        y,
                        false,
                    ) {
                        y += th as i32 + 3;
                    }
                }
                y += 4;
            }
        }

        // ── Year + IGDB Rating ───────────────────────────────────────────────
        let igdb_meta = igdb::get_cached_metadata(&game.slug);
        let mut display_year = game.year;
        if let Some(ref meta) = igdb_meta {
            if let Some(ry_year) = meta.release_year {
                if display_year.is_none() || display_year == Some(1996) {
                    display_year = Some(ry_year);
                }
            }
        }

        let mut quick_parts: Vec<String> = Vec::new();
        if let Some(yr) = display_year {
            quick_parts.push(yr.to_string());
        }
        if let Some(ref meta) = igdb_meta {
            if let Some(rating) = meta.rating {
                if rating > 0.0 {
                    quick_parts.push(format!("IGDB {:.0}%", rating.round()));
                }
            }
        }
        if !quick_parts.is_empty() && y + fonts.height(meta_pt, false) <= meta_max_y {
            let line = quick_parts.join("  ·  ");
            if let Some((_, th)) = fonts.draw_text(
                canvas,
                tc,
                meta_pt,
                false,
                &line,
                Color::RGBA(config::GREY.0, config::GREY.1, config::GREY.2, text_alpha),
                rx + pad,
                y,
                false,
            ) {
                y += th as i32 + 5;
            }
        }

        // ── Playtime & Last Played ───────────────────────────────────────────
        let pt_str = game.playtime_str();
        let lp_str = game.last_played_str();
        let mut stat_parts: Vec<String> = Vec::new();
        if !pt_str.is_empty() {
            stat_parts.push(pt_str);
        }
        if !lp_str.is_empty() {
            stat_parts.push(format!("Played {}", lp_str));
        }
        if !stat_parts.is_empty() && y + fonts.height(meta_pt, false) <= meta_max_y {
            let stat_line = stat_parts.join("  ·  ");
            if let Some((_, th)) = fonts.draw_text(
                canvas,
                tc,
                meta_pt,
                false,
                &stat_line,
                Color::RGBA(config::CYAN.0, config::CYAN.1, config::CYAN.2, text_alpha),
                rx + pad,
                y,
                false,
            ) {
                y += th as i32 + 8;
            }
        }

        // ── IGDB Developer / Genres / Summary (properly wrapped & clamped) ───
        if let Some(meta) = igdb_meta {
            if !meta.companies.is_empty() {
                let comp_str = format!("Dev: {}", meta.companies.join(", "));
                let lines = {
                    let mf = fonts.get_font(meta_pt, false);
                    wrap_text_clamped(&comp_str, mf, inner_w as u32, 2)
                };
                for line in lines {
                    if y + fonts.height(meta_pt, false) > meta_max_y {
                        break;
                    }
                    if let Some((_, th)) = fonts.draw_text(
                        canvas,
                        tc,
                        meta_pt,
                        false,
                        &line,
                        Color::RGBA(config::GREY.0, config::GREY.1, config::GREY.2, text_alpha),
                        rx + pad,
                        y,
                        false,
                    ) {
                        y += th as i32 + 3;
                    }
                }
                y += 2;
            }
            if !meta.genres.is_empty() {
                let genres_str = format!("Genres: {}", meta.genres.join(", "));
                let lines = {
                    let mf = fonts.get_font(meta_pt, false);
                    wrap_text_clamped(&genres_str, mf, inner_w as u32, 2)
                };
                for line in lines {
                    if y + fonts.height(meta_pt, false) > meta_max_y {
                        break;
                    }
                    if let Some((_, th)) = fonts.draw_text(
                        canvas,
                        tc,
                        meta_pt,
                        false,
                        &line,
                        Color::RGBA(config::GREY.0, config::GREY.1, config::GREY.2, text_alpha),
                        rx + pad,
                        y,
                        false,
                    ) {
                        y += th as i32 + 3;
                    }
                }
                y += 4;
            }

            let summary = meta.summary.trim();
            if !summary.is_empty() {
                let lh = fonts.height(hint_pt, false) + 3;
                let avail_lines = ((meta_max_y - y) / lh.max(1)).clamp(0, 6) as usize;
                if avail_lines > 0 {
                    let wrapped = {
                        let hf = fonts.get_font(hint_pt, false);
                        wrap_text_clamped(summary, hf, inner_w as u32, avail_lines)
                    };
                    for line in wrapped {
                        if let Some((_, th)) = fonts.draw_text(
                            canvas,
                            tc,
                            hint_pt,
                            false,
                            &line,
                            Color::RGBA(
                                config::GREY_DIM.0,
                                config::GREY_DIM.1,
                                config::GREY_DIM.2,
                                text_alpha,
                            ),
                            rx + pad,
                            y,
                            false,
                        ) {
                            y += th as i32 + 3;
                        }
                    }
                }
            }
        }

        // ── Web Links (Clean bottom section, never colliding with metadata) ──
        if !links.is_empty() {
            canvas.set_draw_color(Color::RGB(
                config::BORDER_BG.0,
                config::BORDER_BG.1,
                config::BORDER_BG.2,
            ));
            let _ = canvas.draw_line((rx + pad, links_top_y - 4), (rx + w - pad, links_top_y - 4));

            for (i, (name, url)) in links.into_iter().enumerate() {
                let lnk_y = links_top_y + 4 + (i as i32) * link_spacing;
                let (tw, th) = fonts.size_of(meta_pt, false, name).unwrap_or((100, 18));
                let click_rect = Rect::new(rx + pad, lnk_y, tw.min(inner_w as u32), th);

                let color = if self.clicked_url.as_deref() == Some(url.as_str())
                    && self.click_timer > 0.0
                {
                    Color::RGBA(
                        config::MAGENTA.0,
                        config::MAGENTA.1,
                        config::MAGENTA.2,
                        text_alpha,
                    )
                } else if click_rect.contains_point((mx, my)) {
                    Color::RGBA(config::CYAN.0, config::CYAN.1, config::CYAN.2, text_alpha)
                } else {
                    Color::RGBA(
                        config::VIOLET.0,
                        config::VIOLET.1,
                        config::VIOLET.2,
                        text_alpha,
                    )
                };

                let _ = fonts.draw_text(
                    canvas, tc, meta_pt, false, name, color, rx + pad, lnk_y, false,
                );
                self.link_rects.push((click_rect, url));
            }
        }

        // ── Clickable F1 Keybinds & Settings footer ──────────────────────────
        let help_rect = Rect::new(rx + pad, footer_top_y, inner_w as u32, f1_h as u32);
        self.help_btn_rect = Some(help_rect);
        let help_hov = help_rect.contains_point((mx, my));
        let help_col = if help_hov {
            config::CYAN
        } else {
            config::GREY_DIM
        };
        let _ = fonts.draw_text(
            canvas,
            tc,
            hint_pt,
            false,
            "F1  Keybinds & Settings",
            Color::RGB(help_col.0, help_col.1, help_col.2),
            rx + pad,
            footer_top_y + 6,
            false,
        );
    }

    fn build_links(game: &Game) -> Vec<(&'static str, String)> {
        let mut links: Vec<(&'static str, String)> = Vec::new();
        let slug_low = game.slug.to_lowercase();
        let title_low = game.name.to_lowercase();

        if title_low.contains("world of warcraft") {
            links.push(("wowhead", "https://www.wowhead.com".to_string()));
            links.push(("mmo-champion", "https://www.mmo-champion.com".to_string()));
            links.push(("raider.io", "https://raider.io".to_string()));
            links.push(("archon", "https://www.archon.gg".to_string()));
            links.push(("raidbots", "https://www.raidbots.com".to_string()));
        } else if title_low.contains("diablo") {
            if title_low.contains("ii") || title_low.contains('2') {
                links.push(("maxroll diablo ii", "https://maxroll.gg/d2".to_string()));
            } else if title_low.contains("iii") || title_low.contains('3') {
                links.push(("maxroll diablo iii", "https://maxroll.gg/d3".to_string()));
            } else if title_low.contains("iv") || title_low.contains('4') {
                links.push(("maxroll diablo iv", "https://maxroll.gg/d4".to_string()));
            } else {
                links.push(("maxroll", "https://maxroll.gg".to_string()));
            }
        } else if title_low.contains("path of exile 2") || slug_low.contains("poe2") {
            links.push((
                "path of exile 2",
                "https://www.pathofexile.com/poe2".to_string(),
            ));
            links.push(("maxroll poe 2", "https://maxroll.gg/poe2".to_string()));
        } else if title_low.contains("path of exile") || slug_low.contains("poe") {
            links.push(("path of exile", "https://www.pathofexile.com".to_string()));
            links.push(("maxroll poe", "https://maxroll.gg/poe".to_string()));
        } else if title_low.contains("satisfactory") {
            links.push((
                "satisfactory calculator",
                "https://www.satisfactory-calculator.com".to_string(),
            ));
            links.push((
                "satisfactory tools",
                "https://www.satisfactorytools.com".to_string(),
            ));
        } else if title_low.contains("minecraft") {
            links.push(("minecraft wiki", "https://minecraft.wiki".to_string()));
        }

        if game.platform == Platform::Steam && game.steam_appid.is_some() && !game.is_shortcut {
            let appid = game.steam_appid.as_deref().unwrap_or_default();
            links.push((
                "steam store",
                format!("https://store.steampowered.com/app/{}", appid),
            ));
            links.push((
                "steam community",
                format!("https://steamcommunity.com/app/{}", appid),
            ));
        } else if links.is_empty() {
            if game.platform == Platform::Lutris {
                let lslug = game.lutris_slug.as_deref().unwrap_or(&game.slug);
                links.push(("lutris page", format!("https://lutris.net/games/{}", lslug)));
                let pcgw = if let Some(ref appid) = game.steam_appid {
                    format!("https://www.pcgamingwiki.com/api/appid.php?appid={}", appid)
                } else {
                    format!(
                        "https://www.pcgamingwiki.com/w/index.php?search={}",
                        game.name
                    )
                };
                links.push(("pcgamingwiki", pcgw));
            } else {
                links.push((
                    "pcgamingwiki",
                    format!(
                        "https://www.pcgamingwiki.com/w/index.php?search={}",
                        game.name
                    ),
                ));
            }
        }
        links
    }

    pub fn handle_click(&mut self, mx: i32, my: i32) -> SidebarClick {
        if self
            .play_btn_rect
            .map(|r| r.contains_point((mx, my)))
            .unwrap_or(false)
        {
            return SidebarClick::LaunchOrFocus;
        }
        if self
            .details_btn_rect
            .map(|r| r.contains_point((mx, my)))
            .unwrap_or(false)
        {
            return SidebarClick::Details;
        }
        if self
            .help_btn_rect
            .map(|r| r.contains_point((mx, my)))
            .unwrap_or(false)
        {
            return SidebarClick::Help;
        }
        for (rect, url) in &self.link_rects {
            if rect.contains_point((mx, my)) {
                self.clicked_url = Some(url.clone());
                self.click_timer = 0.15;
                let u = url.clone();
                let _ = Command::new("xdg-open").arg(u).spawn();
                return SidebarClick::Link;
            }
        }
        SidebarClick::None
    }
}

// ---------------------------------------------------------------------------
// Details Overlay (Mouse + Gamepad + Running Controls + Full IGDB Info)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DetailsAction {
    Launch,
    LaunchVodka,
    FocusRunning,
    StopRunning,
    ToggleFavorite,
    ToggleHide,
    NextCoverArt,
    SelectCustomArt,
    RemoveCustomArt,
}

#[derive(Clone, Debug)]
pub enum DetailsResult {
    None,
    Close,
    Launch(Game),
    LaunchVodka(Game),
    FocusRunning(RunningInfo),
    StopRunning(RunningInfo, String),
    Toast(String, bool), // (message, should_close)
}

pub struct DetailsOverlay {
    screen_w: u32,
    screen_h: u32,
    pub game: Option<Game>,
    open: bool,
    pub alpha_tw: Tween,
    alpha: f64,
    action_idx: usize,
    panel_rect: Option<Rect>,
    row_rects: Vec<Rect>,
}

impl DetailsOverlay {
    pub fn new(screen_size: (u32, u32)) -> Self {
        Self {
            screen_w: screen_size.0,
            screen_h: screen_size.1,
            game: None,
            open: false,
            alpha_tw: Tween::new(0.0, 255.0, 0.16),
            alpha: 0.0,
            action_idx: 0,
            panel_rect: None,
            row_rects: Vec::new(),
        }
    }

    pub fn resize(&mut self, w: u32, h: u32) {
        self.screen_w = w;
        self.screen_h = h;
    }

    pub fn open(&mut self, game: Game) {
        self.game = Some(game);
        self.open = true;
        self.action_idx = 0;
        self.alpha_tw.reset(0.0, 255.0, Some(0.16));
    }

    pub fn close(&mut self) {
        self.open = false;
        self.game = None;
        self.panel_rect = None;
        self.row_rects.clear();
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    fn build_actions(&self, is_running: bool) -> Vec<(&'static str, DetailsAction)> {
        let Some(ref g) = self.game else {
            return Vec::new();
        };
        let is_hid = hidden::is_hidden(&g.slug);
        let is_fav = hidden::is_favorite(&g.slug);
        let has_custom = art::has_custom_art(&g.slug);

        let mut actions = Vec::new();
        if is_running {
            actions.push(("Focus running game", DetailsAction::FocusRunning));
            actions.push(("Stop running game", DetailsAction::StopRunning));
        } else if g.slug == "grand-theft-auto-vi" {
            actions.push(("Launch game (PengVIn)", DetailsAction::Launch));
            actions.push(("Launch GTA VI (VODKA)", DetailsAction::LaunchVodka));
        } else {
            actions.push(("Launch game", DetailsAction::Launch));
        }
        actions.push((
            if is_fav {
                "Remove from favorites"
            } else {
                "Add to favorites"
            },
            DetailsAction::ToggleFavorite,
        ));
        actions.push((
            if is_hid { "Unhide game" } else { "Hide game" },
            DetailsAction::ToggleHide,
        ));
        if !has_custom {
            actions.push(("Next cover art (SteamGridDB)", DetailsAction::NextCoverArt));
        }
        actions.push((
            if has_custom {
                "Change custom art"
            } else {
                "Add custom art"
            },
            DetailsAction::SelectCustomArt,
        ));
        if has_custom {
            actions.push(("Remove custom art", DetailsAction::RemoveCustomArt));
        }
        actions
    }

    pub fn handle_up(&mut self, is_running: bool) {
        let n = self.build_actions(is_running).len();
        if n > 0 {
            self.action_idx = (self.action_idx + n - 1) % n;
        }
    }

    pub fn handle_down(&mut self, is_running: bool) {
        let n = self.build_actions(is_running).len();
        if n > 0 {
            self.action_idx = (self.action_idx + 1) % n;
        }
    }

    pub fn hover_at(&mut self, mx: i32, my: i32) -> bool {
        for (i, r) in self.row_rects.iter().enumerate() {
            if r.contains_point((mx, my)) {
                if self.action_idx != i {
                    self.action_idx = i;
                    return true;
                }
                return false;
            }
        }
        false
    }

    pub fn handle_click(
        &mut self,
        mx: i32,
        my: i32,
        running_games: &HashMap<String, RunningInfo>,
    ) -> DetailsResult {
        for (i, r) in self.row_rects.iter().enumerate() {
            if r.contains_point((mx, my)) {
                self.action_idx = i;
                return self.handle_confirm(running_games);
            }
        }
        if let Some(pr) = self.panel_rect {
            if !pr.contains_point((mx, my)) {
                return DetailsResult::Close;
            }
        }
        DetailsResult::None
    }

    pub fn handle_confirm(
        &mut self,
        running_games: &HashMap<String, RunningInfo>,
    ) -> DetailsResult {
        let Some(game) = self.game.clone() else {
            return DetailsResult::Close;
        };
        let running = running_games.get(&game.slug).cloned();
        let actions = self.build_actions(running.is_some());
        let Some(&(_, act)) = actions.get(self.action_idx) else {
            return DetailsResult::Close;
        };

        match act {
            DetailsAction::Launch => DetailsResult::Launch(game),
            DetailsAction::LaunchVodka => DetailsResult::LaunchVodka(game),
            DetailsAction::FocusRunning => {
                if let Some(info) = running {
                    DetailsResult::FocusRunning(info)
                } else {
                    DetailsResult::Launch(game)
                }
            }
            DetailsAction::StopRunning => {
                if let Some(info) = running {
                    DetailsResult::StopRunning(info, game.name)
                } else {
                    DetailsResult::Close
                }
            }
            DetailsAction::ToggleFavorite => {
                let now_fav = hidden::toggle_favorite(&game.slug);
                DetailsResult::Toast(
                    format!(
                        "{}: {}",
                        if now_fav { "Favorited" } else { "Unfavorited" },
                        game.name
                    ),
                    false,
                )
            }
            DetailsAction::ToggleHide => {
                let now_hid = hidden::toggle(&game.slug);
                DetailsResult::Toast(
                    format!("{}: {}", if now_hid { "Hidden" } else { "Unhidden" }, game.name),
                    true,
                )
            }
            DetailsAction::NextCoverArt => {
                let g_clone = game.clone();
                thread::spawn(move || {
                    art::swap_to_next_art(&g_clone);
                });
                DetailsResult::Toast("Fetching alternate cover...".to_string(), false)
            }
            DetailsAction::SelectCustomArt => {
                let slug = game.slug.clone();
                thread::spawn(move || {
                    if let Ok(res) = Command::new("zenity")
                        .args([
                            "--file-selection",
                            "--title=Select Custom Art",
                            "--file-filter=Images (png, jpg, jpeg, webp) | *.png *.jpg *.jpeg *.webp",
                        ])
                        .output()
                    {
                        if res.status.success() {
                            let stdout = String::from_utf8_lossy(&res.stdout);
                            let src = PathBuf::from(stdout.trim());
                            if src.exists() {
                                let dest_dir = config::custom_art_dir();
                                let _ = fs::create_dir_all(&dest_dir);
                                for ext in [".png", ".jpg", ".jpeg", ".webp"] {
                                    let old_p = dest_dir.join(format!("{}{}", slug, ext));
                                    if old_p.exists() {
                                        let _ = fs::remove_file(&old_p);
                                    }
                                }
                                let ext = src
                                    .extension()
                                    .and_then(|e| e.to_str())
                                    .map(|e| format!(".{}", e.to_lowercase()))
                                    .unwrap_or_else(|| ".jpg".to_string());
                                let dest = dest_dir.join(format!("{}{}", slug, ext));
                                if fs::copy(&src, &dest).is_ok() {
                                    art::invalidate(&slug);
                                    art::push_toast("Custom cover art applied");
                                }
                            }
                        }
                    }
                });
                DetailsResult::None
            }
            DetailsAction::RemoveCustomArt => {
                if art::remove_custom_art(&game.slug) {
                    let n = self.build_actions(running.is_some()).len();
                    if n > 0 {
                        self.action_idx = self.action_idx.min(n - 1);
                    }
                }
                DetailsResult::None
            }
        }
    }

    pub fn update(&mut self, dt: f64, running_games: &HashMap<String, RunningInfo>) {
        if !self.open {
            return;
        }
        let Some(ref g) = self.game else {
            return;
        };
        self.alpha_tw.update(dt);
        self.alpha = self.alpha_tw.value;
        let is_running = running_games.contains_key(&g.slug);
        let n = self.build_actions(is_running).len();
        if n > 0 && self.action_idx >= n {
            self.action_idx = n - 1;
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw<'ttf>(
        &mut self,
        canvas: &mut Canvas<Window>,
        tc: &TextureCreator<WindowContext>,
        fonts: &mut FontCache<'ttf>,
        art_cache: &mut ArtCache,
        icons: &mut IconCache,
        running_games: &HashMap<String, RunningInfo>,
        gamepad_mode: bool,
        shift_x: i32,
        shift_y: i32,
    ) {
        self.row_rects.clear();
        self.panel_rect = None;

        if !self.open {
            return;
        }
        let Some(game) = self.game.clone() else {
            return;
        };

        let is_running = running_games.contains_key(&game.slug);
        let sw = self.screen_w as i32;
        let sh = self.screen_h as i32;
        let alpha = self.alpha.clamp(0.0, 255.0) as u8;

        let title_pt: u16 = if sw >= 1920 { 30 } else { 24 };
        let meta_pt: u16 = if sw >= 1920 { 15 } else { 14 };
        let action_pt: u16 = if sw >= 1920 { 17 } else { 15 };
        let hint_pt: u16 = 13;

        canvas.set_blend_mode(BlendMode::Blend);

        // Dark backdrop veil
        canvas.set_draw_color(Color::RGBA(0, 0, 0, alpha.min(205)));
        let _ = canvas.fill_rect(Rect::new(0, 0, self.screen_w, self.screen_h));

        // Responsive OLED panel
        let pw = ((sw as f64 * 0.52) as i32).clamp(520, 920).min(sw - 40);
        let ph = ((sh as f64 * 0.62) as i32).clamp(440, 680).min(sh - 40);
        let progress = (alpha as f64) / 255.0;
        let slide_offset = ((1.0 - progress) * 28.0) as i32;

        let px = (sw - pw) / 2 + shift_x;
        let py = (sh - ph) / 2 + slide_offset + shift_y;
        let panel_rect = Rect::new(px, py, pw as u32, ph as u32);
        self.panel_rect = Some(panel_rect);

        canvas.set_draw_color(Color::RGBA(
            config::BG_PANEL.0,
            config::BG_PANEL.1,
            config::BG_PANEL.2,
            alpha.min(252),
        ));
        let _ = canvas.fill_rect(panel_rect);

        // Left column cover art
        let art_col_w = (pw * 34) / 100;
        let mut art_w = (art_col_w - 36).max(80);
        let mut art_h = art_w * 900 / 600;
        let max_art_h = ph - 48;
        if art_h > max_art_h {
            art_h = max_art_h;
            art_w = art_h * 600 / 900;
        }
        let art_x = px + (art_col_w - art_w) / 2;
        let art_y = py + (ph - art_h) / 2;
        let art_rect = Rect::new(art_x, art_y, art_w as u32, art_h as u32);

        if let Some((tex, tw, th)) = art_cache.get_or_load_texture(tc, &game) {
            tex.set_alpha_mod(alpha);
            let src = art::aspect_fill_src_rect(tw, th, art_rect.width(), art_rect.height());
            let _ = canvas.copy(tex, Some(src), Some(art_rect));
            tex.set_alpha_mod(255);
        } else {
            art::draw_placeholder(
                canvas, tc, fonts, title_pt, meta_pt, &game, art_rect, alpha,
            );
        }
        canvas.set_draw_color(Color::RGBA(
            config::BORDER_BG.0,
            config::BORDER_BG.1,
            config::BORDER_BG.2,
            alpha,
        ));
        let _ = canvas.draw_rect(art_rect);

        // Right column info + actions
        let rx = px + art_col_w + 12;
        let rw = (pw - art_col_w - 36).max(120);
        let mut ry = py + 24;

        // Badges row
        let mut bx = rx;
        let plat = game.display_platform_label().to_uppercase();
        let bc = colour_for_platform(game.platform);
        let mut bh_row = 0i32;
        if let Ok((tw, th)) = fonts.size_of(11, true, &plat) {
            let bw = tw + 12;
            let bh = th + 6;
            canvas.set_draw_color(Color::RGBA(bc.0, bc.1, bc.2, alpha));
            let _ = canvas.fill_rect(Rect::new(bx, ry, bw, bh));
            let _ = fonts.draw_text(
                canvas,
                tc,
                11,
                true,
                &plat,
                Color::RGBA(0, 0, 0, alpha),
                bx + 6,
                ry + 3,
                false,
            );
            bx += bw as i32 + 8;
            bh_row = bh_row.max(bh as i32);
        }
        if game.multiplayer_note.is_some() {
            if let Ok((tw, th)) = fonts.size_of(11, true, "MULTIPLAYER") {
                let bw = tw + 12;
                let bh = th + 6;
                canvas.set_draw_color(Color::RGBA(
                    config::CYAN.0,
                    config::CYAN.1,
                    config::CYAN.2,
                    alpha,
                ));
                let _ = canvas.fill_rect(Rect::new(bx, ry, bw, bh));
                let _ = fonts.draw_text(
                    canvas,
                    tc,
                    11,
                    true,
                    "MULTIPLAYER",
                    Color::RGBA(0, 0, 0, alpha),
                    bx + 6,
                    ry + 3,
                    false,
                );
                bx += bw as i32 + 8;
                bh_row = bh_row.max(bh as i32);
            }
        }
        if is_running {
            if let Ok((tw, th)) = fonts.size_of(11, true, "RUNNING") {
                let bw = tw + 12;
                let bh = th + 6;
                canvas.set_draw_color(Color::RGBA(config::GREEN.0, config::GREEN.1, config::GREEN.2, alpha));
                let _ = canvas.fill_rect(Rect::new(bx, ry, bw, bh));
                let _ = fonts.draw_text(
                    canvas,
                    tc,
                    11,
                    true,
                    "RUNNING",
                    Color::RGBA(0, 0, 0, alpha),
                    bx + 6,
                    ry + 3,
                    false,
                );
                bx += bw as i32 + 8;
                bh_row = bh_row.max(bh as i32);
            }
        }
        if game.launch_via_lutris
            && game.platform != Platform::Lutris
            && game.platform != Platform::Recomp
        {
            if let Some((tw, th)) = fonts.draw_text(
                canvas,
                tc,
                12,
                false,
                "via Lutris",
                Color::RGBA(
                    config::BADGE_LUTRIS.0,
                    config::BADGE_LUTRIS.1,
                    config::BADGE_LUTRIS.2,
                    alpha,
                ),
                bx,
                ry + 3,
                false,
            ) {
                bx += tw as i32 + 8;
                bh_row = bh_row.max(th as i32);
            }
        }
        if hidden::is_hidden(&game.slug) {
            let _ = fonts.draw_text(
                canvas,
                tc,
                12,
                true,
                "HIDDEN",
                Color::RGBA(
                    config::MAGENTA.0,
                    config::MAGENTA.1,
                    config::MAGENTA.2,
                    alpha,
                ),
                bx,
                ry + 3,
                false,
            );
        }
        ry += bh_row + 12;

        // Title
        let title_lines = {
            let tf = fonts.get_font(title_pt, true);
            wrap_text_clamped(&game.name, tf, rw as u32, 2)
        };
        for line in &title_lines {
            if let Some((_, th)) = fonts.draw_text(
                canvas,
                tc,
                title_pt,
                true,
                line,
                Color::RGBA(config::WHITE.0, config::WHITE.1, config::WHITE.2, alpha),
                rx,
                ry,
                false,
            ) {
                ry += th as i32 + 2;
            }
        }
        ry += 6;

        // Metadata line (Year · Rating · Playtime · Last Played)
        let igdb_meta = igdb::get_cached_metadata(&game.slug);
        let mut display_year = game.year;
        if let Some(ref meta) = igdb_meta {
            if let Some(ry_year) = meta.release_year {
                if display_year.is_none() || display_year == Some(1996) {
                    display_year = Some(ry_year);
                }
            }
        }
        let mut mparts = Vec::new();
        if let Some(yr) = display_year {
            mparts.push(yr.to_string());
        }
        if let Some(ref meta) = igdb_meta {
            if let Some(r) = meta.rating {
                if r > 0.0 {
                    mparts.push(format!("IGDB {:.0}%", r.round()));
                }
            }
        }
        let pt_str = game.playtime_str();
        if !pt_str.is_empty() {
            mparts.push(pt_str);
        }
        let lp_str = game.last_played_str();
        if !lp_str.is_empty() {
            mparts.push(format!("Played {}", lp_str));
        }
        if !mparts.is_empty() {
            let mline = mparts.join("  ·  ");
            let trimmed = {
                let mf = fonts.get_font(meta_pt, false);
                truncate_ellipsis(&mline, mf, rw as u32)
            };
            if let Some((_, th)) = fonts.draw_text(
                canvas,
                tc,
                meta_pt,
                false,
                &trimmed,
                Color::RGBA(config::CYAN.0, config::CYAN.1, config::CYAN.2, alpha),
                rx,
                ry,
                false,
            ) {
                ry += th as i32 + 6;
            }
        }

        if let Some(ref mp_note) = game.multiplayer_note {
            let trimmed = {
                let mf = fonts.get_font(meta_pt, false);
                truncate_ellipsis(mp_note, mf, rw as u32)
            };
            if let Some((_, th)) = fonts.draw_text(
                canvas,
                tc,
                meta_pt,
                false,
                &trimmed,
                Color::RGBA(
                    config::BADGE_RECOMP.0,
                    config::BADGE_RECOMP.1,
                    config::BADGE_RECOMP.2,
                    alpha,
                ),
                rx,
                ry,
                false,
            ) {
                ry += th as i32 + 6;
            }
        }

        // IGDB Developer / Genres / Summary
        if let Some(ref meta) = igdb_meta {
            let mut info_bits = Vec::new();
            if !meta.companies.is_empty() {
                info_bits.push(meta.companies.join(", "));
            }
            if !meta.genres.is_empty() {
                info_bits.push(meta.genres.join(", "));
            }
            if !info_bits.is_empty() {
                let line = {
                    let mf = fonts.get_font(hint_pt, false);
                    truncate_ellipsis(&info_bits.join("  ·  "), mf, rw as u32)
                };
                if let Some((_, th)) = fonts.draw_text(
                    canvas,
                    tc,
                    hint_pt,
                    false,
                    &line,
                    Color::RGBA(config::GREY.0, config::GREY.1, config::GREY.2, alpha),
                    rx,
                    ry,
                    false,
                ) {
                    ry += th as i32 + 6;
                }
            }
            let summary = meta.summary.trim();
            if !summary.is_empty() {
                let slines = {
                    let hf = fonts.get_font(hint_pt, false);
                    wrap_text_clamped(summary, hf, rw as u32, 2)
                };
                for line in slines {
                    if let Some((_, th)) = fonts.draw_text(
                        canvas,
                        tc,
                        hint_pt,
                        false,
                        &line,
                        Color::RGBA(
                            config::GREY_DIM.0,
                            config::GREY_DIM.1,
                            config::GREY_DIM.2,
                            alpha,
                        ),
                        rx,
                        ry,
                        false,
                    ) {
                        ry += th as i32 + 2;
                    }
                }
            }
        }

        ry += 14;

        // Action list
        let actions = self.build_actions(is_running);
        let row_h = fonts.height(action_pt, true) + 14;
        let hint_y = py + ph - fonts.height(hint_pt, false) - 16;

        for (i, (label, act_kind)) in actions.iter().enumerate() {
            if ry + row_h > hint_y - 12 {
                break;
            }
            let selected = i == self.action_idx;
            let row_rect = Rect::new(rx, ry, rw as u32, row_h as u32);
            self.row_rects.push(row_rect);

            let is_danger = *act_kind == DetailsAction::StopRunning
                || *act_kind == DetailsAction::RemoveCustomArt;
            let is_focus = *act_kind == DetailsAction::FocusRunning;

            if selected {
                let ac = if is_danger {
                    config::MAGENTA
                } else if is_focus {
                    config::GREEN
                } else {
                    config::CYAN
                };
                canvas.set_draw_color(Color::RGBA(
                    ac.0,
                    ac.1,
                    ac.2,
                    ((36.0 / 255.0) * (alpha as f32)) as u8,
                ));
                let _ = canvas.fill_rect(row_rect);
                canvas.set_draw_color(Color::RGBA(
                    config::BORDER_BG.0,
                    config::BORDER_BG.1,
                    config::BORDER_BG.2,
                    alpha,
                ));
                let _ = canvas.draw_rect(row_rect);
            } else {
                canvas.set_draw_color(Color::RGBA(
                    config::BG_CARD.0,
                    config::BG_CARD.1,
                    config::BG_CARD.2,
                    alpha,
                ));
                let _ = canvas.fill_rect(row_rect);
                canvas.set_draw_color(Color::RGBA(
                    config::BORDER_BG.0,
                    config::BORDER_BG.1,
                    config::BORDER_BG.2,
                    alpha,
                ));
                let _ = canvas.draw_rect(row_rect);
            }

            let text_c = if selected {
                if is_danger {
                    Color::RGBA(config::MAGENTA.0, config::MAGENTA.1, config::MAGENTA.2, alpha)
                } else if is_focus {
                    Color::RGBA(config::GREEN.0, config::GREEN.1, config::GREEN.2, alpha)
                } else {
                    Color::RGBA(config::WHITE.0, config::WHITE.1, config::WHITE.2, alpha)
                }
            } else {
                Color::RGBA(config::GREY.0, config::GREY.1, config::GREY.2, alpha)
            };

            let ty = ry + (row_h - fonts.height(action_pt, true)) / 2;
            if selected && gamepad_mode {
                icons.draw_hint(
                    canvas,
                    tc,
                    fonts,
                    rx + 12,
                    ty,
                    "cross",
                    label,
                    action_pt,
                    true,
                    18,
                    text_c,
                    10,
                );
            } else {
                let prefix = if selected { ">  " } else { "    " };
                let _ = fonts.draw_text(
                    canvas,
                    tc,
                    action_pt,
                    selected,
                    &format!("{}{}", prefix, label),
                    text_c,
                    rx + 12,
                    ty,
                    false,
                );
            }
            ry += row_h + 7;
        }

        // Bottom hint bar
        canvas.set_draw_color(Color::RGBA(
            config::BORDER_BG.0,
            config::BORDER_BG.1,
            config::BORDER_BG.2,
            alpha,
        ));
        let _ = canvas.draw_line((rx, hint_y - 10), (px + pw - 24, hint_y - 10));

        if gamepad_mode {
            let mut cx = rx;
            for (icon_name, label) in [("dpad", "Navigate"), ("cross", "Confirm"), ("circle", "Close")] {
                cx = icons.draw_hint(
                    canvas,
                    tc,
                    fonts,
                    cx,
                    hint_y,
                    icon_name,
                    label,
                    hint_pt,
                    false,
                    16,
                    Color::RGBA(config::GREY.0, config::GREY.1, config::GREY.2, alpha),
                    6,
                );
                cx += 20;
            }
        } else {
            let _ = fonts.draw_text(
                canvas,
                tc,
                hint_pt,
                false,
                "Up/Down or Click to select  ·  Enter Confirm  ·  Esc / Right-Click Close",
                Color::RGBA(config::GREY.0, config::GREY.1, config::GREY.2, alpha),
                rx,
                hint_y,
                false,
            );
        }

        // Panel border
        canvas.set_draw_color(Color::RGBA(
            config::BORDER_BG.0,
            config::BORDER_BG.1,
            config::BORDER_BG.2,
            alpha,
        ));
        let _ = canvas.draw_rect(panel_rect);
    }
}

// ---------------------------------------------------------------------------
// Keybinds & Settings Overlay (Mouse-Clickable, 1440p-Responsive)
// ---------------------------------------------------------------------------

const KEYBINDS: &[(&str, &[(&str, &str)])] = &[
    (
        "Navigation",
        &[
            ("Arrows / WASD", "Move selection"),
            ("Home / End", "Jump to first / last"),
            ("Page Up / Down", "Scroll by page"),
            ("Click / Double-Click", "Select / Launch game"),
            ("Right-Click", "Open Details / Close"),
            ("Mouse Wheel", "Scroll grid"),
        ],
    ),
    (
        "Library & Actions",
        &[
            ("Enter / Space", "Launch or focus game"),
            ("I", "Details & cover art"),
            ("B", "Toggle favorite"),
            ("H / Tab", "Hide / View hidden"),
            ("[  /  ]", "Filter platform tab"),
            ("O  /  /", "Cycle sort / Search"),
            ("F5", "Refresh library"),
        ],
    ),
    (
        "DualSense / Gamepad",
        &[
            ("D-Pad / Left Stick", "Navigate grid"),
            ("Cross", "Launch or focus"),
            ("Triangle", "Details / Actions"),
            ("Square", "Hide / Unhide game"),
            ("Circle", "Back / Close overlay"),
            ("L1 / R1", "Switch filter tab"),
            ("L2 / R2", "Page scroll"),
            ("L3 / R3", "Sort / Favorite"),
            ("Create / Options", "Hidden / Refresh"),
            ("Touchpad", "Keybinds & Settings"),
        ],
    ),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeybindsClick {
    None,
    Close,
    TogglePixelShift,
    ToggleFps,
    ToggleAnimations,
    ToggleMute,
    ToggleBars,
}

pub struct KeybindsOverlay {
    sw: u32,
    sh: u32,
    open: bool,
    pub pixel_shift_enabled: bool,
    panel_rect: Option<Rect>,
    pill_rects: Vec<(Rect, KeybindsClick)>,
    hovered_pill: Option<KeybindsClick>,
}

impl KeybindsOverlay {
    pub fn new(screen_size: (u32, u32)) -> Self {
        Self {
            sw: screen_size.0,
            sh: screen_size.1,
            open: false,
            pixel_shift_enabled: config::get_bool("ui", "pixel_shift"),
            panel_rect: None,
            pill_rects: Vec::new(),
            hovered_pill: None,
        }
    }

    pub fn resize(&mut self, w: u32, h: u32) {
        self.sw = w;
        self.sh = h;
    }

    pub fn toggle(&mut self) {
        self.open = !self.open;
    }

    pub fn close(&mut self) {
        self.open = false;
        self.panel_rect = None;
        self.pill_rects.clear();
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn hover_at(&mut self, mx: i32, my: i32) -> bool {
        let new_h = self
            .pill_rects
            .iter()
            .find(|(r, _)| r.contains_point((mx, my)))
            .map(|(_, act)| *act);
        if new_h != self.hovered_pill {
            self.hovered_pill = new_h;
            true
        } else {
            false
        }
    }

    pub fn handle_click(&self, mx: i32, my: i32) -> KeybindsClick {
        for (r, act) in &self.pill_rects {
            if r.contains_point((mx, my)) {
                return *act;
            }
        }
        if let Some(pr) = self.panel_rect {
            if !pr.contains_point((mx, my)) {
                return KeybindsClick::Close;
            }
        }
        KeybindsClick::None
    }

    pub fn toggle_pixel_shift(&mut self) {
        self.pixel_shift_enabled = !self.pixel_shift_enabled;
        config::set_val(
            "ui",
            "pixel_shift",
            ConfigVal::Bool(self.pixel_shift_enabled),
        );
    }

    pub fn toggle_fps(&mut self, canvas: &mut Canvas<Window>, target_fps: &mut u32) {
        let vsync_enabled = config::get_bool("general", "vsync");
        let fps_limit = config::get_int("general", "fps");

        let (next_vsync, next_fps) = if vsync_enabled {
            (false, 30)
        } else if fps_limit == 30 {
            (false, 60)
        } else if fps_limit == 60 {
            (false, 144)
        } else {
            (true, 144)
        };

        config::set_val("general", "vsync", ConfigVal::Bool(next_vsync));
        config::set_val("general", "fps", ConfigVal::Int(next_fps));
        *target_fps = next_fps as u32;

        unsafe {
            sdl2::sys::SDL_RenderSetVSync(canvas.raw(), if next_vsync { 1 } else { 0 });
        }
    }

    pub fn toggle_animations(&mut self, grid: &mut Grid) {
        let current_anim = config::get_bool("ui", "animations");
        config::set_val("ui", "animations", ConfigVal::Bool(!current_anim));
        if current_anim {
            grid.scroll_y = grid.target_y;
            grid.sel_scale_tw.value = 1.06;
            grid.sel_scale_tw.done = true;
            grid.dirty = true;
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw<'ttf>(
        &mut self,
        canvas: &mut Canvas<Window>,
        tc: &TextureCreator<WindowContext>,
        fonts: &mut FontCache<'ttf>,
        icons: &mut IconCache,
        audio_muted: bool,
        mouse_pos: (i32, i32),
        shift_x: i32,
        shift_y: i32,
    ) {
        self.pill_rects.clear();
        self.panel_rect = None;

        if !self.open {
            return;
        }

        let sw = self.sw as i32;
        let sh = self.sh as i32;

        let heading_pt: u16 = 17;
        let key_pt: u16 = 13;
        let desc_pt: u16 = 13;
        let title_pt: u16 = 24;
        let hint_pt: u16 = 12;

        canvas.set_blend_mode(BlendMode::Blend);

        // Dark backdrop veil
        canvas.set_draw_color(Color::RGBA(0, 0, 0, 210));
        let _ = canvas.fill_rect(Rect::new(0, 0, self.sw, self.sh));

        // Responsive panel (plenty of width so Settings strip never overflows!)
        let pw = ((sw as f64 * 0.62) as i32).clamp(700, 980).min(sw - 40);
        let ph = ((sh as f64 * 0.68) as i32).clamp(520, 680).min(sh - 40);
        let px = (sw - pw) / 2 + shift_x;
        let py = (sh - ph) / 2 + shift_y;
        let panel_rect = Rect::new(px, py, pw as u32, ph as u32);
        self.panel_rect = Some(panel_rect);

        canvas.set_draw_color(Color::RGBA(
            config::BG_PANEL.0,
            config::BG_PANEL.1,
            config::BG_PANEL.2,
            252,
        ));
        let _ = canvas.fill_rect(panel_rect);

        // Title
        let _ = fonts.draw_text(
            canvas,
            tc,
            title_pt,
            true,
            "Keybinds & Settings",
            Color::RGB(config::WHITE.0, config::WHITE.1, config::WHITE.2),
            px + pw / 2,
            py + 18,
            true,
        );

        let col_w = (pw - 48) / (KEYBINDS.len() as i32);
        let mut cx = px + 24;
        let top_y = py + 62;
        let key_font_h = fonts.height(key_pt, true);

        for (section_name, bindings) in KEYBINDS {
            let mut y = top_y;
            if let Some((_, hh)) = fonts.draw_text(
                canvas,
                tc,
                heading_pt,
                true,
                section_name,
                Color::RGB(config::VIOLET.0, config::VIOLET.1, config::VIOLET.2),
                cx,
                y,
                false,
            ) {
                y += hh as i32 + 8;
            }

            canvas.set_draw_color(Color::RGB(
                config::BORDER_BG.0,
                config::BORDER_BG.1,
                config::BORDER_BG.2,
            ));
            let _ = canvas.draw_line((cx, y), (cx + col_w - 20, y));
            y += 10;

            for (key_label, desc_label) in *bindings {
                let mut drew_icon = false;
                let mut kh = key_font_h;

                if section_name.contains("Gamepad") {
                    let low = key_label.to_lowercase();
                    let mapped = if low.contains("cross") {
                        Some("cross")
                    } else if low.contains("circle") {
                        Some("circle")
                    } else if low.contains("triangle") {
                        Some("triangle")
                    } else if low.contains("square") {
                        Some("square")
                    } else if low.contains("d-pad") {
                        Some("dpad")
                    } else if low.contains("l1") {
                        Some("l1")
                    } else if low.contains("l2") {
                        Some("l2")
                    } else if low.contains("create") {
                        Some("create")
                    } else if low.contains("touchpad") {
                        Some("touchpad")
                    } else {
                        None
                    };

                    if let Some(icon_name) = mapped {
                        if let Some(tex) = icons.get(tc, icon_name) {
                            let iy = y + (key_font_h - 16) / 2;
                            tex.set_alpha_mod(255);
                            let _ = canvas.copy(tex, None, Some(Rect::new(cx, iy, 16, 16)));
                            if let Some((_, h)) = fonts.draw_text(
                                canvas,
                                tc,
                                key_pt,
                                true,
                                key_label,
                                Color::RGB(config::CYAN.0, config::CYAN.1, config::CYAN.2),
                                cx + 22,
                                y,
                                false,
                            ) {
                                kh = h as i32;
                            }
                            drew_icon = true;
                        }
                    }
                }

                if !drew_icon {
                    if let Some((_, h)) = fonts.draw_text(
                        canvas,
                        tc,
                        key_pt,
                        true,
                        key_label,
                        Color::RGB(config::CYAN.0, config::CYAN.1, config::CYAN.2),
                        cx,
                        y,
                        false,
                    ) {
                        kh = h as i32;
                    }
                }

                y += kh + 1;
                if let Some((_, dh)) = fonts.draw_text(
                    canvas,
                    tc,
                    desc_pt,
                    false,
                    desc_label,
                    Color::RGB(config::GREY.0, config::GREY.1, config::GREY.2),
                    cx + 6,
                    y,
                    false,
                ) {
                    y += dh as i32 + 7;
                }
            }

            cx += col_w;
        }

        // Bottom close hint
        let hint_h = fonts.height(hint_pt, false);
        let _ = fonts.draw_text(
            canvas,
            tc,
            hint_pt,
            false,
            "Click any setting pill to toggle  ·  F1, Esc, or click outside to close",
            Color::RGB(config::GREY_DIM.0, config::GREY_DIM.1, config::GREY_DIM.2),
            px + pw / 2,
            py + ph - hint_h - 14,
            true,
        );

        // Settings strip (4 crisp equal-row clickable pills, never overflowing!)
        let strip_h = 34i32;
        let strip_y = py + ph - strip_h - hint_h - 28;
        canvas.set_draw_color(Color::RGB(
            config::BORDER_BG.0,
            config::BORDER_BG.1,
            config::BORDER_BG.2,
        ));
        let _ = canvas.draw_line((px + 24, strip_y - 12), (px + pw - 24, strip_y - 12));

        let ps_lbl = format!(
            "Pixel Shift: {}",
            if self.pixel_shift_enabled { "ON" } else { "OFF" }
        );
        let vsync_enabled = config::get_bool("general", "vsync");
        let fps_limit = config::get_int("general", "fps");
        let fps_lbl = if vsync_enabled {
            "FPS: VSYNC".to_string()
        } else {
            format!("FPS: {}", fps_limit)
        };
        let anim_enabled = config::get_bool("ui", "animations");
        let anim_lbl = format!("Animations: {}", if anim_enabled { "ON" } else { "OFF" });
        let sound_lbl = format!("Sound: {}", if audio_muted { "OFF" } else { "ON" });
        let bars_enabled = config::get_bool("ui", "show_bars");
        let bars_lbl = format!("Bars: {}", if bars_enabled { "ON" } else { "OFF" });

        let pills = [
            ("[P]", ps_lbl.as_str(), self.pixel_shift_enabled, KeybindsClick::TogglePixelShift),
            ("[F]", fps_lbl.as_str(), true, KeybindsClick::ToggleFps),
            ("[N]", anim_lbl.as_str(), anim_enabled, KeybindsClick::ToggleAnimations),
            ("[M]", sound_lbl.as_str(), !audio_muted, KeybindsClick::ToggleMute),
            ("[T]", bars_lbl.as_str(), bars_enabled, KeybindsClick::ToggleBars),
        ];

        let avail_w = pw - 48;
        let gap = 10;
        let pill_w = (avail_w - gap * (pills.len() as i32 - 1)) / (pills.len() as i32);
        let mut pill_x = px + 24;
        let (mx, my) = mouse_pos;

        for (key_txt, lbl_txt, active, click_act) in pills {
            let pill_rect = Rect::new(pill_x, strip_y, pill_w as u32, strip_h as u32);
            self.pill_rects.push((pill_rect, click_act));
            let hovered = pill_rect.contains_point((mx, my));

            if active {
                canvas.set_draw_color(Color::RGBA(
                    config::CYAN.0,
                    config::CYAN.1,
                    config::CYAN.2,
                    if hovered { 34 } else { 18 },
                ));
            } else {
                canvas.set_draw_color(Color::RGB(
                    if hovered {
                        config::BG_ELEVATED.0
                    } else {
                        config::BG_CARD.0
                    },
                    if hovered {
                        config::BG_ELEVATED.1
                    } else {
                        config::BG_CARD.1
                    },
                    if hovered {
                        config::BG_ELEVATED.2
                    } else {
                        config::BG_CARD.2
                    },
                ));
            }
            let _ = canvas.fill_rect(pill_rect);

            canvas.set_draw_color(Color::RGB(
                config::BORDER_BG.0,
                config::BORDER_BG.1,
                config::BORDER_BG.2,
            ));
            let _ = canvas.draw_rect(pill_rect);

            let full = format!("{}  {}", key_txt, lbl_txt);
            let txt_c = if active {
                config::CYAN
            } else if hovered {
                config::WHITE
            } else {
                config::GREY
            };
            let ty = strip_y + (strip_h - key_font_h) / 2;
            let _ = fonts.draw_text(
                canvas,
                tc,
                key_pt,
                true,
                &full,
                Color::RGB(txt_c.0, txt_c.1, txt_c.2),
                pill_x + pill_w / 2,
                ty,
                true,
            );

            pill_x += pill_w + gap;
        }

        // Panel border
        canvas.set_draw_color(Color::RGB(
            config::BORDER_BG.0,
            config::BORDER_BG.1,
            config::BORDER_BG.2,
        ));
        let _ = canvas.draw_rect(panel_rect);
    }
}
