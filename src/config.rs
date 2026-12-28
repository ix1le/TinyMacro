use std::path::{Path, PathBuf};

use crate::model::PathMode;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HkSlot {
    Rec,
    Play,
    Cut,
}

impl HkSlot {
    pub const ALL: [HkSlot; 3] = [HkSlot::Rec, HkSlot::Play, HkSlot::Cut];
}

#[derive(Clone, Debug)]
pub struct Config {
    pub hk_rec: u16,
    pub hk_play: u16,
    pub hk_cut: u16,
    pub speed: f64,
    pub mouse_mode: PathMode,
    pub always_on_top: bool,
}

impl Config {
    pub fn new() -> Self {
        Config {
            hk_rec: 0x77,
            hk_play: 0x79,
            hk_cut: 0x78,
            speed: 1.0,
            mouse_mode: PathMode::Rel,
            always_on_top: false,
        }
    }

    pub fn get(&self, s: HkSlot) -> u16 {
        match s {
            HkSlot::Rec => self.hk_rec,
            HkSlot::Play => self.hk_play,
            HkSlot::Cut => self.hk_cut,
        }
    }

    pub fn set(&mut self, s: HkSlot, vk: u16) {
        match s {
            HkSlot::Rec => self.hk_rec = vk,
            HkSlot::Play => self.hk_play = vk,
            HkSlot::Cut => self.hk_cut = vk,
        }
    }

    pub fn slot_of(&self, vk: u16) -> Option<HkSlot> {
        HkSlot::ALL.into_iter().find(|&s| self.get(s) == vk)
    }

    pub fn to_toml(&self, last_file: Option<&Path>) -> String {
        let quote = |s: &str| toml::Value::String(s.to_string()).to_string();
        let last = last_file.map_or(String::new(), |p| format!("last_file = {}\n\n", quote(&p.to_string_lossy())));
        format!(
            "# TinyMacro settings\n\n{last}[playback]\nspeed = {:?}\nmouse = {}   # rel = raw input, abs = screen coordinates\n\n[hotkeys]\nrecord = {}\nplay = {}\nsplit = {}\n\n[window]\nalways_on_top = {}\n",
            self.speed,
            quote(self.mouse_mode.name()),
            quote(&vk_name(self.hk_rec)),
            quote(&vk_name(self.hk_play)),
            quote(&vk_name(self.hk_cut)),
            self.always_on_top,
        )
    }

    pub fn from_toml(text: &str) -> Option<(Config, Option<PathBuf>)> {
        let t: toml::Table = text.parse().ok()?;
        let get = |section: &str, key: &str| t.get(section).and_then(|s| s.get(key));
        let mut c = Config::new();
        if let Some(v) = get("playback", "speed").and_then(|v| v.as_float().or(v.as_integer().map(|i| i as f64))) {
            if v > 0.0 && v.is_finite() {
                c.speed = v;
            }
        }
        if get("playback", "mouse").and_then(|v| v.as_str()) == Some("abs") {
            c.mouse_mode = PathMode::Abs;
        }
        for (name, slot) in [("record", HkSlot::Rec), ("play", HkSlot::Play), ("split", HkSlot::Cut)] {
            if let Some(vk) = get("hotkeys", name).and_then(|v| v.as_str()).and_then(vk_code) {
                c.set(slot, vk);
            }
        }
        c.always_on_top = get("window", "always_on_top").and_then(|v| v.as_bool()).unwrap_or(false);
        let last = t.get("last_file").and_then(|v| v.as_str()).map(PathBuf::from);
        Some((c, last))
    }
}

fn base_name(vk: u16) -> String {
    match vk {
        0x70..=0x87 => format!("F{}", vk - 0x6F),
        0x41..=0x5A | 0x30..=0x39 => ((vk as u8) as char).to_string(),
        0x60..=0x69 => format!("Num{}", vk - 0x60),
        0x10 => "Shift".to_string(),
        0x11 => "Ctrl".to_string(),
        0x12 => "Alt".to_string(),
        0x08 => "Backspace".to_string(),
        0x09 => "Tab".to_string(),
        0x0D => "Enter".to_string(),
        0x13 => "Pause".to_string(),
        0x1B => "Esc".to_string(),
        0x20 => "Space".to_string(),
        0x21 => "PgUp".to_string(),
        0x22 => "PgDn".to_string(),
        0x23 => "End".to_string(),
        0x24 => "Home".to_string(),
        0x25 => "Left".to_string(),
        0x26 => "Up".to_string(),
        0x27 => "Right".to_string(),
        0x28 => "Down".to_string(),
        0x2C => "PrintScreen".to_string(),
        0x2D => "Insert".to_string(),
        0x2E => "Delete".to_string(),
        0x91 => "ScrollLock".to_string(),
        0xC0 => "`".to_string(),
        _ => format!("VK{:02X}", vk),
    }
}

pub const MOD_CTRL: u16 = 0x100;
pub const MOD_SHIFT: u16 = 0x200;
pub const MOD_ALT: u16 = 0x400;

pub fn mod_bit(vk: u16) -> u16 {
    match vk {
        0x10 | 0xA0 | 0xA1 => MOD_SHIFT,
        0x11 | 0xA2 | 0xA3 => MOD_CTRL,
        0x12 | 0xA4 | 0xA5 => MOD_ALT,
        _ => 0,
    }
}

pub fn vk_name(code: u16) -> String {
    let mut s = String::new();
    if code & MOD_CTRL != 0 {
        s.push_str("Ctrl+");
    }
    if code & MOD_SHIFT != 0 {
        s.push_str("Shift+");
    }
    if code & MOD_ALT != 0 {
        s.push_str("Alt+");
    }
    s.push_str(&base_name(code & 0xFF));
    s
}

fn vk_code(name: &str) -> Option<u16> {
    let mut parts: Vec<&str> = name.split('+').map(str::trim).collect();
    let key = parts.pop()?;
    let mut code = (1..=0xFFu16).find(|vk| base_name(*vk).eq_ignore_ascii_case(key))?;
    for m in parts {
        code |= match m.to_ascii_lowercase().as_str() {
            "ctrl" => MOD_CTRL,
            "shift" => MOD_SHIFT,
            "alt" => MOD_ALT,
            _ => return None,
        };
    }
    Some(code)
}
