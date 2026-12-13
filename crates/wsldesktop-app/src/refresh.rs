use wsldesktop_core::error::{DomainError, DomainResult};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct RefreshEpoch(u64);

impl RefreshEpoch {
    pub const fn new(value: u64) -> Self {
        Self(value)
    }
    pub const fn value(self) -> u64 {
        self.0
    }
}

pub(crate) struct RefreshState<T> {
    snapshot: T,
    error: Option<DomainError>,
    issued: RefreshEpoch,
    applied: RefreshEpoch,
    in_flight: Option<RefreshEpoch>,
    pending: bool,
}

impl<T: Default + PartialEq> Default for RefreshState<T> {
    fn default() -> Self {
        Self {
            snapshot: T::default(),
            error: None,
            issued: RefreshEpoch::default(),
            applied: RefreshEpoch::default(),
            in_flight: None,
            pending: false,
        }
    }
}

impl<T: Default + PartialEq> RefreshState<T> {
    pub(crate) fn invalidate(&mut self) {
        self.snapshot = T::default();
        self.error = None;
        self.in_flight = None;
        self.pending = false;
    }
}

impl<T: PartialEq> RefreshState<T> {
    pub fn has_snapshot(&self) -> bool {
        self.applied.value() != 0
    }
    pub fn is_in_flight(&self) -> bool {
        self.in_flight.is_some()
    }
    pub fn snapshot(&self) -> &T {
        &self.snapshot
    }
    pub fn error(&self) -> Option<&DomainError> {
        self.error.as_ref()
    }

    pub fn request(&mut self) -> Option<RefreshEpoch> {
        if self.in_flight.is_some() {
            self.pending = true;
            return None;
        }
        self.issued = RefreshEpoch(
            self.issued
                .0
                .checked_add(1)
                .expect("refresh epochs exhausted"),
        );
        self.in_flight = Some(self.issued);
        Some(self.issued)
    }
    pub(crate) fn supersede(&mut self) -> RefreshEpoch {
        self.in_flight = None;
        self.pending = false;
        self.request().unwrap()
    }
    pub(crate) fn request_fresh(&mut self) -> Option<RefreshEpoch> {
        if self.in_flight.is_none() {
            return self.request();
        }
        self.issued = RefreshEpoch(
            self.issued
                .0
                .checked_add(1)
                .expect("refresh epochs exhausted"),
        );
        self.pending = true;
        None
    }

    pub fn complete(&mut self, epoch: RefreshEpoch) -> bool {
        if self.in_flight != Some(epoch) {
            return false;
        }
        self.in_flight = None;
        std::mem::take(&mut self.pending)
    }

    pub fn apply(&mut self, epoch: RefreshEpoch, result: DomainResult<T>) -> bool {
        if epoch <= self.applied || epoch < self.issued {
            return false;
        }
        self.applied = epoch;
        self.issued = self.issued.max(epoch);
        match result {
            Ok(snapshot) => {
                let changed = self.snapshot != snapshot || self.error.is_some();
                self.snapshot = snapshot;
                self.error = None;
                changed
            }
            Err(error) => {
                let changed = self.error.as_ref() != Some(&error);
                self.error = Some(error);
                changed
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::RefreshState;

    #[test]
    fn fresh_requests_coalesce_behind_an_inflight_query_and_reject_its_old_result() {
        let mut state = RefreshState::<i32>::default();
        let initial = state.request().unwrap();
        assert!(state.apply(initial, Ok(10)));
        assert!(!state.complete(initial));
        let old = state.request().unwrap();
        assert!(state.request_fresh().is_none());
        assert!(state.request_fresh().is_none());
        assert!(state.is_in_flight());
        assert!(!state.apply(old, Ok(20)));
        assert_eq!(*state.snapshot(), 10);
        assert!(state.complete(old));
        assert!(!state.complete(old));
        let fresh = state.request().unwrap();
        assert!(fresh > old);
        assert!(state.apply(fresh, Ok(30)));
        assert!(!state.complete(fresh));
        assert_eq!(*state.snapshot(), 30);
    }
}
