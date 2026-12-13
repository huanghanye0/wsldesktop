use std::time::Duration;

pub struct WslcForeground {
    visible: bool,
    focused: bool,
    in_view: bool,
    session: Option<String>,
    running_containers: bool,
}

impl WslcForeground {
    pub fn new(
        visible: bool,
        focused: bool,
        in_view: bool,
        session: Option<String>,
        running_containers: bool,
    ) -> Self {
        Self {
            visible,
            focused,
            in_view,
            session,
            running_containers,
        }
    }
    pub fn is_subscription_start_allowed(&self) -> bool {
        self.visible && self.focused && self.in_view && self.session.is_some()
    }
}

#[derive(Default)]
pub struct WslcSubscriptionPolicy {
    session: Option<String>,
    left_view_at: Option<Duration>,
    unfocused_at: Option<Duration>,
}

impl WslcSubscriptionPolicy {
    pub fn update(&mut self, foreground: &WslcForeground, now: Duration) -> Option<&str> {
        if foreground.in_view {
            self.left_view_at = None;
        } else {
            self.left_view_at.get_or_insert(now);
        }
        if foreground.focused {
            self.unfocused_at = None;
        } else {
            self.unfocused_at.get_or_insert(now);
        }
        if !foreground.visible || self.session != foreground.session {
            self.session = None;
        }
        if foreground.is_subscription_start_allowed() {
            self.session = foreground.session.clone();
        } else if self
            .left_view_at
            .is_some_and(|left| now.saturating_sub(left) >= Duration::from_secs(10))
            || (!foreground.running_containers
                && self.unfocused_at.is_some_and(|unfocused| {
                    now.saturating_sub(unfocused) >= Duration::from_secs(60)
                }))
        {
            self.session = None;
        }
        self.session.as_deref()
    }
}

#[derive(Default)]
pub struct ReconnectBackoff {
    attempts: u8,
}

impl ReconnectBackoff {
    pub fn failed(&mut self) -> Duration {
        let seconds = (1u64 << self.attempts).min(30);
        self.attempts = (self.attempts + 1).min(5);
        Duration::from_secs(seconds)
    }
    pub fn reset(&mut self) {
        self.attempts = 0;
    }
}
