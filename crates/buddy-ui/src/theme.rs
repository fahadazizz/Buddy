//! How the bar looks: colors, text sizes and the symbols it uses.

use buddy_win::canvas::{Color, Style};

pub const WHITE: Color = Color::rgb(0xffffff);
/// The bar itself.
pub const BASE: Color = Color::rgb(0x14161c);
/// What lies above it (an open list).
pub const RAISED: Color = Color::rgb(0x20232c);
pub const TEXT: Color = Color::rgb(0xf1f3f8);
pub const MUTED: Color = Color::rgb(0xa3aabb);
pub const FAINT: Color = Color::rgb(0x737b8e);
pub const ACCENT: Color = Color::rgb(0x7aa2ff);
pub const INK_ON_ACCENT: Color = Color::rgb(0x0c1430);
pub const VIOLET: Color = Color::rgb(0xb18cff);
pub const GREEN: Color = Color::rgb(0x5fd39a);
pub const AMBER: Color = Color::rgb(0xf6c268);
pub const RED: Color = Color::rgb(0xff7a7a);

pub const BODY: Style = Style::new(13.5);
pub const SMALL: Style = Style::new(12.0);
pub const TITLE: Style = Style::new(18.0).weight(600);
pub const HEAD: Style = Style::new(14.0).weight(600);

// Symbols in Windows' own icon font.
pub const GEAR: &str = "\u{E713}";
pub const STOP: &str = "\u{E71A}";
pub const CLOSE: &str = "\u{E711}";
pub const SEND: &str = "\u{E724}";
pub const UNDO: &str = "\u{E7A7}";
pub const CHECK: &str = "\u{E73E}";
pub const CHEVRON_DOWN: &str = "\u{E70D}";
pub const TRASH: &str = "\u{E74D}";
pub const MIC: &str = "\u{E720}";
pub const KEY: &str = "\u{E8D7}";
pub const MOUSE: &str = "\u{E962}";
pub const HISTORY: &str = "\u{E81C}";
pub const SHIELD: &str = "\u{EA18}";
pub const INFO: &str = "\u{E946}";
pub const BULB: &str = "\u{EA80}";
pub const WARN: &str = "\u{E7BA}";
