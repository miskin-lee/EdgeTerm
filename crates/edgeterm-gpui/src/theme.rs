//! Four UI palettes ported from the original stylesheet and xterm themes.

use gpui::{Rgba, rgb, rgba};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum ThemeMode {
    #[default]
    Dark,
    Light,
    SerialxDark,
    SerialxLight,
}

impl ThemeMode {
    pub const ALL: [ThemeMode; 4] = [
        ThemeMode::Dark,
        ThemeMode::Light,
        ThemeMode::SerialxDark,
        ThemeMode::SerialxLight,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ThemeMode::Dark => "Dark",
            ThemeMode::Light => "Light",
            ThemeMode::SerialxDark => "Dark (serialX)",
            ThemeMode::SerialxLight => "Light (serialX)",
        }
    }

    pub fn is_light(self) -> bool {
        matches!(self, ThemeMode::Light | ThemeMode::SerialxLight)
    }
}

#[derive(Clone, Copy)]
pub struct Theme {
    pub mode: ThemeMode,
    pub bg_app: u32,
    pub bg_panel: u32,
    pub bg_panel_alt: u32,
    pub bg_field: u32,
    pub bg_active: u32,
    pub bg_hover: u32,
    pub border: u32,
    pub border_strong: u32,
    pub fg: u32,
    pub fg_dim: u32,
    pub fg_faint: u32,
    pub accent: u32,
    pub accent_soft: u32,
    pub accent_contrast: u32,
    pub green: u32,
    pub yellow: u32,
    pub red: u32,
    pub menu_bg: u32,
    pub menu_border: u32,
    pub dir_label: u32,
    pub symlink_label: u32,
    pub panel_session: u32,
    pub panel_sender: u32,
    pub tag_colors: [u32; 8],
    pub term_bg: u32,
    pub term_fg: u32,
    pub term_cursor: u32,
    pub term_selection: u32,
    /// ANSI 0-15.
    pub ansi: [u32; 16],
}

impl Theme {
    pub fn mode(mode: ThemeMode) -> Theme {
        match mode {
            ThemeMode::Dark => Theme::dark(),
            ThemeMode::Light => Theme::light(),
            ThemeMode::SerialxDark => Theme::serialx_dark(),
            ThemeMode::SerialxLight => Theme::serialx_light(),
        }
    }

    fn dark() -> Theme {
        Theme {
            mode: ThemeMode::Dark,
            bg_app: 0x181818,
            bg_panel: 0x181818,
            bg_panel_alt: 0x1f1f1f,
            bg_field: 0x313131,
            bg_active: 0x04395e,
            bg_hover: 0x2a2d2e,
            border: 0x2b2b2b,
            border_strong: 0x3c3c3c,
            fg: 0xcccccc,
            fg_dim: 0x9d9d9d,
            fg_faint: 0x6e7681,
            accent: 0x0078d4,
            accent_soft: 0x04395e,
            accent_contrast: 0xffffff,
            green: 0x89d185,
            yellow: 0xcca700,
            red: 0xf85149,
            menu_bg: 0x202020,
            menu_border: 0x3f3f3f,
            dir_label: 0x9cdcfe,
            symlink_label: 0xc586c0,
            panel_session: 0x6ea8fe,
            panel_sender: 0xff9f66,
            tag_colors: [
                0xf14c4c, 0xf0883e, 0xe3b341, 0x3fb950, 0x39c5cf, 0x4ea1f3, 0xbc8cff, 0xdb61a2,
            ],
            term_bg: 0x1f1f1f,
            term_fg: 0xcccccc,
            term_cursor: 0xaeafad,
            term_selection: 0x264f78,
            ansi: [
                0x000000, 0xcd3131, 0x0dbc79, 0xe5e510, 0x2472c8, 0xbc3fbc, 0x11a8cd, 0xe5e5e5,
                0x666666, 0xf14c4c, 0x23d18b, 0xf5f543, 0x3b8eea, 0xd670d6, 0x29b8db, 0xe5e5e5,
            ],
        }
    }

    fn light() -> Theme {
        Theme {
            mode: ThemeMode::Light,
            bg_app: 0xf8f8f8,
            bg_panel: 0xf8f8f8,
            bg_panel_alt: 0xffffff,
            bg_field: 0xffffff,
            bg_active: 0xe8e8e8,
            bg_hover: 0xf2f2f2,
            border: 0xe5e5e5,
            border_strong: 0xcecece,
            fg: 0x3b3b3b,
            fg_dim: 0x616161,
            fg_faint: 0x868686,
            accent: 0x005fb8,
            accent_soft: 0xbed6ed,
            accent_contrast: 0xffffff,
            green: 0x107c10,
            yellow: 0xbf8803,
            red: 0xcd3131,
            menu_bg: 0xffffff,
            menu_border: 0xd6d6d6,
            dir_label: 0x26569e,
            symlink_label: 0x652d90,
            panel_session: 0x2563eb,
            panel_sender: 0xc2410c,
            tag_colors: [
                0xcd3131, 0xc2410c, 0xa16207, 0x15803d, 0x0e7490, 0x005fb8, 0x7c3aed, 0xbe185d,
            ],
            term_bg: 0xffffff,
            term_fg: 0x3b3b3b,
            term_cursor: 0x005fb8,
            term_selection: 0xadd6ff,
            ansi: [
                0x000000, 0xcd3131, 0x107c10, 0x949800, 0x0451a5, 0xbc05bc, 0x0598bc, 0x555555,
                0x666666, 0xcd3131, 0x14ce14, 0xb5ba00, 0x0451a5, 0xbc05bc, 0x0598bc, 0xa5a5a5,
            ],
        }
    }

    fn serialx_dark() -> Theme {
        Theme {
            mode: ThemeMode::SerialxDark,
            bg_app: 0x0f1116,
            bg_panel: 0x0e1015,
            bg_panel_alt: 0x13161c,
            bg_field: 0x13161c,
            bg_active: 0x34365e,
            bg_hover: 0x181b23,
            border: 0x1f232c,
            border_strong: 0x252a34,
            fg: 0xb2b8c4,
            fg_dim: 0x767d8c,
            fg_faint: 0x555c6a,
            accent: 0x8b87ff,
            accent_soft: 0x34365e,
            accent_contrast: 0xffffff,
            green: 0x4fc38a,
            yellow: 0xe0b070,
            red: 0xef8a83,
            menu_bg: 0x171b22,
            menu_border: 0x2b313c,
            dir_label: 0x62b0f5,
            symlink_label: 0xb98af5,
            panel_session: 0x62b0f5,
            panel_sender: 0xf2b45c,
            tag_colors: [
                0xef8a83, 0xf29a5c, 0xe3c26b, 0x4fc38a, 0x4fc9dc, 0x62b0f5, 0xb98af5, 0xec8fc6,
            ],
            term_bg: 0x0b0d11,
            term_fg: 0xb2b8c4,
            term_cursor: 0x8b87ff,
            term_selection: 0x34365e,
            ansi: [
                0x1b1f27, 0xef8a83, 0x4fc38a, 0xe0b070, 0x7aa2f7, 0xc792ea, 0x5fd1d8, 0xb2b8c4,
                0x767d8c, 0xff9f98, 0x6ee0a2, 0xf0c88a, 0x99b8ff, 0xd8aaff, 0x7fe6ec, 0xedf0f5,
            ],
        }
    }

    fn serialx_light() -> Theme {
        Theme {
            mode: ThemeMode::SerialxLight,
            bg_app: 0xf4f4f2,
            bg_panel: 0xfbfbf9,
            bg_panel_alt: 0xf7f7f5,
            bg_field: 0xffffff,
            bg_active: 0xe7e7e2,
            bg_hover: 0xf0f0ec,
            border: 0xe4e4e0,
            border_strong: 0xdededa,
            fg: 0x3b3b42,
            fg_dim: 0x86868f,
            fg_faint: 0xacacb4,
            accent: 0x5b57d8,
            accent_soft: 0xc4c2f2,
            accent_contrast: 0xffffff,
            green: 0x2f8a5b,
            yellow: 0xa8730f,
            red: 0xcb4b40,
            menu_bg: 0xffffff,
            menu_border: 0xdededa,
            dir_label: 0x2f7fd4,
            symlink_label: 0x8a3ee0,
            panel_session: 0x2f7fd4,
            panel_sender: 0xb2740b,
            tag_colors: [
                0xcb4b40, 0xc25e12, 0x9a7b0a, 0x2f8a5b, 0x0f8593, 0x2f7fd4, 0x8a3ee0, 0xc2408c,
            ],
            term_bg: 0xffffff,
            term_fg: 0x3b3b42,
            term_cursor: 0x5b57d8,
            term_selection: 0xc4c2f2,
            ansi: [
                0x17171b, 0xcb4b40, 0x2f8a5b, 0xa8730f, 0x2f6fd6, 0x8e44ad, 0x1a8a96, 0x3b3b42,
                0x86868f, 0xe0665b, 0x3aa66f, 0xc08a2a, 0x4f89e8, 0xa85ec8, 0x2aa3b1, 0x5c5c66,
            ],
        }
    }

    /// A dock or panel surface: translucent over a background image so the
    /// picture shows through, opaque otherwise.
    pub fn surface(&self, color: u32, has_backdrop: bool) -> Rgba {
        if has_backdrop {
            rgba((color << 8) | 0xC7)
        } else {
            rgb(color)
        }
    }
}
