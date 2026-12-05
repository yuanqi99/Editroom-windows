//! The app's looks, copied key for key from Editroom's `UI/Theme.swift`.
//!
//! Every colour Editroom draws is here with the same name and the same hex value, so the ports of
//! its views can ask for `p.text_dim` where the Swift source asks for `Theme.textDim`.
//! `cpui_theme` projects the same palette onto cpui's own `Theme`, which the framework's built-in
//! widgets (buttons, inputs, popovers) draw with.

use cpui::{Color, Theme};

/// The app's looks, picked in Settings > General. Dark is the original; Auto is Light or Dark, as
/// the OS is. (`Theme.swift:31`, `enum AppTheme`.)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AppTheme {
    Auto,
    #[default]
    Dark,
    Grey,
    Amber,
    Light,
}

impl AppTheme {
    pub const ALL: [AppTheme; 5] = [
        AppTheme::Auto,
        AppTheme::Dark,
        AppTheme::Grey,
        AppTheme::Amber,
        AppTheme::Light,
    ];

    /// `AppTheme.rawValue`: what Settings stores and what the settings file keeps.
    pub const fn key(self) -> &'static str {
        match self {
            AppTheme::Auto => "auto",
            AppTheme::Dark => "dark",
            AppTheme::Grey => "grey",
            AppTheme::Amber => "amber",
            AppTheme::Light => "light",
        }
    }

    pub fn from_key(key: &str) -> Option<AppTheme> {
        AppTheme::ALL.into_iter().find(|t| t.key() == key)
    }

    /// `AppTheme.name`: first letter capitalised.
    pub fn name(self) -> &'static str {
        match self {
            AppTheme::Auto => "Auto",
            AppTheme::Dark => "Dark",
            AppTheme::Grey => "Grey",
            AppTheme::Amber => "Amber",
            AppTheme::Light => "Light",
        }
    }

    /// The theme it paints with: Auto becomes Light or Dark.
    pub fn resolved(self, system_is_dark: bool) -> AppTheme {
        match self {
            AppTheme::Auto => {
                if system_is_dark {
                    AppTheme::Dark
                } else {
                    AppTheme::Light
                }
            }
            other => other,
        }
    }

    pub fn is_light(self, system_is_dark: bool) -> bool {
        self.resolved(system_is_dark) == AppTheme::Light
    }

    pub fn palette(self, system_is_dark: bool) -> Palette {
        match self.resolved(system_is_dark) {
            AppTheme::Grey => Palette::GREY,
            AppTheme::Amber => Palette::AMBER,
            AppTheme::Light => Palette::LIGHT,
            _ => Palette::DARK,
        }
    }
}

/// Every colour a theme sets. Chrome tints (hovers, strokes, quiet fills) are `ink` at low opacity:
/// white on the dark themes, black on Light. Clips stay dark in every theme, so what's drawn on them
/// (names, waveforms, fades, the white selection edge) reads the same everywhere.
/// (`Theme.swift:62`, `struct Palette`.)
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Palette {
    pub bg: u32,
    pub panel: u32,
    pub lane: u32,
    pub lane_alt: u32,
    pub raised: u32,
    pub field: u32,
    pub ink: u32,
    pub stroke_alpha: f64,
    pub hover_alpha: f64,
    pub text: u32,
    pub text_dim: u32,
    pub text_faint: u32,
    /// Type on a `text`-coloured fill (the white pill buttons).
    pub on_text: u32,
    pub accent: u32,
    pub video: u32,
    pub audio: u32,
    pub text_clip: u32,
    pub clip_stroke: u32,
    pub offline: u32,
    /// The empty timeline's hint.
    pub hint: u32,
    /// Unlit meter segments; a switch that's off; quiet large buttons.
    pub well: u32,
    pub control: u32,
    pub button: u32,
    pub button_hover: u32,
    /// Behind the transport's play button; dashed outlines of empty places.
    pub transport: u32,
    pub outline: u32,
    /// Quiet meter segments, and quiet chip type.
    pub meter_low: u32,
    pub chip: u32,
    /// The export sheet.
    pub sheet: u32,
    pub sheet_field: u32,
    pub sheet_field_hover: u32,
    pub sheet_field_stroke: u32,
    pub sheet_label: u32,
}

impl Palette {
    // MARK: Colours

    pub fn bg_c(self) -> Color {
        Color::hex(self.bg)
    }
    pub fn panel_c(self) -> Color {
        Color::hex(self.panel)
    }
    pub fn lane_c(self) -> Color {
        Color::hex(self.lane)
    }
    pub fn lane_alt_c(self) -> Color {
        Color::hex(self.lane_alt)
    }
    pub fn raised_c(self) -> Color {
        Color::hex(self.raised)
    }
    pub fn field_c(self) -> Color {
        Color::hex(self.field)
    }
    pub fn ink_c(self) -> Color {
        Color::hex(self.ink)
    }
    pub fn text_c(self) -> Color {
        Color::hex(self.text)
    }
    pub fn text_dim_c(self) -> Color {
        Color::hex(self.text_dim)
    }
    pub fn text_faint_c(self) -> Color {
        Color::hex(self.text_faint)
    }
    pub fn on_text_c(self) -> Color {
        Color::hex(self.on_text)
    }
    pub fn accent_c(self) -> Color {
        Color::hex(self.accent)
    }
    pub fn video_c(self) -> Color {
        Color::hex(self.video)
    }
    pub fn audio_c(self) -> Color {
        Color::hex(self.audio)
    }
    pub fn text_clip_c(self) -> Color {
        Color::hex(self.text_clip)
    }
    pub fn clip_stroke_c(self) -> Color {
        Color::hex(self.clip_stroke)
    }
    pub fn offline_c(self) -> Color {
        Color::hex(self.offline)
    }
    pub fn hint_c(self) -> Color {
        Color::hex(self.hint)
    }
    pub fn well_c(self) -> Color {
        Color::hex(self.well)
    }
    pub fn control_c(self) -> Color {
        Color::hex(self.control)
    }
    pub fn button_c(self) -> Color {
        Color::hex(self.button)
    }
    pub fn button_hover_c(self) -> Color {
        Color::hex(self.button_hover)
    }
    pub fn transport_c(self) -> Color {
        Color::hex(self.transport)
    }
    pub fn outline_c(self) -> Color {
        Color::hex(self.outline)
    }
    pub fn meter_low_c(self) -> Color {
        Color::hex(self.meter_low)
    }
    pub fn chip_c(self) -> Color {
        Color::hex(self.chip)
    }
    pub fn sheet_c(self) -> Color {
        Color::hex(self.sheet)
    }
    pub fn sheet_field_c(self) -> Color {
        Color::hex(self.sheet_field)
    }
    pub fn sheet_field_hover_c(self) -> Color {
        Color::hex(self.sheet_field_hover)
    }
    pub fn sheet_field_stroke_c(self) -> Color {
        Color::hex(self.sheet_field_stroke)
    }
    pub fn sheet_label_c(self) -> Color {
        Color::hex(self.sheet_label)
    }

    /// Chrome tints: `ink` at low opacity, so hovers, strokes and quiet fills follow the theme.
    pub fn hover_c(self) -> Color {
        self.ink_c().alpha(self.hover_alpha as f32)
    }
    pub fn stroke_c(self) -> Color {
        self.ink_c().alpha(self.stroke_alpha as f32)
    }
    pub fn ink_at(self, alpha: f64) -> Color {
        self.ink_c().alpha(alpha as f32)
    }

    /// A selected clip's edge: white on the dark themes, near-black on Light (white doesn't show
    /// against its pale lanes). (`Theme.swift:137`.)
    pub fn selection_c(self) -> Color {
        if self.bg == Palette::LIGHT.bg {
            Color::hex(0x1C1C1B)
        } else {
            Color::hex(0xFFFFFF)
        }
    }

    /// Too loud: the same red-orange in every theme. (`Theme.swift:148`.)
    pub const ALERT: u32 = 0xFF4A1C;
    /// Meter yellow. (`Theme.swift:150`.)
    pub const SNAP: u32 = 0xF2C14E;

    pub fn alert_c(self) -> Color {
        Color::hex(Self::ALERT)
    }
    pub fn snap_c(self) -> Color {
        Color::hex(Self::SNAP)
    }

    /// With thumbnails off, clips are flat colour by media type, as in Premiere: pictures blue,
    /// audio green, text plum, solids ochre. (`Theme.swift:173`, `clipType`.)
    pub fn clip_type(&self, kind: ClipKind) -> Color {
        match kind {
            ClipKind::Video | ClipKind::Image => Color::hex(0x3A5A80),
            ClipKind::Audio => Color::hex(0x2F6A47),
            ClipKind::Text => Color::hex(0x664675),
            ClipKind::Solid => Color::hex(0x7A6428),
        }
    }

    /// The clip's own fill, before thumbnails. (`Theme.swift:161`, `clip(_:)`.)
    pub fn clip(&self, kind: ClipKind) -> Color {
        match kind {
            ClipKind::Video => self.video_c(),
            ClipKind::Audio => self.audio_c(),
            ClipKind::Image => self.video_c(),
            ClipKind::Text => self.text_clip_c(),
            ClipKind::Solid => self.text_clip_c(),
        }
    }

    /// Exactly the colours Editroom has always had. (`Theme.swift:82`.)
    pub const DARK: Palette = Palette {
        bg: 0x0A0A0A,
        panel: 0x111111,
        lane: 0x0D0D0D,
        lane_alt: 0x0A0A0A,
        raised: 0x1A1A1A,
        field: 0x181818,
        ink: 0xFFFFFF,
        stroke_alpha: 0.085,
        hover_alpha: 0.07,
        text: 0xF2F2F0,
        text_dim: 0x9A9A96,
        text_faint: 0x5C5C59,
        on_text: 0x0A0A0A,
        accent: 0xFF4A1C,
        video: 0x1E1E1E,
        audio: 0x151515,
        text_clip: 0x1B1B1B,
        clip_stroke: 0x2C2C2C,
        offline: 0x5A1F1F,
        hint: 0x3E3E3C,
        well: 0x262626,
        control: 0x3A3A3A,
        button: 0x242424,
        button_hover: 0x2E2E2E,
        transport: 0x161616,
        outline: 0x2C2C2C,
        meter_low: 0xD9D9D6,
        chip: 0xC9C9C5,
        sheet: 0x141414,
        sheet_field: 0x1E1E1E,
        sheet_field_hover: 0x262626,
        sheet_field_stroke: 0x2E2E2E,
        sheet_label: 0xA8A8A4,
    };

    /// A step lighter than Dark: charcoal rather than black. (`Theme.swift:92`.)
    pub const GREY: Palette = Palette {
        bg: 0x1C1C1C,
        panel: 0x232323,
        lane: 0x1F1F1F,
        lane_alt: 0x1C1C1C,
        raised: 0x2D2D2D,
        field: 0x2A2A2A,
        ink: 0xFFFFFF,
        stroke_alpha: 0.09,
        hover_alpha: 0.07,
        text: 0xF2F2F0,
        text_dim: 0xA6A6A2,
        text_faint: 0x6F6F6C,
        on_text: 0x1C1C1C,
        accent: 0xFF4A1C,
        video: 0x333333,
        audio: 0x2A2A2A,
        text_clip: 0x303030,
        clip_stroke: 0x444444,
        offline: 0x6A2A2A,
        hint: 0x585856,
        well: 0x383838,
        control: 0x4C4C4C,
        button: 0x363636,
        button_hover: 0x404040,
        transport: 0x2A2A2A,
        outline: 0x444444,
        meter_low: 0xD9D9D6,
        chip: 0xCFCFCB,
        sheet: 0x262626,
        sheet_field: 0x303030,
        sheet_field_hover: 0x383838,
        sheet_field_stroke: 0x424242,
        sheet_label: 0xAEAEAA,
    };

    /// Warm near-black, cream type and an amber accent, like an old amber screen.
    /// (`Theme.swift:102`.)
    pub const AMBER: Palette = Palette {
        bg: 0x100B06,
        panel: 0x18120A,
        lane: 0x130E08,
        lane_alt: 0x100B06,
        raised: 0x261C10,
        field: 0x22190E,
        ink: 0xFFE8CC,
        stroke_alpha: 0.09,
        hover_alpha: 0.075,
        text: 0xF7E7CF,
        text_dim: 0xB39B7C,
        text_faint: 0x76634C,
        on_text: 0x140E07,
        accent: 0xFFA43A,
        video: 0x2E2316,
        audio: 0x21180D,
        text_clip: 0x2A1F13,
        clip_stroke: 0x45341F,
        offline: 0x5E2414,
        hint: 0x5A4830,
        well: 0x352816,
        control: 0x523F27,
        button: 0x33261A,
        button_hover: 0x403021,
        transport: 0x21190F,
        outline: 0x3E3022,
        meter_low: 0xE6D6BD,
        chip: 0xD8C6AA,
        sheet: 0x1A140C,
        sheet_field: 0x261D13,
        sheet_field_hover: 0x30251A,
        sheet_field_stroke: 0x3A2D1F,
        sheet_label: 0xB8A182,
    };

    /// Light chrome with dark clips (media reads best on dark), and the viewer stays black.
    /// (`Theme.swift:112`.)
    pub const LIGHT: Palette = Palette {
        bg: 0xE3E3E0,
        panel: 0xF4F4F2,
        lane: 0xEAEAE7,
        lane_alt: 0xE3E3E0,
        raised: 0xFFFFFF,
        field: 0xFFFFFF,
        ink: 0x000000,
        stroke_alpha: 0.11,
        hover_alpha: 0.055,
        text: 0x1C1C1B,
        text_dim: 0x5F5F5B,
        text_faint: 0x98988F,
        on_text: 0xFFFFFF,
        accent: 0xF0451A,
        video: 0x6A6A67,
        audio: 0x73736F,
        text_clip: 0x6A6A67,
        clip_stroke: 0x5A5A57,
        offline: 0x9A3A30,
        hint: 0x9E9E99,
        well: 0xD5D5D1,
        control: 0xC6C6C1,
        button: 0xE4E4E1,
        button_hover: 0xDADAD6,
        transport: 0xE6E6E3,
        outline: 0xC4C4BF,
        meter_low: 0x8C8C87,
        chip: 0x3A3A38,
        sheet: 0xF4F4F2,
        sheet_field: 0xFFFFFF,
        sheet_field_hover: 0xF8F8F6,
        sheet_field_stroke: 0xD3D3CE,
        sheet_label: 0x5F5F5B,
    };
}

/// The kinds of clip on the timeline. (`Model/Project.swift`, `enum ClipKind`.)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipKind {
    Video,
    Audio,
    Image,
    Text,
    Solid,
}

/// A hairline between panels. Solid: one colour whatever is under it (see-through, it looked
/// lighter over the grey panels than over the near-black viewer): `#1F1F1F` on the dark theme, to
/// match its other borders; on the others, the line's colour as it looks on a panel.
/// (`Theme.swift:441`, `Hairline`.)
pub fn hairline(p: Palette, solid: bool) -> Color {
    if !solid {
        return p.stroke_c();
    }
    if p.panel == 0x111111 {
        return Color::hex(0x1F1F1F);
    }
    // panel blended with ink by strokeAlpha * 0.72.
    let t = (p.stroke_alpha * 0.72) as f32;
    Color::hex(p.panel).mix(Color::hex(p.ink), t)
}

/// A faint 1 pt highlight along a panel's top edge, like light catching the lip of a housing.
/// (`Theme.swift:436`, `panelTopLight`.)
pub fn panel_top_light(p: Palette) -> Color {
    p.ink_at(0.045)
}

/// The palette projected onto cpui's own theme, which the framework's widgets draw with. Every slot
/// cpui has a name for is filled from the matching Editroom colour; the rest of Editroom's palette
/// (lanes, clips, meters, the sheet) is drawn by our own canvases from `Palette` directly.
pub fn cpui_theme(p: Palette) -> Theme {
    let mut t = if p.bg == Palette::LIGHT.bg {
        Theme::light()
    } else {
        Theme::dark()
    };
    t.background = p.bg_c();
    t.foreground = p.text_c();
    t.surface = p.panel_c();
    t.muted = p.lane_c();
    t.muted_foreground = p.text_dim_c();
    t.border = Color::hex(p.panel).mix(p.ink_c(), p.stroke_alpha as f32);
    t.border_strong = p.outline_c();
    t.accent = p.accent_c();
    t.accent_hover = p.accent_c().mix(Color::hex(0xFFFFFF), 0.12);
    t.accent_active = p.accent_c().mix(Color::hex(0x000000), 0.12);
    t.accent_foreground = p.on_text_c();
    t.secondary = p.button_c();
    t.secondary_foreground = p.text_c();
    t.danger = p.alert_c();
    t.danger_hover = p.alert_c().mix(Color::hex(0xFFFFFF), 0.12);
    t.danger_active = p.alert_c().mix(Color::hex(0x000000), 0.12);
    t.danger_foreground = Color::hex(0xFFFFFF);
    t.success = Color::hex(0x2F6A47);
    t.success_foreground = Color::hex(0xFFFFFF);
    t.warning = p.snap_c();
    t.warning_foreground = p.on_text_c();
    t.ring = p.accent_c().alpha(0.55);
    t.shadow = Color::hex(0x000000).alpha(0.5);
    t.scrim = Color::hex(0x000000).alpha(0.55);
    t.tooltip = p.raised_c();
    t.tooltip_foreground = p.text_c();
    t.selection = p.selection_c().alpha(0.22);
    t
}
