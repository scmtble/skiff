use crate::k8s::resources::StatusSeverity;
use gpui::{Hsla, WindowAppearance, hsla, rgb, rgba};
use serde::{Deserialize, Serialize};

pub const UI_FONT: &str = "Inter";
pub const MONO_FONT: &str = "JetBrains Mono";

pub const PRIMARY_KEY_LABEL: &str = if cfg!(target_os = "macos") {
    "⌘"
} else {
    "Ctrl"
};

/// Platform-standard primary modifier: Cmd on macOS, Ctrl on Windows/Linux.
pub fn is_primary_modifier(m: &gpui::Modifiers) -> bool {
    if cfg!(target_os = "macos") {
        m.platform
    } else {
        m.control
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    #[default]
    Auto,
    Dark,
    Light,
}

impl ThemeMode {
    pub fn cycle(self) -> Self {
        match self {
            ThemeMode::Auto => ThemeMode::Dark,
            ThemeMode::Dark => ThemeMode::Light,
            ThemeMode::Light => ThemeMode::Auto,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ThemeMode::Auto => "Auto",
            ThemeMode::Dark => "Dark",
            ThemeMode::Light => "Light",
        }
    }

    pub fn is_dark(self, appearance: WindowAppearance) -> bool {
        match self {
            ThemeMode::Dark => true,
            ThemeMode::Light => false,
            ThemeMode::Auto => matches!(
                appearance,
                WindowAppearance::Dark | WindowAppearance::VibrantDark
            ),
        }
    }
}

#[derive(Debug, Clone, Copy)]
#[allow(dead_code)]
pub struct ThemePalette {
    pub is_dark: bool,

    // Backgrounds
    pub bg_default: Hsla,
    pub bg_subtle: Hsla,
    pub bg_muted: Hsla,
    pub bg_strong: Hsla,
    pub bg_elevated: Hsla,
    pub bg_card: Hsla,
    pub bg_inverse: Hsla,
    pub bg_selected: Hsla,
    pub bg_hover: Hsla,
    pub bg_pressed: Hsla,
    pub bg_overlay: Hsla,
    pub bg_disabled: Hsla,

    // Brand
    pub brand_400: Hsla,
    pub brand_500: Hsla,
    pub brand_600: Hsla,
    pub brand_700: Hsla,
    pub brand_800: Hsla,
    pub brand_950: Hsla,
    pub brand_subtle: Hsla,

    // Semantic
    pub success_bg: Hsla,
    pub success_bg_subtle: Hsla,
    pub success_text: Hsla,
    pub success_icon: Hsla,
    pub success_border_subtle: Hsla,

    pub warning_bg: Hsla,
    pub warning_bg_subtle: Hsla,
    pub warning_text: Hsla,
    pub warning_icon: Hsla,
    pub warning_border_subtle: Hsla,

    pub danger_bg: Hsla,
    pub danger_bg_hover: Hsla,
    pub danger_bg_subtle: Hsla,
    pub danger_text: Hsla,
    pub danger_icon: Hsla,
    pub danger_border_subtle: Hsla,

    pub info_bg: Hsla,
    pub info_bg_subtle: Hsla,
    pub info_text: Hsla,
    pub info_icon: Hsla,
    pub info_border_subtle: Hsla,

    // Text
    pub text_default: Hsla,
    pub text_strong: Hsla,
    pub text_muted: Hsla,
    pub text_subtle: Hsla,
    pub text_placeholder: Hsla,
    pub text_disabled: Hsla,
    pub text_inverse: Hsla,
    pub text_on_color: Hsla,

    // Icons
    pub icon_default: Hsla,
    pub icon_strong: Hsla,
    pub icon_muted: Hsla,

    // Borders
    pub border_subtle: Hsla,
    pub border_default: Hsla,
    pub border_strong: Hsla,
    pub border_bold: Hsla,
    pub border_card: Hsla,
    pub border_focus: Hsla,

    // DataViz
    pub dataviz_cpu: Hsla,
    pub dataviz_memory: Hsla,
    pub dataviz_neutral: Hsla,

    // Terminal & ANSI
    pub terminal_bg: Hsla,
    pub terminal_fg: Hsla,
    pub ansi_red: Hsla,
    pub ansi_green: Hsla,
    pub ansi_yellow: Hsla,
    pub ansi_blue: Hsla,
    pub ansi_magenta: Hsla,
    pub ansi_cyan: Hsla,

    // YAML syntax highlighting
    pub yaml_key: Hsla,
    pub yaml_string: Hsla,
    pub yaml_number: Hsla,
    pub yaml_bool: Hsla,
    pub yaml_comment: Hsla,
    pub yaml_punctuation: Hsla,
}

impl ThemePalette {
    pub fn for_mode(mode: ThemeMode, appearance: WindowAppearance) -> Self {
        if mode.is_dark(appearance) {
            Self::dark()
        } else {
            Self::light()
        }
    }

    pub fn dark() -> Self {
        Self {
            is_dark: true,

            bg_default: rgb(0x18181b).into(),
            bg_subtle: rgb(0x09090b).into(),
            bg_muted: rgb(0x27272a).into(),
            bg_strong: rgb(0x3f3f46).into(),
            bg_elevated: rgb(0x18181b).into(),
            bg_card: rgb(0x1d1d20).into(),
            bg_inverse: rgb(0xfafafa).into(),
            bg_selected: rgb(0x1f242c).into(),
            bg_hover: rgba(0xffffff0d).into(),
            bg_pressed: rgba(0xffffff1a).into(),
            bg_overlay: rgba(0x000000a3).into(),
            bg_disabled: rgb(0x27272a).into(),

            brand_400: rgb(0x60a7e9).into(),
            brand_500: rgb(0x3889e3).into(),
            brand_600: rgb(0x146ed7).into(),
            brand_700: rgb(0x045bc3).into(),
            brand_800: rgb(0x134a9c).into(),
            brand_950: rgb(0x16284a).into(),
            brand_subtle: rgb(0x16284a).into(),

            success_bg: rgb(0x007956).into(),
            success_bg_subtle: rgb(0x002c22).into(),
            success_text: rgb(0x5ee9b5).into(),
            success_icon: rgb(0x00d294).into(),
            success_border_subtle: rgb(0x005f46).into(),

            warning_bg: rgb(0xfcbb00).into(),
            warning_bg_subtle: rgb(0x461901).into(),
            warning_text: rgb(0xffd236).into(),
            warning_icon: rgb(0xfcbb00).into(),
            warning_border_subtle: rgb(0x953d00).into(),

            danger_bg: rgb(0xe40014).into(),
            danger_bg_hover: rgb(0xbf000f).into(),
            danger_bg_subtle: rgb(0x460809).into(),
            danger_text: rgb(0xffa3a3).into(),
            danger_icon: rgb(0xff6568).into(),
            danger_border_subtle: rgb(0x9f0712).into(),

            info_bg: rgb(0x7f22fe).into(),
            info_bg_subtle: rgb(0x2f0d68).into(),
            info_text: rgb(0xc4b4ff).into(),
            info_icon: rgb(0xa685ff).into(),
            info_border_subtle: rgb(0x5d0ec0).into(),

            text_default: rgb(0xfafafa).into(),
            text_strong: rgb(0xffffff).into(),
            text_muted: rgb(0xd4d4d8).into(),
            text_subtle: rgb(0x9f9fa9).into(),
            text_placeholder: rgb(0x71717b).into(),
            text_disabled: rgb(0x52525c).into(),
            text_inverse: rgb(0x18181b).into(),
            text_on_color: rgb(0xffffff).into(),

            icon_default: rgb(0xd4d4d8).into(),
            icon_strong: rgb(0xfafafa).into(),
            icon_muted: rgb(0x9f9fa9).into(),

            border_subtle: rgb(0x27272a).into(),
            border_default: rgb(0x3f3f46).into(),
            border_strong: rgb(0x52525c).into(),
            border_bold: rgb(0x71717b).into(),
            border_card: rgb(0x27272a).into(),
            border_focus: rgb(0x60a7e9).into(),

            dataviz_cpu: rgb(0x60a7e9).into(),
            dataviz_memory: rgb(0x00d294).into(),
            dataviz_neutral: rgb(0x52525c).into(),

            terminal_bg: rgb(0x282a36).into(),
            terminal_fg: rgb(0xf8f8f2).into(),
            ansi_red: rgb(0xf87171).into(),
            ansi_green: rgb(0xa3e635).into(),
            ansi_yellow: rgb(0xfacc15).into(),
            ansi_blue: rgb(0x60a5fa).into(),
            ansi_magenta: rgb(0xa78bfa).into(),
            ansi_cyan: rgb(0x22d3ee).into(),

            yaml_key: rgb(0x60a7e9).into(),
            yaml_string: rgb(0x5ee9b5).into(),
            yaml_number: rgb(0xffd236).into(),
            yaml_bool: rgb(0xc4b4ff).into(),
            yaml_comment: rgb(0x71717b).into(),
            yaml_punctuation: rgb(0x9f9fa9).into(),
        }
    }

    pub fn light() -> Self {
        Self {
            is_dark: false,

            bg_default: rgb(0xffffff).into(),
            bg_subtle: rgb(0xfafafa).into(),
            bg_muted: rgb(0xf4f4f5).into(),
            bg_strong: rgb(0xe4e4e7).into(),
            bg_elevated: rgb(0xffffff).into(),
            bg_card: rgb(0xf6f6f7).into(),
            bg_inverse: rgb(0x18181b).into(),
            bg_selected: rgb(0xf0f6fc).into(),
            bg_hover: rgba(0x09090b0d).into(),
            bg_pressed: rgba(0x09090b1a).into(),
            bg_overlay: rgba(0x09090b66).into(),
            bg_disabled: rgb(0xf4f4f5).into(),

            brand_400: rgb(0x60a7e9).into(),
            brand_500: rgb(0x3889e3).into(),
            brand_600: rgb(0x146ed7).into(),
            brand_700: rgb(0x045bc3).into(),
            brand_800: rgb(0x134a9c).into(),
            brand_950: rgb(0x16284a).into(),
            brand_subtle: rgb(0xf0f6fc).into(),

            success_bg: rgb(0x007956).into(),
            success_bg_subtle: rgb(0xecfdf5).into(),
            success_text: rgb(0x007956).into(),
            success_icon: rgb(0x009767).into(),
            success_border_subtle: rgb(0xa4f4cf).into(),

            warning_bg: rgb(0xf99c00).into(),
            warning_bg_subtle: rgb(0xfffbeb).into(),
            warning_text: rgb(0xb75000).into(),
            warning_icon: rgb(0xf99c00).into(),
            warning_border_subtle: rgb(0xfee685).into(),

            danger_bg: rgb(0xe40014).into(),
            danger_bg_hover: rgb(0xbf000f).into(),
            danger_bg_subtle: rgb(0xfef2f2).into(),
            danger_text: rgb(0xbf000f).into(),
            danger_icon: rgb(0xe40014).into(),
            danger_border_subtle: rgb(0xffcaca).into(),

            info_bg: rgb(0x7f22fe).into(),
            info_bg_subtle: rgb(0xf5f3ff).into(),
            info_text: rgb(0x7008e7).into(),
            info_icon: rgb(0x7f22fe).into(),
            info_border_subtle: rgb(0xddd6ff).into(),

            text_default: rgb(0x09090b).into(),
            text_strong: rgb(0x000000).into(),
            text_muted: rgb(0x3f3f46).into(),
            text_subtle: rgb(0x71717b).into(),
            text_placeholder: rgb(0x9f9fa9).into(),
            text_disabled: rgb(0xd4d4d8).into(),
            text_inverse: rgb(0xfafafa).into(),
            text_on_color: rgb(0xffffff).into(),

            icon_default: rgb(0x52525c).into(),
            icon_strong: rgb(0x09090b).into(),
            icon_muted: rgb(0x71717b).into(),

            border_subtle: rgb(0xf4f4f5).into(),
            border_default: rgb(0xe4e4e7).into(),
            border_strong: rgb(0xd4d4d8).into(),
            border_bold: rgb(0x9f9fa9).into(),
            border_card: rgb(0xe4e4e7).into(),
            border_focus: rgb(0x3889e3).into(),

            dataviz_cpu: rgb(0x146ed7).into(),
            dataviz_memory: rgb(0x009767).into(),
            dataviz_neutral: rgb(0xd4d4d8).into(),

            terminal_bg: rgb(0xfafafa).into(),
            terminal_fg: rgb(0x18181b).into(),
            ansi_red: rgb(0xb91c1c).into(),
            ansi_green: rgb(0x15803d).into(),
            ansi_yellow: rgb(0xa16207).into(),
            ansi_blue: rgb(0x1d4ed8).into(),
            ansi_magenta: rgb(0x6d28d9).into(),
            ansi_cyan: rgb(0x0e7490).into(),

            yaml_key: rgb(0x045bc3).into(),
            yaml_string: rgb(0x007956).into(),
            yaml_number: rgb(0xb75000).into(),
            yaml_bool: rgb(0x7008e7).into(),
            yaml_comment: rgb(0x9f9fa9).into(),
            yaml_punctuation: rgb(0x71717b).into(),
        }
    }

    pub fn severity_colors(&self, severity: StatusSeverity) -> (Hsla, Hsla, Hsla, Hsla) {
        // returns (bg_subtle, border_subtle, text, dot_icon)
        match severity {
            StatusSeverity::Healthy => (
                self.success_bg_subtle,
                self.success_border_subtle,
                self.success_text,
                self.success_icon,
            ),
            StatusSeverity::Progressing => (
                self.info_bg_subtle,
                self.info_border_subtle,
                self.info_text,
                self.info_icon,
            ),
            StatusSeverity::Warning => (
                self.warning_bg_subtle,
                self.warning_border_subtle,
                self.warning_text,
                self.warning_icon,
            ),
            StatusSeverity::Error => (
                self.danger_bg_subtle,
                self.danger_border_subtle,
                self.danger_text,
                self.danger_icon,
            ),
            StatusSeverity::Neutral => (
                self.bg_muted,
                self.border_default,
                self.text_subtle,
                self.text_placeholder,
            ),
        }
    }

    /// Deterministic cluster badge palette (bg_subtle, border, text) for distinguishing clusters
    pub fn cluster_color(&self, idx: usize) -> (Hsla, Hsla, Hsla) {
        let dark_palette: [(u32, u32, u32); 8] = [
            (0x16284a, 0x1b407a, 0x60a7e9), // blue
            (0x002c22, 0x005f46, 0x5ee9b5), // emerald
            (0x2f0d68, 0x5d0ec0, 0xc4b4ff), // violet
            (0x461901, 0x953d00, 0xffd236), // amber
            (0x4a1030, 0x9d174d, 0xf9a8d4), // pink
            (0x083344, 0x155e75, 0x67e8f9), // cyan
            (0x361f07, 0x9a3412, 0xfdba74), // orange
            (0x1a2e05, 0x3f6212, 0xbef264), // lime
        ];
        let light_palette: [(u32, u32, u32); 8] = [
            (0xf0f6fc, 0xc3dcf4, 0x045bc3),
            (0xecfdf5, 0xa4f4cf, 0x007956),
            (0xf5f3ff, 0xddd6ff, 0x7008e7),
            (0xfffbeb, 0xfee685, 0xb75000),
            (0xfdf2f8, 0xfbcfe8, 0xbe185d),
            (0xecfeff, 0xa5f3fc, 0x0e7490),
            (0xfff7ed, 0xfed7aa, 0xc2410c),
            (0xf7fee7, 0xd9f99d, 0x4d7c0f),
        ];
        let (bg, border, text) = if self.is_dark {
            dark_palette[idx % dark_palette.len()]
        } else {
            light_palette[idx % light_palette.len()]
        };
        (rgb(bg).into(), rgb(border).into(), rgb(text).into())
    }

    pub fn transparent(&self) -> Hsla {
        hsla(0.0, 0.0, 0.0, 0.0)
    }

    pub fn provider_color(&self, provider: crate::k8s::contexts::ClusterProvider) -> Hsla {
        use crate::k8s::contexts::ClusterProvider;
        let hex = match provider {
            ClusterProvider::Eks => if self.is_dark { 0xffb347 } else { 0xd97706 },
            ClusterProvider::Aks => if self.is_dark { 0x38bdf8 } else { 0x0078d4 },
            ClusterProvider::Gke => if self.is_dark { 0x60a5fa } else { 0x2563eb },
            ClusterProvider::DigitalOcean => if self.is_dark { 0x38bdf8 } else { 0x0080ff },
            ClusterProvider::Oracle => if self.is_dark { 0xf87171 } else { 0xdc2626 },
            ClusterProvider::DockerDesktop => if self.is_dark { 0x38bdf8 } else { 0x0284c7 },
            ClusterProvider::Minikube => if self.is_dark { 0x60a7e9 } else { 0x146ed7 },
            ClusterProvider::OrbStack => if self.is_dark { 0xa78bfa } else { 0x7c3aed },
            ClusterProvider::Kind => if self.is_dark { 0x60a7e9 } else { 0x146ed7 },
            ClusterProvider::K3s => if self.is_dark { 0xfbbf24 } else { 0xd97706 },
            ClusterProvider::Aliyun => if self.is_dark { 0xfb923c } else { 0xea580c },
            ClusterProvider::Generic => if self.is_dark { 0x60a7e9 } else { 0x146ed7 },
        };
        rgb(hex).into()
    }
}

pub fn hash_context_index(name: &str) -> usize {
    let mut h: usize = 5381;
    for b in name.bytes() {
        h = h.wrapping_mul(33).wrapping_add(b as usize);
    }
    h
}
