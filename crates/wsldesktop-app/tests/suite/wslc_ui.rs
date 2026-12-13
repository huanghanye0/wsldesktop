use crate::support::{
    UiFixture, UiFixtureOptions, contained, lock_ui, roundtrip_with_layout, wait_app,
};
use gpui_kit::{
    App, MouseButton, ScrollDelta, TestAppContext, Window,
    component::{Theme, ThemeMode},
    point, px, size,
    test::{TestEventExt, TestQueryExt, TestWindowExt},
};
use std::{sync::Arc, time::Duration};
use wsldesktop_app::services::AppServices;
use wsldesktop_core::{
    ports::{WslcAction, WslcEnvironment, WslcResource, WslcSession, WslcSnapshot},
    resource_lock::{ResourceLock, WslcResourceKind},
    settings::{AppSettings, LocalePreference},
    task::{TaskId, TaskKind, TaskState},
    test_support::FakeWslcGateway,
    wslc::{WslcStreamRequest, credentials::RegistryCredential, resources::ResourceOperation},
};

const WIN_SIZES: [(f32, f32); 2] = [(960., 620.), (1280., 800.)];
const LOCALES: [LocalePreference; 2] = [LocalePreference::En, LocalePreference::ZhCn];

fn res(kind: WslcResourceKind, id: &str, name: &str, props: serde_json::Value) -> WslcResource {
    WslcResource::new("sandbox", kind, id, name).with_properties(props.as_object().unwrap().clone())
}

fn open_wslc(
    cx: &mut TestAppContext,
    env: WslcEnvironment,
    locale: LocalePreference,
    (w, h): (f32, f32),
) -> UiFixture {
    let mut snapshot = WslcSnapshot::new(env);
    let resources = if env == WslcEnvironment::Ready {
        let mut s = WslcSession::new("sandbox");
        s.is_active = true;
        s.runtime_id = Some(42);
        let mut admin = WslcSession::new("wslc-cli-admin-user");
        admin.is_active = true;
        admin.is_accessible = false;
        snapshot.sessions = vec![s, admin];
        vec![
            res(
                WslcResourceKind::Container,
                "worker",
                "Alpha",
                serde_json::json!({"State":"running","Image":"alpine"}),
            ),
            res(
                WslcResourceKind::Container,
                "other",
                "Omega",
                serde_json::json!({"State":"exited","Image":"busybox"}),
            ),
        ]
    } else {
        vec![]
    };
    let wslc = Arc::new(
        FakeWslcGateway::default()
            .with_snapshot(snapshot.clone())
            .with_resources(resources),
    );
    wslc.runs()
        .set_response("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".into());
    let mut settings = AppSettings::default();
    settings.locale_preference = locale;
    let ui = UiFixture::open(
        cx,
        UiFixtureOptions {
            dimensions: size(w, h),
            settings,
            wslc,
            ..Default::default()
        },
    );
    ui.inspect(cx, |win, cx| {
        win.activate_window();
        win.render_frame(cx);
        win.click("nav-containers", cx);
    });
    wait_app(cx, |cx| {
        ui.coordinator.read(cx).stores().wslc().read(cx).snapshot() == &snapshot
    });
    if env == WslcEnvironment::Ready {
        wait_app(cx, |cx| {
            let store = ui.coordinator.read(cx).stores().wslc().read(cx);
            store.resources("sandbox").is_some() && !store.is_refreshing_resources("sandbox")
        });
    }
    ui
}

fn set_resources(ui: &UiFixture, cx: &mut TestAppContext, resources: Vec<WslcResource>) {
    ui.wslc.resources().set_response(resources.clone());
    ui.wslc
        .inspect()
        .set_response(resources.iter().map(|r| r.properties().clone()).collect());
    let wslc = ui
        .coordinator
        .read_with(cx, |c, _| c.stores().wslc().clone());
    wslc.update(cx, |s, cx| s.set_resources("sandbox".into(), resources, cx));
    cx.run_until_parked();
}

fn click_label(ui: &UiFixture, cx: &mut TestAppContext, label: &str) {
    ui.inspect(cx, |w, cx| {
        let p = w.find_by_label(label).bounds().center();
        w.pointer_down(p, MouseButton::Left, cx);
        w.pointer_up(p, MouseButton::Left, cx);
    });
    cx.run_until_parked();
}

fn menu_item(ui: &UiFixture, cx: &mut TestAppContext, label: &str) {
    ui.click(cx, "wslc-resource-actions");
    click_label(ui, cx, label);
}

fn wait_idle(ui: &UiFixture, cx: &mut TestAppContext) {
    wait_app(cx, |cx| {
        !ui.coordinator.read(cx).stores().wslc().read(cx).is_acting()
    });
}

fn load_docker_registry(ui: &UiFixture, cx: &mut TestAppContext) {
    ui.wslc
        .registry_index()
        .set_response(vec![RegistryCredential::new(
            "https://index.docker.io/v1/",
            "alice",
        )]);
    ui.coordinator
        .read_with(cx, |c, _| c.stores().wslc().clone())
        .update(cx, |s, cx| s.request_registries(cx));
    wait_app(cx, |cx| {
        !ui.coordinator
            .read(cx)
            .stores()
            .wslc()
            .read(cx)
            .registries()
            .is_empty()
    });
}

fn open_run_for_worker(ui: &UiFixture, cx: &mut TestAppContext) {
    ui.click(cx, "wslc-row-open-worker");
    ui.press(cx, "escape");
    ui.click(cx, "wslc-run");
}

fn scroll_run_bottom(w: &mut Window, cx: &mut App) {
    w.scroll(
        "wslc-run-scroll",
        ScrollDelta::Pixels(point(px(0.), px(-3000.))),
        cx,
    );
}

fn log_stream_count(ui: &UiFixture) -> usize {
    ui.wslc
        .streams()
        .calls()
        .iter()
        .filter(|(_, r)| matches!(r, WslcStreamRequest::Logs { .. }))
        .count()
}

#[gpui_kit::test]
fn standby_and_degraded_views_do_not_wake_sessions(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    for (env, id) in [
        (WslcEnvironment::Standby, "wslc-standby"),
        (WslcEnvironment::NotInstalled, "wslc-missing"),
        (WslcEnvironment::UnsupportedVersion, "wslc-unsupported"),
        (WslcEnvironment::DisabledByPolicy, "wslc-policy"),
        (WslcEnvironment::ServiceUnavailable, "wslc-service"),
        (WslcEnvironment::PermissionDenied, "wslc-permission"),
    ] {
        for locale in LOCALES {
            let ui = open_wslc(cx, env, locale, (960., 620.));
            ui.inspect(cx, |w, _| {
                assert!(w.find(id).visible());
                contained(w, "page-content", &["wslc-view"]);
                contained(w, "wslc-view", &["wslc-toolbar", id]);
            });
            assert!(ui.wslc.actions().calls().is_empty());
            assert!(ui.wslc.resources().calls().is_empty());
            assert!(ui.wslc.streams().calls().is_empty());
            if env == WslcEnvironment::Standby {
                ui.click(cx, "wslc-start-default");
                wait_app(cx, |_| ui.wslc.actions().calls().len() == 1);
                assert_eq!(ui.wslc.actions().calls(), [WslcAction::StartDefaultSession]);
            }
            ui.close(cx);
        }
    }
}

#[gpui_kit::test]
fn containers_drawer_and_run_form_fit_the_production_window(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    for dims in WIN_SIZES {
        for locale in LOCALES {
            let ui = open_wslc(cx, WslcEnvironment::Ready, locale, dims);
            ui.inspect(cx, |w, _| {
                contained(w, "wslc-view", &["wslc-master"]);
                assert!(w.try_find("wslc-detail").is_none());
                assert!(w.find("wslc-row-worker").visible());
                assert!(w.find("wslc-row-other").visible());
                let (master, rw, ro) = (
                    w.find("wslc-master").bounds(),
                    w.find("wslc-row-worker").bounds(),
                    w.find("wslc-row-other").bounds(),
                );
                assert!((rw.size.width - ro.size.width).abs() <= px(1.));
                assert!(rw.size.width > master.size.width * 0.8);
            });
            ui.click(cx, "wslc-row-open-worker");
            ui.inspect(cx, |w, _| {
                assert!(w.find("wslc-detail").visible());
                assert!(w.find("wslc-drawer-header").visible());
                assert!(w.find("wslc-drawer-close").visible());
                contained(w, "wslc-view", &["wslc-detail"]);
                contained(w, "wslc-detail", &["wslc-inspector"]);
                assert!(w.find("wslc-inspector").bounds().size.height > px(200.));
            });
            ui.click(cx, "wslc-drawer-next");
            ui.click(cx, "wslc-drawer-prev");
            ui.press(cx, "escape");
            ui.inspect(cx, |w, _| assert!(w.try_find("wslc-detail").is_none()));
            ui.click(cx, "wslc-row-open-worker");
            ui.click(cx, "wslc-drawer-close");
            ui.inspect(cx, |w, _| assert!(w.try_find("wslc-detail").is_none()));
            ui.click(cx, "wslc-run");
            ui.inspect(cx, |w, _| {
                assert_eq!(w.find("wslc-run-image").value(), Some("alpine"));
                contained(w, "main-window", &["wslc-run-dialog"]);
                contained(
                    w,
                    "wslc-run-dialog",
                    &["wslc-run-actions", "wslc-run-scroll"],
                );
                assert!(
                    w.find("wslc-run-scroll").bounds().bottom()
                        <= w.find("wslc-run-actions").bounds().top() + px(1.)
                );
            });
            ui.click(cx, "wslc-run-add-port");
            roundtrip_with_layout(
                ui.handle,
                &ui.coordinator,
                cx,
                &[
                    ("wslc-run-cancel", "Cancel", "取消"),
                    ("wslc-run-confirm", "Run", "运行"),
                ],
                |w| {
                    contained(
                        w,
                        "wslc-run-dialog",
                        &["wslc-run-scroll", "wslc-run-actions"],
                    );
                    contained(w, "wslc-run-scroll", &["wslc-run-image"]);
                },
            );
            ui.inspect(cx, |w, _| {
                assert_eq!(w.find("wslc-run-host-port-1").value(), Some("8080"));
                assert_eq!(w.find("wslc-run-container-port-1").value(), Some("80"));
            });
            ui.click(cx, "wslc-run-confirm");
            wait_app(cx, |cx| {
                ui.coordinator
                    .read(cx)
                    .stores()
                    .tasks()
                    .read(cx)
                    .records()
                    .iter()
                    .any(|r| r.state == TaskState::Succeeded)
            });
            let calls = ui.wslc.runs().calls();
            assert_eq!(calls.len(), 1);
            assert_eq!(calls[0].0, "sandbox");
            assert_eq!(calls[0].1.image, "alpine");
            assert_eq!(calls[0].1.ports.len(), 1);
            ui.close(cx);
        }
    }
}

#[gpui_kit::test]
fn keyboard_navigation_reaches_containers_outside_the_virtual_viewport(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    let ui = open_wslc(
        cx,
        WslcEnvironment::Ready,
        LocalePreference::En,
        (960., 620.),
    );
    let resources: Vec<_> = (0..40)
        .map(|ix| {
            res(
                WslcResourceKind::Container,
                &format!("worker-{ix}"),
                &format!("Worker {ix}"),
                serde_json::json!({"State":"running","Image":format!("image-{ix}")}),
            )
        })
        .collect();
    set_resources(&ui, cx, resources);
    ui.inspect(cx, |w, _| {
        assert!(w.try_find("wslc-row-worker-39").is_none())
    });
    ui.click(cx, "wslc-row-open-worker-0");
    ui.press(cx, "escape");
    ui.press(cx, "end");
    ui.inspect(cx, |w, _| assert!(w.find("wslc-row-worker-39").visible()));
    ui.click(cx, "wslc-run");
    ui.inspect(cx, |w, cx| {
        assert_eq!(w.find("wslc-run-image").value(), Some("image-39"));
        w.press("escape", cx);
    });
    ui.click(cx, "wslc-row-open-worker-39");
    ui.press(cx, "escape");
    ui.press(cx, "home");
    ui.inspect(cx, |w, _| assert!(w.find("wslc-row-worker-0").visible()));
    ui.close(cx);
}

#[gpui_kit::test]
fn resumed_logs_copy_each_history_line_once(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    let ui = open_wslc(
        cx,
        WslcEnvironment::Ready,
        LocalePreference::En,
        (960., 620.),
    );
    ui.wslc
        .set_log_history(vec!["first".into(), "second".into()]);
    ui.click(cx, "wslc-row-open-worker");
    for expected_streams in [1, 2] {
        wait_app(cx, |_| log_stream_count(&ui) == expected_streams);
        cx.executor().advance_clock(Duration::from_millis(100));
        cx.run_until_parked();
        ui.click(cx, "wslc-log-copy");
        cx.read(|cx| {
            assert_eq!(
                cx.read_from_clipboard().unwrap().text().unwrap(),
                "first\nsecond"
            )
        });
        if expected_streams == 1 {
            for tab in ["Inspect", "Logs"] {
                ui.inspect(cx, |w, cx| {
                    let off = w.find_by_label(tab).bounds().center()
                        - w.find("wslc-inspector").bounds().origin;
                    w.click_at("wslc-inspector", off, cx);
                });
                cx.run_until_parked();
            }
        }
    }
    ui.close(cx);
}

#[gpui_kit::test]
fn resource_tables_and_creation_forms_fit_both_locales_and_window_sizes(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    for dims in WIN_SIZES {
        for locale in LOCALES {
            let ui = open_wslc(cx, WslcEnvironment::Ready, locale, dims);
            set_resources(
                &ui,
                cx,
                vec![
                    res(
                        WslcResourceKind::Image,
                        "image",
                        "alpine:3.21",
                        serde_json::json!({
                            "Id":"image","Repository":"alpine","Tag":"3.21","Containers":"1","Size":8388608
                        }),
                    ),
                    res(
                        WslcResourceKind::Volume,
                        "disk",
                        "disk",
                        serde_json::json!({
                            "Name":"disk","Driver":"vhd","Status":{"HostPath":"D:\\volumes\\disk.vhdx","SizeBytes":"8589934592"}
                        }),
                    ),
                    res(
                        WslcResourceKind::Network,
                        "network",
                        "private",
                        serde_json::json!({
                            "Id":"network","Name":"private","Driver":"bridge","IPAM":{"Config":[{"Subnet":"10.42.0.0/24"}]},"Containers":{}
                        }),
                    ),
                ],
            );
            load_docker_registry(&ui, cx);
            for (nav, cell, en, zh) in [
                (
                    "nav-images",
                    "wslc-resource-cell-alpine:3.21-0",
                    "Pull image",
                    "拉取镜像",
                ),
                (
                    "nav-volumes",
                    "wslc-resource-cell-disk-0",
                    "Create volume",
                    "创建卷",
                ),
                (
                    "nav-networks",
                    "wslc-resource-cell-network-0",
                    "Create network",
                    "创建网络",
                ),
                (
                    "nav-registries",
                    "wslc-resource-cell-https://index.docker.io/v1/-0",
                    "Sign in",
                    "登录",
                ),
            ] {
                ui.click(cx, nav);
                ui.wait_for(cx, cell);
                ui.inspect(cx, |w, _| {
                    contained(w, "wslc-view", &["wslc-resources-view"]);
                    contained(
                        w,
                        "wslc-resources-view",
                        &["wslc-resource-table", "wslc-resource-create"],
                    );
                });
                ui.click(cx, "wslc-resource-create");
                roundtrip_with_layout(
                    ui.handle,
                    &ui.coordinator,
                    cx,
                    &[
                        ("wslc-resource-cancel", "Cancel", "取消"),
                        ("wslc-resource-confirm", en, zh),
                    ],
                    |w| {
                        contained(
                            w,
                            "wslc-resource-dialog",
                            &[
                                "wslc-resource-form",
                                "wslc-resource-confirm",
                                "wslc-resource-cancel",
                            ],
                        )
                    },
                );
                ui.inspect(cx, |w, cx| {
                    contained(w, "main-window", &["wslc-resource-dialog"]);
                    contained(
                        w,
                        "wslc-resource-dialog",
                        &["wslc-resource-form", "wslc-resource-confirm"],
                    );
                    w.press("escape", cx);
                });
                cx.run_until_parked();
            }
            ui.close(cx);
        }
    }
}

#[gpui_kit::test]
fn empty_resource_guidance_and_run_disclosure_survive_locale_and_theme_changes(
    cx: &mut TestAppContext,
) {
    let _guard = lock_ui();
    for dims in WIN_SIZES {
        for locale in LOCALES {
            let ui = open_wslc(cx, WslcEnvironment::Ready, locale, dims);
            for mode in [ThemeMode::Light, ThemeMode::Dark] {
                cx.update(|cx| Theme::change(mode, None, cx));
                for (nav, en, zh) in [
                    ("nav-images", "No images to display", "暂无可显示的镜像"),
                    ("nav-volumes", "No volumes to display", "暂无可显示的卷"),
                    ("nav-networks", "No networks to display", "暂无可显示的网络"),
                    (
                        "nav-registries",
                        "No registries to display",
                        "暂无可显示的镜像仓库",
                    ),
                ] {
                    ui.click(cx, nav);
                    ui.wait_for(cx, "wslc-resource-empty");
                    ui.inspect(cx, |w, _| {
                        assert_eq!(
                            w.find("wslc-resource-empty").label(),
                            Some(if locale == LocalePreference::En {
                                en
                            } else {
                                zh
                            })
                        );
                        contained(
                            w,
                            "wslc-resources-view",
                            &["wslc-resource-empty", "wslc-resource-create"],
                        );
                    });
                }
                ui.click(cx, "nav-containers");
                open_run_for_worker(&ui, cx);
                ui.inspect(cx, |w, cx| {
                    assert_eq!(w.find("wslc-run-session").label(), Some("sandbox"));
                    contained(w, "wslc-run-dialog", &["wslc-run-session"]);
                    scroll_run_bottom(w, cx);
                    w.click("wslc-run-advanced", cx);
                    assert_eq!(w.find("wslc-run-advanced").expanded(), Some(true));
                    assert!(w.try_find("wslc-run-command").is_some());
                    w.click("wslc-run-advanced", cx);
                    assert_eq!(w.find("wslc-run-advanced").expanded(), Some(false));
                    assert!(w.try_find("wslc-run-command").is_none());
                    assert_eq!(w.find("wslc-run-image").value(), Some("alpine"));
                    w.press("escape", cx);
                    assert!(w.try_find("wslc-run-dialog").is_none());
                    assert_eq!(w.find("wslc-run").focused(), Some(true));
                });
                assert!(ui.wslc.actions().calls().is_empty());
                assert!(ui.wslc.runs().calls().is_empty());
            }
            ui.close(cx);
        }
    }
}

#[gpui_kit::test]
fn run_dialog_auto_expands_advanced_section_on_validation_error(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    let ui = open_wslc(
        cx,
        WslcEnvironment::Ready,
        LocalePreference::En,
        (1280., 800.),
    );
    open_run_for_worker(&ui, cx);
    ui.inspect(cx, |w, cx| {
        w.click("wslc-run-image", cx);
        w.input("alpine:latest", cx);
        scroll_run_bottom(w, cx);
        w.click("wslc-run-advanced", cx);
        assert_eq!(w.find("wslc-run-advanced").expanded(), Some(true));
        scroll_run_bottom(w, cx);
        w.click("wslc-run-cpus", cx);
        w.input("not-a-number", cx);
        w.click("wslc-run-advanced", cx);
        assert_eq!(w.find("wslc-run-advanced").expanded(), Some(false));
    });
    ui.click(cx, "wslc-run-confirm");
    ui.inspect(cx, |w, _| {
        assert_eq!(w.find("wslc-run-advanced").expanded(), Some(true));
        assert!(w.try_find("wslc-run-cpus").is_some());
    });
    ui.close(cx);
}

#[gpui_kit::test]
fn run_container_fields_have_localized_accessible_names(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    for dims in WIN_SIZES {
        for locale in LOCALES {
            let ui = open_wslc(cx, WslcEnvironment::Ready, locale, dims);
            open_run_for_worker(&ui, cx);
            ui.click(cx, "wslc-run-add-port");
            ui.inspect(cx, |w, _| {
                for (id, en, zh) in [
                    ("wslc-run-restart", "Restart policy", "重启策略"),
                    ("wslc-run-mode", "Run mode", "运行方式"),
                    ("wslc-run-ip-1", "Host IP", "宿主机 IP"),
                    ("wslc-run-host-port-1", "Host port", "宿主机端口"),
                    ("wslc-run-container-port-1", "Container port", "容器端口"),
                    ("wslc-run-protocol-1", "Protocol", "协议"),
                ] {
                    assert_eq!(
                        w.find(id).label(),
                        Some(if locale == LocalePreference::En {
                            en
                        } else {
                            zh
                        }),
                        "{id}"
                    );
                }
            });
            assert!(ui.wslc.runs().calls().is_empty());
            ui.close(cx);
        }
    }
}

#[gpui_kit::test]
fn vhd_volume_deletion_requires_visible_disk_consent(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    for locale in LOCALES {
        for dims in WIN_SIZES {
            let ui = open_wslc(cx, WslcEnvironment::Ready, locale, dims);
            set_resources(
                &ui,
                cx,
                vec![res(
                    WslcResourceKind::Volume,
                    "disk",
                    "disk",
                    serde_json::json!({
                        "Name":"disk","Driver":"vhd","Status":{"HostPath":"D:\\volumes\\disk.vhdx","SizeBytes":"8589934592"}
                    }),
                )],
            );
            ui.click(cx, "nav-volumes");
            ui.wait_for(cx, "wslc-resource-cell-disk-0");
            ui.click(cx, "wslc-resource-cell-disk-0");
            menu_item(&ui, cx, &wsldesktop_ui::tr!("wslc_resource.delete_entry"));
            ui.wait_for(cx, "wslc-vhd-host-path");
            roundtrip_with_layout(
                ui.handle,
                &ui.coordinator,
                cx,
                &[
                    ("wslc-resource-close", "Cancel", "取消"),
                    (
                        "wslc-resource-delete-confirm",
                        "Delete VHD volume",
                        "删除 VHD 卷",
                    ),
                ],
                |w| {
                    contained(
                        w,
                        "wslc-resource-confirmation",
                        &[
                            "wslc-vhd-host-path",
                            "wslc-vhd-destruction-consent",
                            "wslc-resource-confirmation-actions",
                        ],
                    );
                },
            );
            ui.inspect(cx, |w, cx| {
                assert_eq!(
                    w.find("wslc-resource-delete-confirm").disabled(),
                    Some(true)
                );
                assert_eq!(
                    w.find("wslc-vhd-host-path").label(),
                    Some("D:\\volumes\\disk.vhdx")
                );
                contained(w, "main-window", &["wslc-resource-confirmation"]);
                contained(
                    w,
                    "wslc-resource-confirmation",
                    &[
                        "wslc-vhd-destruction-consent",
                        "wslc-resource-confirmation-actions",
                    ],
                );
                w.press("enter", cx);
            });
            assert!(ui.wslc.resource_operations().calls().is_empty());
            ui.click(cx, "wslc-vhd-destruction-consent");
            ui.inspect(cx, |w, _| {
                assert_ne!(
                    w.find("wslc-resource-delete-confirm").disabled(),
                    Some(true)
                )
            });
            ui.click(cx, "wslc-resource-delete-confirm");
            wait_idle(&ui, cx);
            assert_eq!(
                ui.wslc.resource_operations().calls(),
                [(
                    "sandbox".into(),
                    ResourceOperation::Remove {
                        kind: WslcResourceKind::Volume,
                        id: "disk".into()
                    }
                )]
            );
            ui.inspect(cx, |w, _| {
                assert!(w.try_find("wslc-resource-confirmation").is_none())
            });
            ui.close(cx);
        }
    }
}

#[gpui_kit::test]
fn standby_registry_browsing_and_logout_do_not_wake_a_session(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    for locale in LOCALES {
        let ui = open_wslc(cx, WslcEnvironment::Standby, locale, (960., 620.));
        load_docker_registry(&ui, cx);
        ui.click(cx, "nav-registries");
        ui.wait_for(cx, "wslc-resource-cell-https://index.docker.io/v1/-0");
        ui.click(cx, "wslc-resource-cell-https://index.docker.io/v1/-0");
        ui.inspect(cx, |w, cx| {
            ui.coordinator.update(cx, |c, cx| {
                c.wslc_registry_logout("https://index.docker.io/v1/".into(), cx)
                    .unwrap();
            });
            w.render_frame(cx);
            w.click("wslc-resource-actions", cx);
            assert_eq!(
                w.find_by_label(&wsldesktop_ui::tr!("wslc_resource.logout"))
                    .disabled(),
                Some(true)
            );
            w.press("escape", cx);
        });
        cx.run_until_parked();
        wait_idle(&ui, cx);
        menu_item(&ui, cx, &wsldesktop_ui::tr!("wslc_resource.logout"));
        wait_idle(&ui, cx);
        assert_eq!(
            ui.wslc.registry_logouts().calls(),
            ["https://index.docker.io/v1/", "https://index.docker.io/v1/"]
        );
        assert!(ui.wslc.actions().calls().is_empty());
        assert!(ui.wslc.resources().calls().is_empty());
        assert!(ui.wslc.inspect().calls().is_empty());
        assert!(ui.wslc.streams().calls().is_empty());
        ui.close(cx);
    }
}

#[gpui_kit::test]
fn selecting_an_image_tag_prefills_that_tag_when_the_image_has_multiple_tags(
    cx: &mut TestAppContext,
) {
    let _guard = lock_ui();
    let ui = open_wslc(
        cx,
        WslcEnvironment::Ready,
        LocalePreference::En,
        (960., 620.),
    );
    set_resources(
        &ui,
        cx,
        vec![
            res(
                WslcResourceKind::Image,
                "image",
                "alpine:3.21",
                serde_json::json!({
                    "Id":"image","Repository":"alpine","Tag":"3.21","Containers":"0","Size":8388608
                }),
            ),
            res(
                WslcResourceKind::Image,
                "image",
                "alpine:latest",
                serde_json::json!({
                    "Id":"image","Repository":"alpine","Tag":"latest","Containers":"0","Size":8388608
                }),
            ),
        ],
    );
    ui.click(cx, "nav-images");
    click_label(&ui, cx, "alpine:latest");
    ui.click(cx, "wslc-resource-run");
    ui.inspect(cx, |w, cx| {
        assert_eq!(w.find("wslc-run-image").value(), Some("alpine:latest"));
        w.press("escape", cx);
    });
    ui.close(cx);
}

#[gpui_kit::test]
fn exclusive_session_work_disables_resource_creation_and_load(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    let ui = open_wslc(
        cx,
        WslcEnvironment::Ready,
        LocalePreference::En,
        (960., 620.),
    );
    ui.click(cx, "nav-images");
    let guard = cx.update(|cx| {
        cx.global::<AppServices>()
            .locks()
            .try_acquire(
                TaskId::new(999),
                TaskKind::WslcPrune,
                [ResourceLock::WslcSessionExclusive("sandbox".into())],
            )
            .unwrap()
    });
    for nav in [
        "nav-images",
        "nav-volumes",
        "nav-networks",
        "nav-registries",
    ] {
        ui.click(cx, nav);
        ui.inspect(cx, |w, _| {
            assert_eq!(w.find("wslc-resource-create").disabled(), Some(true));
            if nav == "nav-images" {
                assert_eq!(w.find("wslc-resource-load").disabled(), Some(true));
            }
        });
    }
    drop(guard);
    ui.inspect(cx, |w, _| {
        assert_ne!(w.find("wslc-resource-create").disabled(), Some(true))
    });
    ui.close(cx);
}

#[gpui_kit::test]
fn wslc_containers_and_resource_tables_adapt_to_window_width(cx: &mut TestAppContext) {
    let _guard = lock_ui();
    let mut measurements = Vec::new();
    for dims in [(960., 620.), (1600., 900.)] {
        let ui = open_wslc(cx, WslcEnvironment::Ready, LocalePreference::ZhCn, dims);
        set_resources(
            &ui,
            cx,
            vec![
                res(
                    WslcResourceKind::Container,
                    "c1",
                    "web",
                    serde_json::json!({"State":"running","Image":"nginx:alpine"}),
                ),
                res(
                    WslcResourceKind::Image,
                    "image",
                    "alpine:3.21",
                    serde_json::json!({"Id":"image","Repository":"alpine","Tag":"3.21","Containers":"1"}),
                ),
            ],
        );
        load_docker_registry(&ui, cx);
        let (mut search_w, mut images_span, mut registries_span) = (px(0.), px(0.), px(0.));
        ui.inspect(cx, |w, _| {
            search_w = w.find("wslc-container-search").bounds().size.width;
        });

        ui.click(cx, "nav-images");
        ui.wait_for(cx, "wslc-resource-cell-alpine:3.21-0");
        ui.inspect(cx, |_, _| {});
        cx.run_until_parked();
        ui.inspect(cx, |w, _| {
            let panel = w.find("wslc-resource-table").bounds();
            let last_col = w.find(("col-header", 3_usize)).bounds();
            let span = last_col.right() - panel.origin.x;
            assert!(
                span >= panel.size.width - px(16.),
                "wslc images columns did not expand to fill table: span={} panel={}",
                f32::from(span),
                f32::from(panel.size.width)
            );
            images_span = span;
        });

        ui.click(cx, "nav-registries");
        ui.wait_for(cx, "wslc-resource-cell-https://index.docker.io/v1/-0");
        ui.inspect(cx, |_, _| {});
        cx.run_until_parked();
        ui.inspect(cx, |w, _| {
            let panel = w.find("wslc-resource-table").bounds();
            let last_col = w.find(("col-header", 1_usize)).bounds();
            let span = last_col.right() - panel.origin.x;
            assert!(
                span >= panel.size.width - px(16.),
                "wslc registries columns did not expand to fill table: span={} panel={}",
                f32::from(span),
                f32::from(panel.size.width)
            );
            registries_span = span;
        });
        measurements.push((search_w, images_span, registries_span));
        ui.close(cx);
    }
    assert!(measurements[1].0 > measurements[0].0 + px(300.));
    assert!(measurements[1].1 > measurements[0].1 + px(400.));
    assert!(measurements[1].2 > measurements[0].2 + px(400.));
}
