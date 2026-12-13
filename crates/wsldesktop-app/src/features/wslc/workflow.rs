use crate::{coordinator::AppCoordinator, features::tasks::worker::TaskJob, services::AppServices};
use gpui_kit::{App, Entity};
use wsldesktop_core::{
    error::DomainResult,
    resource_lock::ResourceLock,
    task::{TaskId, TaskKind, TaskTarget},
    task_engine::TaskRequest,
    wslc::ImageTransfer,
};

pub fn transfer_wslc_image(
    coordinator: &Entity<AppCoordinator>,
    session: String,
    transfer: ImageTransfer,
    cx: &mut App,
) -> DomainResult<TaskId> {
    let kind = match &transfer {
        ImageTransfer::Pull(_) => TaskKind::WslcPull,
        ImageTransfer::Push(_) => TaskKind::WslcPush,
        ImageTransfer::Load(_) => TaskKind::WslcLoad,
        ImageTransfer::Save { .. } => TaskKind::WslcSave,
    };
    let request = TaskRequest::new(kind, TaskTarget::WslcSession(session.clone()))
        .with_locks([ResourceLock::WslcSessionShared(session.clone())]);
    let gateway = cx.global::<AppServices>().wslc().clone();
    let job = TaskJob::new(move |reporter| {
        gateway.transfer_image(&session, &transfer, reporter.cancellation(), &reporter)?;
        if let ImageTransfer::Save { destination, .. } = transfer {
            reporter.outcome(wsldesktop_core::task::TaskOutcome::Export {
                archive: destination,
            })?;
        }
        Ok(())
    });
    coordinator.update(cx, |coordinator, cx| coordinator.submit(request, job, cx))
}
