//! The tray app's colours, taken from its icon.

use windows_sys::Win32::Foundation::COLORREF;

pub(super) const GROUND: COLORREF = rgb(0x1C1716);
pub(super) const RAISED: COLORREF = rgb(0x282020);
pub(super) const HOVER: COLORREF = rgb(0x382C2A);
pub(super) const LINE: COLORREF = rgb(0x4A3A36);
pub(super) const TEXT: COLORREF = rgb(0xEBE2DD);
pub(super) const MUTED: COLORREF = rgb(0xB5A69F);
pub(super) const RED: COLORREF = rgb(0xE0675A);
pub(super) const SECOND: COLORREF = rgb(0xDFAE83);
pub(super) const OK: COLORREF = rgb(0x8FC28C);
pub(super) const ATTENTION: COLORREF = rgb(0xE8C268);
pub(super) const DANGER: COLORREF = rgb(0xFF6353);
pub(super) const FIELD: COLORREF = rgb(0x141010);
pub(super) const CHECK_LINE: COLORREF = rgb(0x6D5751);
pub(super) const DISABLED: COLORREF = rgb(0x7A6A64);
pub(super) const SAVE_HOVER: COLORREF = rgb(0xFFF8F4);
pub(super) const TITLE: COLORREF = rgb(0x732D29);
pub(super) const TITLE_LINE: COLORREF = rgb(0x94453F);
pub(super) const TITLE_TEXT: COLORREF = rgb(0xF3E9E4);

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
        assert_eq!(RED, 0x005A67E0);
        assert_eq!(blend(0x000000, 0x0064C8FF, 50), 0x00326480);
    }
}
