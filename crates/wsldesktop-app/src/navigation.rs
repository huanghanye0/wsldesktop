use crate::events::StoreEvent;
use gpui_kit::{Context, EventEmitter};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Route {
    #[default]
    Overview,
    Wsl,
    Wslc,
    Tasks,
    Settings,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WslcPage {
    #[default]
    Containers,
    Images,
    Volumes,
    Networks,
    Registries,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct NavigationSnapshot {
    pub route: Route,
    pub wslc_page: WslcPage,
    pub distro: Option<String>,
    pub session: Option<String>,
    pub container: Option<String>,
    pub search: String,
    pub sort_descending: bool,
}

#[derive(Default)]
pub struct NavigationStore {
    snapshot: NavigationSnapshot,
}
impl EventEmitter<StoreEvent> for NavigationStore {}

impl NavigationStore {
    pub fn snapshot(&self) -> &NavigationSnapshot {
        &self.snapshot
    }
    pub fn route(&self) -> Route {
        self.snapshot.route
    }
    pub fn set_route(&mut self, route: Route, cx: &mut Context<Self>) {
        let mut snapshot = self.snapshot.clone();
        snapshot.route = route;
        self.set_snapshot(snapshot, cx);
    }
    pub fn set_snapshot(&mut self, snapshot: NavigationSnapshot, cx: &mut Context<Self>) {
        if self.snapshot == snapshot {
            return;
        }
        self.snapshot = snapshot;
        cx.notify();
        cx.emit(StoreEvent::NavigationChanged(self.snapshot.clone()));
    }
}
