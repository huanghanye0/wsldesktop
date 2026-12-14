use gpui_kit::{
    App, SharedString,
    component::{Theme, ThemeConfig, ThemeConfigColors, ThemeMode},
};
use std::{
    collections::BTreeSet,
    rc::Rc,
    sync::{LazyLock, Mutex},
};

const SYSTEM_UI_FONT: &str = ".SystemUIFont";
const PREFERRED_WINDOWS_UI_FONTS: &[&str] = &["Segoe UI Variable Text", "Segoe UI"];
const EXCLUDED_SYMBOL_FONTS: &[&str] = &[
    "bookshelf symbol 7",
    "hololens mdl2 assets",
    "marlett",
    "ms outlook",
    "mt extra",
    "segoe fluent icons",
    "segoe mdl2 assets",
    "segoe ui emoji",
    "segoe ui symbol",
    "symbol",
    "webdings",
    "wingdings",
    "wingdings 2",
    "wingdings 3",
];

static SYSTEM_FONTS_CACHE: LazyLock<Mutex<Option<Vec<String>>>> =
    LazyLock::new(|| Mutex::new(None));

pub fn install(cx: &mut App) {
    if !cx.has_global::<Theme>() {
        return;
    }
    let light = Rc::new(light_theme());
    let dark = Rc::new(dark_theme());
    Theme::update(cx, |theme| {
        theme.light_theme = light;
        theme.dark_theme = dark;
    });
    let mode = Theme::global(cx).mode;
    Theme::change(mode, None, cx);
    apply_font_family(cx, None);
}

pub fn default_ui_font_family(installed: &[String]) -> SharedString {
    #[cfg(windows)]
    for candidate in PREFERRED_WINDOWS_UI_FONTS {
        if installed.iter().any(|name| name == candidate) {
            return (*candidate).into();
        }
    }
    let _ = installed;
    SYSTEM_UI_FONT.into()
}

pub fn selectable_system_fonts(installed: &[String]) -> Vec<String> {
    let mut unique = BTreeSet::new();
    for name in installed {
        let trimmed = name.trim();
        if trimmed.is_empty() || trimmed.starts_with('.') {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        if EXCLUDED_SYMBOL_FONTS.contains(&lower.as_str()) {
            continue;
        }
        unique.insert(trimmed.to_owned());
    }
    let mut sorted: Vec<_> = unique.into_iter().collect();
    sorted.sort_by(|a, b| {
        a.to_ascii_lowercase()
            .cmp(&b.to_ascii_lowercase())
            .then_with(|| a.cmp(b))
    });
    sorted
}

pub fn resolve_ui_font_family(preferred: Option<&str>, installed: &[String]) -> SharedString {
    if let Some(name) = preferred.map(str::trim).filter(|name| !name.is_empty())
        && (installed.is_empty() || installed.iter().any(|candidate| candidate == name))
    {
        return name.to_owned().into();
    }
    default_ui_font_family(installed)
}

fn raw_installed_fonts(cx: &App) -> Vec<String> {
    let mut guard = SYSTEM_FONTS_CACHE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(cached) = guard.as_ref() {
        return cached.clone();
    }
    let names = cx.text_system().all_font_names();
    if !names.is_empty() {
        *guard = Some(names.clone());
    }
    names
}

pub fn installed_system_fonts(cx: &App) -> Vec<String> {
    selectable_system_fonts(&raw_installed_fonts(cx))
}

pub fn apply_font_family(cx: &mut App, preferred: Option<&str>) {
    if !cx.has_global::<Theme>() {
        return;
    }
    let installed = raw_installed_fonts(cx);
    let family = resolve_ui_font_family(preferred, &installed);
    if Theme::global(cx).font_family != family {
        Theme::update(cx, |theme| {
            theme.font_family = family;
        });
    }
}

fn color(value: &'static str) -> Option<gpui_kit::SharedString> {
    Some(value.into())
}

pub fn light_theme() -> ThemeConfig {
    let mut colors = ThemeConfigColors::default();
    colors.background = color("#F0EFF4");
    colors.foreground = color("#1B1A21");
    colors.group_box = color("#F8F7FA");
    colors.group_box_foreground = color("#1B1A21");
    colors.group_box_title_foreground = color("#1B1A21");
    colors.popover = color("#FFFFFF");
    colors.popover_foreground = color("#1B1A21");
    colors.muted = color("#E5E3EC");
    colors.muted_foreground = color("#524F61");
    colors.border = color("#D5D2DF");
    colors.input = color("#C1BDCD");
    colors.ring = color("#4A8CF5");
    colors.caret = color("#1E5CC8");
    colors.selection = color("#4A8CF538");

    colors.primary = color("#1E5CC8");
    colors.primary_hover = color("#174CAD");
    colors.primary_active = color("#123D8F");
    colors.primary_foreground = color("#FFFFFF");
    colors.button_primary = color("#4A8CF5");
    colors.button_primary_hover = color("#619CF8");
    colors.button_primary_active = color("#3D80ED");
    colors.button_primary_foreground = color("#12141C");

    colors.button = color("#F8F7FA");
    colors.button_hover = color("#ECEAF3");
    colors.button_active = color("#E1DEE9");
    colors.button_foreground = color("#1B1A21");

    colors.secondary = color("#E7E5EF");
    colors.secondary_hover = color("#DDD9E7");
    colors.secondary_active = color("#D1CDDF");
    colors.secondary_foreground = color("#1B1A21");
    colors.button_secondary = color("#E7E5EF");
    colors.button_secondary_hover = color("#DDD9E7");
    colors.button_secondary_active = color("#D1CDDF");
    colors.button_secondary_foreground = color("#1B1A21");

    colors.accent = color("#E5EEFC");
    colors.accent_foreground = color("#1B2C4D");

    colors.sidebar = color("#1B1A21");
    colors.sidebar_foreground = color("#F0EFF4");
    colors.sidebar_accent = color("#2A2833");
    colors.sidebar_accent_foreground = color("#FFFFFF");
    colors.sidebar_primary = color("#4A8CF5");
    colors.sidebar_primary_foreground = color("#12141C");
    colors.sidebar_border = color("#2E2C38");

    colors.title_bar = color("#E7E5EE");
    colors.title_bar_border = color("#D4D1DF");
    colors.status_bar = color("#E7E5EE");
    colors.status_bar_border = color("#D4D1DF");

    colors.tab_bar = color("#E6E4EE");
    colors.tab_bar_segmented = color("#E6E4EE");
    colors.tab = color("#E6E4EE");
    colors.tab_foreground = color("#524F61");
    colors.tab_active = color("#F8F7FA");
    colors.tab_active_foreground = color("#1B1A21");

    colors.table = color("#F8F7FA");
    colors.table_head = color("#ECEAF2");
    colors.table_head_foreground = color("#524F61");
    colors.table_foot = color("#ECEAF2");
    colors.table_foot_foreground = color("#524F61");
    colors.table_even = color("#F3F2F7");
    colors.table_hover = color("#EDF2FA");
    colors.table_active = color("#E1EBFA");
    colors.table_active_border = color("#4A8CF5");
    colors.table_row_border = color("#E2E0EA");

    colors.list = color("#F8F7FA");
    colors.list_head = color("#ECEAF2");
    colors.list_even = color("#F3F2F7");
    colors.list_hover = color("#EDF2FA");
    colors.list_active = color("#E1EBFA");
    colors.list_active_border = color("#4A8CF5");
    colors.list_highlight_foreground = color("#1E5CC8");

    colors.progress_bar = color("#4A8CF5");
    colors.slider_bar = color("#4A8CF5");
    colors.slider_thumb = color("#FFFFFF");
    colors.switch = color("#BCB8C9");
    colors.switch_thumb = color("#FFFFFF");
    colors.skeleton = color("#E4E2EC");
    colors.description_list_label = color("#ECEAF2");
    colors.description_list_label_foreground = color("#524F61");

    colors.success = color("#1D6D49");
    colors.success_hover = color("#17593B");
    colors.success_active = color("#11462E");
    colors.success_foreground = color("#FFFFFF");
    colors.warning = color("#8D5308");
    colors.warning_hover = color("#764406");
    colors.warning_active = color("#603704");
    colors.warning_foreground = color("#FFFFFF");
    colors.danger = color("#B92B3A");
    colors.danger_hover = color("#A02230");
    colors.danger_active = color("#871B27");
    colors.danger_foreground = color("#FFFFFF");
    colors.button_danger = color("#B92B3A");
    colors.button_danger_hover = color("#A02230");
    colors.button_danger_active = color("#871B27");
    colors.button_danger_foreground = color("#FFFFFF");
    colors.info = color("#2361A6");
    colors.info_hover = color("#1C4F8A");
    colors.info_active = color("#153F70");
    colors.info_foreground = color("#FFFFFF");

    colors.link = color("#1E5CC8");
    colors.link_hover = color("#174CAD");
    colors.link_active = color("#123D8F");

    colors.scrollbar = color("#F0EFF400");
    colors.scrollbar_thumb = color("#1B1A2138");
    colors.scrollbar_thumb_hover = color("#4A8CF599");
    colors.drag_border = color("#4A8CF5");
    colors.drop_target = color("#4A8CF524");
    colors.overlay = color("#1B1A2152");

    colors.chart_1 = color("#4A8CF5");
    colors.chart_2 = color("#1B1A21");
    colors.chart_3 = color("#6D7A96");
    colors.chart_4 = color("#2B8A5E");
    colors.chart_5 = color("#8EB8FA");
    colors.chart_grid = color("#DBD8E4");

    let mut config = ThemeConfig::default();
    config.is_default = true;
    config.name = "Studio Wool Felt Light".into();
    config.mode = ThemeMode::Light;
    config.radius = Some(10);
    config.radius_lg = Some(14);
    config.shadow = Some(true);
    config.colors = colors;
    config
}

pub fn dark_theme() -> ThemeConfig {
    let mut colors = ThemeConfigColors::default();
    colors.background = color("#1B1A21");
    colors.foreground = color("#F0EFF4");
    colors.group_box = color("#24222B");
    colors.group_box_foreground = color("#F0EFF4");
    colors.group_box_title_foreground = color("#F0EFF4");
    colors.popover = color("#2C2A35");
    colors.popover_foreground = color("#F0EFF4");
    colors.muted = color("#201E27");
    colors.muted_foreground = color("#B6B3C4");
    colors.border = color("#363342");
    colors.input = color("#474457");
    colors.ring = color("#4A8CF5");
    colors.caret = color("#6CA4FA");
    colors.selection = color("#4A8CF540");

    colors.primary = color("#6CA4FA");
    colors.primary_hover = color("#88B7FC");
    colors.primary_active = color("#5594F6");
    colors.primary_foreground = color("#12141C");
    colors.button_primary = color("#4A8CF5");
    colors.button_primary_hover = color("#66A0F9");
    colors.button_primary_active = color("#3D80ED");
    colors.button_primary_foreground = color("#12141C");

    colors.button = color("#2B2935");
    colors.button_hover = color("#353342");
    colors.button_active = color("#403D4F");
    colors.button_foreground = color("#F0EFF4");

    colors.secondary = color("#2B2935");
    colors.secondary_hover = color("#353342");
    colors.secondary_active = color("#403D4F");
    colors.secondary_foreground = color("#F0EFF4");
    colors.button_secondary = color("#2B2935");
    colors.button_secondary_hover = color("#353342");
    colors.button_secondary_active = color("#403D4F");
    colors.button_secondary_foreground = color("#F0EFF4");

    colors.accent = color("#25334B");
    colors.accent_foreground = color("#E6F0FF");

    colors.sidebar = color("#16151C");
    colors.sidebar_foreground = color("#F0EFF4");
    colors.sidebar_accent = color("#282633");
    colors.sidebar_accent_foreground = color("#FFFFFF");
    colors.sidebar_primary = color("#4A8CF5");
    colors.sidebar_primary_foreground = color("#12141C");
    colors.sidebar_border = color("#2C2A36");

    colors.title_bar = color("#141319");
    colors.title_bar_border = color("#2D2B37");
    colors.status_bar = color("#141319");
    colors.status_bar_border = color("#2D2B37");

    colors.tab_bar = color("#1E1D25");
    colors.tab_bar_segmented = color("#1E1D25");
    colors.tab = color("#1E1D25");
    colors.tab_foreground = color("#B6B3C4");
    colors.tab_active = color("#2F2D3A");
    colors.tab_active_foreground = color("#F0EFF4");

    colors.table = color("#24222B");
    colors.table_head = color("#1F1D26");
    colors.table_head_foreground = color("#B6B3C4");
    colors.table_foot = color("#1F1D26");
    colors.table_foot_foreground = color("#B6B3C4");
    colors.table_even = color("#211F28");
    colors.table_hover = color("#2A2C3B");
    colors.table_active = color("#24344E");
    colors.table_active_border = color("#4A8CF5");
    colors.table_row_border = color("#312F3D");

    colors.list = color("#24222B");
    colors.list_head = color("#1F1D26");
    colors.list_even = color("#211F28");
    colors.list_hover = color("#2A2C3B");
    colors.list_active = color("#24344E");
    colors.list_active_border = color("#4A8CF5");
    colors.list_highlight_foreground = color("#6CA4FA");

    colors.progress_bar = color("#4A8CF5");
    colors.slider_bar = color("#4A8CF5");
    colors.slider_thumb = color("#F0EFF4");
    colors.switch = color("#434052");
    colors.switch_thumb = color("#F0EFF4");
    colors.skeleton = color("#2B2936");
    colors.description_list_label = color("#1F1D26");
    colors.description_list_label_foreground = color("#B6B3C4");

    colors.success = color("#6ED3A3");
    colors.success_hover = color("#85DDB3");
    colors.success_active = color("#59C390");
    colors.success_foreground = color("#0D2017");
    colors.warning = color("#F2BE63");
    colors.warning_hover = color("#F6CB7D");
    colors.warning_active = color("#E3AC4C");
    colors.warning_foreground = color("#211706");
    colors.danger = color("#F48993");
    colors.danger_hover = color("#F7A1A9");
    colors.danger_active = color("#E7727D");
    colors.danger_foreground = color("#290B0E");
    colors.button_danger = color("#BA2F3E");
    colors.button_danger_hover = color("#C93A49");
    colors.button_danger_active = color("#A62634");
    colors.button_danger_foreground = color("#FFFFFF");
    colors.info = color("#82B8FA");
    colors.info_hover = color("#9AC7FC");
    colors.info_active = color("#6CA8F6");
    colors.info_foreground = color("#0E1A2B");

    colors.link = color("#6CA4FA");
    colors.link_hover = color("#88B7FC");
    colors.link_active = color("#5594F6");

    colors.scrollbar = color("#1B1A2100");
    colors.scrollbar_thumb = color("#F0EFF442");
    colors.scrollbar_thumb_hover = color("#4A8CF5AA");
    colors.drag_border = color("#4A8CF5");
    colors.drop_target = color("#4A8CF528");
    colors.overlay = color("#0B0A0F8C");

    colors.chart_1 = color("#4A8CF5");
    colors.chart_2 = color("#9AC2FC");
    colors.chart_3 = color("#B6B3C4");
    colors.chart_4 = color("#6ED3A3");
    colors.chart_5 = color("#7A8AA6");
    colors.chart_grid = color("#312F3D");

    let mut config = ThemeConfig::default();
    config.is_default = true;
    config.name = "Studio Wool Felt Dark".into();
    config.mode = ThemeMode::Dark;
    config.radius = Some(10);
    config.radius_lg = Some(14);
    config.shadow = Some(true);
    config.colors = colors;
    config
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(names: &[&str]) -> Vec<String> {
        names.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn selectable_system_fonts_deduplicates_sorts_and_filters_symbol_fonts() {
        let fonts = selectable_system_fonts(&list(&[
            "Segoe UI",
            "Microsoft YaHei UI",
            "Segoe MDL2 Assets",
            "Webdings",
            "Wingdings",
            ".SystemUIFont",
            "segoe ui",
            "Arial",
            " ",
            "Noto Sans SC",
            "Segoe UI Symbol",
        ]));
        assert!(fonts.contains(&"Arial".to_owned()));
        assert!(fonts.contains(&"Microsoft YaHei UI".to_owned()));
        assert!(fonts.contains(&"Noto Sans SC".to_owned()));
        assert!(fonts.contains(&"Segoe UI".to_owned()));
        assert!(
            !fonts
                .iter()
                .any(|f| f == "Segoe MDL2 Assets" || f == "Webdings" || f == ".SystemUIFont")
        );
        assert_eq!(fonts[0], "Arial");
    }

    #[test]
    fn resolve_ui_font_family_honors_installed_preference_and_falls_back_safely() {
        let installed = list(&["Microsoft YaHei UI", "Segoe UI", "Segoe UI Variable Text"]);
        assert_eq!(
            resolve_ui_font_family(Some("Microsoft YaHei UI"), &installed),
            SharedString::from("Microsoft YaHei UI")
        );
        #[cfg(windows)]
        assert_eq!(
            resolve_ui_font_family(None, &installed),
            SharedString::from("Segoe UI Variable Text")
        );
        #[cfg(windows)]
        assert_eq!(
            resolve_ui_font_family(Some("Missing Font"), &installed),
            SharedString::from("Segoe UI Variable Text")
        );
        #[cfg(windows)]
        assert_eq!(
            resolve_ui_font_family(None, &list(&["Microsoft YaHei UI", "Segoe UI"])),
            SharedString::from("Segoe UI")
        );
        assert_eq!(
            resolve_ui_font_family(Some("Custom Font"), &[]),
            SharedString::from("Custom Font")
        );
    }
}
