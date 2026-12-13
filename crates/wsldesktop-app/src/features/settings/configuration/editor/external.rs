use super::{ConfigEditor, ConfigTarget};
use crate::{
    io::{catch_domain, run_in, run_in_domain},
    services::AppServices,
};
use gpui_kit::{Context, Window};
use wsldesktop_core::error::{DomainError, ErrorKind};

impl ConfigEditor {
    pub(super) fn external_disabled(&self) -> bool {
        self.readonly()
            || matches!(self.target, ConfigTarget::Host(_))
                && self
                    .model
                    .as_ref()
                    .is_none_or(|model| model.baseline().bytes().is_none())
    }

    pub(super) fn open_external(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.external_disabled() {
            return;
        }
        let services = cx.global::<AppServices>();
        let host = services.host().clone();
        let directory = services.data_dir().path().join("config-edit-copies");
        let target = self.target.clone();
        let source = self.model.as_ref().unwrap().source().to_owned();
        self.confirming = true;
        self.operation = Some(run_in(
            window,
            cx,
            move || {
                let path = catch_domain(|| match &target {
                    ConfigTarget::Host(_) => Ok(None),
                    ConfigTarget::Distro(_) => {
                        host.create_guest_config_copy(&directory, &source).map(Some)
                    }
                });
                let result = path.as_ref().map_err(Clone::clone).and_then(|path| {
                    catch_domain(|| match (&target, path) {
                        (ConfigTarget::Host(kind), _) => host.open_host_config(*kind),
                        (_, Some(path)) => host.open_config_copy(path),
                        _ => Err(DomainError::new(ErrorKind::UnsupportedCapability)),
                    })
                });
                (path.ok().flatten(), result)
            },
            |this, (path, result), _, cx| {
                this.confirming = false;
                if path.is_some() {
                    this.external_copy = path;
                }
                this.error = result.err();
                cx.notify();
            },
        ));
        cx.notify();
    }

    pub(super) fn load_external_copy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = (!self.readonly())
            .then(|| self.external_copy.clone())
            .flatten()
        else {
            return;
        };
        let host = cx.global::<AppServices>().host().clone();
        self.confirming = true;
        self.operation = Some(run_in_domain(
            window,
            cx,
            move || {
                host.load_guest_config_copy(&path)
                    .map(|snapshot| snapshot.document().source_text().to_owned())
            },
            |this, result, window, cx| {
                this.confirming = false;
                match result {
                    Ok(source) if !this.identity_changed => {
                        this.request_backup_source(source, window, cx)
                    }
                    Err(error) => this.error = Some(error),
                    _ => {}
                }
                cx.notify();
            },
        ));
        cx.notify();
    }
}
