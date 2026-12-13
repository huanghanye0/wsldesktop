use super::{RunRequested, check_box, form_grid, input_field, invalid_field, open_centered_dialog};
use crate::{coordinator::AppCoordinator, shell::DirtyDraft};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Div, ElementId, Entity, SharedString, Subscription,
    TestSupportExt, Window,
    assets::IconName,
    component::{
        ActiveTheme, Disableable, IndexPath, Selectable, Sizable, StyledExt, WindowExt,
        button::{Button, ButtonVariants},
        form::Field,
        h_flex,
        input::{Input, InputState, Textarea, TextareaState},
        scroll::ScrollableElement,
        select::{SearchableVec, Select, SelectEvent, SelectItem, SelectState},
        v_flex,
    },
    div,
    prelude::*,
};
use std::{collections::BTreeMap, net::IpAddr, path::PathBuf};
use wsldesktop_core::{
    error::{DomainError, DomainResult, ErrorKind, ValidationCode},
    ports::{FilePickerRequest, WslcSession},
    wslc::run::{
        ContainerMount, MountSource, PortMapping, PortProtocol, RestartPolicy, RunContainerOptions,
        RunMode, parse_command,
    },
};
use wsldesktop_ui::{
    primitives::{
        StatusTone, cancel_dialog_button, dialog_actions, disclosure_button, error_text,
        form_section, muted_xs, render_status_banner,
    },
    tr,
};

const ADVANCED_FIELDS: [(&str, &str); 7] = [
    ("command", "wslc_run.command"),
    ("entrypoint", "wslc_run.entrypoint"),
    ("workdir", "wslc_run.workdir"),
    ("user", "wslc_run.user"),
    ("network", "wslc_run.network"),
    ("cpus", "wslc_run.cpus"),
    ("memory", "wslc_run.memory"),
];

#[derive(Clone)]
struct Choice<T: Clone + PartialEq> {
    value: T,
    title: SharedString,
}
impl<T: Clone + PartialEq> SelectItem for Choice<T> {
    type Value = T;
    fn value(&self) -> &T {
        &self.value
    }
    fn title(&self) -> SharedString {
        self.title.clone()
    }
}

struct PortRow {
    id: u64,
    ip: Entity<InputState>,
    host: Entity<InputState>,
    container: Entity<InputState>,
    protocol: PortProtocol,
    selector: Entity<SelectState<SearchableVec<Choice<PortProtocol>>>>,
}
struct MountRow {
    id: u64,
    source: Entity<InputState>,
    target: Entity<InputState>,
    named: bool,
    readonly: bool,
    selector: Entity<SelectState<SearchableVec<Choice<bool>>>>,
}
struct PairRow {
    id: u64,
    key: Entity<InputState>,
    value: Entity<InputState>,
}

#[derive(Default)]
struct RunRows {
    ports: Vec<PortRow>,
    mounts: Vec<MountRow>,
    environment: Vec<PairRow>,
    labels: Vec<PairRow>,
    next_id: u64,
}

impl RunRows {
    fn alloc_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }
}

pub(crate) fn open_run_dialog(
    coordinator: Entity<AppCoordinator>,
    request: RunRequested,
    draft: DirtyDraft,
    window: &mut Window,
    cx: &mut App,
) {
    let view = cx.new(|cx| RunDialog::new(coordinator, request, draft, window, cx));
    let width = window.rem_size() * 44.;
    open_centered_dialog(
        view,
        (|_| tr!("wslc_run.title"), width),
        |v| v.picking,
        RunDialog::confirm,
        window,
        cx,
    );
}

struct RunDialog {
    coordinator: Entity<AppCoordinator>,
    session: WslcSession,
    draft: DirtyDraft,
    fields: BTreeMap<&'static str, Entity<InputState>>,
    rows: RunRows,
    restart: RestartPolicy,
    mode: RunMode,
    remove: bool,
    restart_selector: Entity<SelectState<SearchableVec<Choice<RestartPolicy>>>>,
    mode_selector: Entity<SelectState<SearchableVec<Choice<RunMode>>>>,
    paste: Entity<TextareaState>,
    show_paste: bool,
    advanced: bool,
    picking: bool,
    original: Vec<String>,
    error: Option<DomainError>,
    subscriptions: Vec<Subscription>,
}

impl RunDialog {
    fn new(
        coordinator: Entity<AppCoordinator>,
        request: RunRequested,
        draft: DirtyDraft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let options = request.options;
        let fields: BTreeMap<_, _> = [
            ("image", options.image),
            ("name", options.name),
            ("command", command_text(&options.command)),
            ("entrypoint", options.entrypoint),
            ("workdir", options.working_directory),
            ("user", options.user),
            ("network", options.network),
            (
                "cpus",
                options
                    .cpu_millis
                    .map_or(String::new(), |v| format!("{}.{:03}", v / 1000, v % 1000)),
            ),
            (
                "memory",
                options
                    .memory_bytes
                    .map_or(String::new(), |v| (v / 1024 / 1024).to_string()),
            ),
        ]
        .into_iter()
        .map(|(k, v)| (k, input(&v, window, cx)))
        .collect();
        let restart_selector = selector(restart_choices(), options.restart, window, cx);
        let mode_selector = selector(mode_choices(), options.mode, window, cx);
        let paste = cx.new(|cx| TextareaState::new(window, cx).auto_grow(3, 6));
        let mut this = Self {
            coordinator,
            session: request.session,
            draft,
            fields,
            rows: RunRows::default(),
            restart: options.restart,
            mode: options.mode,
            remove: options.remove_after_exit,
            restart_selector,
            mode_selector,
            paste,
            show_paste: false,
            advanced: false,
            picking: false,
            original: Vec::new(),
            error: None,
            subscriptions: Vec::new(),
        };
        this.subscriptions.extend(
            this.fields
                .values()
                .map(|s| cx.observe(s, |t, _, cx| t.changed(cx))),
        );
        for port in options.ports {
            this.add_port(Some(port), window, cx);
        }
        for mount in options.mounts {
            this.add_mount(Some(mount), window, cx);
        }
        for (k, v) in options.environment {
            let row = this.pair(&k, &v, window, cx);
            this.rows.environment.push(row);
        }
        for (k, v) in options.labels {
            let row = this.pair(&k, &v, window, cx);
            this.rows.labels.push(row);
        }
        this.original = this.values(cx);
        let settings = this.coordinator.read(cx).stores().settings().clone();
        this.subscriptions.extend([
            cx.observe(&this.paste, |t, _, cx| t.changed(cx)),
            cx.subscribe(&this.restart_selector, |t, _, e, cx| {
                if let SelectEvent::Confirm(Some(v)) = e {
                    t.restart = *v;
                    t.changed(cx);
                }
            }),
            cx.subscribe(&this.mode_selector, |t, _, e, cx| {
                if let SelectEvent::Confirm(Some(v)) = e {
                    t.mode = *v;
                    t.changed(cx);
                }
            }),
            cx.observe_in(&settings, window, |t, _, win, cx| {
                refresh_selector(&t.restart_selector, restart_choices(), &t.restart, win, cx);
                refresh_selector(&t.mode_selector, mode_choices(), &t.mode, win, cx);
                for r in &t.rows.mounts {
                    refresh_selector(&r.selector, mount_choices(), &r.named, win, cx);
                }
                cx.notify();
            }),
        ]);
        cx.defer_in(window, |t, win, cx| {
            t.fields["image"].update(cx, |s, cx| s.focus(win, cx))
        });
        this
    }

    fn observe_inputs(&mut self, states: &[&Entity<InputState>], cx: &mut Context<Self>) {
        self.subscriptions.extend(
            states
                .iter()
                .map(|&s| cx.observe(s, |t, _, cx| t.changed(cx))),
        );
    }

    fn values(&self, cx: &App) -> Vec<String> {
        let mut out: Vec<_> = self.fields.values().map(|s| input_val(s, cx)).collect();
        out.push(if self.show_paste {
            self.paste.read(cx).value().to_string()
        } else {
            String::new()
        });
        out.push(format!(
            "{:?}/{:?}/{}",
            self.restart, self.mode, self.remove
        ));
        out.extend(self.rows.ports.iter().flat_map(|r| {
            [
                input_val(&r.ip, cx),
                input_val(&r.host, cx),
                input_val(&r.container, cx),
                format!("{:?}", r.protocol),
            ]
        }));
        out.extend(self.rows.mounts.iter().flat_map(|r| {
            [
                input_val(&r.source, cx),
                input_val(&r.target, cx),
                format!("{}/{}", r.named, r.readonly),
            ]
        }));
        out.extend(
            self.rows
                .environment
                .iter()
                .chain(&self.rows.labels)
                .flat_map(|r| [input_val(&r.key, cx), input_val(&r.value, cx)]),
        );
        out
    }
    fn changed(&mut self, cx: &mut Context<Self>) {
        self.draft.set_dirty(self.values(cx) != self.original);
        self.error = None;
        cx.notify();
    }
    fn pair(
        &mut self,
        key: &str,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> PairRow {
        let row = PairRow {
            id: self.rows.alloc_id(),
            key: input(key, window, cx),
            value: input(value, window, cx),
        };
        self.observe_inputs(&[&row.key, &row.value], cx);
        row
    }
    fn add_port(&mut self, port: Option<PortMapping>, window: &mut Window, cx: &mut Context<Self>) {
        let port = port.unwrap_or_else(|| PortMapping::new(8080, 80));
        let id = self.rows.alloc_id();
        let row = PortRow {
            id,
            ip: input(
                &port.host_ip.map_or(String::new(), |ip| ip.to_string()),
                window,
                cx,
            ),
            host: input(&port.host_port.to_string(), window, cx),
            container: input(&port.container_port.to_string(), window, cx),
            protocol: port.protocol,
            selector: selector(protocol_choices(), port.protocol, window, cx),
        };
        self.observe_inputs(&[&row.ip, &row.host, &row.container], cx);
        self.subscriptions
            .push(cx.subscribe(&row.selector, move |t, _, e, cx| {
                if let SelectEvent::Confirm(Some(v)) = e
                    && let Some(r) = t.rows.ports.iter_mut().find(|r| r.id == id)
                {
                    r.protocol = *v;
                    t.changed(cx);
                }
            }));
        self.rows.ports.push(row);
    }
    fn add_mount(
        &mut self,
        mount: Option<ContainerMount>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mount = mount.unwrap_or_else(|| {
            ContainerMount::new(MountSource::HostDirectory(PathBuf::new()), "/data")
        });
        let id = self.rows.alloc_id();
        let (source, named) = match mount.source {
            MountSource::HostDirectory(path) => (path.display().to_string(), false),
            MountSource::NamedVolume(name) => (name, true),
        };
        let row = MountRow {
            id,
            source: input(&source, window, cx),
            target: input(&mount.target, window, cx),
            named,
            readonly: mount.readonly,
            selector: selector(mount_choices(), named, window, cx),
        };
        self.observe_inputs(&[&row.source, &row.target], cx);
        self.subscriptions
            .push(cx.subscribe(&row.selector, move |t, _, e, cx| {
                if let SelectEvent::Confirm(Some(v)) = e
                    && let Some(r) = t.rows.mounts.iter_mut().find(|r| r.id == id)
                {
                    r.named = *v;
                    t.changed(cx);
                }
            }));
        self.rows.mounts.push(row);
    }

    fn options(&self, cx: &App) -> DomainResult<RunContainerOptions> {
        let val = |k: &str| input_val(&self.fields[k], cx);
        let default_registry = self
            .coordinator
            .read(cx)
            .stores()
            .settings()
            .read(cx)
            .preferences()
            .default_image_registry
            .clone();
        let image = wsldesktop_core::wslc::resources::apply_default_image_registry(
            val("image").trim(),
            default_registry.as_deref(),
        );
        let mut options = RunContainerOptions::new(image);
        options.name = val("name").trim().into();
        options.restart = self.restart;
        options.mode = self.mode;
        options.remove_after_exit = self.remove;
        options.command = parse_command(&val("command"))?;
        options.entrypoint = val("entrypoint");
        options.working_directory = val("workdir");
        options.user = val("user");
        options.network = val("network");
        options.cpu_millis = parse_cpu_millis(&val("cpus"))?;
        options.memory_bytes = parse_memory_bytes(&val("memory"))?;
        for r in &self.rows.ports {
            let mut port = PortMapping::new(
                r.host
                    .read(cx)
                    .value()
                    .parse()
                    .map_err(|_| invalid("ports"))?,
                r.container
                    .read(cx)
                    .value()
                    .parse()
                    .map_err(|_| invalid("ports"))?,
            );
            let ip = r.ip.read(cx).value();
            if !ip.trim().is_empty() {
                port.host_ip = Some(ip.trim().parse::<IpAddr>().map_err(|_| invalid("ports"))?);
            }
            port.protocol = r.protocol;
            options.ports.push(port);
        }
        for r in &self.rows.mounts {
            let src = input_val(&r.source, cx);
            let source = if r.named {
                MountSource::NamedVolume(src)
            } else {
                MountSource::HostDirectory(src.into())
            };
            let mut mount = ContainerMount::new(source, r.target.read(cx).value());
            mount.readonly = r.readonly;
            options.mounts.push(mount);
        }
        options.environment = pairs(&self.rows.environment, "environment", cx)?;
        options.labels = pairs(&self.rows.labels, "labels", cx)?;
        options.validate()?;
        Ok(options)
    }

    fn import_environment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let result = pairs(&self.rows.environment, "environment", cx).and_then(|env| {
            let mut options = RunContainerOptions::new("placeholder");
            options.environment = env;
            options.import_environment(&self.paste.read(cx).value())?;
            Ok(options.environment)
        });
        match result {
            Ok(env) => {
                for (k, v) in env {
                    if let Some(r) = self
                        .rows
                        .environment
                        .iter()
                        .find(|r| r.key.read(cx).value().as_ref() == k)
                    {
                        r.value.update(cx, |s, cx| s.set_value(v, window, cx));
                    } else {
                        let row = self.pair(&k, &v, window, cx);
                        self.rows.environment.push(row);
                    }
                }
                self.show_paste = false;
                self.changed(cx);
            }
            Err(error) => {
                self.error = Some(error);
                cx.notify();
            }
        }
    }

    fn pick_folder(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.rows.mounts.iter().find(|r| r.id == id) else {
            return;
        };
        let path = PathBuf::from(input_val(&row.source, cx));
        let directory = if path.is_absolute() {
            path
        } else {
            std::env::current_dir().unwrap_or_else(|_| PathBuf::from("C:\\"))
        };
        let request = FilePickerRequest::Folder {
            title: tr!("wslc_run.pick_folder"),
            directory,
        };
        self.picking = true;
        self.draft.set_saving(true);
        cx.notify();
        crate::io::pick_file_in(request, window, cx, move |this, res, win, cx| {
            this.picking = false;
            this.draft.set_saving(false);
            match res {
                Ok(Some(path)) => {
                    if let Some(r) = this.rows.mounts.iter().find(|r| r.id == id) {
                        r.source
                            .update(cx, |s, cx| s.set_value(path.display().to_string(), win, cx));
                    }
                    this.changed(cx);
                }
                Ok(None) => cx.notify(),
                Err(error) => {
                    this.error = Some(error);
                    cx.notify();
                }
            }
        })
        .detach();
    }

    fn advanced_configured_count(&self, cx: &App) -> usize {
        let fields = ADVANCED_FIELDS
            .iter()
            .filter(|(k, _)| !self.fields[k].read(cx).value().trim().is_empty())
            .count();
        let labels = self
            .rows
            .labels
            .iter()
            .filter(|r| {
                !r.key.read(cx).value().trim().is_empty()
                    || !r.value.read(cx).value().trim().is_empty()
            })
            .count();
        fields + usize::from(self.remove) + labels
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.picking {
            return;
        }
        let result = self.options(cx).and_then(|options| {
            self.coordinator.update(cx, |c, cx| {
                c.run_wslc_container(self.session.clone(), options, cx)
            })
        });
        match result {
            Ok(_) => {
                self.draft.set_dirty(false);
                window.close_dialog(cx);
            }
            Err(error) => {
                if let ErrorKind::ValidationFailed { field, code } = error.kind()
                    && (matches!(
                        field.as_str(),
                        "limits" | "labels" | "command" | "working_directory"
                    ) || (field.as_str() == "restart"
                        && *code == ValidationCode::IncompatibleOptions))
                {
                    self.advanced = true;
                }
                self.error = Some(error);
                cx.notify();
            }
        }
    }

    fn inp(
        &self,
        id: impl Into<ElementId>,
        state: &Entity<InputState>,
        label: &'static str,
    ) -> Field {
        input_field(id, state, label, self.picking)
    }

    fn sel<T: Clone + PartialEq + 'static>(
        &self,
        id: impl Into<ElementId>,
        state: &Entity<SelectState<SearchableVec<Choice<T>>>>,
        label: &'static str,
    ) -> Field {
        Field::new().label(tr!(label)).child(
            Select::new(state)
                .id(id)
                .accessibility_label(tr!(label))
                .small()
                .disabled(self.picking),
        )
    }

    fn field(&self, key: &'static str, label: &'static str) -> Field {
        self.inp(format!("wslc-run-{key}"), &self.fields[key], label)
    }

    fn add_btn(
        &self,
        id: &'static str,
        label: &'static str,
        icon: Option<IconName>,
        on_add: fn(&mut Self, &mut Window, &mut Context<Self>),
        cx: &mut Context<Self>,
    ) -> Button {
        let mut btn = Button::new(id)
            .outline()
            .small()
            .label(tr!(label))
            .disabled(self.picking)
            .on_click(cx.listener(move |this, _, window, cx| {
                on_add(this, window, cx);
                this.changed(cx);
            }));
        if let Some(icon) = icon {
            btn = btn.icon(icon);
        }
        btn
    }

    fn rm_btn(
        &self,
        id: String,
        on_remove: impl Fn(&mut Self) + 'static,
        cx: &mut Context<Self>,
    ) -> Button {
        Button::new(id)
            .ghost()
            .small()
            .label(tr!("wslc_run.remove_row"))
            .disabled(self.picking)
            .on_click(cx.listener(move |this, _, _, cx| {
                on_remove(this);
                this.changed(cx);
            }))
    }

    fn pairs_view(&self, env: bool, cx: &mut Context<Self>) -> AnyElement {
        let rows = if env {
            &self.rows.environment
        } else {
            &self.rows.labels
        };
        v_flex()
            .gap_2()
            .children(rows.iter().map(|r| {
                let id = r.id;
                h_flex()
                    .gap_2()
                    .items_end()
                    .child(
                        form_grid(
                            2,
                            [
                                self.inp(format!("wslc-run-key-{id}"), &r.key, "wslc_run.key"),
                                self.inp(
                                    format!("wslc-run-value-{id}"),
                                    &r.value,
                                    "wslc_run.value",
                                ),
                            ],
                        )
                        .flex_1(),
                    )
                    .child(self.rm_btn(
                        format!("wslc-run-remove-pair-{id}"),
                        move |this| {
                            let list = if env {
                                &mut this.rows.environment
                            } else {
                                &mut this.rows.labels
                            };
                            list.retain(|r| r.id != id);
                        },
                        cx,
                    ))
            }))
            .into_any_element()
    }

    fn render_port_row(&self, r: &PortRow, cx: &mut Context<Self>) -> AnyElement {
        let id = r.id;
        h_flex()
            .gap_2()
            .items_end()
            .child(
                form_grid(
                    4,
                    [
                        self.inp(format!("wslc-run-ip-{id}"), &r.ip, "wslc_run.host_ip"),
                        self.inp(
                            format!("wslc-run-host-port-{id}"),
                            &r.host,
                            "wslc_run.host_port",
                        ),
                        self.inp(
                            format!("wslc-run-container-port-{id}"),
                            &r.container,
                            "wslc_run.container_port",
                        ),
                        self.sel(
                            format!("wslc-run-protocol-{id}"),
                            &r.selector,
                            "wslc_run.protocol",
                        ),
                    ],
                )
                .flex_1(),
            )
            .child(self.rm_btn(
                format!("wslc-run-remove-port-{id}"),
                move |this| this.rows.ports.retain(|r| r.id != id),
                cx,
            ))
            .into_any_element()
    }

    fn render_mount_row(&self, r: &MountRow, cx: &mut Context<Self>) -> AnyElement {
        let id = r.id;
        let source_label = if r.named {
            "wslc_run.volume_name"
        } else {
            "wslc_run.host_folder"
        };
        v_flex()
            .gap_2()
            .child(form_grid(
                2,
                [
                    self.sel(
                        format!("wslc-run-mount-type-{id}"),
                        &r.selector,
                        "wslc_run.mount_type",
                    ),
                    self.inp(
                        format!("wslc-run-target-{id}"),
                        &r.target,
                        "wslc_run.target",
                    ),
                ],
            ))
            .child(
                h_flex()
                    .gap_2()
                    .items_end()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(div().text_sm().child(tr!(source_label)))
                            .child(
                                Input::new(&r.source)
                                    .id(format!("wslc-run-source-{id}"))
                                    .small()
                                    .disabled(self.picking)
                                    .aria_label(tr!(source_label)),
                            ),
                    )
                    .when(!r.named, |v| {
                        v.child(
                            Button::new(format!("wslc-run-browse-{id}"))
                                .small()
                                .label(tr!("wslc_run.browse"))
                                .disabled(self.picking)
                                .on_click(cx.listener(move |this, _, win, cx| {
                                    this.pick_folder(id, win, cx)
                                })),
                        )
                    })
                    .child(
                        check_box(
                            format!("wslc-run-readonly-{id}"),
                            "wslc_run.readonly",
                            r.readonly,
                            move |this, v, _, cx| {
                                if let Some(r) = this.rows.mounts.iter_mut().find(|r| r.id == id) {
                                    r.readonly = v;
                                }
                                this.changed(cx);
                            },
                            cx,
                        )
                        .disabled(self.picking),
                    )
                    .child(self.rm_btn(
                        format!("wslc-run-remove-mount-{id}"),
                        move |this| this.rows.mounts.retain(|r| r.id != id),
                        cx,
                    )),
            )
            .into_any_element()
    }

    fn list_header(
        &self,
        title: &'static str,
        bordered: bool,
        (add_id, add_label, icon): (&'static str, &'static str, Option<IconName>),
        on_add: fn(&mut Self, &mut Window, &mut Context<Self>),
        cx: &mut Context<Self>,
    ) -> Div {
        section_bar(title, bordered, cx).child(self.add_btn(add_id, add_label, icon, on_add, cx))
    }

    fn render_advanced(&self, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .gap_3()
            .pl_3()
            .pt_1()
            .border_l_2()
            .border_color(cx.theme().border)
            .child(form_grid(
                2,
                ADVANCED_FIELDS.iter().map(|(k, l)| self.field(k, l)),
            ))
            .child(
                check_box(
                    "wslc-run-auto-remove",
                    "wslc_run.auto_remove",
                    self.remove,
                    |this, v, _, cx| {
                        this.remove = v;
                        this.changed(cx);
                    },
                    cx,
                )
                .disabled(self.picking),
            )
            .child(self.list_header(
                "wslc_run.labels",
                false,
                ("wslc-run-add-label", "wslc_run.add_entry", None),
                |this, win, cx| {
                    let row = this.pair("", "", win, cx);
                    this.rows.labels.push(row);
                },
                cx,
            ))
            .child(self.pairs_view(false, cx))
            .into_any_element()
    }
}

impl Render for RunDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _ = &self.subscriptions;
        let conflict = self.remove && self.restart == RestartPolicy::Always;
        let configured = self.advanced_configured_count(cx);
        let badge = (configured > 0).then(|| {
            (
                StatusTone::Primary,
                tr!("wslc_run.advanced_configured", count = configured).into(),
            )
        });
        let body =
            v_flex()
                .gap_3()
                .p_1()
                .child(
                    form_section("wslc-run-identity", tr!("glossary.wslc_container"), cx).child(
                        form_grid(
                            2,
                            [
                                self.field("image", "wslc_run.image"),
                                self.field("name", "wslc_run.name"),
                            ],
                        ),
                    ),
                )
                .child(muted_xs(tr!("wslc_run.name_hint"), cx))
                .child(form_grid(
                    2,
                    [
                        self.sel(
                            "wslc-run-restart",
                            &self.restart_selector,
                            "wslc_run.restart",
                        ),
                        self.sel("wslc-run-mode", &self.mode_selector, "wslc_run.mode"),
                    ],
                ))
                .child(muted_xs(tr!("wslc_run.restart_hint"), cx))
                .child(self.list_header(
                    "wslc_run.ports",
                    true,
                    (
                        "wslc-run-add-port",
                        "wslc_run.add_port",
                        Some(IconName::Plus),
                    ),
                    |this, win, cx| this.add_port(None, win, cx),
                    cx,
                ))
                .children(self.rows.ports.iter().map(|r| self.render_port_row(r, cx)))
                .child(self.list_header(
                    "wslc_run.mounts",
                    true,
                    (
                        "wslc-run-add-mount",
                        "wslc_run.add_mount",
                        Some(IconName::Plus),
                    ),
                    |this, win, cx| this.add_mount(None, win, cx),
                    cx,
                ))
                .children(
                    self.rows
                        .mounts
                        .iter()
                        .map(|r| self.render_mount_row(r, cx)),
                )
                .child(
                    section_bar("wslc_run.environment", true, cx)
                        .child(
                            Button::new("wslc-run-paste-env")
                                .ghost()
                                .small()
                                .selected(self.show_paste)
                                .aria_expanded(self.show_paste)
                                .icon(IconName::Clipboard)
                                .label(tr!("wslc_run.paste_env"))
                                .disabled(self.picking)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.show_paste = !this.show_paste;
                                    cx.notify();
                                })),
                        )
                        .child(self.add_btn(
                            "wslc-run-add-env",
                            "wslc_run.add_entry",
                            Some(IconName::Plus),
                            |this, win, cx| {
                                let row = this.pair("", "", win, cx);
                                this.rows.environment.push(row);
                            },
                            cx,
                        )),
                )
                .child(self.pairs_view(true, cx))
                .when(self.show_paste, |v| {
                    v.child(
                        v_flex()
                            .gap_2()
                            .child(
                                Textarea::new(&self.paste)
                                    .accessibility_id("wslc-run-env-paste")
                                    .aria_label(tr!("wslc_run.paste_env"))
                                    .h(window.rem_size() * 6.)
                                    .disabled(self.picking),
                            )
                            .child(
                                Button::new("wslc-run-import-env")
                                    .outline()
                                    .small()
                                    .label(tr!("wslc_run.import_env"))
                                    .disabled(self.picking)
                                    .on_click(cx.listener(|this, _, win, cx| {
                                        this.import_environment(win, cx)
                                    })),
                            ),
                    )
                })
                .child(
                    disclosure_button(
                        "wslc-run-advanced",
                        tr!("wslc_run.advanced"),
                        Some(tr!("wslc_run.advanced_description").into()),
                        badge,
                        None,
                        self.advanced,
                        cx,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.advanced = !this.advanced;
                        cx.notify();
                    })),
                )
                .when(self.advanced, |v| v.child(self.render_advanced(cx)));
        v_flex()
            .id("wslc-run-dialog")
            .test_support()
            .gap_3()
            .child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .child(muted_xs(tr!("glossary.wslc_session"), cx).flex_shrink_0())
                    .child(
                        div()
                            .id("wslc-run-session")
                            .test_support()
                            .aria_label(self.session.id.clone())
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .font_family(cx.theme().mono_font_family.clone())
                            .truncate()
                            .child(self.session.id.clone()),
                    ),
            )
            .child(
                div().id("wslc-run-scroll").test_support().w_full().child(
                    div()
                        .w_full()
                        .max_h(window.viewport_size().height * 0.55)
                        .child(body)
                        .overflow_y_scrollbar(),
                ),
            )
            .when(conflict, |v| {
                v.child(render_status_banner(
                    "wslc-run-conflict",
                    StatusTone::Danger,
                    tr!("wslc_run.restart_conflict"),
                    cx,
                ))
            })
            .when_some(self.error.as_ref(), |v, e| {
                v.child(error_text(e, cx).id("wslc-run-error").test_support())
            })
            .child(
                dialog_actions(cx)
                    .id("wslc-run-actions")
                    .test_support()
                    .child(cancel_dialog_button("wslc-run-cancel").disabled(self.picking))
                    .child(
                        Button::new("wslc-run-confirm")
                            .primary()
                            .icon(IconName::Play)
                            .label(tr!("wslc.run_action"))
                            .disabled(
                                self.picking
                                    || conflict
                                    || self.fields["image"].read(cx).value().trim().is_empty(),
                            )
                            .on_click(cx.listener(|this, _, win, cx| this.confirm(win, cx))),
                    ),
            )
    }
}

fn section_bar(title: &'static str, bordered: bool, cx: &App) -> Div {
    let mut header = h_flex().gap_2();
    if bordered {
        header = header.pt_3().border_t_1().border_color(cx.theme().border);
    }
    header.child(div().flex_1().text_sm().font_semibold().child(tr!(title)))
}

fn input_val(state: &Entity<InputState>, cx: &App) -> String {
    state.read(cx).value().to_string()
}

fn input(value: &str, window: &mut Window, cx: &mut App) -> Entity<InputState> {
    let state = cx.new(|cx| InputState::new(window, cx));
    state.update(cx, |s, cx| s.set_value(value.to_owned(), window, cx));
    state
}

fn selector<T: Clone + PartialEq + 'static>(
    choices: Vec<Choice<T>>,
    value: T,
    window: &mut Window,
    cx: &mut App,
) -> Entity<SelectState<SearchableVec<Choice<T>>>> {
    let state = cx.new(|cx| {
        SelectState::new(
            SearchableVec::new(choices),
            Some(IndexPath::new(0)),
            window,
            cx,
        )
    });
    state.update(cx, |s, cx| s.set_selected_value(&value, window, cx));
    state
}

fn refresh_selector<T: Clone + PartialEq + 'static>(
    state: &Entity<SelectState<SearchableVec<Choice<T>>>>,
    choices: Vec<Choice<T>>,
    value: &T,
    window: &mut Window,
    cx: &mut App,
) {
    state.update(cx, |s, cx| {
        s.set_items(SearchableVec::new(choices), window, cx);
        s.set_selected_value(value, window, cx);
    });
}

fn choices<T: Clone + PartialEq>(
    items: impl IntoIterator<Item = (T, impl Into<SharedString>)>,
) -> Vec<Choice<T>> {
    items
        .into_iter()
        .map(|(value, title)| Choice {
            value,
            title: title.into(),
        })
        .collect()
}

fn restart_choices() -> Vec<Choice<RestartPolicy>> {
    choices([(RestartPolicy::No, "no"), (RestartPolicy::Always, "always")])
}
fn mode_choices() -> Vec<Choice<RunMode>> {
    choices([
        (RunMode::Detached, tr!("wslc_run.background")),
        (RunMode::Interactive, tr!("wslc_run.interactive")),
    ])
}
fn protocol_choices() -> Vec<Choice<PortProtocol>> {
    choices([(PortProtocol::Tcp, "TCP"), (PortProtocol::Udp, "UDP")])
}
fn mount_choices() -> Vec<Choice<bool>> {
    choices([
        (false, tr!("wslc_run.host_folder")),
        (true, tr!("wslc_run.volume_name")),
    ])
}

fn parse_cpu_millis(raw: &str) -> DomainResult<Option<u32>> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(None);
    }
    let (whole, frac) = raw.split_once('.').unwrap_or((raw, ""));
    if frac.len() > 3 || !frac.bytes().all(|b| b.is_ascii_digit()) {
        return Err(invalid("limits"));
    }
    let whole: u32 = whole.parse().map_err(|_| invalid("limits"))?;
    let fractional: u32 = if frac.is_empty() {
        0
    } else {
        frac.parse::<u32>().map_err(|_| invalid("limits"))? * 10u32.pow(3 - frac.len() as u32)
    };
    whole
        .checked_mul(1000)
        .and_then(|v| v.checked_add(fractional))
        .map(Some)
        .ok_or_else(|| invalid("limits"))
}

fn parse_memory_bytes(raw: &str) -> DomainResult<Option<u64>> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(None);
    }
    raw.parse::<u64>()
        .ok()
        .and_then(|v| v.checked_mul(1024 * 1024))
        .map(Some)
        .ok_or_else(|| invalid("limits"))
}

fn pairs(rows: &[PairRow], field: &str, cx: &App) -> DomainResult<BTreeMap<String, String>> {
    let mut values = BTreeMap::new();
    for r in rows {
        let key = r.key.read(cx).value().trim().to_owned();
        if key.is_empty() || values.insert(key, input_val(&r.value, cx)).is_some() {
            return Err(invalid(field));
        }
    }
    Ok(values)
}

fn invalid(field: &str) -> DomainError {
    invalid_field(field, ValidationCode::InvalidValue)
}

fn command_text(args: &[String]) -> String {
    args.iter()
        .map(|arg| format!("'{}'", arg.replace('\'', "'\\''")))
        .collect::<Vec<_>>()
        .join(" ")
}
