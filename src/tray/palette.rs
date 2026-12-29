//! The tray app's colours: one plain graphite surface with faint lines, and
//! the red of its icon.

use windows_sys::Win32::Foundation::COLORREF;

pub(super) const GROUND: COLORREF = rgb(0x282A2E);
pub(super) const RAISED: COLORREF = rgb(0x303236);
pub(super) const HOVER: COLORREF = rgb(0x404246);
pub(super) const LINE: COLORREF = rgb(0x393B3E);
pub(super) const TEXT: COLORREF = rgb(0xD6D8DB);
pub(super) const MUTED: COLORREF = rgb(0xA9AEB5);
pub(super) const RED: COLORREF = rgb(0xDF7B6F);
pub(super) const SECOND: COLORREF = rgb(0xD3AB84);
pub(super) const OK: COLORREF = rgb(0x7FB98A);
pub(super) const ATTENTION: COLORREF = rgb(0xD9B871);
pub(super) const HOLD: COLORREF = rgb(0xFA9D48);
pub(super) const DANGER: COLORREF = rgb(0xF08A7E);
pub(super) const FIELD: COLORREF = rgb(0x202225);
pub(super) const CHECK_LINE: COLORREF = rgb(0x757B84);
pub(super) const DISABLED: COLORREF = rgb(0x7C8189);
pub(super) const SAVE_HOVER: COLORREF = rgb(0xEDEEF0);
/// The section icons in Settings.
pub(super) const ICON: COLORREF = rgb(0xD9786C);
pub(super) const BUTTON: COLORREF = rgb(0x35373B);
/// The outline of a button or a shortcut key.
pub(super) const BUTTON_LINE: COLORREF = rgb(0x45474B);
/// The windows' rim, lit from above: its top, just above the middle, and foot.
pub(super) const RIM: [COLORREF; 3] = [rgb(0x5E5F62), rgb(0x37393D), rgb(0x313336)];
/// The top strip as it pulses once after a copy, from its top to its foot. The
/// light goes on down behind the text.
pub(super) const COPIED: [COLORREF; 2] = [rgb(0x497959), rgb(0x374F42)];
pub(super) const COPIED_TEXT: COLORREF = rgb(0xEEF6EF);

/// D19-Q1b. The fields retain their neutral background and native text.
pub(super) mod warm {
    use super::{COLORREF, rgb};

    pub const PANEL: COLORREF = rgb(0x393031);
    pub const RAISED: COLORREF = rgb(0x493839);
    pub const TEXT: COLORREF = rgb(0xF0E6E4);
    pub const MUTED: COLORREF = rgb(0xD6C7C4);
    pub const LINE: COLORREF = rgb(0x544346);
    pub const RIM: COLORREF = rgb(0xA87570);
    pub const TITLE: COLORREF = rgb(0x683F3B);
    pub const TITLE_INK: COLORREF = rgb(0xFAEDEA);
    pub const LEADER: COLORREF = rgb(0x925C55);
    pub const TITLE_LINE: COLORREF = rgb(0x84554F);
    pub const LAMP: COLORREF = rgb(0xFFA695);
    pub const BUTTON: COLORREF = rgb(0x514041);
    pub const BUTTON_LINE: COLORREF = rgb(0x715858);
}

/// GDI stores colours as blue, green, red.
const fn rgb(value: u32) -> COLORREF {
    ((value >> 16) & 0xff) | (value & 0xff00) | ((value & 0xff) << 16)
}

pub(super) fn blend(base: COLORREF, ink: COLORREF, percent: u32) -> COLORREF {
    [0, 8, 16].into_iter().fold(0, |color, shift| {
        let channel = |value: COLORREF| (value >> shift) & 0xff;
        let mixed = ((100 - percent) * channel(base) + percent * channel(ink) + 50) / 100;
        color | (mixed << shift)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_use_the_gdi_byte_order() {
        assert_eq!(RED, 0x006F7BDF);
        assert_eq!(HOLD, 0x00489DFA);
        assert_eq!(blend(0x000000, 0x0064C8FF, 50), 0x00326480);
    }
}
