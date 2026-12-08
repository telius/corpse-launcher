use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::PathBuf;
use std::sync::mpsc::{self, Sender};
use std::sync::{LazyLock, Mutex};
use std::thread;

use sdl2::image::LoadSurface;
use sdl2::pixels::{Color, PixelFormatEnum};
use sdl2::rect::Rect;
use sdl2::render::{BlendMode, Canvas, Texture, TextureCreator};
use sdl2::surface::Surface;
use sdl2::video::{Window, WindowContext};

use crate::config;
use crate::game::Game;
use crate::igdb;
use crate::sgdb;
use crate::ui::{wrap_text_clamped, FontCache};

const MAX_CACHED_TEXTURES: usize = 96;

pub struct OwnedTexture(pub Texture);

impl Drop for OwnedTexture {
    fn drop(&mut self) {
        unsafe {
            let ptr = self.0.raw();
            if !ptr.is_null() {
                sdl2::sys::SDL_DestroyTexture(ptr);
            }
        }
    }
}

struct DecodedImage {
    slug: String,
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

static FETCHING: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(|| Mutex::new(HashSet::new()));
static SGDB_FAILED: LazyLock<Mutex<HashSet<String>>> =
    LazyLock::new(|| Mutex::new(HashSet::new()));
static FETCHED_PATHS: LazyLock<Mutex<HashMap<String, PathBuf>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
static INVALIDATED_SLUGS: LazyLock<Mutex<HashSet<String>>> =
    LazyLock::new(|| Mutex::new(HashSet::new()));
static ART_TOASTS: LazyLock<Mutex<VecDeque<String>>> =
    LazyLock::new(|| Mutex::new(VecDeque::new()));

static DECODING_SLUGS: LazyLock<Mutex<HashSet<String>>> =
    LazyLock::new(|| Mutex::new(HashSet::new()));
static DECODED_QUEUE: LazyLock<Mutex<VecDeque<DecodedImage>>> =
    LazyLock::new(|| Mutex::new(VecDeque::new()));

static DECODE_TX: LazyLock<Mutex<Sender<(String, PathBuf)>>> = LazyLock::new(|| {
    let (tx, rx) = mpsc::channel::<(String, PathBuf)>();
    thread::spawn(move || {
        while let Ok((slug, path)) = rx.recv() {
            let decoded = decode_image_file(&path);
            if let Ok(mut set) = DECODING_SLUGS.lock() {
                set.remove(&slug);
            }
            if let Some((width, height, pixels)) = decoded {
                if let Ok(mut q) = DECODED_QUEUE.lock() {
                    q.push_back(DecodedImage {
                        slug,
                        width,
                        height,
                        pixels,
                    });
                }
            }
        }
    });
    Mutex::new(tx)
});

static SGDB_TX: LazyLock<Mutex<Sender<(String, String, Option<String>)>>> = LazyLock::new(|| {
    let (tx, rx) = mpsc::channel::<(String, String, Option<String>)>();
    thread::spawn(move || {
        while let Ok((slug, name, appid)) = rx.recv() {
            println!("[art] Fetching SGDB art: {:?}", name);
            let path = sgdb::fetch_art(&slug, appid.as_deref(), &name);

            if let Ok(mut fetching) = FETCHING.lock() {
                fetching.remove(&slug);
            }
            match path {
                Some(p) if p.exists() => {
                    println!(
                        "[art] SGDB done: {:?} → {:?}",
                        name,
                        p.file_name().unwrap_or_default()
                    );
                    if let Ok(mut fp) = FETCHED_PATHS.lock() {
                        fp.insert(slug.clone(), p);
                    }
                    invalidate(&slug);
                }
                _ => {
                    if let Ok(mut failed) = SGDB_FAILED.lock() {
                        failed.insert(slug);
                    }
                    println!("[art] SGDB no result: {:?}", name);
                }
            }
        }
    });
    Mutex::new(tx)
});

fn decode_image_file(path: &PathBuf) -> Option<(u32, u32, Vec<u8>)> {
    let surf = Surface::from_file(path).ok()?;
    let rgba = surf.convert_format(PixelFormatEnum::ABGR8888).ok()?;
    let w = rgba.width();
    let h = rgba.height();
    let pitch = rgba.pitch() as usize;
    let row_bytes = (w as usize) * 4;
    let raw = rgba.without_lock()?;
    let mut pixels = Vec::with_capacity(row_bytes * (h as usize));
    if pitch == row_bytes {
        pixels.extend_from_slice(&raw[..row_bytes * (h as usize)]);
    } else {
        for y in 0..(h as usize) {
            let start = y * pitch;
            pixels.extend_from_slice(&raw[start..start + row_bytes]);
        }
    }
    Some((w, h, pixels))
}

pub fn push_toast(msg: impl Into<String>) {
    if let Ok(mut q) = ART_TOASTS.lock() {
        q.push_back(msg.into());
    }
}

pub fn take_toast() -> Option<String> {
    ART_TOASTS.lock().ok()?.pop_front()
}

pub fn get_custom_art_path(slug: &str) -> Option<PathBuf> {
    let dir = config::custom_art_dir();
    for ext in [".png", ".jpg", ".jpeg", ".webp"] {
        let p = dir.join(format!("{}{}", slug, ext));
        if p.exists() {
            return Some(p);
        }
    }
    None
}

pub fn has_custom_art(slug: &str) -> bool {
    get_custom_art_path(slug).is_some()
}

pub fn remove_custom_art(slug: &str) -> bool {
    let dir = config::custom_art_dir();
    let mut removed = false;
    for ext in [".png", ".jpg", ".jpeg", ".webp"] {
        let p = dir.join(format!("{}{}", slug, ext));
        if p.exists() && fs::remove_file(&p).is_ok() {
            removed = true;
        }
    }
    if removed {
        invalidate(slug);
        push_toast("Custom art removed");
    }
    removed
}

pub fn invalidate(slug: &str) {
    if let Ok(mut inv) = INVALIDATED_SLUGS.lock() {
        inv.insert(slug.to_string());
    }
}

/// Compute a centered aspect-fill source rect so landscape/square images crop cleanly
/// into 2:3 portrait cards without stretching.
pub fn aspect_fill_src_rect(src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> Rect {
    if src_w == 0 || src_h == 0 || dst_w == 0 || dst_h == 0 {
        return Rect::new(0, 0, src_w.max(1), src_h.max(1));
    }
    let src_ratio = (src_w as f64) / (src_h as f64);
    let dst_ratio = (dst_w as f64) / (dst_h as f64);

    if (src_ratio - dst_ratio).abs() < 0.04 {
        return Rect::new(0, 0, src_w, src_h);
    }

    if src_ratio > dst_ratio {
        // Source is wider than destination -> crop left/right
        let crop_w = ((src_h as f64) * dst_ratio).round().clamp(1.0, src_w as f64) as u32;
        let x = ((src_w - crop_w) / 2) as i32;
        Rect::new(x, 0, crop_w, src_h)
    } else {
        // Source is taller than destination -> crop top/bottom
        let crop_h = ((src_w as f64) / dst_ratio).round().clamp(1.0, src_h as f64) as u32;
        let y = ((src_h - crop_h) / 2) as i32;
        Rect::new(0, y, src_w, crop_h)
    }
}

pub fn swap_to_next_art(game: &Game) -> bool {
    if has_custom_art(&game.slug) {
        push_toast("Remove custom art before cycling covers");
        return false;
    }
    if !sgdb::has_key() {
        push_toast("No SteamGridDB API key configured");
        return false;
    }
    let Some(sgdb_id) = sgdb::get_sgdb_id(&game.name, game.steam_appid.as_deref()) else {
        push_toast(format!("No SteamGridDB match for {}", game.name));
        return false;
    };

    let style = config::get_str("art", "sgdb_style");
    let dimensions = config::get_str("art", "sgdb_dimensions");
    let urls = sgdb::fetch_all_grid_urls(sgdb_id, &style, &dimensions);
    if urls.is_empty() {
        push_toast(format!("No alternate covers found for {}", game.name));
        return false;
    }

    let mut selections = config::load_art_selections();
    let current_url = selections.get(&game.slug).cloned().unwrap_or_default();
    let idx = urls.iter().position(|u| *u == current_url).unwrap_or(0);
    let next_idx = (idx + 1) % urls.len();
    let next_url = &urls[next_idx];

    let dest = sgdb::cache_path(&game.slug);
    if sgdb::download_url_to_path(next_url, &dest) {
        selections.insert(game.slug.clone(), next_url.clone());
        config::save_art_selections(&selections);
        if let Ok(mut fp) = FETCHED_PATHS.lock() {
            fp.insert(game.slug.clone(), dest);
        }
        invalidate(&game.slug);
        push_toast(format!("Cover {}/{} loaded", next_idx + 1, urls.len()));
        return true;
    }
    push_toast("Failed to download alternate cover");
    false
}

fn enqueue_sgdb_fetch(game: &Game) {
    let slug = game.slug.clone();
    let name = game.name.clone();
    let appid = game.steam_appid.clone();

    let should_send = {
        let Ok(mut fetching) = FETCHING.lock() else {
            return;
        };
        let Ok(failed) = SGDB_FAILED.lock() else {
            return;
        };
        if fetching.contains(&slug) || failed.contains(&slug) || !sgdb::has_key() {
            false
        } else {
            fetching.insert(slug.clone());
            true
        }
    };

    if should_send {
        if let Ok(tx) = SGDB_TX.lock() {
            let _ = tx.send((slug, name, appid));
        }
    }
}

fn enqueue_decode(slug: &str, path: PathBuf) {
    let should_send = {
        let Ok(mut set) = DECODING_SLUGS.lock() else {
            return;
        };
        if set.contains(slug) {
            false
        } else {
            set.insert(slug.to_string());
            true
        }
    };
    if should_send {
        if let Ok(tx) = DECODE_TX.lock() {
            let _ = tx.send((slug.to_string(), path));
        }
    }
}

struct CachedTex {
    tex: OwnedTexture,
    width: u32,
    height: u32,
    last_used: u64,
}

pub struct ArtCache {
    textures: HashMap<String, CachedTex>,
    tick: u64,
}

impl ArtCache {
    pub fn new() -> Self {
        Self {
            textures: HashMap::new(),
            tick: 0,
        }
    }

    pub fn process_pending(&mut self, tc: &TextureCreator<WindowContext>) -> bool {
        let mut changed = false;

        if let Ok(mut inv) = INVALIDATED_SLUGS.lock() {
            if !inv.is_empty() {
                for slug in inv.drain() {
                    self.textures.remove(&slug);
                }
                changed = true;
            }
        }

        // Upload up to 6 decoded images per frame for silky smooth responsiveness
        for _ in 0..6 {
            let next = DECODED_QUEUE.lock().ok().and_then(|mut q| q.pop_front());
            let Some(mut img) = next else {
                break;
            };
            let pitch = img.width * 4;
            if let Ok(surf) = Surface::from_data(
                img.pixels.as_mut_slice(),
                img.width,
                img.height,
                pitch,
                PixelFormatEnum::ABGR8888,
            ) {
                if let Ok(mut tex) = tc.create_texture_from_surface(&surf) {
                    tex.set_blend_mode(BlendMode::Blend);
                    self.evict_if_needed();
                    self.tick += 1;
                    self.textures.insert(
                        img.slug,
                        CachedTex {
                            tex: OwnedTexture(tex),
                            width: img.width,
                            height: img.height,
                            last_used: self.tick,
                        },
                    );
                    changed = true;
                }
            };
        }

        changed
    }

    fn evict_if_needed(&mut self) {
        if self.textures.len() < MAX_CACHED_TEXTURES {
            return;
        }
        if let Some(oldest_key) = self
            .textures
            .iter()
            .min_by_key(|(_, v)| v.last_used)
            .map(|(k, _)| k.clone())
        {
            self.textures.remove(&oldest_key);
        }
    }

    pub fn get_or_load_texture(
        &mut self,
        tc: &TextureCreator<WindowContext>,
        game: &Game,
    ) -> Option<(&mut Texture, u32, u32)> {
        self.process_pending(tc);

        // Always request IGDB metadata asynchronously regardless of whether art exists
        igdb::request_metadata_async(&game.name, &game.slug);

        if self.textures.contains_key(&game.slug) {
            self.tick += 1;
            let t = self.tick;
            if let Some(entry) = self.textures.get_mut(&game.slug) {
                entry.last_used = t;
                return Some((&mut entry.tex.0, entry.width, entry.height));
            }
        }

        let path = get_custom_art_path(&game.slug)
            .or_else(|| {
                FETCHED_PATHS
                    .lock()
                    .ok()
                    .and_then(|m| m.get(&game.slug).cloned())
            })
            .or_else(|| game.art_path.clone().filter(|p| p.exists()))
            .or_else(|| {
                let p = sgdb::cache_path(&game.slug);
                if p.exists() {
                    Some(p)
                } else {
                    None
                }
            });

        if let Some(p) = path {
            enqueue_decode(&game.slug, p);
            return None;
        }

        enqueue_sgdb_fetch(game);
        None
    }
}

#[allow(clippy::too_many_arguments)]
pub fn draw_placeholder<'ttf>(
    canvas: &mut Canvas<Window>,
    tc: &TextureCreator<WindowContext>,
    fonts: &mut FontCache<'ttf>,
    title_pt: u16,
    badge_pt: u16,
    game: &Game,
    rect: Rect,
    alpha_mod: u8,
) {
    let scale = (alpha_mod as f32) / 255.0;
    canvas.set_blend_mode(BlendMode::Blend);

    // Card background
    canvas.set_draw_color(Color::RGBA(
        config::BG_CARD.0,
        config::BG_CARD.1,
        config::BG_CARD.2,
        alpha_mod,
    ));
    let _ = canvas.fill_rect(rect);

    // Lightweight 8-band subtle violet top glow (instead of 180 draw_line calls)
    let bands = 8i32;
    let half_h = (rect.height() as i32 / 2).max(bands);
    let band_h = (half_h / bands).max(1);
    for b in 0..bands {
        let a = ((52.0 * (1.0 - (b as f32) / (bands as f32))) * scale) as u8;
        canvas.set_draw_color(Color::RGBA(
            config::VIOLET_DARK.0,
            config::VIOLET_DARK.1,
            config::VIOLET_DARK.2,
            a,
        ));
        let _ = canvas.fill_rect(Rect::new(
            rect.x(),
            rect.y() + b * band_h,
            rect.width(),
            band_h as u32,
        ));
    }

    // Subtle border
    canvas.set_draw_color(Color::RGBA(
        config::BORDER_BG.0,
        config::BORDER_BG.1,
        config::BORDER_BG.2,
        alpha_mod,
    ));
    let _ = canvas.draw_rect(rect);

    // Vertically centered wrapped title with ellipsis
    let max_w = (rect.width() as i32 - 20).max(20) as u32;
    let lines = {
        let tf = fonts.get_font(title_pt, true);
        wrap_text_clamped(&game.name, tf, max_w, 3)
    };
    let line_h = fonts.height(title_pt, true);
    let total_text_h = (lines.len() as i32) * (line_h + 3);
    let mut text_y = rect.y() + ((rect.height() as i32 - 28 - total_text_h) / 2).max(12);
    for line in &lines {
        if let Some((_, h)) = fonts.draw_text(
            canvas,
            tc,
            title_pt,
            true,
            line,
            Color::RGBA(
                config::WHITE.0,
                config::WHITE.1,
                config::WHITE.2,
                alpha_mod,
            ),
            rect.x() + (rect.width() as i32) / 2,
            text_y,
            true,
        ) {
            text_y += h as i32 + 3;
        }
    }

    // Platform badge at bottom
    let label = game.display_platform_label().to_uppercase();
    if let Ok((tw, th)) = fonts.size_of(badge_pt, false, &label) {
        let _ = fonts.draw_text(
            canvas,
            tc,
            badge_pt,
            false,
            &label,
            Color::RGBA(
                config::GREY_DIM.0,
                config::GREY_DIM.1,
                config::GREY_DIM.2,
                alpha_mod,
            ),
            rect.x() + (rect.width() as i32 - tw as i32) / 2,
            rect.y() + rect.height() as i32 - th as i32 - 10,
            false,
        );
    }
}
