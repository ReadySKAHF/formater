//! Сочетание клавиш для вызова меню: разбор строки конфига (`"Ctrl+Alt+F"`),
//! вывод обратно и преобразование клавиш winit в виртуальные коды Windows.

use std::fmt;
use winit::keyboard::KeyCode;

pub const MOD_ALT: u32 = 0x1;
pub const MOD_CTRL: u32 = 0x2;
pub const MOD_SHIFT: u32 = 0x4;
pub const MOD_WIN: u32 = 0x8;

/// Порядок модификаторов в записи сочетания.
const MODS: [(u32, &str); 4] = [(MOD_CTRL, "Ctrl"), (MOD_ALT, "Alt"), (MOD_SHIFT, "Shift"), (MOD_WIN, "Win")];

/// Клавиши с собственными названиями (остальные — буквы, цифры и F1–F24).
const NAMED: [(&str, u32); 13] = [
    ("Space", 0x20),
    ("Tab", 0x09),
    ("Insert", 0x2D),
    ("Delete", 0x2E),
    ("Home", 0x24),
    ("End", 0x23),
    ("PageUp", 0x21),
    ("PageDown", 0x22),
    ("Left", 0x25),
    ("Up", 0x26),
    ("Right", 0x27),
    ("Down", 0x28),
    ("`", 0xC0),
];

const VK_F1: u32 = 0x70;
const VK_F24: u32 = 0x87;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Hotkey {
    /// Комбинация `MOD_*`.
    pub mods: u32,
    /// Виртуальный код клавиши Windows.
    pub vk: u32,
}

impl Default for Hotkey {
    fn default() -> Self {
        Hotkey { mods: MOD_ALT, vk: u32::from(b'F') }
    }
}

impl Hotkey {
    pub fn parse(text: &str) -> Option<Hotkey> {
        let mut mods = 0;
        let mut vk = None;
        for token in text.split('+').map(str::trim).filter(|t| !t.is_empty()) {
            if let Some(&(bit, _)) = MODS.iter().find(|(_, name)| name.eq_ignore_ascii_case(token)) {
                mods |= bit;
            } else if vk.replace(key_vk(token)?).is_some() {
                return None; // две основные клавиши
            }
        }
        let hotkey = Hotkey { mods, vk: vk? };
        hotkey.is_valid().then_some(hotkey)
    }

    /// Одиночную букву, цифру или пробел занять нельзя — иначе они перестанут печататься;
    /// F-клавиши и навигация допустимы и без модификаторов.
    pub fn is_valid(&self) -> bool {
        self.mods != 0 || (VK_F1..=VK_F24).contains(&self.vk)
    }

    pub fn pack(self) -> u64 {
        u64::from(self.mods) << 32 | u64::from(self.vk)
    }

    pub fn unpack(value: u64) -> Hotkey {
        Hotkey { mods: (value >> 32) as u32, vk: value as u32 }
    }

    /// Запись для интерфейса: `Ctrl + Alt + F`.
    pub fn pretty(&self) -> String {
        self.to_string().replace('+', " + ")
    }
}

impl fmt::Display for Hotkey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (bit, name) in MODS {
            if self.mods & bit != 0 {
                write!(f, "{name}+")?;
            }
        }
        write!(f, "{}", key_name(self.vk))
    }
}

/// Названия модификаторов для подсказки «Ctrl + …» во время записи.
pub fn mods_prefix(mods: u32) -> String {
    MODS.iter().filter(|(bit, _)| mods & bit != 0).map(|(_, name)| format!("{name} + ")).collect()
}

fn key_name(vk: u32) -> String {
    match vk {
        0x30..=0x39 | 0x41..=0x5A => char::from(vk as u8).to_string(),
        VK_F1..=VK_F24 => format!("F{}", vk - VK_F1 + 1),
        _ => NAMED.iter().find(|(_, code)| *code == vk).map_or_else(|| format!("0x{vk:X}"), |(name, _)| (*name).to_owned()),
    }
}

fn key_vk(name: &str) -> Option<u32> {
    let upper = name.to_ascii_uppercase();
    let mut chars = upper.chars();
    if let (Some(c), None) = (chars.next(), chars.next())
        && (c.is_ascii_uppercase() || c.is_ascii_digit())
    {
        return Some(c as u32);
    }
    if let Some(n) = upper.strip_prefix('F').and_then(|n| n.parse::<u32>().ok())
        && (1..=24).contains(&n)
    {
        return Some(VK_F1 + n - 1);
    }
    NAMED.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, code)| *code)
}

/// Физическая клавиша → виртуальный код (не зависит от раскладки: Alt+Ф на русской — это Alt+F).
pub fn vk_from_key_code(code: KeyCode) -> Option<u32> {
    use KeyCode::*;
    let letters = [
        KeyA, KeyB, KeyC, KeyD, KeyE, KeyF, KeyG, KeyH, KeyI, KeyJ, KeyK, KeyL, KeyM, KeyN, KeyO, KeyP, KeyQ, KeyR,
        KeyS, KeyT, KeyU, KeyV, KeyW, KeyX, KeyY, KeyZ,
    ];
    let digits = [Digit0, Digit1, Digit2, Digit3, Digit4, Digit5, Digit6, Digit7, Digit8, Digit9];
    let functions = [
        F1, F2, F3, F4, F5, F6, F7, F8, F9, F10, F11, F12, F13, F14, F15, F16, F17, F18, F19, F20, F21, F22, F23, F24,
    ];
    if let Some(i) = letters.iter().position(|&k| k == code) {
        return Some(0x41 + i as u32);
    }
    if let Some(i) = digits.iter().position(|&k| k == code) {
        return Some(0x30 + i as u32);
    }
    if let Some(i) = functions.iter().position(|&k| k == code) {
        return Some(VK_F1 + i as u32);
    }
    let name = match code {
        Space => "Space",
        Tab => "Tab",
        Insert => "Insert",
        Delete => "Delete",
        Home => "Home",
        End => "End",
        PageUp => "PageUp",
        PageDown => "PageDown",
        ArrowLeft => "Left",
        ArrowUp => "Up",
        ArrowRight => "Right",
        ArrowDown => "Down",
        Backquote => "`",
        _ => return None,
    };
    key_vk(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_prints_round_trip() {
        let hk = Hotkey::parse("ctrl + alt+ f").unwrap();
        assert_eq!(hk, Hotkey { mods: MOD_CTRL | MOD_ALT, vk: u32::from(b'F') });
        assert_eq!(hk.to_string(), "Ctrl+Alt+F");
        assert_eq!(hk.pretty(), "Ctrl + Alt + F");
        assert_eq!(Hotkey::parse("Win+Shift+F12").unwrap().to_string(), "Shift+Win+F12");
        assert_eq!(Hotkey::parse("Alt+PageDown").unwrap().vk, 0x22);
    }

    #[test]
    fn rejects_bad_combinations() {
        assert!(Hotkey::parse("F").is_none(), "буква без модификатора");
        assert!(Hotkey::parse("Alt").is_none(), "нет основной клавиши");
        assert!(Hotkey::parse("Alt+F+G").is_none(), "две основные клавиши");
        assert!(Hotkey::parse("Alt+Banana").is_none());
        assert!(Hotkey::parse("F9").is_some(), "F-клавиша допустима отдельно");
    }

    #[test]
    fn pack_round_trip_and_default() {
        let hk = Hotkey { mods: MOD_ALT | MOD_SHIFT, vk: 0x71 };
        assert_eq!(Hotkey::unpack(hk.pack()), hk);
        assert_eq!(Hotkey::default().to_string(), "Alt+F");
    }

    #[test]
    fn maps_physical_keys() {
        assert_eq!(vk_from_key_code(KeyCode::KeyF), Some(u32::from(b'F')));
        assert_eq!(vk_from_key_code(KeyCode::Digit5), Some(u32::from(b'5')));
        assert_eq!(vk_from_key_code(KeyCode::F9), Some(0x78));
        assert_eq!(vk_from_key_code(KeyCode::ControlLeft), None);
    }
}
