use super::{
    ResourceDialogAction, ResourceRequested, bordered_bg, check_box, dialog_frame, input_field,
    invalid_field, mono_xs, open_centered_dialog, small_icon_btn, transfer_wslc_image,
};
use crate::{coordinator::AppCoordinator, services::AppServices, shell::DirtyDraft};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, Subscription, Task, TestSupportExt, Window,
    assets::IconName,
    component::{
        ActiveTheme, Disableable, Sizable, StyledExt, WindowExt,
        button::{Button, ButtonVariants},
        form::{Field, Form},
        h_flex,
        input::{Input, InputState},
        radio::{Radio, RadioGroup},
        scroll::ScrollableElement,
        v_flex,
    },
    div,
    prelude::*,
};
use std::{collections::BTreeMap, path::PathBuf};
use wsldesktop_core::{
    error::{DomainError, DomainResult, ErrorKind, ValidationCode},
    ports::FilePickerRequest,
    wsl_lifecycle::ExportFormat,
    wslc::{
        ImageTransfer,
        resources::{
            ImageSearchResult, NetworkCreateOptions, ResourceOperation, VolumeAllocation,
            VolumeCreateOptions, apply_default_image_registry, normalize_default_image_registry,
        },
    },
};
use wsldesktop_ui::{
    primitives::{
        StatusTone, cancel_dialog_button, dialog_actions, error_text, muted_sm, muted_xs,
        render_status_banner, semantic_tag,
    },
    tr,
};

pub(crate) fn open_resource_dialog(
    coordinator: Entity<AppCoordinator>,
    request: ResourceRequested,
    draft: DirtyDraft,
    window: &mut Window,
    cx: &mut App,
) {
    if matches!(
        request.action,
        ResourceDialogAction::Inspect(_)
            | ResourceDialogAction::Remove(_)
            | ResourceDialogAction::Prune(_)
    ) {
        super::resource_confirmation::open_confirmation(coordinator, request, window, cx);
        return;
    }
    let view = cx.new(|cx| ResourceDialog::new(coordinator, request, draft, window, cx));
    let width = window.rem_size() * 36.;
    open_centered_dialog(
        view,
        (|v| tr!(v.title()), width),
        |v| v.picking,
        ResourceDialog::handle_enter,
        window,
        cx,
    );
}

#[derive(Default)]
struct ResourceFlags {
    vhd: bool,
    fixed: bool,
    internal: bool,
    save_default_registry: bool,
    preset: usize,
}

#[derive(Default)]
struct ImageSearchState {
    searching: bool,
    searched: bool,
    results: Vec<ImageSearchResult>,
    error: Option<DomainError>,
    task: Option<Task<()>>,
}

struct ResourceDialog {
    coordinator: Entity<AppCoordinator>,
    request: ResourceRequested,
    draft: DirtyDraft,
    fields: BTreeMap<&'static str, Entity<InputState>>,
    flags: ResourceFlags,
    picking: bool,
    picker: Option<Task<()>>,
    search: ImageSearchState,
    original: Vec<String>,
    error: Option<DomainError>,
    subscriptions: Vec<Subscription>,
}

impl ResourceDialog {
    fn new(
        coordinator: Entity<AppCoordinator>,
        request: ResourceRequested,
        draft: DirtyDraft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let image = match &request.action {
            ResourceDialogAction::Push(s)
            | ResourceDialogAction::Save(s)
            | ResourceDialogAction::PullQuery(s) => s.as_str(),
            _ => "",
        };
        let auto_search = matches!(
            request.action,
            ResourceDialogAction::PullQuery(ref q) if !q.trim().is_empty()
        );
        let default_registry = coordinator
            .read(cx)
            .stores()
            .settings()
            .read(cx)
            .preferences()
            .default_image_registry
            .clone()
            .unwrap_or_default();
        let fields: BTreeMap<_, _> = [
            ("image", image),
            ("registry", default_registry.as_str()),
            ("name", ""),
            ("capacity", "8"),
            ("subnet", ""),
            ("gateway", ""),
            ("server", "https://index.docker.io/v1/"),
            ("username", ""),
            ("password", ""),
            ("path", ""),
        ]
        .into_iter()
        .map(|(key, value)| {
            let field = cx.new(|cx| {
                let state = InputState::new(window, cx);
                if key == "registry" {
                    state.placeholder(tr!("wslc_resource.mirror_placeholder"))
                } else {
                    state
                }
            });
            field.update(cx, |s, cx| {
                s.set_value(value, window, cx);
                if key == "password" {
                    s.set_masked(true, window, cx);
                }
            });
            (key, field)
        })
        .collect();
        let subscriptions = fields
            .values()
            .map(|s| cx.observe(s, |this: &mut Self, _, cx| this.changed(cx)))
            .collect();
        let mut this = Self {
            coordinator,
            request,
            draft,
            fields,
            flags: ResourceFlags::default(),
            picking: false,
            picker: None,
            search: ImageSearchState::default(),
            original: Vec::new(),
            error: None,
            subscriptions,
        };
        this.original = this.values(cx);
        if auto_search {
            this.search_images(window, cx);
        }
        cx.defer_in(window, |this, window, cx| {
            let key = match this.request.action {
                ResourceDialogAction::CreateVolume | ResourceDialogAction::CreateNetwork => "name",
                ResourceDialogAction::Login => "username",
                ResourceDialogAction::Save(_) | ResourceDialogAction::Load => "path",
                _ => "image",
            };
            this.fields[key].update(cx, |s, cx| s.focus(window, cx));
        });
        this
    }
    fn val(&self, key: &str, cx: &App) -> String {
        self.fields[key].read(cx).value().to_string()
    }
    fn values(&self, cx: &App) -> Vec<String> {
        let mut values: Vec<_> = self
            .fields
            .values()
            .map(|s| s.read(cx).value().to_string())
            .collect();
        values.extend([
            self.flags.vhd.to_string(),
            self.flags.fixed.to_string(),
            self.flags.internal.to_string(),
            self.flags.preset.to_string(),
        ]);
        values
    }
    fn changed(&mut self, cx: &mut Context<Self>) {
        self.draft.set_dirty(self.values(cx) != self.original);
        self.error = None;
        cx.notify();
    }
    fn title(&self) -> &'static str {
        match self.request.action {
            ResourceDialogAction::Pull | ResourceDialogAction::PullQuery(_) => "wslc_resource.pull",
            ResourceDialogAction::Push(_) => "wslc_resource.push",
            ResourceDialogAction::Save(_) => "wslc_resource.save",
            ResourceDialogAction::Load => "wslc_resource.load",
            ResourceDialogAction::CreateVolume => "wslc_resource.create_volume",
            ResourceDialogAction::CreateNetwork => "wslc_resource.create_network",
            _ => "wslc_resource.login",
        }
    }
    fn handle_enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(
            self.request.action,
            ResourceDialogAction::Pull | ResourceDialogAction::PullQuery(_)
        ) {
            if !self.picking {
                self.search_images(window, cx);
            }
        } else {
            self.confirm(window, cx);
        }
    }
    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.picking {
            return;
        }
        match self.submit(cx) {
            Ok(()) => {
                self.draft.set_dirty(false);
                window.close_dialog(cx);
            }
            Err(error) => {
                self.error = Some(error);
                cx.notify();
            }
        }
    }
    fn submit(&mut self, cx: &mut Context<Self>) -> DomainResult<()> {
        if matches!(self.request.action, ResourceDialogAction::Login) {
            let (server, user, pass) = (
                self.val("server", cx),
                self.val("username", cx),
                self.val("password", cx).into_bytes(),
            );
            return self.coordinator.update(cx, |c, cx| {
                c.wslc_registry_login(self.request.session.clone(), server, user, pass, cx)
            });
        }
        let session = self
            .request
            .session
            .clone()
            .ok_or_else(|| DomainError::new(ErrorKind::PermissionDenied))?;
        let transfer = match self.request.action {
            ResourceDialogAction::Pull | ResourceDialogAction::PullQuery(_) => {
                let registry = normalize_default_image_registry(&self.val("registry", cx))?;
                let resolved =
                    apply_default_image_registry(&self.val("image", cx), registry.as_deref());
                if self.flags.save_default_registry {
                    let settings = self.coordinator.read(cx).stores().settings().clone();
                    settings.update(cx, |store, cx| {
                        let mut prefs = store.preferences().clone();
                        prefs.default_image_registry = registry.clone();
                        store.set_preferences(prefs, cx);
                    });
                }
                Some(ImageTransfer::Pull(resolved))
            }
            ResourceDialogAction::Push(_) => Some(ImageTransfer::Push(self.val("image", cx))),
            ResourceDialogAction::Save(_) | ResourceDialogAction::Load => {
                let path = PathBuf::from(self.val("path", cx));
                if !path.is_absolute() {
                    return Err(invalid_field("path", ValidationCode::InvalidValue));
                }
                Some(
                    if matches!(self.request.action, ResourceDialogAction::Load) {
                        ImageTransfer::Load(path)
                    } else {
                        ImageTransfer::Save {
                            images: vec![self.val("image", cx)],
                            destination: path,
                        }
                    },
                )
            }
            _ => None,
        };
        if let Some(transfer) = transfer {
            return transfer_wslc_image(&self.coordinator, session.id, transfer, cx).map(|_| ());
        }
        let operation = if matches!(self.request.action, ResourceDialogAction::CreateVolume) {
            let mut options = VolumeCreateOptions::new(self.val("name", cx));
            if self.flags.vhd {
                let bytes = self
                    .val("capacity", cx)
                    .parse::<u64>()
                    .ok()
                    .and_then(|size| size.checked_mul(1024 * 1024 * 1024))
                    .filter(|b| *b > 0)
                    .ok_or_else(|| invalid_field("capacity", ValidationCode::OutOfRange))?;
                let alloc = if self.flags.fixed {
                    VolumeAllocation::Fixed
                } else {
                    VolumeAllocation::Dynamic
                };
                options = options.with_vhd(bytes, alloc);
            }
            ResourceOperation::CreateVolume(options)
        } else {
            let mut options = NetworkCreateOptions::new(self.val("name", cx));
            options.subnet = self.val("subnet", cx);
            options.gateway = self.val("gateway", cx);
            options.internal = self.flags.internal;
            ResourceOperation::CreateNetwork(options)
        };
        self.coordinator.update(cx, |c, cx| {
            c.wslc_resource_operation(session, operation, None, cx)
        })
    }
    fn search_images(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.fields["image"].read(cx).value().trim().to_owned();
        if query.is_empty() {
            self.search = ImageSearchState::default();
            cx.notify();
            return;
        }
        // Strip tag suffix so searching `nginx:latest` still finds `nginx` repositories.
        let term = query
            .rsplit_once(':')
            .filter(|(_, tag)| !tag.contains('/'))
            .map_or(query.as_str(), |(repo, _)| repo)
            .to_owned();
        self.search.searching = true;
        self.search.error = None;
        cx.notify();
        let wslc = cx.global::<AppServices>().wslc().clone();
        self.search.task = Some(crate::io::run_in_domain(
            window,
            cx,
            move || wslc.search_images(&term),
            |this, result, _, cx| {
                this.search.searching = false;
                this.search.searched = true;
                this.search.task = None;
                match result {
                    Ok(items) => {
                        this.search.results = items;
                        this.search.error = None;
                    }
                    Err(error) => {
                        this.search.results.clear();
                        this.search.error = Some(error);
                    }
                }
                cx.notify();
            },
        ));
    }

    fn pick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.picking {
            return;
        }
        let directory = cx.global::<AppServices>().data_dir().path().to_owned();
        let request = if matches!(self.request.action, ResourceDialogAction::Load) {
            FilePickerRequest::Import {
                title: tr!("wslc_resource.load"),
                directory,
            }
        } else {
            FilePickerRequest::Export {
                title: tr!("wslc_resource.save"),
                directory,
                file_name: "image.tar".into(),
                format: ExportFormat::Tar,
            }
        };
        self.picking = true;
        self.draft.set_saving(true);
        self.error = None;
        cx.notify();
        self.picker = Some(crate::io::pick_file_in(
            request,
            window,
            cx,
            |this, res, win, cx| {
                this.picking = false;
                this.draft.set_saving(false);
                this.picker = None;
                match res {
                    Ok(Some(path)) => {
                        this.fields["path"]
                            .update(cx, |s, cx| s.set_value(path.display().to_string(), win, cx));
                        this.changed(cx);
                    }
                    Ok(None) => cx.notify(),
                    Err(error) => {
                        this.error = Some(error);
                        cx.notify();
                    }
                }
            },
        ));
    }

    fn field_input(&self, key: &'static str, label: &'static str) -> Input {
        Input::new(&self.fields[key])
            .id(format!("wslc-resource-{key}"))
            .small()
            .aria_label(tr!(label))
    }

    fn field(&self, key: &'static str, label: &'static str) -> Field {
        input_field(
            format!("wslc-resource-{key}"),
            &self.fields[key],
            label,
            self.picking,
        )
    }

    fn input_with_action(&self, key: &'static str, label: &'static str, action: Button) -> Field {
        Field::new().label(tr!(label)).child(
            h_flex()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(self.field_input(key, label).disabled(self.picking)),
                )
                .child(action),
        )
    }

    fn radio_field(
        &self,
        (group_id, label): (&'static str, &'static str),
        selected: usize,
        options: &[(&'static str, String)],
        on_change: impl Fn(&mut Self, &usize, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> Field {
        let group = options.iter().fold(
            RadioGroup::horizontal(group_id)
                .selected_index(Some(selected))
                .disabled(self.picking),
            |group, (id, text)| group.child(Radio::new(*id).label(text.clone())),
        );
        Field::new()
            .label(tr!(label))
            .child(group.on_change(cx.listener(on_change)))
    }

    fn render_search_row(
        &self,
        ix: usize,
        entry: &ImageSearchResult,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hover_bg = cx.theme().list_hover;
        let pick_name = format!("{}:latest", entry.name);
        let desc = entry.description.clone();
        v_flex()
            .id(("wslc-search-result", ix))
            .w_full()
            .px_2p5()
            .py_1p5()
            .gap_0p5()
            .border_b_1()
            .border_color(cx.theme().border)
            .hover(move |s| s.bg(hover_bg))
            .on_click(cx.listener(move |this, _, win, cx| {
                this.fields["image"].update(cx, |s, cx| s.set_value(pick_name.clone(), win, cx));
                this.changed(cx);
            }))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        h_flex()
                            .min_w_0()
                            .items_center()
                            .gap_1p5()
                            .child(
                                div()
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .text_xs()
                                    .font_semibold()
                                    .truncate()
                                    .child(entry.name.clone()),
                            )
                            .when(entry.is_official, |row| {
                                row.child(semantic_tag(
                                    StatusTone::Primary,
                                    tr!("wslc_resource.official_image"),
                                    cx,
                                ))
                            }),
                    )
                    .child(
                        muted_xs(format!("★ {}", entry.star_count), cx)
                            .flex_shrink_0()
                            .font_family(cx.theme().mono_font_family.clone()),
                    ),
            )
            .when(!desc.is_empty(), |col| {
                col.child(muted_xs(desc, cx).truncate())
            })
            .test_support()
            .into_any_element()
    }

    fn render_search_status(&self, cx: &mut Context<Self>) -> Option<Field> {
        if self.search.searching {
            return Some(Field::new().child(muted_xs(tr!("wslc_resource.searching_images"), cx)));
        }
        if let Some(error) = &self.search.error {
            return Some(
                Field::new().child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().danger)
                        .child(wsldesktop_ui::error::render(error)),
                ),
            );
        }
        if self.search.searched && self.search.results.is_empty() {
            return Some(
                Field::new().child(
                    muted_xs(tr!("wslc_resource.no_search_results"), cx)
                        .id("wslc-resource-search-empty")
                        .test_support(),
                ),
            );
        }
        (!self.search.results.is_empty()).then(|| {
            Field::new().child(
                bordered_bg(v_flex(), cx)
                    .id("wslc-resource-search-results")
                    .test_support()
                    .w_full()
                    .overflow_hidden()
                    .children(
                        self.search
                            .results
                            .iter()
                            .enumerate()
                            .map(|(ix, entry)| self.render_search_row(ix, entry, cx)),
                    ),
            )
        })
    }

    fn check_field(
        &self,
        id: &'static str,
        label: &'static str,
        checked: bool,
        on_change: fn(&mut Self, bool, &mut Window, &mut Context<Self>),
        cx: &mut Context<Self>,
    ) -> Field {
        Field::new().child(check_box(id, label, checked, on_change, cx).disabled(self.picking))
    }

    fn bool_radio_field(
        &self,
        id_and_label: (&'static str, &'static str),
        value: bool,
        options: &[(&'static str, String)],
        on_set: fn(&mut Self, bool),
        cx: &mut Context<Self>,
    ) -> Field {
        self.radio_field(
            id_and_label,
            usize::from(value),
            options,
            move |this, ix, _, cx| {
                on_set(this, *ix == 1);
                this.changed(cx);
            },
            cx,
        )
    }

    fn build_form(&self, cx: &mut Context<Self>) -> Form {
        let mut form = Form::new().columns(1);
        match self.request.action {
            ResourceDialogAction::CreateVolume => {
                form = form
                    .child(self.field("name", "wslc_resource.name_optional"))
                    .child(self.bool_radio_field(
                        ("wslc-volume-storage", "wslc_resource.storage"),
                        self.flags.vhd,
                        &[
                            ("wslc-volume-guest", tr!("wslc_resource.guest")),
                            ("wslc-volume-vhd", tr!("wslc_resource.vhd")),
                        ],
                        |t, v| t.flags.vhd = v,
                        cx,
                    ));
                if self.flags.vhd {
                    form = form
                        .child(self.field("capacity", "wslc_resource.capacity_gib"))
                        .child(self.bool_radio_field(
                            ("wslc-volume-allocation", "wslc_resource.allocation"),
                            self.flags.fixed,
                            &[
                                ("wslc-volume-dynamic", tr!("wslc_resource.dynamic")),
                                ("wslc-volume-fixed", tr!("wslc_resource.fixed")),
                            ],
                            |t, v| t.flags.fixed = v,
                            cx,
                        ));
                }
            }
            ResourceDialogAction::CreateNetwork => {
                form = form
                    .child(self.field("name", "wslc_resource.name"))
                    .child(self.field("subnet", "wslc_resource.subnet_optional"))
                    .child(self.field("gateway", "wslc_resource.gateway_optional"))
                    .child(self.check_field(
                        "wslc-network-internal",
                        "wslc_resource.internal",
                        self.flags.internal,
                        |t, v, _, cx| {
                            t.flags.internal = v;
                            t.changed(cx);
                        },
                        cx,
                    ));
            }
            ResourceDialogAction::Login => {
                form = form
                    .child(self.radio_field(
                        ("wslc-registry-preset", "wslc_resource.registry"),
                        self.flags.preset,
                        &[
                            ("wslc-registry-docker", "Docker Hub".into()),
                            ("wslc-registry-ghcr", "ghcr.io".into()),
                            ("wslc-registry-private", tr!("wslc_resource.private")),
                        ],
                        |this, ix, win, cx| {
                            this.flags.preset = *ix;
                            let url = match ix {
                                0 => "https://index.docker.io/v1/",
                                1 => "ghcr.io",
                                _ => "",
                            };
                            this.fields["server"].update(cx, |s, cx| s.set_value(url, win, cx));
                            this.changed(cx);
                        },
                        cx,
                    ))
                    .child(
                        Field::new().label(tr!("wslc_resource.server")).child(
                            self.field_input("server", "wslc_resource.server")
                                .readonly(self.flags.preset != 2),
                        ),
                    )
                    .child(self.field("username", "wslc_resource.username"))
                    .child(
                        Field::new().label(tr!("wslc_resource.password")).child(
                            self.field_input("password", "wslc_resource.password")
                                .mask_toggle(),
                        ),
                    );
            }
            ResourceDialogAction::Pull | ResourceDialogAction::PullQuery(_) => {
                let (raw_image, raw_registry) = (self.val("image", cx), self.val("registry", cx));
                let preview = normalize_default_image_registry(&raw_registry)
                    .ok()
                    .and_then(|r| {
                        let resolved = apply_default_image_registry(&raw_image, r.as_deref());
                        (!resolved.is_empty() && resolved != raw_image.trim()).then_some(resolved)
                    });
                let search_btn = small_icon_btn(
                    "wslc-resource-search-btn",
                    IconName::Search,
                    "wslc_resource.search_images",
                )
                .outline()
                .loading(self.search.searching)
                .disabled(raw_image.trim().is_empty() || self.picking)
                .on_click(cx.listener(|this, _, win, cx| this.search_images(win, cx)));
                form = form
                    .child(self.input_with_action("image", "wslc_resource.image", search_btn))
                    .child(self.field("registry", "wslc_resource.mirror"))
                    .child(self.check_field(
                        "wslc-resource-save-registry",
                        "wslc_resource.save_default_mirror",
                        self.flags.save_default_registry,
                        |t, v, _, cx| {
                            t.flags.save_default_registry = v;
                            cx.notify();
                        },
                        cx,
                    ));
                if let Some(resolved) = preview {
                    form = form.child(
                        Field::new().child(
                            mono_xs(tr!("wslc_resource.resolved_image", image = resolved), cx)
                                .id("wslc-resource-resolved-image")
                                .test_support(),
                        ),
                    );
                }
                if let Some(status) = self.render_search_status(cx) {
                    form = form.child(status);
                }
            }
            ResourceDialogAction::Push(_) | ResourceDialogAction::Save(_) => {
                form = form.child(self.field("image", "wslc_resource.image"));
            }
            _ => {}
        }
        if matches!(
            self.request.action,
            ResourceDialogAction::Load | ResourceDialogAction::Save(_)
        ) {
            let browse = small_icon_btn(
                "wslc-resource-browse",
                IconName::FolderOpen,
                "common.browse",
            )
            .outline()
            .disabled(self.picking)
            .on_click(cx.listener(|this, _, win, cx| this.pick(win, cx)));
            form = form.child(self.input_with_action("path", "wslc_resource.archive", browse));
        }
        form
    }
}

impl Render for ResourceDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _ = &self.subscriptions;
        let help = match self.request.action {
            ResourceDialogAction::CreateVolume => "wslc_resource.volume_help",
            ResourceDialogAction::CreateNetwork => "wslc_resource.network_help",
            ResourceDialogAction::Login => "wslc_resource.registry_help",
            _ => "wslc_resource.transfer_help",
        };
        let confirm_icon = match self.request.action {
            ResourceDialogAction::Pull | ResourceDialogAction::PullQuery(_) => IconName::Download,
            ResourceDialogAction::Push(_) => IconName::Upload,
            ResourceDialogAction::Load | ResourceDialogAction::Save(_) => IconName::FileArchive,
            ResourceDialogAction::Login => IconName::LogIn,
            _ => IconName::Plus,
        };
        let form = self.build_form(cx);
        dialog_frame("wslc-resource-dialog", window)
            .child(
                div()
                    .id("wslc-resource-form")
                    .test_support()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .id("wslc-resource-form-scroll")
                            .test_support()
                            .size_full()
                            .child(
                                v_flex()
                                    .p_1()
                                    .gap_3()
                                    .child(muted_sm(tr!(help), cx))
                                    .child(form),
                            )
                            .overflow_y_scrollbar(),
                    ),
            )
            .when(
                matches!(self.request.action, ResourceDialogAction::Login)
                    && self.request.session.is_none(),
                |v| {
                    v.child(render_status_banner(
                        "wslc-resource-login-wakeup",
                        StatusTone::Warning,
                        tr!("wslc_resource.login_starts_session"),
                        cx,
                    ))
                },
            )
            .when_some(self.error.as_ref(), |v, e| v.child(error_text(e, cx)))
            .child(
                dialog_actions(cx)
                    .id("wslc-resource-dialog-actions")
                    .test_support()
                    .child(
                        cancel_dialog_button("wslc-resource-cancel")
                            .small()
                            .disabled(self.picking),
                    )
                    .child(
                        small_icon_btn("wslc-resource-confirm", confirm_icon, self.title())
                            .primary()
                            .disabled(self.picking)
                            .on_click(cx.listener(|this, _, win, cx| this.confirm(win, cx))),
                    ),
            )
    }
}
