//! fossa, the ishell family's design system
//! (docs/decisions/0027-fossa.md), and its palette: the colours
//! by role. docs/fossa.md says what each is for. The built-in
//! theme (`crate::theme`) gives each `ui.*` scope its role.

pub type Rgb = (u8, u8, u8);

/// The terminal's background, for reference: ae never paints it. Also
/// the ink of whatever is drawn on [`SELECTED`].
pub const BG: Rgb = (0x0A, 0x0F, 0x14);
/// Boxes, the modeline, notifications.
pub const PANEL: Rgb = (0x0F, 0x14, 0x19);
/// The modeline's segments, on [`PANEL`]. Not under [`DIM`] or
/// [`ERROR`]: neither is readable on it.
pub const CHIP: Rgb = (0x1A, 0x22, 0x29);
/// An idle border.
pub const LINE: Rgb = (0x26, 0x32, 0x3C);
pub const FG: Rgb = (0xD6, 0xE4, 0xEA);
/// Labels, hints.
pub const MUTED: Rgb = (0x8A, 0x9B, 0xA6);
/// Line numbers, metadata.
pub const DIM: Rgb = (0x71, 0x80, 0x8B);
/// The cursor, the focus, the mode, and "you" in authorship.
pub const ACCENT: Rgb = (0x2D, 0xD4, 0xBF);
/// The logo's gradient.
pub const TEAL_DARK: Rgb = (0x1E, 0x8A, 0x9A);
/// The background of the chosen item of a list, and nothing else.
pub const SELECTED: Rgb = (0xF5, 0xC2, 0x6B);
/// What an AI agent wrote.
pub const AGENT: Rgb = (0xD4, 0x9A, 0x4A);
/// Another person.
pub const OTHER: Rgb = (0x6E, 0xA8, 0xFF);
/// Added, accepted, ok.
pub const LIVE: Rgb = (0x86, 0xEF, 0xAC);
/// An error, a denial, something removed.
pub const ERROR: Rgb = (0xEF, 0x44, 0x44);
/// Needs you and isn't the AI: an alarm.
pub const ATTENTION: Rgb = (0xA7, 0x8B, 0xFA);
/// The background of marked text.
pub const REGION: Rgb = (0x23, 0x38, 0x4A);
/// The background of a search result.
pub const MATCH: Rgb = (0x13, 0x4E, 0x4A);

/// How much of `ui.cursor.line`'s colour is behind the cursor's line.
pub const CURSOR_LINE_TINT: f32 = 0.3;

/// `amount` of `colour` over `under`.
pub fn blend(colour: Rgb, under: Rgb, amount: f32) -> Rgb {
    let mix = |c: u8, u: u8| (f32::from(u) + (f32::from(c) - f32::from(u)) * amount) as u8;
    (
        mix(colour.0, under.0),
        mix(colour.1, under.1),
        mix(colour.2, under.2),
    )
}

/// WCAG 2's relative luminance, 0.0 (black) to 1.0 (white).
pub fn luminance((r, g, b): Rgb) -> f64 {
    let linear = |channel: u8| {
        let c = f64::from(channel) / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
}

/// WCAG 2's contrast ratio, 1.0 (the same lightness) to 21.0.
pub fn contrast(a: Rgb, b: Rgb) -> f64 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contrast_is_wcags() {
        assert!((contrast((0, 0, 0), (255, 255, 255)) - 21.0).abs() < 1e-9);
        assert!((contrast(FG, FG) - 1.0).abs() < 1e-9);
        // #777777 on white: the well-known near miss of 4.5.
        assert!((contrast((0x77, 0x77, 0x77), (255, 255, 255)) - 4.48).abs() < 0.01);
    }

    #[test]
    fn every_text_role_is_readable_on_the_background_and_on_a_panel() {
        let text = [
            ("fg", FG),
            ("muted", MUTED),
            ("dim", DIM),
            ("accent", ACCENT),
            ("agent", AGENT),
            ("other", OTHER),
            ("live", LIVE),
            ("error", ERROR),
            ("attention", ATTENTION),
        ];
        for (name, colour) in text {
            for (under, background) in [("bg", BG), ("panel", PANEL)] {
                let ratio = contrast(colour, background);
                assert!(ratio >= 4.5, "{name} on {under}: {ratio:.2}");
            }
        }
        assert!(contrast(BG, SELECTED) >= 4.5, "the ink on the chosen item");
    }

    #[test]
    fn what_the_modeline_draws_on_a_chip_is_readable() {
        for (name, colour) in [
            ("fg", FG),
            ("muted", MUTED),
            ("accent", ACCENT),
            ("agent", AGENT),
            ("other", OTHER),
            ("live", LIVE),
            ("attention", ATTENTION),
        ] {
            let ratio = contrast(colour, CHIP);
            assert!(ratio >= 4.5, "{name} on chip: {ratio:.2}");
        }
        for (name, block) in [("agent", AGENT), ("error", ERROR), ("accent", ACCENT)] {
            let ratio = contrast(BG, block);
            assert!(ratio >= 4.5, "the ink on {name}: {ratio:.2}");
        }
        // Why an idle agent is muted and a stopped one is a block.
        assert!(contrast(DIM, CHIP) < 4.5);
        assert!(contrast(ERROR, CHIP) < 4.5);
    }

    #[test]
    fn what_a_list_draws_is_readable() {
        for (name, block) in [("selected", SELECTED), ("accent", ACCENT)] {
            let ratio = contrast(BG, block);
            assert!(ratio >= 4.5, "the ink on {name}: {ratio:.2}");
        }
        for (name, colour) in [("accent", ACCENT), ("dim", DIM), ("muted", MUTED)] {
            let ratio = contrast(colour, PANEL);
            assert!(ratio >= 4.5, "{name} on panel: {ratio:.2}");
        }
        // Why a rule's words are in dim, on a line in `line`.
        assert!(contrast(LINE, PANEL) < 4.5);
    }

    #[test]
    fn an_agent_and_an_error_differ_in_lightness() {
        let ratio = contrast(AGENT, ERROR);
        assert!(ratio >= 1.4, "{ratio:.2}");
    }
}
