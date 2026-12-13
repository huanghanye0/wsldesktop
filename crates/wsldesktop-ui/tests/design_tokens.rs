use gpui_kit::SharedString;
use wsldesktop_ui::{
    primitives::{StatusTone, ratio_u64, usage_tone},
    theme::{dark_theme, light_theme},
};

#[test]
fn capacity_ratios_preserve_unknown_and_overcommitted_storage() {
    assert_eq!(ratio_u64(1, 0), None);
    assert_eq!(ratio_u64(0, 100), Some(0.));
    assert_eq!(ratio_u64(25, 100), Some(0.25));
    assert_eq!(ratio_u64(125, 100), Some(1.25));
}

#[test]
fn usage_thresholds_distinguish_normal_warning_and_danger() {
    assert_eq!(usage_tone(None), StatusTone::Primary);
    assert_eq!(usage_tone(Some(0.77)), StatusTone::Primary);
    assert_eq!(usage_tone(Some(0.78)), StatusTone::Warning);
    assert_eq!(usage_tone(Some(0.89)), StatusTone::Warning);
    assert_eq!(usage_tone(Some(0.9)), StatusTone::Danger);
}

#[test]
fn wool_felt_anchor_palette_is_preserved_in_light_and_dark_themes() {
    let light = light_theme();
    assert_eq!(light.colors.background.as_deref(), Some("#F0EFF4"));
    assert_eq!(light.colors.foreground.as_deref(), Some("#1B1A21"));
    assert_eq!(light.colors.sidebar.as_deref(), Some("#1B1A21"));
    assert_eq!(light.colors.sidebar_foreground.as_deref(), Some("#F0EFF4"));
    assert_eq!(light.colors.button_primary.as_deref(), Some("#4A8CF5"));
    assert_eq!(light.colors.ring.as_deref(), Some("#4A8CF5"));
    assert_eq!(light.colors.progress_bar.as_deref(), Some("#4A8CF5"));

    let dark = dark_theme();
    assert_eq!(dark.colors.background.as_deref(), Some("#1B1A21"));
    assert_eq!(dark.colors.foreground.as_deref(), Some("#F0EFF4"));
    assert_eq!(dark.colors.button_primary.as_deref(), Some("#4A8CF5"));
    assert_eq!(dark.colors.ring.as_deref(), Some("#4A8CF5"));
    assert_eq!(dark.colors.progress_bar.as_deref(), Some("#4A8CF5"));
}

#[test]
fn both_palettes_keep_body_status_and_button_text_readable() {
    for theme in [light_theme(), dark_theme()] {
        let colors = &theme.colors;
        for background in [&colors.background, &colors.group_box, &colors.popover] {
            for foreground in [
                &colors.foreground,
                &colors.muted_foreground,
                &colors.primary,
                &colors.success,
                &colors.warning,
                &colors.danger,
                &colors.info,
            ] {
                assert_contrast(foreground, background);
            }
        }
        for background in [
            &colors.button_primary,
            &colors.button_primary_hover,
            &colors.button_primary_active,
        ] {
            assert_contrast(&colors.button_primary_foreground, background);
        }
        for background in [
            &colors.button_danger,
            &colors.button_danger_hover,
            &colors.button_danger_active,
        ] {
            assert_contrast(&colors.button_danger_foreground, background);
        }
        assert_contrast(&colors.button_foreground, &colors.button);
        assert_contrast(&colors.secondary_foreground, &colors.secondary);
        assert_contrast(&colors.accent_foreground, &colors.accent);
        assert_contrast(&colors.primary_foreground, &colors.primary);
        assert_contrast(&colors.muted_foreground, &colors.muted);
        assert_contrast(&colors.tab_foreground, &colors.tab);
        assert_contrast(&colors.tab_active_foreground, &colors.tab_active);
        assert_contrast(&colors.sidebar_foreground, &colors.sidebar);
        assert_contrast(&colors.sidebar_accent_foreground, &colors.sidebar_accent);
        assert_contrast(&colors.sidebar_primary_foreground, &colors.sidebar_primary);
    }
}

fn assert_contrast(foreground: &Option<SharedString>, background: &Option<SharedString>) {
    let foreground = foreground.as_deref().expect("foreground token");
    let background = background.as_deref().expect("background token");
    let first = luminance(foreground);
    let second = luminance(background);
    let contrast = (first.max(second) + 0.05) / (first.min(second) + 0.05);
    assert!(contrast >= 4.5, "{foreground} on {background}: {contrast}");
}

fn luminance(color: &str) -> f64 {
    assert_eq!(color.len(), 7);
    assert!(color.starts_with('#'));
    [0.2126, 0.7152, 0.0722]
        .into_iter()
        .enumerate()
        .map(|(index, weight)| {
            let offset = 1 + index * 2;
            let value =
                f64::from(u8::from_str_radix(&color[offset..offset + 2], 16).unwrap()) / 255.;
            let linear = if value <= 0.04045 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            };
            weight * linear
        })
        .sum()
}
