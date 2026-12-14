#![forbid(unsafe_code)]

pub mod command;
pub mod error;
pub mod i18n;
pub mod primitives;
pub mod table;
pub mod task;
pub mod theme;

rust_i18n::i18n!("locales", fallback = "en");

#[macro_export]
macro_rules! tr {
    ($key:expr, locale = $locale:expr $(, $name:ident = $value:expr)* $(,)?) => {
        $crate::i18n::translate(&$key, $locale, &[$(stringify!($name)),*], &[$(&$value),*])
    };
    ($key:expr $(, $name:ident = $value:expr)* $(,)?) => {
        $crate::i18n::translate(&$key, &$crate::i18n::locale(), &[$(stringify!($name)),*], &[$(&$value),*])
    };
}

#[macro_export]
macro_rules! tr_count {
    ($key:expr, $count:expr, locale = $locale:expr) => {
        $crate::i18n::translate_count($key, $count as u64, $locale)
    };
    ($key:expr, $count:expr) => {
        $crate::i18n::translate_count($key, $count as u64, &$crate::i18n::locale())
    };
}

#[cfg(test)]
mod tests {
    #[test]
    fn gpui_kit_test_support_is_linked() {
        let _ = std::any::type_name::<gpui_kit::TestAppContext>();
    }
}
