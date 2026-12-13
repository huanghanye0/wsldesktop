use super::{OverviewAction, OverviewView};
use crate::{
    navigation::{Route, WslcPage},
    services::AppServices,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme, Disableable, Icon, Sizable, StyledExt, WindowExt,
    alert::Alert,
    button::{Button, ButtonVariants},
    h_flex,
    menu::{DropdownMenu, PopupMenuItem},
    scroll::ScrollableElement,
    v_flex,
};
use gpui_kit::{App, Context, IntoElement, Render, TestSupportExt, Window, div, prelude::*};
use wsldesktop_core::{
    ports::{DistroState, WslEnvironment, WslcEnvironment},
    resource_lock::ResourceLock,
    settings::WslcContainerRef,
    task::{TaskKind, TaskState},
    wsl_lifecycle::{DistroCommand, WslConfirmation},
};
use wsldesktop_ui::{
    primitives::{
        StatusTone, bubble_sheen_panel, capacity_meter, error_text, metric_pair, muted_sm,
        muted_xs, quiet_panel, ratio_u64, status_dot, status_indicator, surface_panel, usage_tone,
    },
    task, tr, tr_count,
};

#[derive(Clone)]
struct Warning {
    id: String,
    text: String,
    target: WarningTarget,
}
#[derive(Clone)]
enum WarningTarget {
    Route(Route),
    CrashLogs(Vec<String>),
    Guidance,
}

impl OverviewView {
    fn navigate(
        &self,
        route: Route,
        distro: Option<String>,
        container: Option<WslcContainerRef>,
        cx: &mut Context<Self>,
    ) {
        let mut snapshot = self.stores.navigation().read(cx).snapshot().clone();
        snapshot.route = route;
        snapshot.distro = distro;
        if let Some(container) = container {
            snapshot.session = Some(container.session);
            snapshot.container = Some(container.id);
            snapshot.wslc_page = WslcPage::Containers;
        }
        cx.emit(OverviewAction::Navigate(snapshot));
    }
    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.stores.wsl().read(cx);
        let ready = store.snapshot().environment == WslEnvironment::Ready;
        let default = store
            .snapshot()
            .distros
            .iter()
            .find(|distro| distro.is_default)
            .cloned();
        let owner = cx.entity().downgrade();
        let install = |id| {
            let weak = owner.clone();
            Button::new(id)
                .small()
                .outline()
                .icon(IconName::Plus)
                .label(tr!("overview.install_import"))
                .disabled(!ready)
                .dropdown_menu(move |menu, _, _| {
                    let online = weak.clone();
                    let local = weak.clone();
                    menu.item(
                        PopupMenuItem::new(tr!("wsl_install.online_entry")).on_click(
                            move |_, _, cx| {
                                let _ = online.update(cx, |_, cx| {
                                    cx.emit(OverviewAction::Install(
                                        crate::features::wsl::InstallRequested::Online,
                                    ))
                                });
                            },
                        ),
                    )
                    .item(
                        PopupMenuItem::new(tr!("wsl_install.local_entry")).on_click(
                            move |_, _, cx| {
                                let _ = local.update(cx, |_, cx| {
                                    cx.emit(OverviewAction::Install(
                                        crate::features::wsl::InstallRequested::Local,
                                    ))
                                });
                            },
                        ),
                    )
                })
        };
        let mut header = h_flex()
            .id("overview-actions")
            .test_support()
            .items_center()
            .gap_2()
            .flex_wrap();
        if let Some(default) = default {
            let locked = cx
                .global::<AppServices>()
                .locks()
                .check([ResourceLock::WslDistroExclusive(default.name.clone())])
                .err();
            header = header.child(
                Button::new("overview-terminal")
                    .small()
                    .primary()
                    .icon(IconName::Terminal)
                    .label(tr!("overview.open_terminal"))
                    .disabled(
                        !ready
                            || !wsldesktop_core::wsl_lifecycle::command_available(
                                &default,
                                DistroCommand::Terminal,
                            )
                            || locked.is_some(),
                    )
                    .when_some(locked, |button, error| {
                        button.tooltip(wsldesktop_ui::error::render(&error))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.error = this
                            .coordinator
                            .update(cx, |coordinator, cx| {
                                coordinator.instant_wsl(
                                    default.clone(),
                                    DistroCommand::Terminal,
                                    WslConfirmation::default(),
                                    cx,
                                )
                            })
                            .err();
                        cx.notify();
                    })),
            );
        }
        header = header.child(install("overview-install"));
        if self.has_wslc(cx) {
            header = header.child(
                Button::new("overview-pull")
                    .small()
                    .outline()
                    .icon(IconName::Download)
                    .label(tr!("wslc_resource.pull"))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(OverviewAction::Pull))),
            );
        }
        header
    }
    fn has_wslc(&self, cx: &App) -> bool {
        !self.stores.settings().read(cx).preferences().hide_wslc_nav
            && matches!(
                self.stores.wslc().read(cx).snapshot().environment,
                WslcEnvironment::Ready | WslcEnvironment::Standby
            )
    }
    fn warnings(&self, cx: &App) -> Vec<Warning> {
        let mut warnings = Vec::new();
        let tasks = self.stores.tasks().read(cx).records();
        for batch in tasks
            .iter()
            .filter(|record| record.kind == TaskKind::WorkloadAutoStart)
        {
            if batch.state == TaskState::Failed
                || tasks.iter().any(|child| {
                    child.parent_id == Some(batch.id)
                        && matches!(child.state, TaskState::Failed | TaskState::Interrupted)
                })
            {
                warnings.push(Warning {
                    id: format!("autostart-{}", batch.id.value()),
                    text: tr!("overview.autostart_failed"),
                    target: WarningTarget::Route(Route::Tasks),
                });
            }
        }
        if let Some(snapshot) = &self.snapshot {
            for disk in snapshot
                .disks
                .iter()
                .filter(|disk| disk.free_bytes < 10 * 1024 * 1024 * 1024)
            {
                warnings.push(Warning {
                    id: format!("disk-{}", disk.root.display()),
                    text: tr!(
                        "overview.low_space",
                        root = disk.root.display(),
                        free = task::bytes(disk.free_bytes)
                    ),
                    target: WarningTarget::Route(Route::Settings),
                });
            }
        }
        let orphans = self
            .stores
            .wsl()
            .read(cx)
            .snapshot()
            .distros
            .iter()
            .filter(|distro| distro.is_orphaned)
            .count();
        if orphans > 0 {
            warnings.push(Warning {
                id: "orphaned".into(),
                text: tr_count!("overview.orphaned", orphans),
                target: WarningTarget::Route(Route::Wsl),
            });
        }
        if self.status.autostart() == wsldesktop_core::telemetry::AppAutostartStatus::Disabled {
            warnings.push(Warning {
                id: "startup-disabled".into(),
                text: tr!("overview.startup_disabled"),
                target: WarningTarget::Guidance,
            });
        }
        let acknowledged = &self
            .stores
            .settings()
            .read(cx)
            .preferences()
            .acknowledged_crash_logs;
        let unread = self
            .status
            .crash_logs()
            .iter()
            .filter(|name| !acknowledged.contains(*name))
            .cloned()
            .collect::<Vec<_>>();
        if !unread.is_empty() {
            warnings.push(Warning {
                id: "crash".into(),
                text: tr_count!("overview.unread_crashes", unread.len()),
                target: WarningTarget::CrashLogs(unread),
            });
        }
        warnings.retain(|warning| !self.dismissed.contains(&warning.id));
        warnings
    }
    fn warning(&self, warning: &Warning, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let id = warning.id.clone();
        h_flex()
            .id(format!("overview-p1-{}", warning.id))
            .test_support()
            .items_start()
            .gap_2()
            .child(div().flex_1().min_w_0().child(Alert::warning(
                format!("overview-warning-{id}"),
                warning.text.clone(),
            )))
            .child(warning_actions(
                cx.entity().downgrade(),
                warning.clone(),
                false,
                self.crash_export_focus.clone(),
            ))
            .into_any_element()
    }
    fn review_warning(&mut self, warning: &Warning, window: &mut Window, cx: &mut Context<Self>) {
        match &warning.target {
            WarningTarget::Route(route) => self.navigate(*route, None, None, cx),
            WarningTarget::CrashLogs(names) => crate::features::settings::open_export_dialog(
                self.coordinator.clone(),
                names.clone(),
                window,
                cx,
            ),
            WarningTarget::Guidance => self.navigate(Route::Settings, None, None, cx),
        }
    }
    fn dismiss_warning(&mut self, warning: &Warning, cx: &mut Context<Self>) {
        if let WarningTarget::CrashLogs(names) = &warning.target {
            self.stores.settings().update(cx, |store, cx| {
                let mut preferences = store.preferences().clone();
                preferences
                    .acknowledged_crash_logs
                    .extend(names.iter().cloned());
                store.set_preferences(preferences, cx);
            });
        } else {
            self.dismissed.insert(warning.id.clone());
        }
        cx.notify();
    }
    fn banners(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.stores.wsl().read(cx);
        let migration = store.migration_scan_error().is_some()
            || store.has_damaged_migration_record()
            || !store.migrations().is_empty();
        let service = store.snapshot().environment == WslEnvironment::ServiceUnavailable;
        let warnings = self.warnings(cx);
        let extra = warnings.iter().skip(2).cloned().collect::<Vec<_>>();
        let owner = cx.entity().downgrade();
        let crash_export_focus = self.crash_export_focus.clone();
        v_flex()
            .id("overview-banners")
            .test_support()
            .gap_2()
            .when(migration, |view| {
                view.child(crate::features::wsl::recovery_banner(
                    &self.coordinator,
                    &self.stores,
                    cx,
                ))
            })
            .when(service, |view| {
                view.child(
                    Alert::error("overview-service-failure", tr!("wsl.service_body"))
                        .title(tr!("wsl.service")),
                )
            })
            .children(
                warnings
                    .iter()
                    .take(2)
                    .map(|warning| self.warning(warning, cx)),
            )
            .when(!extra.is_empty(), |view| {
                view.child(
                    Button::new("overview-more-warnings")
                        .small()
                        .ghost()
                        .label(tr_count!("overview.more_warnings", extra.len()))
                        .on_click(move |_, window, cx| {
                            let extra = extra.clone();
                            let owner = owner.clone();
                            let crash_export_focus = crash_export_focus.clone();
                            window.open_dialog(cx, move |dialog, _, _| {
                                dialog.title(tr!("overview.notifications")).child(
                                    v_flex()
                                        .id("overview-other-notifications")
                                        .test_support()
                                        .max_h(gpui_kit::rems(20.))
                                        .overflow_y_scroll()
                                        .gap_3()
                                        .children(extra.iter().map(|warning| {
                                            v_flex()
                                                .gap_2()
                                                .child(div().text_sm().child(warning.text.clone()))
                                                .child(warning_actions(
                                                    owner.clone(),
                                                    warning.clone(),
                                                    true,
                                                    crash_export_focus.clone(),
                                                ))
                                        })),
                                )
                            });
                        }),
                )
            })
            .when_some(self.error.as_ref(), |view, error| {
                view.child(error_text(error, cx))
            })
    }
    fn summaries(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let snapshot = self.snapshot.as_ref();
        let cpu = snapshot.and_then(|snapshot| snapshot.host_cpu_percent);
        let host_used = snapshot
            .map(|snapshot| {
                snapshot
                    .memory_total_bytes
                    .saturating_sub(snapshot.memory_available_bytes)
            })
            .unwrap_or(0);
        let host_total = snapshot.map_or(0, |snapshot| snapshot.memory_total_bytes);
        let host_mem_ratio = ratio_u64(host_used, host_total);
        let memory = snapshot
            .map(|snapshot| {
                format!(
                    "{} / {}",
                    task::bytes(host_used),
                    task::bytes(snapshot.memory_total_bytes)
                )
            })
            .unwrap_or_else(|| "—".into());
        let wsl = self.stores.wsl().read(cx).snapshot();
        let running = wsl
            .distros
            .iter()
            .filter(|distro| distro.state == DistroState::Running)
            .count();
        let ready = wsl.environment == WslEnvironment::Ready;
        let locked = cx
            .global::<AppServices>()
            .locks()
            .check([ResourceLock::WslGlobalExclusive])
            .is_err();
        let wsl_mem_ratio = snapshot
            .filter(|_| host_total > 0)
            .and_then(|snapshot| ratio_u64(snapshot.wsl_memory_bytes, host_total));
        let weak = cx.entity().downgrade();
        let wsl_headline = snapshot
            .and_then(|snapshot| snapshot.wsl_storage_bytes)
            .map(task::bytes)
            .unwrap_or_else(|| {
                snapshot
                    .map(|snapshot| task::bytes(snapshot.wsl_memory_bytes))
                    .unwrap_or_else(|| "—".into())
            });
        let card_hover_border = cx.theme().ring.opacity(0.65);
        let wsl_card = summary_card(
            "overview-wsl-card",
            IconName::Terminal,
            "WSL",
            wsl_headline,
            h_flex()
                .items_center()
                .gap_1()
                .child(status_indicator(
                    if running > 0 {
                        StatusTone::Success
                    } else if ready {
                        StatusTone::Muted
                    } else {
                        StatusTone::Danger
                    },
                    tr!(
                        "shell.wsl_count",
                        running = running,
                        total = wsl.distros.len()
                    ),
                    cx,
                ))
                .child(
                    div()
                        .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| {
                            cx.stop_propagation();
                        })
                        .child(
                            Button::new("overview-wsl-menu")
                                .ghost()
                                .xsmall()
                                .icon(IconName::Ellipsis)
                                .accessibility_label(tr!("overview.wsl_actions"))
                                .dropdown_menu(move |menu, _, _| {
                                    let weak = weak.clone();
                                    menu.item(
                                        PopupMenuItem::new(tr!("wsl.shutdown"))
                                            .disabled(!ready || locked)
                                            .on_click(move |_, _, cx| {
                                                let _ = weak.update(cx, |_, cx| {
                                                    cx.emit(OverviewAction::Shutdown)
                                                });
                                            }),
                                    )
                                }),
                        ),
                ),
            cx,
        )
        .hover(move |style| style.border_color(card_hover_border))
        .on_click(cx.listener(|this, _, _, cx| this.navigate(Route::Wsl, None, None, cx)))
        .child(metric_pair(
            "overview-wsl-cpu",
            "CPU",
            percent(snapshot.and_then(|s| s.wsl_cpu_percent)),
            cx,
        ))
        .child(metered_metric(
            "overview-wsl-memory",
            tr!("overview.memory"),
            snapshot.map_or_else(|| "—".into(), |s| task::bytes(s.wsl_memory_bytes)),
            wsl_mem_ratio,
            usage_tone(wsl_mem_ratio),
            cx,
        ))
        .child(metric_pair(
            "overview-wsl-storage",
            tr!("overview.storage"),
            opt_bytes(snapshot.and_then(|s| s.wsl_storage_bytes)),
            cx,
        ));
        let host_headline = snapshot.map_or_else(|| "—".into(), |_| task::bytes(host_used));
        let host_cpu_ratio = cpu.map(|value| (value as f32 / 100.0).clamp(0.0, 1.0));
        let host_card = summary_card(
            "overview-host-card",
            IconName::Cpu,
            &tr!("common.host"),
            host_headline,
            status_indicator(
                if cpu.is_some() {
                    StatusTone::Success
                } else {
                    StatusTone::Muted
                },
                format!("CPU {}", percent(cpu)),
                cx,
            ),
            cx,
        )
        .hover(move |style| style.border_color(card_hover_border))
        .on_click(cx.listener(|this, _, _, cx| this.navigate(Route::Settings, None, None, cx)))
        .child(metered_metric(
            "overview-host-cpu",
            "CPU",
            percent(cpu),
            host_cpu_ratio,
            usage_tone(host_cpu_ratio),
            cx,
        ))
        .child(metered_metric(
            "overview-host-memory",
            tr!("overview.memory"),
            memory,
            host_mem_ratio,
            usage_tone(host_mem_ratio),
            cx,
        ));
        let mut cards = h_flex()
            .id("overview-summaries")
            .test_support()
            .items_stretch()
            .gap_3()
            .child(host_card)
            .child(wsl_card);
        if self.has_wslc(cx) {
            let store = self.stores.wslc().read(cx);
            let active = store
                .snapshot()
                .sessions
                .iter()
                .filter(|session| session.is_active && session.is_accessible)
                .count();
            let wslc_mem_ratio = snapshot
                .filter(|_| host_total > 0)
                .and_then(|snapshot| ratio_u64(snapshot.wslc_memory_bytes, host_total));
            let wslc_headline = snapshot
                .and_then(|s| s.wslc_storage_bytes)
                .or_else(|| snapshot.map(|s| s.wslc_memory_bytes))
                .map_or_else(|| "—".into(), task::bytes);
            cards = cards.child(
                summary_card(
                    "overview-wslc-card",
                    IconName::Container,
                    "WSLC",
                    wslc_headline,
                    status_indicator(
                        if active > 0 {
                            StatusTone::Success
                        } else {
                            StatusTone::Warning
                        },
                        tr_count!("overview.active_sessions", active),
                        cx,
                    ),
                    cx,
                )
                .hover(move |style| style.border_color(card_hover_border))
                .on_click(cx.listener(|this, _, _, cx| this.navigate(Route::Wslc, None, None, cx)))
                .child(metric_pair(
                    "overview-wslc-cpu",
                    "CPU",
                    percent(snapshot.and_then(|s| s.wslc_cpu_percent)),
                    cx,
                ))
                .child(metered_metric(
                    "overview-wslc-memory",
                    tr!("overview.memory"),
                    snapshot.map_or_else(|| "—".into(), |s| task::bytes(s.wslc_memory_bytes)),
                    wslc_mem_ratio,
                    if active > 0 {
                        usage_tone(wslc_mem_ratio)
                    } else {
                        StatusTone::Warning
                    },
                    cx,
                ))
                .child(metric_pair(
                    "overview-wslc-storage",
                    tr!("overview.storage"),
                    opt_bytes(snapshot.and_then(|s| s.wslc_storage_bytes)),
                    cx,
                )),
            );
        }
        cards
    }
    fn featured(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.stores.wsl().read(cx);
        let distros = &store.snapshot().distros;
        let mut wsl_rows = v_flex().w_full();
        if distros.is_empty() {
            wsl_rows = wsl_rows.child(muted_sm(tr!("overview.no_distros"), cx).px_4().py_4());
        }
        let row_hover = cx.theme().list_hover;
        let wsl_ready = store.snapshot().environment == WslEnvironment::Ready;
        for (ix, distro) in distros.iter().take(5).enumerate() {
            let name = distro.name.clone();
            let row_name = name.clone();
            let distro_for_term = distro.clone();
            let can_terminal = wsl_ready
                && wsldesktop_core::wsl_lifecycle::command_available(
                    distro,
                    DistroCommand::Terminal,
                );
            let locked = cx
                .global::<AppServices>()
                .locks()
                .check([ResourceLock::WslDistroExclusive(distro.name.clone())])
                .is_err();
            let tone = if distro.is_orphaned {
                StatusTone::Danger
            } else if distro.state == DistroState::Running {
                StatusTone::Success
            } else {
                StatusTone::Muted
            };
            let disk_ratio = distro
                .allocated_bytes
                .zip(distro.capacity_bytes)
                .and_then(|(used, total)| ratio_u64(used, total));
            let disk_label = distro.allocated_bytes.map(task::bytes);
            wsl_rows = wsl_rows.child(
                v_flex()
                    .id(format!("overview-distro-row-{name}"))
                    .px_3()
                    .py_2()
                    .gap_1()
                    .when(ix > 0, |row| {
                        row.border_t_1().border_color(cx.theme().border)
                    })
                    .when(distro.is_managed || distro.is_orphaned, |row| {
                        row.opacity(0.68)
                    })
                    .hover(move |style| style.bg(row_hover))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.navigate(Route::Wsl, Some(row_name.clone()), None, cx)
                    }))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(status_dot(tone, cx))
                            .when(distro.is_default, |row| {
                                row.child(
                                    Icon::new(IconName::Star)
                                        .xsmall()
                                        .text_color(cx.theme().warning),
                                )
                            })
                            .child(
                                h_flex().flex_1().min_w_0().justify_start().child(
                                    Button::new(format!("overview-distro-{name}"))
                                        .ghost()
                                        .small()
                                        .label(name.clone())
                                        .max_w_full()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.navigate(Route::Wsl, Some(name.clone()), None, cx)
                                        })),
                                ),
                            )
                            .when_some(disk_label, |row, size| {
                                row.child(
                                    muted_xs(size, cx)
                                        .font_family(cx.theme().mono_font_family.clone())
                                        .flex_shrink_0(),
                                )
                            })
                            .when(can_terminal, |row| {
                                let term_id =
                                    format!("overview-distro-terminal-{}", distro_for_term.name);
                                row.child(
                                    div()
                                        .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .child(
                                            Button::new(term_id)
                                                .ghost()
                                                .xsmall()
                                                .icon(IconName::Terminal)
                                                .disabled(locked)
                                                .accessibility_label(tr!("overview.open_terminal"))
                                                .tooltip(tr!("overview.open_terminal"))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.error = this
                                                        .coordinator
                                                        .update(cx, |coordinator, cx| {
                                                            coordinator.instant_wsl(
                                                                distro_for_term.clone(),
                                                                DistroCommand::Terminal,
                                                                WslConfirmation::default(),
                                                                cx,
                                                            )
                                                        })
                                                        .err();
                                                    cx.notify();
                                                })),
                                        ),
                                )
                            }),
                    )
                    .when(disk_ratio.is_some(), |row| {
                        row.child(capacity_meter(disk_ratio, usage_tone(disk_ratio), cx))
                    }),
            );
        }
        let wsl = featured_panel(
            "overview-distros",
            &tr!("shell.wsl"),
            Button::new("overview-all-distros")
                .ghost()
                .xsmall()
                .label(tr!("overview.view_all"))
                .on_click(cx.listener(|this, _, _, cx| this.navigate(Route::Wsl, None, None, cx))),
            cx,
        )
        .child(wsl_rows);
        let mut task_rows = v_flex().w_full();
        let mut records = self
            .stores
            .tasks()
            .read(cx)
            .records()
            .iter()
            .collect::<Vec<_>>();
        records.sort_by_key(|record| std::cmp::Reverse((record.created_at, record.id)));
        if records.is_empty() {
            task_rows = task_rows.child(muted_sm(tr!("overview.no_tasks"), cx).px_4().py_4());
        }
        for (ix, record) in records.into_iter().take(3).enumerate() {
            let task_id = record.id;
            let tone = match record.state {
                TaskState::Running | TaskState::Queued => StatusTone::Primary,
                TaskState::Succeeded => StatusTone::Success,
                TaskState::Failed => StatusTone::Danger,
                TaskState::Interrupted | TaskState::Cancelled | TaskState::RecoveryRequired => {
                    StatusTone::Warning
                }
            };
            let active = task::is_active(record.state);
            let progress_ratio = task::progress_value(&record.progress).map(|v| v / 100.0);
            task_rows = task_rows.child(
                v_flex()
                    .id(("overview-task", record.id.value()))
                    .test_support()
                    .px_3()
                    .py_2()
                    .gap_1()
                    .when(ix > 0, |row| {
                        row.border_t_1().border_color(cx.theme().border)
                    })
                    .hover(move |style| style.bg(row_hover))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(OverviewAction::OpenTask(task_id));
                    }))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(status_dot(tone, cx))
                            .child(
                                h_flex().flex_1().min_w_0().justify_start().child(
                                    Button::new(("overview-task-open", record.id.value()))
                                        .ghost()
                                        .small()
                                        .label(task::kind(record.kind))
                                        .max_w_full()
                                        .on_click(cx.listener(move |_, _, _, cx| {
                                            cx.emit(OverviewAction::OpenTask(task_id));
                                        })),
                                ),
                            )
                            .child(muted_xs(task::state(record.state), cx).flex_shrink_0()),
                    )
                    .when(active, |row| {
                        row.child(capacity_meter(progress_ratio, StatusTone::Primary, cx))
                    }),
            );
        }
        let tasks = featured_panel(
            "overview-recent-tasks",
            &tr!("overview.recent_tasks"),
            Button::new("overview-all-tasks")
                .ghost()
                .xsmall()
                .label(tr!("overview.view_all"))
                .on_click(
                    cx.listener(|this, _, _, cx| this.navigate(Route::Tasks, None, None, cx)),
                ),
            cx,
        )
        .child(task_rows);
        let mut featured = h_flex()
            .id("overview-featured")
            .test_support()
            .items_stretch()
            .gap_3()
            .child(wsl);
        if self.has_wslc(cx) {
            let store = self.stores.wslc().read(cx);
            let mut container_rows = v_flex().w_full();
            let running = store
                .snapshot()
                .sessions
                .iter()
                .filter(|session| session.is_active && session.is_accessible)
                .flat_map(|session| store.resources(&session.id).unwrap_or_default().iter())
                .filter(|resource| resource.is_running())
                .take(5)
                .collect::<Vec<_>>();
            if running.is_empty() {
                container_rows =
                    container_rows.child(muted_sm(tr!("overview.standby"), cx).px_4().py_4());
            }
            for (ix, container) in running.into_iter().enumerate() {
                let target = WslcContainerRef::new(&container.session, &container.id);
                let row_target = target.clone();
                let session_name = container.session.clone();
                container_rows = container_rows.child(
                    h_flex()
                        .id(format!(
                            "overview-container-row-{}:{}",
                            target.session, target.id
                        ))
                        .px_3()
                        .py_2()
                        .items_center()
                        .gap_2()
                        .when(ix > 0, |row| {
                            row.border_t_1().border_color(cx.theme().border)
                        })
                        .hover(move |style| style.bg(row_hover))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.navigate(Route::Wslc, None, Some(row_target.clone()), cx)
                        }))
                        .child(status_dot(StatusTone::Success, cx))
                        .child(
                            h_flex().flex_1().min_w_0().justify_start().child(
                                Button::new(format!(
                                    "overview-container-{}:{}",
                                    target.session, target.id
                                ))
                                .ghost()
                                .small()
                                .label(container.name.clone())
                                .max_w_full()
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.navigate(Route::Wslc, None, Some(target.clone()), cx)
                                    },
                                )),
                            ),
                        )
                        .child(
                            muted_xs(session_name, cx)
                                .font_family(cx.theme().mono_font_family.clone())
                                .flex_shrink_0(),
                        ),
                );
            }
            let containers = featured_panel(
                "overview-containers",
                &tr!("overview.active_containers"),
                Button::new("overview-all-containers")
                    .ghost()
                    .xsmall()
                    .label(tr!("overview.view_all"))
                    .on_click(
                        cx.listener(|this, _, _, cx| this.navigate(Route::Wslc, None, None, cx)),
                    ),
                cx,
            )
            .child(container_rows);
            featured = featured.child(containers);
        }
        featured.child(tasks)
    }
}

fn warning_actions(
    owner: gpui_kit::WeakEntity<OverviewView>,
    warning: Warning,
    in_dialog: bool,
    focus: gpui_kit::FocusHandle,
) -> impl IntoElement {
    let suffix = format!("{}{}", if in_dialog { "expanded-" } else { "" }, warning.id);
    let review = warning.clone();
    let review_owner = owner.clone();
    let review_focus = focus.clone();
    h_flex()
        .gap_2()
        .child(
            Button::new(format!("overview-warning-open-{suffix}"))
                .when(
                    matches!(warning.target, WarningTarget::CrashLogs(_)),
                    |button| button.track_focus(&focus),
                )
                .small()
                .ghost()
                .label(if matches!(warning.target, WarningTarget::CrashLogs(_)) {
                    tr!("diagnostics.export_title")
                } else {
                    tr!("overview.review")
                })
                .on_click(move |_, window, cx| {
                    if in_dialog {
                        window.close_dialog(cx);
                    }
                    if matches!(review.target, WarningTarget::CrashLogs(_)) {
                        review_focus.focus(window, cx);
                    }
                    let _ = review_owner
                        .update(cx, |view, cx| view.review_warning(&review, window, cx));
                }),
        )
        .child(
            Button::new(format!("overview-warning-dismiss-{suffix}"))
                .small()
                .ghost()
                .icon(IconName::X)
                .accessibility_label(tr!("common.close"))
                .on_click(move |_, window, cx| {
                    if in_dialog {
                        window.close_dialog(cx);
                    }
                    let _ = owner.update(cx, |view, cx| view.dismiss_warning(&warning, cx));
                }),
        )
}

fn percent(percent: Option<f64>) -> String {
    percent.map_or_else(|| "—".into(), |percent| format!("{percent:.1}%"))
}
fn opt_bytes(bytes: Option<u64>) -> String {
    bytes.map_or_else(|| "—".into(), task::bytes)
}
fn metered_metric(
    id: &'static str,
    label: impl Into<gpui_kit::SharedString>,
    value: String,
    ratio: Option<f32>,
    tone: StatusTone,
    cx: &App,
) -> gpui_kit::Div {
    v_flex()
        .gap_1()
        .child(metric_pair(id, label, value, cx))
        .child(capacity_meter(ratio, tone, cx))
}
fn summary_card<S: IntoElement>(
    id: &'static str,
    icon: IconName,
    title: &str,
    headline: String,
    status: S,
    cx: &App,
) -> impl IntoElement + ParentElement + Styled + gpui_kit::StatefulInteractiveElement + use<S> {
    bubble_sheen_panel(id, cx)
        .flex_1()
        .min_w_0()
        .p_4()
        .gap_2p5()
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    h_flex()
                        .items_center()
                        .gap_1p5()
                        .min_w_0()
                        .child(
                            Icon::new(icon)
                                .xsmall()
                                .text_color(cx.theme().muted_foreground),
                        )
                        .child(
                            div()
                                .text_xs()
                                .font_semibold()
                                .text_color(cx.theme().muted_foreground)
                                .truncate()
                                .child(title.to_owned()),
                        ),
                )
                .child(status),
        )
        .child(
            div()
                .font_family(cx.theme().mono_font_family.clone())
                .text_xl()
                .font_semibold()
                .text_color(cx.theme().foreground)
                .child(headline),
        )
}
fn featured_panel<A: IntoElement>(
    id: &'static str,
    title: &str,
    action: A,
    cx: &App,
) -> impl IntoElement + ParentElement + Styled + use<A> {
    quiet_panel(id, cx)
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .gap_2()
                .px_3()
                .py_2()
                .border_b_1()
                .border_color(cx.theme().border)
                .child(
                    div()
                        .text_sm()
                        .font_semibold()
                        .text_color(cx.theme().foreground)
                        .truncate()
                        .child(title.to_owned()),
                )
                .child(action),
        )
}
impl Render for OverviewView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let hidden = self.stores.settings().read(cx).preferences().hide_wslc_nav;
        let wslc = self.stores.wslc().read(cx).snapshot();
        let promo = !hidden
            && matches!(
                wslc.environment,
                WslcEnvironment::NotInstalled | WslcEnvironment::UnsupportedVersion
            )
            && !self
                .stores
                .settings()
                .read(cx)
                .preferences()
                .dismissed_wslc_promo;
        let restricted = wslc
            .sessions
            .iter()
            .any(|session| session.is_active && !session.is_accessible)
            && !wslc
                .sessions
                .iter()
                .any(|session| session.is_active && session.is_accessible);
        let guidance = if hidden {
            None
        } else if restricted {
            Some("overview.inaccessible_sessions")
        } else {
            match wslc.environment {
                WslcEnvironment::PermissionDenied => Some("wslc.permission_body"),
                WslcEnvironment::DisabledByPolicy => Some("wslc.policy_body"),
                WslcEnvironment::ServiceUnavailable => Some("wslc.service_body"),
                _ => None,
            }
        };
        let wsl_guide = match self.stores.wsl().read(cx).snapshot().environment {
            WslEnvironment::NotInstalled => Some("wsl.missing_body"),
            WslEnvironment::ServiceUnavailable => Some("wsl.service_body"),
            WslEnvironment::Ready => None,
        };
        div()
            .relative()
            .size_full()
            .min_h_0()
            .child(
                div()
                    .id("overview-view")
                    .test_support()
                    .size_full()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .pr_2()
                    .child(
                        v_flex()
                            .gap_4()
                            .pb_3()
                            .child(self.header(cx))
                            .child(self.banners(cx))
                            .child(self.summaries(cx))
                            .child(self.featured(cx))
                            .when(
                                self.snapshot
                                    .as_ref()
                                    .is_some_and(|snapshot| !snapshot.warnings.is_empty()),
                                |view| {
                                    view.child(
                                        v_flex()
                                            .id("overview-partial-telemetry")
                                            .test_support()
                                            .gap_1()
                                            .text_sm()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(tr!("overview.partial_telemetry"))
                                            .children(
                                                self.snapshot
                                                    .as_ref()
                                                    .into_iter()
                                                    .flat_map(|snapshot| {
                                                        snapshot.warnings.iter().take(2)
                                                    })
                                                    .map(|error| {
                                                        div().child(wsldesktop_ui::error::render(
                                                            error,
                                                        ))
                                                    }),
                                            ),
                                    )
                                },
                            )
                            .when_some(wsl_guide, |view, key| {
                                view.child(
                                    v_flex().gap_2().child(muted_sm(tr!(key), cx)).child(
                                        Button::new("overview-open-wsl")
                                            .small()
                                            .ghost()
                                            .label(tr!("overview.open_distros"))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.navigate(Route::Wsl, None, None, cx)
                                            })),
                                    ),
                                )
                            })
                            .when_some(guidance, |view, key| {
                                view.child(
                                    muted_sm(tr!(key), cx)
                                        .id("overview-wslc-guidance")
                                        .test_support(),
                                )
                            })
                            .when_some(self.snapshot.as_ref(), |view, snapshot| {
                                view.child(
                                    h_flex()
                                        .id("overview-volumes")
                                        .test_support()
                                        .items_stretch()
                                        .gap_3()
                                        .children(snapshot.disks.iter().map(|disk| {
                                            let used =
                                                disk.total_bytes.saturating_sub(disk.free_bytes);
                                            let ratio = ratio_u64(used, disk.total_bytes);
                                            let tone = if disk.free_bytes < 10 * 1024 * 1024 * 1024
                                            {
                                                StatusTone::Warning
                                            } else {
                                                usage_tone(ratio)
                                            };
                                            v_flex()
                                                .flex_1()
                                                .min_w_0()
                                                .px_3()
                                                .py_2()
                                                .gap_1()
                                                .bg(cx.theme().muted.opacity(0.65))
                                                .border_1()
                                                .border_color(cx.theme().border.opacity(0.8))
                                                .rounded(cx.theme().radius)
                                                .child(
                                                    h_flex()
                                                        .items_center()
                                                        .justify_between()
                                                        .gap_2()
                                                        .child(
                                                            h_flex()
                                                                .items_center()
                                                                .gap_1p5()
                                                                .min_w_0()
                                                                .child(
                                                                    Icon::new(IconName::HardDrive)
                                                                        .xsmall()
                                                                        .text_color(
                                                                            cx.theme()
                                                                                .muted_foreground,
                                                                        ),
                                                                )
                                                                .child(
                                                                    div()
                                                                        .font_family(
                                                                            cx.theme()
                                                                                .mono_font_family
                                                                                .clone(),
                                                                        )
                                                                        .text_xs()
                                                                        .text_color(
                                                                            cx.theme()
                                                                                .muted_foreground,
                                                                        )
                                                                        .truncate()
                                                                        .child(tr!(
                                                                            "overview.disk_free",
                                                                            root =
                                                                                disk.root.display(),
                                                                            free = task::bytes(
                                                                                disk.free_bytes
                                                                            ),
                                                                            total = task::bytes(
                                                                                disk.total_bytes
                                                                            )
                                                                        )),
                                                                ),
                                                        ),
                                                )
                                                .child(capacity_meter(ratio, tone, cx))
                                        })),
                                )
                            })
                            .when(promo, |view| {
                                view.child(
                                    surface_panel("overview-wslc-promo", cx)
                                        .flex_row()
                                        .items_center()
                                        .gap_3()
                                        .px_4()
                                        .py_3()
                                        .child(
                                            Icon::new(IconName::Container)
                                                .small()
                                                .text_color(cx.theme().primary),
                                        )
                                        .child(
                                            muted_sm(tr!("overview.wslc_promo"), cx)
                                                .flex_1()
                                                .min_w_0(),
                                        )
                                        .child(
                                            Button::new("overview-dismiss-promo")
                                                .small()
                                                .ghost()
                                                .icon(IconName::X)
                                                .accessibility_label(tr!("common.close"))
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.stores.settings().update(
                                                        cx,
                                                        |store, cx| {
                                                            let mut settings =
                                                                store.preferences().clone();
                                                            settings.dismissed_wslc_promo = true;
                                                            store.set_preferences(settings, cx);
                                                        },
                                                    )
                                                })),
                                        ),
                                )
                            }),
                    ),
            )
            .vertical_scrollbar(&self.scroll)
    }
}
