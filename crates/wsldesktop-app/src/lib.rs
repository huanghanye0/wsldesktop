#![forbid(unsafe_code)]

pub mod coordinator;
pub mod desktop;
mod events;
pub mod features;
pub(crate) mod io;
pub mod navigation;
pub mod refresh;
pub mod services;
pub mod shell;
pub use shell::MainWindowView;

use gpui_kit as _;
use wsldesktop_adapters as _;
use wsldesktop_core as _;
use wsldesktop_ui as _;

pub fn app_name() -> &'static str {
    "WSLDesktop"
}

pub(crate) fn contains_ignore_case(haystack: &str, needle_lower: &str) -> bool {
    if needle_lower.is_empty() {
        return true;
    }
    if needle_lower.is_ascii() {
        let needle = needle_lower.as_bytes();
        let haystack = haystack.as_bytes();
        if needle.len() > haystack.len() {
            return false;
        }
        return haystack
            .windows(needle.len())
            .any(|window| window.eq_ignore_ascii_case(needle));
    }
    haystack.to_lowercase().contains(needle_lower)
}

pub fn app_logo() -> std::sync::Arc<gpui_kit::Image> {
    static LOGO: std::sync::LazyLock<std::sync::Arc<gpui_kit::Image>> =
        std::sync::LazyLock::new(|| {
            std::sync::Arc::new(gpui_kit::Image::from_bytes(
                gpui_kit::ImageFormat::Svg,
                include_bytes!("../assets/app-icon.svg").to_vec(),
            ))
        });
    std::sync::Arc::clone(&LOGO)
}

#[cfg(test)]
mod tests {
    use super::{app_logo, app_name, contains_ignore_case};

    #[test]
    fn app_crate_links_workspace_and_test_support() {
        assert_eq!(app_name(), "WSLDesktop");
        let logo = app_logo();
        assert_eq!(logo.format(), gpui_kit::ImageFormat::Svg);
        assert!(!logo.bytes().is_empty());
        let _ = std::any::type_name::<gpui_kit::TestAppContext>();
    }

    #[test]
    fn contains_ignore_case_handles_ascii_and_unicode() {
        assert!(contains_ignore_case("Ubuntu-24.04", ""));
        assert!(contains_ignore_case("Ubuntu-24.04", "ubuntu"));
        assert!(contains_ignore_case("ghcr.io/Org/App", "org/app"));
        assert!(!contains_ignore_case("abc", "abcd"));
        assert!(contains_ignore_case("测试环境-Alpha", "测试环境"));
        assert!(contains_ignore_case("Übung", "übung"));
    }
}
