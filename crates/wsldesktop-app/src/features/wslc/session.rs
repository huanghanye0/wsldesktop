use gpui_kit::{SharedString, component::select::SelectItem};
use wsldesktop_core::ports::WslcSession;
use wsldesktop_ui::tr;

#[derive(Clone)]
pub(crate) struct SessionChoice {
    value: SharedString,
    title: SharedString,
    unavailable: bool,
}

impl SessionChoice {
    pub(crate) fn new(session: &WslcSession) -> Self {
        let title = if session.is_accessible {
            session.id.clone()
        } else {
            tr!("wslc.session_inaccessible", name = session.id)
        };
        Self {
            value: session.id.clone().into(),
            title: title.into(),
            unavailable: !session.is_accessible,
        }
    }
}

impl SelectItem for SessionChoice {
    type Value = SharedString;
    fn title(&self) -> SharedString {
        self.title.clone()
    }
    fn value(&self) -> &SharedString {
        &self.value
    }
    fn disabled(&self) -> bool {
        self.unavailable
    }
}
