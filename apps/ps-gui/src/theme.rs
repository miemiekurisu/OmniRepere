//! Appearance theme (doc v1.3 SS29 Appearance, SS31.6 follow-system Light/Dark).
//!
//! The GUI never hard-codes a palette: egui owns the dark/light styles, this
//! module only maps the persisted user choice onto an egui
//! [`egui::ThemePreference`] and reports which theme is actually in force.
//! [`ThemeChoice::System`] is the default, so a machine in light mode gets a
//! light launcher (SS31.6) without any configuration.

use egui::{Context, Theme, ThemePreference};

/// User-facing appearance choice for the whole GUI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThemeChoice {
    /// Follow the OS light/dark setting (doc SS31.6 default).
    #[default]
    System,
    /// Force the light style.
    Light,
    /// Force the dark style.
    Dark,
}

impl ThemeChoice {
    /// Every choice, in Settings display order.
    pub const ALL: [Self; 3] = [Self::System, Self::Light, Self::Dark];

    /// Settings label, retained as a test contract for the on-disk choice.
    #[cfg(test)]
    pub const fn label(self) -> &'static str {
        match self {
            Self::System => "跟随系统",
            Self::Light => "浅色",
            Self::Dark => "深色",
        }
    }

    /// Stable on-disk tag (unknown tags read back as [`Self::System`]).
    pub const fn tag(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    /// Parses an on-disk tag; anything unknown (or from a future version)
    /// falls back to following the system, so a bad settings file can never
    /// brick the appearance (doc SS29 "no crash on bad settings").
    pub fn from_tag(raw: &str) -> Self {
        match raw {
            "light" => Self::Light,
            "dark" => Self::Dark,
            _ => Self::System,
        }
    }

    /// The egui preference this choice stands for.
    pub const fn preference(self) -> ThemePreference {
        match self {
            Self::System => ThemePreference::System,
            Self::Light => ThemePreference::Light,
            Self::Dark => ThemePreference::Dark,
        }
    }

    /// Which theme is in force for this choice, given the OS theme
    /// (`None` when the platform could not report one; egui then falls back
    /// to its dark default, which matches [`Self::preference`]).
    pub fn resolve(self, system: Option<Theme>) -> Theme {
        match self {
            Self::Light => Theme::Light,
            Self::Dark => Theme::Dark,
            Self::System => system.unwrap_or(Theme::Dark),
        }
    }

    /// Settings-facing name for a theme, retained as a test contract.
    #[cfg(test)]
    pub fn theme_name(theme: Theme) -> &'static str {
        match theme {
            Theme::Light => "浅色",
            Theme::Dark => "深色",
        }
    }

    /// Settings-facing name for the current egui theme, test-only.
    #[cfg(test)]
    pub fn effective_label(ctx: &Context) -> &'static str {
        Self::theme_name(Self::effective(ctx))
    }

    /// Returns the theme egui is currently rendering with.
    pub fn effective(ctx: &Context) -> Theme {
        ctx.theme()
    }

    /// Applies the choice to `ctx`, but only when the theme actually in force
    /// would change: an untouched preference must not schedule extra repaints
    /// (doc SS30.1 idle CPU). Returns the newly applied theme, or `None` when
    /// nothing changed.
    pub fn apply(ctx: &Context, choice: Self) -> Option<Theme> {
        let wanted = choice.resolve(ctx.system_theme());
        if wanted == ctx.theme() && choice.preference() == ctx.options(|opt| opt.theme_preference) {
            return None;
        }
        ctx.set_theme(choice.preference());
        // Suppress egui's default dark focus ring (a dark outline around the
        // search box when focused); our custom `search_field_focus_stroke`
        // draws the intended highlight instead.
        ctx.style_mut_of(wanted, |style| {
            style.visuals.widgets.active.bg_stroke = egui::Stroke::NONE;
        });
        ctx.request_repaint();
        Some(wanted)
    }
}

/// Opaque maximum-contrast foreground for the current dark/light surface.
///
/// The function is deliberately pure: callers can test the palette without
/// scheduling a repaint, and [`apply_high_contrast`] only writes visuals when
/// the exact desired style differs from the current one.
#[must_use]
pub fn high_contrast_visuals(visuals: &egui::Visuals) -> egui::Visuals {
    let mut visuals = visuals.clone();
    let text = if visuals.dark_mode {
        egui::Color32::WHITE
    } else {
        egui::Color32::BLACK
    };
    let weak = egui::Color32::from_gray(if visuals.dark_mode { 184 } else { 71 });

    visuals.override_text_color = Some(text);
    visuals.weak_text_color = Some(weak);
    visuals.panel_fill = if visuals.dark_mode {
        egui::Color32::BLACK
    } else {
        egui::Color32::WHITE
    };
    visuals.window_fill = visuals.panel_fill;
    visuals.extreme_bg_color = if visuals.dark_mode {
        egui::Color32::from_gray(16)
    } else {
        egui::Color32::from_gray(240)
    };
    visuals.selection.stroke = egui::Stroke::new(2.0, text);

    for state in [
        &mut visuals.widgets.noninteractive,
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
        &mut visuals.widgets.open,
    ] {
        state.bg_stroke = egui::Stroke::new(1.5, text);
        state.fg_stroke = egui::Stroke::new(state.fg_stroke.width.max(1.5), text);
    }
    visuals
}

/// Applies high contrast only when the current visuals differ, so an idle
/// launcher does not schedule repaints merely because it re-checks a setting.
pub fn apply_high_contrast(ctx: &Context, enabled: bool) {
    let wanted = if enabled {
        high_contrast_visuals(&ctx.global_style().visuals)
    } else {
        match ctx.theme() {
            egui::Theme::Light => egui::Visuals::light(),
            egui::Theme::Dark => egui::Visuals::dark(),
        }
    };
    if wanted != ctx.global_style().visuals {
        ctx.set_visuals(wanted);
    }
}

// ---------- appearance tokens (doc §31.1/§31.2/§31.3) ----------

/// How far the Active Result surface stays from the raw accent (0 = the accent
/// at full strength, 1 = indistinguishable from the panel). §31.3 asks for a
/// low-contrast rounded background and §31.1 bans high-saturation neon, so the
/// accent only ever survives as a quiet lift off the panel.
pub const ACTIVE_DILUTE: f32 = 0.55;
/// Same knob for hover, which must stay quieter than Active (§31.5 fade).
pub const HOVER_DILUTE: f32 = 0.78;
/// How much of the text colour the Active outline borrows (1 = a plain
/// text-coloured outline, 0 = an invisible one).
pub const ACTIVE_STROKE_MIX: f32 = 0.22;
/// How much of the text colour active filter-crumb text borrows.
pub const ACCENT_TEXT_MIX: f32 = 0.35;
/// Quiet outline strength for the Full Search inset input (0 = panel, 1 =
/// text). Deliberately lower than Active rows: the input outline should read
/// as structure, never as selected state.
pub const SEARCH_FIELD_STROKE_MIX: f32 = 0.12;

/// The accent hue composited over the live panel fill and diluted back towards
/// it. [`egui::Selection::bg_fill`] is translucent, so compositing first keeps
/// the token opaque and independent of what a row happens to sit on, and taking
/// every input from `visuals` keeps light and dark mode symmetric.
///
/// `dilute` is a caller-side constant, so a non-finite or out-of-range value is
/// a programming error rather than data: it degrades to "fully diluted", i.e.
/// the quietest possible surface, instead of painting NaN (note that
/// [`f32::clamp`] passes NaN straight through, so clamping alone is not enough).
#[must_use]
pub fn accent_lift(visuals: &egui::Visuals, dilute: f32) -> egui::Color32 {
    let panel = visuals.panel_fill;
    let accent = panel.blend(visuals.selection.bg_fill);
    let t = if dilute.is_finite() {
        dilute.clamp(0.0, 1.0)
    } else {
        1.0
    };
    accent.lerp_to_gamma(panel, t)
}

/// Low-contrast rounded background of the Active Result (§31.3).
#[must_use]
pub fn active_fill(visuals: &egui::Visuals) -> egui::Color32 {
    accent_lift(visuals, ACTIVE_DILUTE)
}

/// Softer variant for hover: never louder than Active.
#[must_use]
pub fn hover_fill(visuals: &egui::Visuals) -> egui::Color32 {
    accent_lift(visuals, HOVER_DILUTE)
}

/// 1 px / very low contrast outline around the Active Result (§31.2).
#[must_use]
pub fn active_stroke(visuals: &egui::Visuals) -> egui::Color32 {
    active_fill(visuals).lerp_to_gamma(visuals.text_color(), ACTIVE_STROKE_MIX)
}

/// Accent-tinted label for an active filter chip/crumb, muted the same way the
/// surfaces are.
#[must_use]
pub fn accent_text(visuals: &egui::Visuals) -> egui::Color32 {
    let base = visuals.panel_fill.blend(visuals.selection.stroke.color);
    base.lerp_to_gamma(visuals.text_color(), ACCENT_TEXT_MIX)
}

/// Surface for the Full Search inset input. `window_fill` gives the input one
/// quiet depth step against the panel without borrowing row-selection colour.
#[must_use]
pub fn search_field_fill(visuals: &egui::Visuals) -> egui::Color32 {
    const SEARCH_FIELD_FILL_MIX: f32 = 0.05;
    visuals
        .panel_fill
        .lerp_to_gamma(visuals.text_color(), SEARCH_FIELD_FILL_MIX)
}

/// One-pixel low-contrast input outline. The focus state deliberately keeps
/// this stroke: the caret already identifies focus and focus rings caused the
/// harsh, flashing effect the revised search field removed.
#[must_use]
pub fn search_field_stroke(visuals: &egui::Visuals) -> egui::Color32 {
    visuals
        .panel_fill
        .lerp_to_gamma(visuals.text_color(), SEARCH_FIELD_STROKE_MIX)
}

/// Static visible-focus stroke for the search field (Accessibility §37).
///
/// The custom TextEdit frame suppresses egui's animated focus ring, so callers
/// paint this token only while the widget owns focus. High contrast gets an
/// extra pixel because its surfaces intentionally rely on opaque black/white.
#[must_use]
pub fn search_field_focus_stroke(visuals: &egui::Visuals) -> egui::Stroke {
    egui::Stroke::new(
        if visuals.override_text_color.is_some() {
            3.0
        } else {
            2.0
        },
        visuals.selection.stroke.color,
    )
}

/// Quiet card surface for grouped Settings controls.
#[must_use]
pub fn settings_card_fill(visuals: &egui::Visuals) -> egui::Color32 {
    const SETTINGS_CARD_FILL_MIX: f32 = 0.025;
    visuals
        .panel_fill
        .lerp_to_gamma(visuals.text_color(), SETTINGS_CARD_FILL_MIX)
}

/// One-pixel Settings card outline, quieter than the search field.
#[must_use]
pub fn settings_card_stroke(visuals: &egui::Visuals) -> egui::Color32 {
    const SETTINGS_CARD_STROKE_MIX: f32 = 0.07;
    visuals
        .panel_fill
        .lerp_to_gamma(visuals.text_color(), SETTINGS_CARD_STROKE_MIX)
}

#[cfg(test)]
mod search_field_tests {
    use super::*;

    #[test]
    fn search_field_surfaces_stay_quiet_in_both_themes() {
        for visuals in [egui::Visuals::dark(), egui::Visuals::light()] {
            let stroke = search_field_stroke(&visuals);
            assert_eq!(stroke.a(), 255);
            assert_ne!(stroke, visuals.panel_fill);
            assert_ne!(stroke, visuals.text_color());
            assert_ne!(search_field_fill(&visuals), visuals.panel_fill);
        }
    }

    #[test]
    fn search_field_focus_is_static_visible_and_high_contrast_aware() {
        for visuals in [egui::Visuals::dark(), egui::Visuals::light()] {
            let focus = search_field_focus_stroke(&visuals);
            assert_eq!(focus.width, 2.0);
            assert_eq!(focus.color.a(), 255);
            assert_ne!(focus.color, visuals.panel_fill);
        }

        let dark = search_field_focus_stroke(&high_contrast_visuals(&egui::Visuals::dark()));
        let light = search_field_focus_stroke(&high_contrast_visuals(&egui::Visuals::light()));
        assert_eq!(dark.width, 3.0);
        assert_eq!(light.width, 3.0);
        assert_eq!(dark.color, egui::Color32::WHITE);
        assert_eq!(light.color, egui::Color32::BLACK);
    }
}

#[cfg(test)]
mod settings_card_tests {
    use super::*;

    #[test]
    fn settings_cards_are_quiet_in_both_themes() {
        for visuals in [egui::Visuals::dark(), egui::Visuals::light()] {
            let fill = settings_card_fill(&visuals);
            let stroke = settings_card_stroke(&visuals);
            assert_ne!(fill, visuals.panel_fill);
            assert_ne!(fill, visuals.text_color());
            assert_ne!(stroke, visuals.panel_fill);
            assert_ne!(stroke, visuals.text_color());
            assert_ne!(stroke, search_field_stroke(&visuals));
            assert_eq!(fill.a(), 255);
            assert_eq!(stroke.a(), 255);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn active_and_hover_are_quiet_lifts_in_both_themes() {
        for visuals in [egui::Visuals::dark(), egui::Visuals::light()] {
            let panel = visuals.panel_fill;
            let active = active_fill(&visuals);
            let hover = hover_fill(&visuals);
            let d_active = (active.intensity() - panel.intensity()).abs();
            let d_hover = (hover.intensity() - panel.intensity()).abs();
            // Visible enough to steer the eye, quiet enough to stay "Minimal".
            assert!(d_active > 0.002, "active must be visible: {d_active}");
            assert!(d_active < 0.25, "active must stay low contrast: {d_active}");
            assert!(d_hover < d_active, "hover must stay quieter than active");
            // Neither state is the raw accent any more.
            assert_ne!(active, panel.blend(visuals.selection.bg_fill));
            // Opaque tokens: what a row sits on must not change its colour.
            assert_eq!(active.a(), 255);
            assert_eq!(hover.a(), 255);
        }
    }

    #[test]
    fn accent_tokens_clamp_instead_of_overflowing() {
        let visuals = egui::Visuals::dark();
        let raw = visuals.panel_fill.blend(visuals.selection.bg_fill);
        assert_eq!(accent_lift(&visuals, 0.0), raw);
        assert_eq!(accent_lift(&visuals, 1.0), visuals.panel_fill);
        // Boundary + beyond: out-of-range and NaN dilution clamp, never NaN.
        assert_eq!(accent_lift(&visuals, -3.0), raw);
        assert_eq!(accent_lift(&visuals, 9.0), visuals.panel_fill);
        assert_eq!(accent_lift(&visuals, f32::NAN), visuals.panel_fill);
        let stroke = active_stroke(&visuals);
        assert_eq!(stroke.a(), 255);
        assert_ne!(stroke, active_fill(&visuals));
        let text = accent_text(&visuals);
        assert_eq!(text.a(), 255);
        assert_ne!(text, visuals.panel_fill);
    }

    #[test]
    fn default_choice_follows_the_system() {
        assert_eq!(ThemeChoice::default(), ThemeChoice::System);
        assert_eq!(ThemeChoice::default().tag(), "system");
    }

    #[test]
    fn every_choice_has_a_distinct_tag_and_label() {
        let tags = ThemeChoice::ALL.map(|choice| choice.tag());
        let labels = ThemeChoice::ALL.map(|choice| choice.label());
        assert_eq!(tags, ["system", "light", "dark"]);
        assert_eq!(labels, ["跟随系统", "浅色", "深色"]);
        for window in tags.windows(2) {
            assert_ne!(window[0], window[1]);
        }
    }

    #[test]
    fn tag_round_trips_and_unknown_tags_follow_the_system() {
        for choice in ThemeChoice::ALL {
            assert_eq!(ThemeChoice::from_tag(choice.tag()), choice);
        }
        for raw in ["", "LIGHT", "Dark ", "auto", "浅色"] {
            assert_eq!(ThemeChoice::from_tag(raw), ThemeChoice::System);
        }
    }

    #[test]
    fn preferences_map_one_to_one() {
        assert_eq!(ThemeChoice::System.preference(), ThemePreference::System);
        assert_eq!(ThemeChoice::Light.preference(), ThemePreference::Light);
        assert_eq!(ThemeChoice::Dark.preference(), ThemePreference::Dark);
    }

    #[test]
    fn resolve_pins_explicit_choices_and_follows_the_os_otherwise() {
        for system in [Some(Theme::Light), Some(Theme::Dark), None] {
            assert_eq!(ThemeChoice::Light.resolve(system), Theme::Light);
            assert_eq!(ThemeChoice::Dark.resolve(system), Theme::Dark);
        }
        assert_eq!(
            ThemeChoice::System.resolve(Some(Theme::Light)),
            Theme::Light
        );
        assert_eq!(ThemeChoice::System.resolve(Some(Theme::Dark)), Theme::Dark);
        assert_eq!(ThemeChoice::System.resolve(None), Theme::Dark);
    }

    #[test]
    fn apply_forces_the_requested_theme_over_the_os_one() {
        let ctx = Context::default();
        // egui starts on the dark style, so forcing light is a real change.
        assert_eq!(ThemeChoice::effective(&ctx), Theme::Dark);
        assert_eq!(
            ThemeChoice::apply(&ctx, ThemeChoice::Light),
            Some(Theme::Light)
        );
        assert_eq!(ThemeChoice::effective(&ctx), Theme::Light);
        assert_eq!(
            ThemeChoice::apply(&ctx, ThemeChoice::Dark),
            Some(Theme::Dark)
        );
        assert_eq!(ThemeChoice::effective(&ctx), Theme::Dark);
    }

    #[test]
    fn applying_the_theme_already_in_force_changes_nothing() {
        let ctx = Context::default();
        assert_eq!(ThemeChoice::effective(&ctx), Theme::Dark);
        // egui already starts on the System preference, so the first real
        // change is pinning Dark.
        assert_eq!(
            ThemeChoice::apply(&ctx, ThemeChoice::Dark),
            Some(Theme::Dark)
        );
        assert_eq!(
            ctx.options(|opt| opt.theme_preference),
            ThemePreference::Dark
        );
        // A *preference* change that keeps the same resolved theme still has
        // to reach egui, otherwise a later OS flip would silently drag the
        // pinned GUI along.
        assert_eq!(
            ThemeChoice::apply(&ctx, ThemeChoice::System),
            Some(Theme::Dark)
        );
        assert_eq!(
            ctx.options(|opt| opt.theme_preference),
            ThemePreference::System
        );
        // Re-applying the identical choice schedules nothing.
        assert_eq!(ThemeChoice::apply(&ctx, ThemeChoice::System), None);
        assert_eq!(
            ThemeChoice::apply(&ctx, ThemeChoice::Dark),
            Some(Theme::Dark)
        );
        assert_eq!(ThemeChoice::apply(&ctx, ThemeChoice::Dark), None);
    }

    #[test]
    fn theme_names_are_distinct_and_cover_both_themes() {
        assert_eq!(ThemeChoice::theme_name(Theme::Light), "浅色");
        assert_eq!(ThemeChoice::theme_name(Theme::Dark), "深色");
        let ctx = Context::default();
        assert_eq!(
            ThemeChoice::effective_label(&ctx),
            ThemeChoice::theme_name(ThemeChoice::effective(&ctx))
        );
    }

    #[test]
    fn effective_reports_the_live_style() {
        let ctx = Context::default();
        ThemeChoice::apply(&ctx, ThemeChoice::Light);
        assert_eq!(ThemeChoice::effective(&ctx), Theme::Light);
        let light_panel = ctx.global_style().visuals.panel_fill;
        ThemeChoice::apply(&ctx, ThemeChoice::Dark);
        let dark_panel = ctx.global_style().visuals.panel_fill;
        // The light style must actually be the light palette, not just a flag.
        assert!(light_panel.r() > dark_panel.r());
        assert!(light_panel.g() > dark_panel.g());
    }

    #[test]
    fn high_contrast_uses_opaque_foregrounds_for_both_themes() {
        let dark = high_contrast_visuals(&egui::Visuals::dark());
        let light = high_contrast_visuals(&egui::Visuals::light());
        assert_eq!(
            dark.widgets.noninteractive.text_color(),
            egui::Color32::WHITE
        );
        assert_eq!(
            light.widgets.noninteractive.text_color(),
            egui::Color32::BLACK
        );
        assert_eq!(dark.override_text_color, Some(egui::Color32::WHITE));
        assert_eq!(light.override_text_color, Some(egui::Color32::BLACK));
        assert_ne!(dark.widgets.inactive.bg_stroke, egui::Stroke::NONE);
        assert_ne!(light.widgets.inactive.bg_stroke, egui::Stroke::NONE);
    }

    #[test]
    fn high_contrast_visuals_are_stable_for_repeated_calls() {
        let first = high_contrast_visuals(&egui::Visuals::dark());
        let second = high_contrast_visuals(&first);
        assert_eq!(first, second);
    }

    #[test]
    fn disabling_high_contrast_restores_the_theme_visuals() {
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            let ctx = Context::default();
            ctx.set_theme(match theme {
                egui::Theme::Light => ThemePreference::Light,
                egui::Theme::Dark => ThemePreference::Dark,
            });
            ctx.set_visuals(high_contrast_visuals(&ctx.global_style().visuals));
            apply_high_contrast(&ctx, false);
            let expected = match theme {
                egui::Theme::Light => egui::Visuals::light(),
                egui::Theme::Dark => egui::Visuals::dark(),
            };
            assert_eq!(ctx.global_style().visuals, expected);
        }
    }
}
