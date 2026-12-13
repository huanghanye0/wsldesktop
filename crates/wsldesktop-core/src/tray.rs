use crate::error::DomainResult;
use crate::settings::{LocalePreference, WslcContainerRef};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EffectiveLocale {
    ZhCn,
    #[default]
    En,
}

impl EffectiveLocale {
    pub fn resolve(preference: LocalePreference, languages: &[String]) -> Self {
        match preference {
            LocalePreference::ZhCn => Self::ZhCn,
            LocalePreference::En => Self::En,
            LocalePreference::FollowSystem => languages
                .first()
                .filter(|tag| tag.to_ascii_lowercase().starts_with("zh"))
                .map_or(Self::En, |_| Self::ZhCn),
        }
    }
    pub fn tag(self) -> &'static str {
        match self {
            Self::ZhCn => "zh-CN",
            Self::En => "en",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrayAction {
    ShowMainWindow,
    RequestQuit,
    Refresh,
    ShutdownWsl,
    OpenDistro(String),
    OpenContainer(WslcContainerRef),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrayEntry {
    label: String,
    action: TrayAction,
    disabled: bool,
}

impl TrayEntry {
    pub fn new(label: impl Into<String>, action: TrayAction) -> Self {
        Self {
            label: label.into(),
            action,
            disabled: false,
        }
    }
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
    pub fn label(&self) -> &str {
        &self.label
    }
    pub fn action(&self) -> &TrayAction {
        &self.action
    }
    pub fn is_disabled(&self) -> bool {
        self.disabled
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct TraySnapshot {
    pub locale: EffectiveLocale,
    pub active_tasks: usize,
    pub quit_blocked: bool,
    pub show_label: String,
    pub quit_label: String,
    pub tooltip: String,
    pub refresh_label: String,
    pub shutdown_label: String,
    pub wsl_label: String,
    pub wslc_label: String,
    pub shutdown_disabled: bool,
    pub wsl_entries: Vec<TrayEntry>,
    pub wslc_entries: Vec<TrayEntry>,
}

pub trait TraySink: Send + Sync {
    fn status_changed(&self, result: DomainResult<()>);
    fn action(&self, action: TrayAction);
}

pub trait TrayRegistration: Send {
    fn update(&self, snapshot: TraySnapshot) -> DomainResult<()>;
}
