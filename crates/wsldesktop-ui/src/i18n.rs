use gpui_kit::component as gpui_component;
use std::sync::Once;

pub fn init() {
    static INIT: Once = Once::new();
    INIT.call_once(|| rust_i18n::extend!(gpui_component));
}

pub fn locale() -> String {
    rust_i18n::locale().to_string()
}

pub fn translate(
    key: &str,
    locale: &str,
    names: &[&str],
    values: &[&dyn std::fmt::Display],
) -> String {
    let values: Vec<_> = values.iter().map(|value| value.to_string()).collect();
    rust_i18n::replace_patterns(&crate::_rust_i18n_translate(locale, key), names, &values)
}

pub fn translate_count(key: &str, count: u64, locale: &str) -> String {
    let suffix = if count == 1 { "one" } else { "other" };
    crate::tr!(format!("{key}.{suffix}"), locale = locale, count = count).to_string()
}
