use crate::support::{ServiceSetup, TestDir, install_coordinator, wait_until};
use gpui_kit::TestAppContext;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use wsldesktop_app::{
    features::wslc::{commands::WslcCommand, transfer_wslc_image},
    refresh::RefreshEpoch,
};
use wsldesktop_core::{
    error::{DomainError, DomainResult, ErrorKind},
    ports::{
        CancellationToken, WslcAction, WslcEnvironment, WslcGateway, WslcResource, WslcSession,
        WslcSnapshot,
    },
    task::{TaskKind, TaskState, TaskTarget},
    test_support::FakeWslcGateway,
    wslc::{ImageTransfer, TransferProgressSink},
};

#[gpui_kit::test]
fn image_transfer_requests_use_the_task_engine_and_forward_to_the_gateway(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let dir = TestDir::new();
    let gateway = Arc::new(FakeWslcGateway::default());
    let coordinator = install_coordinator(
        cx,
        &dir,
        ServiceSetup {
            wslc: gateway.clone(),
            ..Default::default()
        },
    );
    let transfer = ImageTransfer::Pull("redis:latest".into());
    let id = cx
        .update(|cx| transfer_wslc_image(&coordinator, "sandbox".into(), transfer.clone(), cx))
        .unwrap();
    let tasks = coordinator.read_with(cx, |c, _| c.stores().tasks().clone());
    wait_until(cx, "transfer succeeded", |cx| {
        tasks.read_with(cx, |s, _| {
            s.records()
                .iter()
                .any(|r| r.id == id && r.state == TaskState::Succeeded)
        })
    });
    assert_eq!(gateway.transfers().calls(), [("sandbox".into(), transfer)]);
    let record = tasks.read_with(cx, |s, _| {
        s.records().iter().find(|r| r.id == id).unwrap().clone()
    });
    assert_eq!(record.kind, TaskKind::WslcPull);
    assert_eq!(record.target, TaskTarget::WslcSession("sandbox".into()));
    assert!(gateway.actions().calls().is_empty());
}

struct TransferGateway {
    started: mpsc::Sender<(String, CancellationToken)>,
    release: AtomicBool,
    cancelled: AtomicUsize,
}

impl WslcGateway for TransferGateway {
    fn discover(&self) -> DomainResult<WslcSnapshot> {
        let mut snapshot = WslcSnapshot::new(WslcEnvironment::Ready);
        for name in ["sandbox", "other"] {
            let mut session = WslcSession::new(name);
            session.is_active = true;
            snapshot.sessions.push(session);
        }
        Ok(snapshot)
    }
    fn list_resources(&self, _: &str) -> DomainResult<Vec<WslcResource>> {
        Ok(Vec::new())
    }
    fn execute(&self, _: &WslcAction, _: &CancellationToken) -> DomainResult<()> {
        Ok(())
    }
    fn transfer_image(
        &self,
        _: &str,
        transfer: &ImageTransfer,
        cancellation: &CancellationToken,
        _: &dyn TransferProgressSink,
    ) -> DomainResult<()> {
        let ImageTransfer::Pull(image) = transfer else {
            unreachable!()
        };
        self.started
            .send((image.clone(), cancellation.clone()))
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !self.release.load(Ordering::Acquire) {
            if cancellation.is_cancelled() {
                self.cancelled.fetch_add(1, Ordering::AcqRel);
                return Err(DomainError::new(ErrorKind::Cancelled));
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        Ok(())
    }
}

struct TransferGuard(Arc<TransferGateway>);
impl Drop for TransferGuard {
    fn drop(&mut self) {
        self.0.release.store(true, Ordering::Release);
    }
}

#[gpui_kit::test]
fn image_transfers_queue_per_session_block_termination_and_forward_cancellation(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let dir = TestDir::new();
    let (sender, receiver) = mpsc::channel();
    let gateway = Arc::new(TransferGateway {
        started: sender,
        release: AtomicBool::new(false),
        cancelled: AtomicUsize::new(0),
    });
    let guard = TransferGuard(gateway.clone());
    let snapshot = gateway.discover().unwrap();
    let coordinator = install_coordinator(
        cx,
        &dir,
        ServiceSetup {
            wslc: gateway.clone(),
            ..Default::default()
        },
    );
    let stores = coordinator.read_with(cx, |c, _| c.stores().clone());
    stores.wslc().update(cx, |s, cx| {
        s.apply_snapshot(RefreshEpoch::new(1), Ok(snapshot.clone()), cx)
    });
    let ids: Vec<_> = cx.update(|cx| {
        ["one", "two", "three", "four"]
            .iter()
            .enumerate()
            .map(|(ix, image)| {
                transfer_wslc_image(
                    &coordinator,
                    if ix == 3 { "other" } else { "sandbox" }.into(),
                    ImageTransfer::Pull((*image).into()),
                    cx,
                )
                .unwrap()
            })
            .collect()
    });
    let started: Vec<_> = (0..3)
        .map(|_| receiver.recv_timeout(Duration::from_secs(3)).unwrap())
        .collect();
    assert!(!started.iter().any(|(image, _)| image == "three"));
    assert!(started.iter().any(|(image, _)| image == "four"));
    stores.tasks().read_with(cx, |s, _| {
        assert_eq!(
            s.records().iter().find(|r| r.id == ids[2]).unwrap().state,
            TaskState::Queued
        );
    });
    let error = coordinator.update(cx, |c, cx| {
        c.wslc_command(
            Some(snapshot.sessions[0].clone()),
            WslcCommand::TerminateSession,
            true,
            cx,
        )
        .unwrap_err()
    });
    assert!(matches!(error.kind(), ErrorKind::ResourceLocked { .. }));
    coordinator.update(cx, |c, cx| c.cancel(ids[0], cx).unwrap());
    wait_until(cx, "first transfer cancelled", |cx| {
        stores.tasks().read_with(cx, |s, _| {
            s.records().iter().find(|r| r.id == ids[0]).unwrap().state == TaskState::Cancelled
        })
    });
    assert!(
        started
            .iter()
            .find(|(image, _)| image == "one")
            .unwrap()
            .1
            .is_cancelled()
    );
    assert_eq!(gateway.cancelled.load(Ordering::Acquire), 1);
    assert_eq!(
        receiver.recv_timeout(Duration::from_secs(3)).unwrap().0,
        "three"
    );
    drop(guard);
    wait_until(cx, "all transfers done", |cx| {
        stores.tasks().read_with(cx, |s, _| {
            !s.records()
                .iter()
                .any(|r| matches!(r.state, TaskState::Running | TaskState::Queued))
        })
    });
}
