use crate::model::{MouseBtn, Target};

pub struct KeyDef {
    pub name: &'static str,
    pub scan: u16,
    pub ext: bool,
}

const fn k(name: &'static str, scan: u16) -> KeyDef {
    KeyDef { name, scan, ext: false }
}
const fn e(name: &'static str, scan: u16) -> KeyDef {
    KeyDef { name, scan, ext: true }
}

pub static KEYS: &[KeyDef] = &[
    k("esc", 0x01),
    k("1", 0x02), k("2", 0x03), k("3", 0x04), k("4", 0x05), k("5", 0x06),
    k("6", 0x07), k("7", 0x08), k("8", 0x09), k("9", 0x0A), k("0", 0x0B),
    k("minus", 0x0C), k("equals", 0x0D), k("backspace", 0x0E), k("tab", 0x0F),
    k("q", 0x10), k("w", 0x11), k("e", 0x12), k("r", 0x13), k("t", 0x14),
    k("y", 0x15), k("u", 0x16), k("i", 0x17), k("o", 0x18), k("p", 0x19),
    k("lbracket", 0x1A), k("rbracket", 0x1B), k("enter", 0x1C), k("lctrl", 0x1D),
    k("a", 0x1E), k("s", 0x1F), k("d", 0x20), k("f", 0x21), k("g", 0x22),
    k("h", 0x23), k("j", 0x24), k("k", 0x25), k("l", 0x26),
    k("semicolon", 0x27), k("quote", 0x28), k("grave", 0x29), k("lshift", 0x2A),
    k("backslash", 0x2B),
    k("z", 0x2C), k("x", 0x2D), k("c", 0x2E), k("v", 0x2F), k("b", 0x30),
    k("n", 0x31), k("m", 0x32), k("comma", 0x33), k("period", 0x34), k("slash", 0x35),
    k("rshift", 0x36), k("nummul", 0x37), k("lalt", 0x38), k("space", 0x39),
    k("capslock", 0x3A),
    k("f1", 0x3B), k("f2", 0x3C), k("f3", 0x3D), k("f4", 0x3E), k("f5", 0x3F),
    k("f6", 0x40), k("f7", 0x41), k("f8", 0x42), k("f9", 0x43), k("f10", 0x44),
    k("numlock", 0x45), k("scrolllock", 0x46),
    k("num7", 0x47), k("num8", 0x48), k("num9", 0x49), k("numminus", 0x4A),
    k("num4", 0x4B), k("num5", 0x4C), k("num6", 0x4D), k("numplus", 0x4E),
    k("num1", 0x4F), k("num2", 0x50), k("num3", 0x51), k("num0", 0x52), k("numdot", 0x53),
    k("f11", 0x57), k("f12", 0x58),
    e("numenter", 0x1C), e("rctrl", 0x1D), e("numdiv", 0x35), e("printscreen", 0x37),
    e("ralt", 0x38),
    e("home", 0x47), e("up", 0x48), e("pageup", 0x49), e("left", 0x4B), e("right", 0x4D),
    e("end", 0x4F), e("down", 0x50), e("pagedown", 0x51), e("insert", 0x52), e("delete", 0x53),
    e("lwin", 0x5B), e("rwin", 0x5C), e("menu", 0x5D),
];

const MOUSE_NAMES: &[(&str, MouseBtn)] = &[
    ("mouse_left", MouseBtn::Left),
    ("mouse_right", MouseBtn::Right),
    ("mouse_middle", MouseBtn::Middle),
    ("mouse_x1", MouseBtn::X1),
    ("mouse_x2", MouseBtn::X2),
];

fn alias(n: &str) -> &str {
    match n {
        "ctrl" | "control" => "lctrl",
        "shift" => "lshift",
        "alt" => "lalt",
        "return" => "enter",
        "escape" => "esc",
        "del" => "delete",
        "ins" => "insert",
        "pgup" => "pageup",
        "pgdn" => "pagedown",
        "caps" => "capslock",
        "win" => "lwin",
        _ => n,
    }
}

pub fn find_key(name: &str) -> Option<(u16, bool)> {
    let low = name.trim().to_lowercase();
    let n = alias(&low);
    for key in KEYS {
        if key.name == n {
            return Some((key.scan, key.ext));
        }
    }
    if let Some(rest) = n.strip_prefix("sc_e0_") {
        return u16::from_str_radix(rest, 16).ok().map(|s| (s, true));
    }
    if let Some(rest) = n.strip_prefix("sc_") {
        return u16::from_str_radix(rest, 16).ok().map(|s| (s, false));
    }
    None
}

pub fn key_name(scan: u16, ext: bool) -> String {
    for key in KEYS {
        if key.scan == scan && key.ext == ext {
            return key.name.to_string();
        }
    }
    if ext {
        format!("sc_e0_{:02x}", scan)
    } else {
        format!("sc_{:02x}", scan)
    }
}

pub fn parse_target(s: &str) -> Option<Target> {
    let low = s.trim().to_lowercase();
    for (name, btn) in MOUSE_NAMES {
        if *name == low {
            return Some(Target::Mouse(*btn));
        }
    }
    find_key(s).map(|(scan, ext)| Target::Key { scan, ext })
}

pub fn target_name(t: &Target) -> String {
    match t {
        Target::Key { scan, ext } => key_name(*scan, *ext),
        Target::Mouse(b) => {
            for (name, btn) in MOUSE_NAMES {
                if btn == b {
                    return name.to_string();
                }
            }
            "mouse_left".to_string()
        }
    }
}
