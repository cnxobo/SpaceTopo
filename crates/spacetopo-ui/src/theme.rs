use gpui::{Hsla, Rgba, rgb, rgba};
use spacetopo_core::FileCategory;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorMode {
    /// Unified cool-tone semantic palette: directories in layered deep ocean blues,
    /// files color-coded by meaningful category within a cohesive cool spectrum.
    SemanticCool,
    /// Cool-tone thermal intensity: brightness/saturation scales meaningfully with relative size share.
    SizeHeatCool,
}

#[derive(Clone, Copy)]
pub struct Theme {
    pub dark: bool,
    pub bg_app: Rgba,
    pub bg_panel: Rgba,
    pub bg_card: Rgba,
    pub bg_card_hover: Rgba,
    pub bg_input: Rgba,
    pub border: Rgba,
    pub border_strong: Rgba,
    pub text_primary: Rgba,
    pub text_secondary: Rgba,
    pub text_muted: Rgba,
    pub accent: Rgba,
    pub accent_soft: Rgba,
    pub danger: Rgba,
    pub danger_soft: Rgba,
    #[allow(dead_code)]
    pub success: Rgba,
    pub treemap_canvas_bg: Rgba,
    pub treemap_hover_border: Hsla,
    pub treemap_select_border: Hsla,
    pub treemap_collector_border: Hsla,
}

impl Theme {
    pub fn dark() -> Self {
        Self {
            dark: true,
            bg_app: rgb(0x0D1117),
            bg_panel: rgb(0x131820),
            bg_card: rgb(0x19202B),
            bg_card_hover: rgb(0x212B3A),
            bg_input: rgb(0x161D27),
            border: rgb(0x243042),
            border_strong: rgb(0x344660),
            text_primary: rgb(0xEEF4FC),
            text_secondary: rgb(0x9BB0C9),
            text_muted: rgb(0x647A96),
            accent: rgb(0x38BDF8),
            accent_soft: rgba(0x38BDF824),
            danger: rgb(0xF06565),
            danger_soft: rgba(0xF0656526),
            success: rgb(0x2DD4BF),
            treemap_canvas_bg: rgb(0x0A0E14),
            treemap_hover_border: rgb(0xE0F2FE).into(),
            treemap_select_border: rgb(0x38BDF8).into(),
            treemap_collector_border: rgb(0xF06565).into(),
        }
    }

    pub fn light() -> Self {
        Self {
            dark: false,
            bg_app: rgb(0xF2F5FA),
            bg_panel: rgb(0xFFFFFF),
            bg_card: rgb(0xFFFFFF),
            bg_card_hover: rgb(0xEDF3FA),
            bg_input: rgb(0xEBF0F7),
            border: rgb(0xDCE4F0),
            border_strong: rgb(0xBFCDE0),
            text_primary: rgb(0x111827),
            text_secondary: rgb(0x475569),
            text_muted: rgb(0x7C8FA6),
            accent: rgb(0x0284C7),
            accent_soft: rgba(0x0284C71C),
            danger: rgb(0xDC2626),
            danger_soft: rgba(0xDC26261C),
            success: rgb(0x0D9488),
            treemap_canvas_bg: rgb(0xE8EEF6),
            treemap_hover_border: rgb(0x0F172A).into(),
            treemap_select_border: rgb(0x0284C7).into(),
            treemap_collector_border: rgb(0xDC2626).into(),
        }
    }

    /// Unified cool-tone semantic colors: every hue carries a clear meaning.
    pub fn category_color(&self, cat: FileCategory) -> Rgba {
        if self.dark {
            match cat {
                FileCategory::Directory => rgb(0x1C3554),  // Deep ocean blue
                FileCategory::Executable => rgb(0x2563EB), // Cobalt blue (apps/libs/db)
                FileCategory::Video => rgb(0x4F46E5),      // Deep indigo (video/media)
                FileCategory::Audio => rgb(0x7C3AED),      // Cool violet (audio)
                FileCategory::Image => rgb(0x0D9488),      // Crisp teal-mint (images)
                FileCategory::Archive => rgb(0x0284C7),    // Cerulean blue (archives/vhdx/iso)
                FileCategory::Code => rgb(0x0EA5E9),       // Sky cyan (code)
                FileCategory::Document => rgb(0x0891B2),   // Glacier cyan (docs)
                FileCategory::CacheLog => rgb(0x475569),   // Cool slate gray (cache/logs)
                FileCategory::System => rgb(0x334155),     // Deep slate (system reserved)
                FileCategory::Other => rgb(0x3B526B),      // Muted steel blue
            }
        } else {
            match cat {
                FileCategory::Directory => rgb(0xD8E6F5),
                FileCategory::Executable => rgb(0x3B82F6),
                FileCategory::Video => rgb(0x6366F1),
                FileCategory::Audio => rgb(0x8B5CF6),
                FileCategory::Image => rgb(0x14B8A6),
                FileCategory::Archive => rgb(0x0284C7),
                FileCategory::Code => rgb(0x38BDF8),
                FileCategory::Document => rgb(0x06B6D4),
                FileCategory::CacheLog => rgb(0x94A3B8),
                FileCategory::System => rgb(0x64748B),
                FileCategory::Other => rgb(0x7D97B3),
            }
        }
    }

    /// Layered deep cool-blue container fills & borders for nested directories.
    pub fn dir_cool_colors(&self, depth: u8) -> (Hsla, Hsla) {
        if self.dark {
            let (fill_hex, border_hex) = match depth {
                0 => (0x122238, 0x26446B),
                1 => (0x172B47, 0x2F5280),
                2 => (0x1D3556, 0x396296),
                _ => (0x234066, 0x4573AD),
            };
            (rgb(fill_hex).into(), rgb(border_hex).into())
        } else {
            let (fill_hex, border_hex) = match depth {
                0 => (0xE2ECF7, 0xB8CFE8),
                1 => (0xD4E3F4, 0xA2C0E0),
                2 => (0xC5DAEF, 0x8CB0D8),
                _ => (0xB6D0EA, 0x77A0CE),
            };
            (rgb(fill_hex).into(), rgb(border_hex).into())
        }
    }

    /// Cool-tone thermal scale based on relative share (0.0..=1.0) of the current view.
    pub fn cool_heat_colors(&self, share: f32, is_dir: bool) -> (Hsla, Hsla) {
        // Non-linear perceptual boost so 1%..40% differences read clearly
        let t = share.clamp(0.0, 1.0).powf(0.45);
        if self.dark {
            let h = 0.575 - t * 0.045; // deep blue -> crisp sky-cyan as share grows
            let s = if is_dir { 0.38 + t * 0.32 } else { 0.52 + t * 0.32 };
            let l = if is_dir { 0.14 + t * 0.19 } else { 0.24 + t * 0.24 };
            let fill = Hsla { h, s, l, a: 1.0 };
            let border = Hsla {
                h,
                s: (s + 0.10).min(0.85),
                l: (l + 0.14).min(0.68),
                a: 0.78,
            };
            (fill, border)
        } else {
            let h = 0.575 - t * 0.045;
            let s = if is_dir { 0.35 + t * 0.40 } else { 0.55 + t * 0.35 };
            let l = if is_dir { 0.92 - t * 0.22 } else { 0.78 - t * 0.24 };
            let fill = Hsla { h, s, l, a: 1.0 };
            let border = Hsla {
                h,
                s: (s + 0.10).min(0.85),
                l: (l - 0.15).max(0.35),
                a: 0.78,
            };
            (fill, border)
        }
    }
}
