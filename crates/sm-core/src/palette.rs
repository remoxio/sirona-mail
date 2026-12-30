//! The app's surfaces, derived from the desktop's base, text and accent colours (0xRRGGBB).

/// `a` blended towards `b` by `t`, channel by channel in encoded sRGB.
pub fn mix(a: u32, b: u32, t: f32) -> u32 {
    let channel = |shift: u32| {
        let (from, to) = (((a >> shift) & 0xFF) as f32, ((b >> shift) & 0xFF) as f32);
        ((from * (1. - t) + to * t).round() as u32) << shift
    };
    channel(16) | channel(8) | channel(0)
}

/// WCAG's contrast ratio of two colours.
pub fn contrast(a: u32, b: u32) -> f32 {
    let luminance = |color: u32| {
        let linear = |shift: u32| {
            let value = ((color >> shift) & 0xFF) as f32 / 255.;
            if value <= 0.04045 { value / 12.92 } else { ((value + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * linear(16) + 0.7152 * linear(8) + 0.0722 * linear(0)
    };
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

const TEXT_CONTRAST: f32 = 4.5;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Surfaces {
    pub dark: bool,
    /// Folder list, message list, reader.
    pub content: u32,
    /// Ribbon, toolbar.
    pub panel: u32,
    /// Rail, menu bar, ribbon tab strip.
    pub chrome: u32,
    pub border: u32,
    pub text: u32,
    pub text_secondary: u32,
    pub accent: u32,
    /// The accent made readable as small text on content and on a selection in content or chrome.
    pub accent_text: u32,
}

impl Surfaces {
    pub fn new(base: u32, text: u32, accent: u32, dark: bool) -> Self {
        let mut surfaces = Self {
            dark,
            content: base,
            panel: mix(base, text, 0.035),
            chrome: mix(base, text, 0.07),
            border: mix(base, text, if dark { 0.14 } else { 0.19 }),
            text,
            text_secondary: base,
            accent,
            accent_text: accent,
        };
        let readable = |from: u32, on: &[u32]| {
            (0..=100)
                .map(|step| mix(from, text, step as f32 / 100.))
                .find(|color| on.iter().all(|surface| contrast(*color, *surface) >= TEXT_CONTRAST))
                .unwrap_or(text)
        };
        surfaces.text_secondary = readable(mix(text, base, 0.30), &[base]);
        surfaces.accent_text = readable(accent, &[base, surfaces.selection(base), surfaces.selection(surfaces.chrome)]);
        surfaces
    }

    /// The desktop's colours unknown: the fallbacks.
    pub fn fallback(dark: bool) -> Self {
        match dark {
            false => Self::new(0xFFFFFF, 0x24262A, 0x2789B5, false),
            true => Self::new(0x17191B, 0xE8EAEC, 0x61B7E2, true),
        }
    }

    pub fn hover(&self, surface: u32) -> u32 {
        mix(surface, self.text, 0.06)
    }

    pub fn pressed(&self, surface: u32) -> u32 {
        mix(surface, self.text, 0.10)
    }

    pub fn selection(&self, surface: u32) -> u32 {
        mix(surface, self.accent, if self.dark { 0.24 } else { 0.17 })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derives_the_reference_palettes() {
        let light = Surfaces::fallback(false);
        let dark = Surfaces::fallback(true);
        let rows = [
            ("panel", light.panel, 0xF7F7F8, dark.panel, 0x1E2022),
            ("chrome", light.chrome, 0xF0F0F0, dark.chrome, 0x26282A),
            ("border", light.border, 0xD5D6D7, dark.border, 0x343638),
            ("hover", light.hover(light.panel), 0xEAEAEC, dark.hover(dark.panel), 0x2A2C2E),
            ("pressed", light.pressed(light.panel), 0xE2E2E3, dark.pressed(dark.panel), 0x323436),
            ("selection", light.selection(light.content), 0xDAEBF2, dark.selection(dark.content), 0x293F4B),
            ("selection chrome", light.selection(light.chrome), 0xCEDEE6, dark.selection(dark.chrome), 0x344A56),
            ("secondary", light.text_secondary, 0x66676A, dark.text_secondary, 0xA9ABAD),
            ("accent text", light.accent_text, 0x266786, dark.accent_text, 0x73BEE3),
        ];
        for (name, light, light_wanted, dark, dark_wanted) in rows {
            assert_eq!((light, dark), (light_wanted, dark_wanted), "{name}: {light:06X} {dark:06X}");
        }
    }

    #[test]
    fn accent_text_is_readable_on_content_and_selection() {
        for surfaces in [Surfaces::fallback(false), Surfaces::fallback(true)] {
            for surface in [surfaces.content, surfaces.selection(surfaces.content), surfaces.selection(surfaces.chrome)]
            {
                assert!(contrast(surfaces.accent_text, surface) >= TEXT_CONTRAST, "{:06X}", surfaces.accent_text);
            }
        }
    }
}
