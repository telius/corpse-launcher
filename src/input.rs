use std::collections::HashMap;
use std::time::Instant;

use sdl2::controller::{Axis, Button, GameController};
use sdl2::event::{Event, WindowEvent};
use sdl2::keyboard::{Keycode, Mod};
use sdl2::mouse::MouseButton;
use sdl2::{EventPump, GameControllerSubsystem};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    NavUp,
    NavDown,
    NavLeft,
    NavRight,
    NavHome,
    NavEnd,
    Confirm,
    Back,
    Details,
    Hide,
    ToggleFavorite,
    ShowHidden,
    FilterPrev,
    FilterNext,
    CycleSort,
    StartSearch,
    TextInput(String),
    TextBackspace,
    PageLeft,
    PageRight,
    Refresh,
    Quit,
    Help,
    TogglePixelshift,
    ToggleFps,
    ToggleAnimations,
    ToggleMute,
    ToggleBars,
    MouseClick,
    MouseDoubleClick,
    MouseRightClick,
    ScrollUp,
    ScrollDown,
    MouseHover,
    FocusGained,
    FocusLost,
}

const STICK_DEADZONE: f32 = 0.30;
const TRIGGER_THRESHOLD: f32 = 0.50;
const STICK_REPEAT_INIT: f64 = 0.25;
const STICK_REPEAT_RATE: f64 = 0.08;

const DPAD_REPEAT_INIT: f64 = 0.22;
const DPAD_REPEAT_RATE: f64 = 0.06;

const KEY_REPEAT_INIT: f64 = 0.22;
const KEY_REPEAT_RATE: f64 = 0.05;

#[derive(Clone, Default)]
struct RepeatState {
    action: Option<Action>,
    timer: f64,
    phase: u8,
}

pub struct InputHandler {
    gc_sub: Option<GameControllerSubsystem>,
    controllers: HashMap<u32, GameController>,
    dpad_held: Vec<Action>,
    dpad_repeat: RepeatState,
    stick_dir: (i32, i32),
    stick_repeat: RepeatState,
    l2_pressed: bool,
    r2_pressed: bool,
    held_keys: Vec<Keycode>,
    key_repeat: RepeatState,
    pub mouse_pos: (i32, i32),
    last_click_time: Option<Instant>,
    last_click_pos: (i32, i32),
    pub has_focus: bool,
    pub mouse_in_window: bool,
    pub last_input_gamepad: bool,
    pub search_active: bool,
    focus_ignore_until: Option<Instant>,
}

impl InputHandler {
    pub fn new(gc_sub: Option<GameControllerSubsystem>) -> Self {
        let mut handler = Self {
            gc_sub,
            controllers: HashMap::new(),
            dpad_held: Vec::new(),
            dpad_repeat: RepeatState::default(),
            stick_dir: (0, 0),
            stick_repeat: RepeatState::default(),
            l2_pressed: false,
            r2_pressed: false,
            held_keys: Vec::new(),
            key_repeat: RepeatState::default(),
            mouse_pos: (0, 0),
            last_click_time: None,
            last_click_pos: (0, 0),
            has_focus: false,
            mouse_in_window: false,
            last_input_gamepad: false,
            search_active: false,
            focus_ignore_until: None,
        };
        handler.init_controllers();
        handler
    }

    fn init_controllers(&mut self) {
        let Some(ref gc) = self.gc_sub else {
            return;
        };
        let count = gc.num_joysticks().unwrap_or(0);
        for idx in 0..count {
            if gc.is_game_controller(idx) {
                match gc.open(idx) {
                    Ok(c) => {
                        let id = c.instance_id();
                        println!("[input] GameController connected: {} (id={})", c.name(), id);
                        self.controllers.insert(id, c);
                    }
                    Err(e) => {
                        println!("[input] Could not open GameController {}: {}", idx, e);
                    }
                }
            }
        }
        if self.controllers.is_empty() {
            println!("[input] No GameController detected. Keyboard + mouse navigation.");
        }
    }

    pub fn suppress_focus_briefly(&mut self, dur_ms: u64) {
        self.focus_ignore_until = Some(Instant::now() + std::time::Duration::from_millis(dur_ms));
        self.on_focus_lost();
    }

    pub fn has_active_repeat(&self) -> bool {
        !self.held_keys.is_empty()
            || !self.dpad_held.is_empty()
            || self.stick_dir != (0, 0)
    }

    fn stick_direction(&self) -> (i32, i32) {
        for c in self.controllers.values() {
            let ax = c.axis(Axis::LeftX) as f32 / 32768.0;
            let ay = c.axis(Axis::LeftY) as f32 / 32768.0;
            let abs_x = ax.abs();
            let abs_y = ay.abs();
            if abs_x >= STICK_DEADZONE || abs_y >= STICK_DEADZONE {
                // Dominant axis wins so slight vertical drift never blocks left/right
                if abs_x > abs_y {
                    return (if ax > 0.0 { 1 } else { -1 }, 0);
                } else {
                    return (0, if ay > 0.0 { 1 } else { -1 });
                }
            }
        }
        (0, 0)
    }

    fn action_from_stick(&self) -> Option<Action> {
        match self.stick_dir {
            (0, -1) => Some(Action::NavUp),
            (0, 1) => Some(Action::NavDown),
            (-1, 0) => Some(Action::NavLeft),
            (1, 0) => Some(Action::NavRight),
            _ => None,
        }
    }

    fn map_key(key: Keycode, keymod: Mod, search_active: bool) -> Option<Action> {
        if search_active {
            return match key {
                Keycode::Escape => Some(Action::Back),
                Keycode::Return | Keycode::KpEnter => Some(Action::Confirm),
                Keycode::Backspace => Some(Action::TextBackspace),
                Keycode::Up => Some(Action::NavUp),
                Keycode::Down => Some(Action::NavDown),
                Keycode::Left => Some(Action::NavLeft),
                Keycode::Right => Some(Action::NavRight),
                _ => None,
            };
        }

        if keymod.intersects(Mod::LCTRLMOD | Mod::RCTRLMOD) {
            return match key {
                Keycode::F => Some(Action::StartSearch),
                Keycode::R => Some(Action::Refresh),
                _ => None,
            };
        }

        match key {
            Keycode::Up | Keycode::W => Some(Action::NavUp),
            Keycode::Down | Keycode::S => Some(Action::NavDown),
            Keycode::Left | Keycode::A => Some(Action::NavLeft),
            Keycode::Right | Keycode::D => Some(Action::NavRight),
            Keycode::Home => Some(Action::NavHome),
            Keycode::End => Some(Action::NavEnd),
            Keycode::Return | Keycode::KpEnter | Keycode::Space => Some(Action::Confirm),
            Keycode::Escape => Some(Action::Back),
            Keycode::F5 => Some(Action::Refresh),
            Keycode::F1 => Some(Action::Help),
            Keycode::H => Some(Action::Hide),
            Keycode::B => Some(Action::ToggleFavorite),
            Keycode::Tab => Some(Action::ShowHidden),
            Keycode::I => Some(Action::Details),
            Keycode::Slash => Some(Action::StartSearch),
            Keycode::LeftBracket => Some(Action::FilterPrev),
            Keycode::RightBracket => Some(Action::FilterNext),
            Keycode::O => Some(Action::CycleSort),
            Keycode::PageUp => Some(Action::PageLeft),
            Keycode::PageDown => Some(Action::PageRight),
            Keycode::P => Some(Action::TogglePixelshift),
            Keycode::F => Some(Action::ToggleFps),
            Keycode::N => Some(Action::ToggleAnimations),
            Keycode::M => Some(Action::ToggleMute),
            Keycode::T => Some(Action::ToggleBars),
            _ => None,
        }
    }

    fn is_repeatable_key(key: Keycode) -> bool {
        matches!(
            key,
            Keycode::Up
                | Keycode::Down
                | Keycode::Left
                | Keycode::Right
                | Keycode::W
                | Keycode::S
                | Keycode::A
                | Keycode::D
        )
    }

    fn map_dpad_button(btn: Button) -> Option<Action> {
        match btn {
            Button::DPadUp => Some(Action::NavUp),
            Button::DPadDown => Some(Action::NavDown),
            Button::DPadLeft => Some(Action::NavLeft),
            Button::DPadRight => Some(Action::NavRight),
            _ => None,
        }
    }

    fn map_controller_button(btn: Button) -> Option<Action> {
        match btn {
            Button::A => Some(Action::Confirm),         // PS5 Cross
            Button::B => Some(Action::Back),            // PS5 Circle
            Button::Y => Some(Action::Details),         // PS5 Triangle
            Button::X => Some(Action::Hide),            // PS5 Square
            Button::LeftShoulder => Some(Action::FilterPrev),  // L1
            Button::RightShoulder => Some(Action::FilterNext), // R1
            Button::Back => Some(Action::ShowHidden),   // Create
            Button::Start => Some(Action::Refresh),     // Options
            Button::LeftStick => Some(Action::CycleSort),      // L3
            Button::RightStick => Some(Action::ToggleFavorite), // R3
            Button::Touchpad => Some(Action::Help),     // Touchpad click
            _ => None,
        }
    }

    pub fn on_focus_lost(&mut self) {
        self.has_focus = false;
        self.held_keys.clear();
        self.key_repeat = RepeatState::default();
        self.dpad_held.clear();
        self.dpad_repeat = RepeatState::default();
        self.stick_dir = (0, 0);
        self.stick_repeat = RepeatState::default();
        self.l2_pressed = false;
        self.r2_pressed = false;
        if let Some(ref gc) = self.gc_sub {
            gc.set_event_state(false);
        }
    }

    pub fn on_focus_gained(&mut self) {
        if let Some(until) = self.focus_ignore_until {
            if Instant::now() < until {
                return;
            }
            self.focus_ignore_until = None;
        }
        self.has_focus = true;
        if let Some(ref gc) = self.gc_sub {
            gc.set_event_state(true);
        }
        self.stick_dir = self.stick_direction();
    }

    fn handle_event(&mut self, event: Event, actions: &mut Vec<Action>) {
        match event {
            Event::Quit { .. } => actions.push(Action::Quit),

            Event::TextInput { text, .. } if self.has_focus && self.search_active => {
                if !text.is_empty() {
                    self.last_input_gamepad = false;
                    actions.push(Action::TextInput(text));
                }
            }

            Event::KeyDown {
                keycode: Some(key),
                keymod,
                repeat,
                ..
            } if self.has_focus => {
                self.last_input_gamepad = false;
                if repeat {
                    if self.search_active && key == Keycode::Backspace {
                        actions.push(Action::TextBackspace);
                    }
                    return;
                }
                if let Some(act) = Self::map_key(key, keymod, self.search_active) {
                    actions.push(act.clone());
                    if Self::is_repeatable_key(key) && !self.search_active {
                        self.held_keys.retain(|&k| k != key);
                        self.held_keys.push(key);
                        self.key_repeat = RepeatState {
                            action: Some(act),
                            timer: 0.0,
                            phase: 0,
                        };
                    }
                }
            }

            Event::KeyUp {
                keycode: Some(key), ..
            } => {
                let was_active = self.held_keys.last().copied() == Some(key);
                self.held_keys.retain(|&k| k != key);
                if self.held_keys.is_empty() {
                    self.key_repeat = RepeatState::default();
                } else if was_active {
                    if let Some(&prev_k) = self.held_keys.last() {
                        if let Some(act) = Self::map_key(prev_k, Mod::NOMOD, false) {
                            self.key_repeat = RepeatState {
                                action: Some(act),
                                timer: 0.0,
                                phase: 0,
                            };
                        }
                    }
                }
            }

            Event::MouseButtonDown {
                mouse_btn,
                clicks,
                x,
                y,
                ..
            } => {
                self.last_input_gamepad = false;
                match mouse_btn {
                    MouseButton::Left => {
                        self.mouse_pos = (x, y);
                        let now = Instant::now();
                        let fast_repeat = self
                            .last_click_time
                            .map(|t| now.duration_since(t).as_millis() <= 380)
                            .unwrap_or(false);
                        let dx = x - self.last_click_pos.0;
                        let dy = y - self.last_click_pos.1;
                        let near = (dx * dx + dy * dy) <= 144;
                        if clicks >= 2 || (fast_repeat && near) {
                            self.last_click_time = None;
                            actions.push(Action::MouseDoubleClick);
                        } else {
                            self.last_click_time = Some(now);
                            self.last_click_pos = (x, y);
                            actions.push(Action::MouseClick);
                        }
                    }
                    MouseButton::Right => {
                        self.mouse_pos = (x, y);
                        actions.push(Action::MouseRightClick);
                    }
                    _ => {}
                }
            }

            Event::MouseWheel { y, .. } => {
                self.last_input_gamepad = false;
                if y > 0 {
                    actions.push(Action::ScrollUp);
                } else if y < 0 {
                    actions.push(Action::ScrollDown);
                }
            }

            Event::MouseMotion { x, y, .. } => {
                self.mouse_pos = (x, y);
                actions.push(Action::MouseHover);
            }

            Event::ControllerButtonDown { button, .. } if self.has_focus => {
                self.last_input_gamepad = true;
                if let Some(dpad_act) = Self::map_dpad_button(button) {
                    actions.push(dpad_act.clone());
                    self.dpad_held.retain(|a| a != &dpad_act);
                    self.dpad_held.push(dpad_act.clone());
                    self.dpad_repeat = RepeatState {
                        action: Some(dpad_act),
                        timer: 0.0,
                        phase: 0,
                    };
                } else if let Some(act) = Self::map_controller_button(button) {
                    actions.push(act);
                }
            }

            Event::ControllerButtonUp { button, .. } => {
                if let Some(dpad_act) = Self::map_dpad_button(button) {
                    let was_active = self.dpad_held.last() == Some(&dpad_act);
                    self.dpad_held.retain(|a| a != &dpad_act);
                    if self.dpad_held.is_empty() {
                        self.dpad_repeat = RepeatState::default();
                    } else if was_active {
                        if let Some(prev) = self.dpad_held.last().cloned() {
                            self.dpad_repeat = RepeatState {
                                action: Some(prev),
                                timer: 0.0,
                                phase: 0,
                            };
                        }
                    }
                }
            }

            Event::ControllerAxisMotion { axis, value, .. } if self.has_focus => {
                let norm = value as f32 / 32767.0;
                match axis {
                    Axis::TriggerLeft => {
                        let down = norm >= TRIGGER_THRESHOLD;
                        if down && !self.l2_pressed {
                            self.last_input_gamepad = true;
                            actions.push(Action::PageLeft);
                        }
                        self.l2_pressed = down;
                    }
                    Axis::TriggerRight => {
                        let down = norm >= TRIGGER_THRESHOLD;
                        if down && !self.r2_pressed {
                            self.last_input_gamepad = true;
                            actions.push(Action::PageRight);
                        }
                        self.r2_pressed = down;
                    }
                    _ => {}
                }
            }

            Event::ControllerDeviceAdded { which, .. } => {
                if let Some(ref gc) = self.gc_sub {
                    if let Ok(c) = gc.open(which) {
                        let id = c.instance_id();
                        println!("[input] GameController added: {} (id={})", c.name(), id);
                        self.controllers.insert(id, c);
                    }
                }
            }

            Event::ControllerDeviceRemoved { which, .. } => {
                if self.controllers.remove(&which).is_some() {
                    println!("[input] GameController removed (id={})", which);
                }
            }

            Event::Window { win_event, .. } => match win_event {
                WindowEvent::FocusGained => {
                    self.on_focus_gained();
                    actions.push(Action::FocusGained);
                }
                WindowEvent::FocusLost => {
                    self.on_focus_lost();
                    actions.push(Action::FocusLost);
                }
                WindowEvent::Enter => {
                    self.mouse_in_window = true;
                    actions.push(Action::FocusGained);
                }
                WindowEvent::Shown | WindowEvent::Restored | WindowEvent::Exposed => {
                    actions.push(Action::FocusGained);
                }
                WindowEvent::Leave => {
                    self.mouse_in_window = false;
                }
                _ => {}
            },

            _ => {}
        }
    }

    pub fn poll(
        &mut self,
        event_pump: &mut EventPump,
        window_focused: bool,
        dt: f64,
        wait_timeout_ms: u32,
    ) -> Vec<Action> {
        let mut actions = Vec::new();

        if let Some(until) = self.focus_ignore_until {
            if Instant::now() >= until {
                self.focus_ignore_until = None;
            }
        }
        let allow_focus = self.focus_ignore_until.is_none();
        if window_focused != self.has_focus {
            if window_focused && allow_focus {
                self.on_focus_gained();
                actions.push(Action::FocusGained);
            } else if !window_focused {
                self.on_focus_lost();
                actions.push(Action::FocusLost);
            }
        }

        if wait_timeout_ms > 0 {
            if let Some(first) = event_pump.wait_event_timeout(wait_timeout_ms) {
                self.handle_event(first, &mut actions);
            }
        }
        let queued: Vec<Event> = event_pump.poll_iter().collect();
        for ev in queued {
            self.handle_event(ev, &mut actions);
        }

        if !self.has_focus {
            return actions;
        }

        // Keyboard repeat
        if !self.held_keys.is_empty() && !self.search_active {
            if let Some(act) = self.key_repeat.action.clone() {
                self.key_repeat.timer += dt;
                let threshold = if self.key_repeat.phase == 0 {
                    KEY_REPEAT_INIT
                } else {
                    KEY_REPEAT_RATE
                };
                if self.key_repeat.timer >= threshold {
                    self.key_repeat.timer = 0.0;
                    self.key_repeat.phase = 1;
                    actions.push(act);
                }
            }
        }

        // D-Pad repeat
        if !self.dpad_held.is_empty() {
            if let Some(act) = self.dpad_repeat.action.clone() {
                self.dpad_repeat.timer += dt;
                let threshold = if self.dpad_repeat.phase == 0 {
                    DPAD_REPEAT_INIT
                } else {
                    DPAD_REPEAT_RATE
                };
                if self.dpad_repeat.timer >= threshold {
                    self.dpad_repeat.timer = 0.0;
                    self.dpad_repeat.phase = 1;
                    actions.push(act);
                }
            }
        }

        // Left stick continuous state
        let new_stick_dir = self.stick_direction();
        if new_stick_dir != self.stick_dir {
            self.stick_dir = new_stick_dir;
            self.stick_repeat = RepeatState::default();
            if let Some(act) = self.action_from_stick() {
                self.last_input_gamepad = true;
                actions.push(act.clone());
                self.stick_repeat = RepeatState {
                    action: Some(act),
                    timer: 0.0,
                    phase: 0,
                };
            }
        }

        // Stick repeat
        if let Some(act) = self.stick_repeat.action.clone() {
            self.stick_repeat.timer += dt;
            let threshold = if self.stick_repeat.phase == 0 {
                STICK_REPEAT_INIT
            } else {
                STICK_REPEAT_RATE
            };
            if self.stick_repeat.timer >= threshold {
                self.stick_repeat.timer = 0.0;
                self.stick_repeat.phase = 1;
                if self.action_from_stick() == Some(act.clone()) {
                    actions.push(act);
                } else {
                    self.stick_repeat = RepeatState::default();
                }
            }
        }

        actions
    }
}
