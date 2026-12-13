mod backups;
mod conflict;
mod editor;
mod effects;
mod fields;
mod operation;
mod restart;
mod session_restart;

pub(crate) use editor::{ConfigEditor, ConfigSaved, ConfigTarget};
pub(crate) use restart::ConfigRestartScope;

#[derive(Clone)]
pub(crate) enum ConfigApproval {
    WslcSource(wsldesktop_core::configuration::ConfigSourceApproval),
    DefaultUser(Box<wsldesktop_core::configuration::DefaultUserApproval>),
}

pub(super) fn backups_dir(cx: &gpui_kit::App) -> std::path::PathBuf {
    cx.global::<crate::services::AppServices>()
        .data_dir()
        .path()
        .join("config-backups")
}

pub(super) fn diff_frame(
    id: &'static str,
    diff: Option<&gpui_kit::Entity<gpui_kit::component::diff::DiffState>>,
    height: gpui_kit::Rems,
    cx: &gpui_kit::App,
) -> impl gpui_kit::IntoElement + gpui_kit::ParentElement + gpui_kit::Styled {
    use gpui_kit::{
        InteractiveElement, ParentElement, Styled, TestSupportExt,
        component::{ActiveTheme, diff::Diff},
        div,
    };
    div()
        .id(id)
        .test_support()
        .border_1()
        .border_color(cx.theme().border)
        .rounded(cx.theme().radius)
        .children(diff.map(|diff| Diff::new(diff).w_full().h(height)))
}
