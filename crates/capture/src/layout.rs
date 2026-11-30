//! Platform key codes → keymesh keys: what kind of key, and where it sits.

use keymesh_variation::{Key, KeyClass};

/// Where the hands meet (between G and H) and how far the edges are from it,
/// in key units, so both hands get the same spread.
const CENTER: f32 = 6.75;
const HALF_WIDTH: f32 = 7.0;

/// A macOS virtual key code (Carbon `kVK_*`) as a keymesh key. Pure, so the
/// lab can use it on any platform.
pub fn macos_key(code: u16) -> Key {
    let class = match code {
        49 => KeyClass::Space,
        36 | 76 => KeyClass::Enter,
        51 => KeyClass::Backspace,
        54..=63 => KeyClass::Modifier,
        _ => KeyClass::Generic,
    };
    let x = macos_column(code)
        .map_or(0, |units| (((units - CENTER) / HALF_WIDTH).clamp(-1.0, 1.0) * 100.0).round() as i8);
    Key::new(code as u32, class).at(x)
}

/// Center of the key, in key units from the left edge of an ANSI layout.
fn macos_column(code: u16) -> Option<f32> {
    Some(match code {
        // Number row
        50 => 0.5,
        18 => 1.5,
        19 => 2.5,
        20 => 3.5,
        21 => 4.5,
        23 => 5.5,
        22 => 6.5,
        26 => 7.5,
        28 => 8.5,
        25 => 9.5,
        29 => 10.5,
        27 => 11.5,
        24 => 12.5,
        51 => 14.0,
        // Top row
        48 => 0.75,
        12 => 2.0,
        13 => 3.0,
        14 => 4.0,
        15 => 5.0,
        17 => 6.0,
        16 => 7.0,
        32 => 8.0,
        34 => 9.0,
        31 => 10.0,
        35 => 11.0,
        33 => 12.0,
        30 => 13.0,
        42 => 14.25,
        // Home row
        57 => 0.875,
        0 => 2.25,
        1 => 3.25,
        2 => 4.25,
        3 => 5.25,
        5 => 6.25,
        4 => 7.25,
        38 => 8.25,
        40 => 9.25,
        37 => 10.25,
        41 => 11.25,
        39 => 12.25,
        36 => 13.875,
        // Bottom row
        56 => 1.125,
        6 => 2.75,
        7 => 3.75,
        8 => 4.75,
        9 => 5.75,
        11 => 6.75,
        45 => 7.75,
        46 => 8.75,
        43 => 9.75,
        47 => 10.75,
        44 => 11.75,
        60 => 13.625,
        // Space row
        63 => 0.5,
        59 => 1.5,
        58 => 2.5,
        55 => 3.75,
        49 => 7.5,
        54 => 11.25,
        61 => 12.5,
        62 => 13.25,
        // Escape, forward delete, arrows
        53 => 0.5,
        117 => 14.5,
        123 => 13.5,
        125 | 126 => 14.5,
        124 => 15.5,
        _ => return None,
    })
}

/// Key ids for Linux keys with no macOS twin start here.
const LINUX_ONLY_BASE: u32 = 0x2000;

/// A Linux input key code (`KEY_*` from `linux/input-event-codes.h`) as a
/// keymesh key. Keys are given their macOS twin's id, so a key keeps the
/// same character and place on both systems. Pure, testable anywhere.
pub fn linux_key(code: u16) -> Key {
    match linux_to_macos(code) {
        Some(mac) => macos_key(mac),
        None => Key::new(LINUX_ONLY_BASE + code as u32, KeyClass::Generic),
    }
}

/// A Windows key as keymesh sees it: its scan code (set 1, the physical key)
/// and whether it carries the extended (E0) prefix. Plain scan codes are the
/// Linux key codes; the extended ones (right Ctrl and Alt, arrows, Delete,
/// keypad Enter, the Windows keys) map onto theirs. Pure, testable anywhere.
pub fn windows_key(scan: u16, extended: bool) -> Key {
    if !extended {
        return linux_key(scan);
    }
    let linux = match scan {
        0x1C => 96,  // keypad enter
        0x1D => 97,  // right control
        0x38 => 100, // right alt (AltGr)
        0x47 => 102, // home
        0x48 => 103, // up
        0x49 => 104, // page up
        0x4B => 105, // left
        0x4D => 106, // right
        0x4F => 107, // end
        0x50 => 108, // down
        0x51 => 109, // page down
        0x52 => 110, // insert
        0x53 => 111, // delete
        0x5B => 125, // left windows
        0x5C => 126, // right windows
        _ => return Key::new(WINDOWS_EXTENDED_BASE + scan as u32, KeyClass::Generic),
    };
    linux_key(linux)
}

/// Key ids for extended Windows keys with no other twin start here.
const WINDOWS_EXTENDED_BASE: u32 = 0x3000;

/// The macOS virtual key code for the same physical key (ANSI positions).
fn linux_to_macos(code: u16) -> Option<u16> {
    Some(match code {
        1 => 53,   // escape
        2 => 18,   // 1
        3 => 19,   // 2
        4 => 20,   // 3
        5 => 21,   // 4
        6 => 23,   // 5
        7 => 22,   // 6
        8 => 26,   // 7
        9 => 28,   // 8
        10 => 25,  // 9
        11 => 29,  // 0
        12 => 27,  // -
        13 => 24,  // =
        14 => 51,  // backspace
        15 => 48,  // tab
        16 => 12,  // q
        17 => 13,  // w
        18 => 14,  // e
        19 => 15,  // r
        20 => 17,  // t
        21 => 16,  // y
        22 => 32,  // u
        23 => 34,  // i
        24 => 31,  // o
        25 => 35,  // p
        26 => 33,  // [
        27 => 30,  // ]
        28 => 36,  // enter
        29 => 59,  // left control
        30 => 0,   // a
        31 => 1,   // s
        32 => 2,   // d
        33 => 3,   // f
        34 => 5,   // g
        35 => 4,   // h
        36 => 38,  // j
        37 => 40,  // k
        38 => 37,  // l
        39 => 41,  // ;
        40 => 39,  // '
        41 => 50,  // `
        42 => 56,  // left shift
        43 => 42,  // backslash
        44 => 6,   // z
        45 => 7,   // x
        46 => 8,   // c
        47 => 9,   // v
        48 => 11,  // b
        49 => 45,  // n
        50 => 46,  // m
        51 => 43,  // ,
        52 => 47,  // .
        53 => 44,  // /
        54 => 60,  // right shift
        56 => 58,  // left alt
        57 => 49,  // space
        58 => 57,  // caps lock
        96 => 76,  // keypad enter
        97 => 62,  // right control
        100 => 61, // right alt
        103 => 126, // up
        105 => 123, // left
        106 => 124, // right
        108 => 125, // down
        111 => 117, // delete
        125 => 55, // left meta (super)
        126 => 54, // right meta
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_special_keys() {
        assert_eq!(macos_key(49).class, KeyClass::Space);
        assert_eq!(macos_key(36).class, KeyClass::Enter);
        assert_eq!(macos_key(76).class, KeyClass::Enter);
        assert_eq!(macos_key(51).class, KeyClass::Backspace);
        assert_eq!(macos_key(56).class, KeyClass::Modifier); // shift
        assert_eq!(macos_key(55).class, KeyClass::Modifier); // command
        assert_eq!(macos_key(0).class, KeyClass::Generic); // a
        assert_eq!(macos_key(53).class, KeyClass::Generic); // escape
    }

    #[test]
    fn linux_keys_match_their_mac_twins() {
        for (linux, mac) in [(30, 0), (57, 49), (28, 36), (14, 51), (42, 56), (125, 55), (38, 37)] {
            assert_eq!(linux_key(linux), macos_key(mac), "linux {linux} vs mac {mac}");
        }
        assert_eq!(linux_key(57).class, KeyClass::Space);
        assert_eq!(linux_key(29).class, KeyClass::Modifier, "left control");
        assert!(linux_key(30).x < -50 && linux_key(28).x > 50, "a on the left, enter on the right");
        let f13 = linux_key(183);
        assert_eq!((f13.id, f13.class, f13.x), (LINUX_ONLY_BASE + 183, KeyClass::Generic, 0));
    }

    #[test]
    fn windows_keys_match_their_twins() {
        // Plain scan codes are Linux key codes.
        assert_eq!(windows_key(0x1E, false), linux_key(30)); // a
        assert_eq!(windows_key(0x39, false).class, KeyClass::Space);
        assert_eq!(windows_key(0x1C, false).class, KeyClass::Enter);
        assert_eq!(windows_key(0x0E, false).class, KeyClass::Backspace);
        // Extended ones are their own keys: right Ctrl isn't left Ctrl.
        assert_eq!(windows_key(0x1D, true), linux_key(97));
        assert_ne!(windows_key(0x1D, true).id, windows_key(0x1D, false).id);
        assert_eq!(windows_key(0x1C, true).class, KeyClass::Enter, "keypad enter");
        assert_eq!(windows_key(0x5B, true).class, KeyClass::Modifier, "windows key");
        assert!(windows_key(0x4D, true).x > windows_key(0x4B, true).x, "right arrow right of left");
        assert_eq!(windows_key(0x37, true).id, WINDOWS_EXTENDED_BASE + 0x37, "print screen stays apart");
    }

    #[test]
    fn every_linux_letter_has_a_distinct_key() {
        let letters: Vec<u16> = (16..=25).chain(30..=38).chain(44..=50).collect();
        let mut ids: Vec<u32> = letters.iter().map(|&c| linux_key(c).id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 26);
    }

    #[test]
    fn keys_sit_left_to_right() {
        let a = macos_key(0).x;
        let g = macos_key(5).x;
        let l = macos_key(37).x;
        let enter = macos_key(36).x;
        assert!(a < g && g < l && l < enter, "a {a}, g {g}, l {l}, enter {enter}");
        assert!(a < -50 && enter > 50);
        assert!(macos_key(49).x.abs() < 15, "space is near the center");
        assert!((macos_key(1).x + macos_key(37).x).abs() <= 2, "s and l mirror each other");
        assert_eq!(macos_key(200).x, 0, "unknown keys are centered");
    }
}
