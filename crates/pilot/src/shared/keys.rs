//! Горячие клавиши: одна таблица для интерфейса (egui) и для страницы (CEF).

use super::engine::Command;
use egui::Key;

pub fn shortcut(ctrl: bool, shift: bool, alt: bool, key: Key) -> Option<Command> {
    use Command::*;
    let command = match (ctrl, shift, alt, key) {
        (true, false, false, Key::L) => FocusAddress,
        (true, false, false, Key::R) | (false, false, false, Key::F5) => Reload,
        (false, false, true, Key::ArrowLeft) => Back,
        (false, false, true, Key::ArrowRight) => Forward,
        (true, false, false, Key::T) => NewTab,
        (true, true, false, Key::T) => ReopenClosed,
        (true, true, false, Key::C) => CopyUrl,
        (true, true, false, Key::I) | (false, false, false, Key::F12) => DevTools(None),
        (true, false, false, Key::W | Key::F4) => Close(None),
        (true, false, false, Key::D) => TogglePin,
        (true, true, false, Key::M) => SelectSounding,
        (true, true, false, Key::N) => TogglePrivate,
        (true, false, false, Key::S) => ToggleSidebar,
        // Разделение: рядом новая вкладка; вынуть активную (Shift+\ — это «|»).
        (true, false, false, Key::Backslash) => NewTabBeside,
        (true, true, false, Key::Backslash | Key::Pipe) => Unsplit(None),
        (true, false, false, Key::Comma) => OpenSettings,
        (true, false, false, Key::F) => Find,
        (false, shift, false, Key::F3) | (true, shift, false, Key::G) => FindAgain(!shift),
        (true, _, false, Key::Equals | Key::Plus) => Zoom(1),
        (true, false, false, Key::Minus) => Zoom(-1),
        (true, false, false, Key::Num0) => Zoom(0),
        (true, false, false, Key::Tab | Key::PageDown) => SelectOffset(1),
        (true, true, false, Key::Tab) | (true, false, false, Key::PageUp) => SelectOffset(-1),
        (true, false, false, Key::Num9) => SelectIndex(usize::MAX),
        (true, false, false, key) => SelectIndex(DIGITS.iter().position(|&digit| digit == key)?),
        // Пространства: Alt+цифра — по номеру (9 — последнее), Ctrl+Alt+стрелка — соседнее.
        (true, false, true, Key::ArrowLeft) => SelectSpaceOffset(-1),
        (true, false, true, Key::ArrowRight) => SelectSpaceOffset(1),
        (false, false, true, Key::Num9) => SelectSpaceIndex(usize::MAX),
        (false, false, true, key) => SelectSpaceIndex(DIGITS.iter().position(|&digit| digit == key)?),
        _ => return None,
    };
    Some(command)
}

const DIGITS: [Key; 9] = [
    Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9,
];

/// CEF на всех ОС отдаёт коды клавиш Windows (`windows_key_code`).
pub fn from_virtual_key(code: i32) -> Option<Key> {
    let key = match code {
        0x09 => Key::Tab,
        0x21 => Key::PageUp,
        0x22 => Key::PageDown,
        0x25 => Key::ArrowLeft,
        0x27 => Key::ArrowRight,
        0x30 | 0x60 => Key::Num0,
        0x31..=0x39 => DIGITS[(code - 0x31) as usize],
        0x6B | 0xBB => Key::Plus,
        0x6D | 0xBD => Key::Minus,
        0xBC => Key::Comma,
        0xDC => Key::Backslash,
        0x43 => Key::C,
        0x44 => Key::D,
        0x46 => Key::F,
        0x47 => Key::G,
        0x49 => Key::I,
        0x4C => Key::L,
        0x4D => Key::M,
        0x4E => Key::N,
        0x52 => Key::R,
        0x53 => Key::S,
        0x54 => Key::T,
        0x57 => Key::W,
        0x72 => Key::F3,
        0x73 => Key::F4,
        0x74 => Key::F5,
        0x7B => Key::F12,
        _ => return None,
    };
    Some(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctrl(key: Key) -> Option<Command> {
        shortcut(true, false, false, key)
    }

    #[test]
    fn tab_shortcuts() {
        assert_eq!(ctrl(Key::T), Some(Command::NewTab));
        assert_eq!(shortcut(true, true, false, Key::T), Some(Command::ReopenClosed));
        assert_eq!(ctrl(Key::W), Some(Command::Close(None)));
        assert_eq!(ctrl(Key::D), Some(Command::TogglePin));
        assert_eq!(shortcut(true, true, false, Key::M), Some(Command::SelectSounding));
        assert_eq!(ctrl(Key::M), None);
        assert_eq!(ctrl(Key::S), Some(Command::ToggleSidebar));
        assert_eq!(ctrl(Key::Backslash), Some(Command::NewTabBeside));
        assert_eq!(shortcut(true, true, false, Key::Backslash), Some(Command::Unsplit(None)));
        assert_eq!(shortcut(true, true, false, Key::Pipe), Some(Command::Unsplit(None)), "Shift+\\ types |");
        assert_eq!(shortcut(false, false, false, Key::Backslash), None);
        assert_eq!(ctrl(Key::Tab), Some(Command::SelectOffset(1)));
        assert_eq!(shortcut(true, true, false, Key::Tab), Some(Command::SelectOffset(-1)));
        assert_eq!(ctrl(Key::Num1), Some(Command::SelectIndex(0)));
        assert_eq!(ctrl(Key::Num8), Some(Command::SelectIndex(7)));
        assert_eq!(ctrl(Key::Num9), Some(Command::SelectIndex(usize::MAX)));
        assert_eq!(shortcut(true, true, false, Key::C), Some(Command::CopyUrl));
        assert_eq!(shortcut(false, false, false, Key::F12), Some(Command::DevTools(None)));
        assert_eq!(shortcut(true, true, false, Key::I), Some(Command::DevTools(None)));
        assert_eq!(ctrl(Key::Comma), Some(Command::OpenSettings));
        assert_eq!(ctrl(Key::F), Some(Command::Find));
        assert_eq!(shortcut(true, true, false, Key::N), Some(Command::TogglePrivate));
        assert_eq!(ctrl(Key::N), None);
        assert_eq!(shortcut(false, false, false, Key::F3), Some(Command::FindAgain(true)));
        assert_eq!(shortcut(false, true, false, Key::F3), Some(Command::FindAgain(false)));
        assert_eq!(ctrl(Key::G), Some(Command::FindAgain(true)));
        assert_eq!(shortcut(true, true, false, Key::G), Some(Command::FindAgain(false)));
        assert_eq!(shortcut(false, false, false, Key::F), None);
        assert_eq!(ctrl(Key::Equals), Some(Command::Zoom(1)));
        assert_eq!(shortcut(true, true, false, Key::Plus), Some(Command::Zoom(1)), "Ctrl+Shift+= is Ctrl++");
        assert_eq!(ctrl(Key::Minus), Some(Command::Zoom(-1)));
        assert_eq!(ctrl(Key::Num0), Some(Command::Zoom(0)));
        assert_eq!(ctrl(Key::C), None, "Ctrl+C stays with the page");
        assert_eq!(ctrl(Key::A), None);
        assert_eq!(shortcut(false, false, false, Key::T), None);
    }

    #[test]
    fn space_shortcuts() {
        let alt = |key| shortcut(false, false, true, key);
        assert_eq!(alt(Key::Num1), Some(Command::SelectSpaceIndex(0)));
        assert_eq!(alt(Key::Num3), Some(Command::SelectSpaceIndex(2)));
        assert_eq!(alt(Key::Num9), Some(Command::SelectSpaceIndex(usize::MAX)));
        assert_eq!(alt(Key::ArrowLeft), Some(Command::Back), "Alt+arrows stay history");
        assert_eq!(shortcut(true, false, true, Key::ArrowRight), Some(Command::SelectSpaceOffset(1)));
        assert_eq!(shortcut(true, false, true, Key::ArrowLeft), Some(Command::SelectSpaceOffset(-1)));
        assert_eq!(shortcut(true, false, true, Key::Num1), None, "AltGr+digit types a character");
        assert_eq!(alt(Key::T), None);
    }

    #[test]
    fn virtual_keys_match_table() {
        assert_eq!(from_virtual_key(0x31), Some(Key::Num1));
        assert_eq!(from_virtual_key(0x39), Some(Key::Num9));
        assert_eq!(from_virtual_key(0x54), Some(Key::T));
        assert_eq!(from_virtual_key(0x46), Some(Key::F));
        assert_eq!(from_virtual_key(0x72), Some(Key::F3));
        assert_eq!(from_virtual_key(0xDC), Some(Key::Backslash));
        assert_eq!(from_virtual_key(0x41), None);
    }
}
