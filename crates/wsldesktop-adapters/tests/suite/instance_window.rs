use crate::support::assert_protected_dacl;
use std::{
    fs::{File, OpenOptions},
    io::{BufRead, BufReader, Read, Write},
    num::NonZeroIsize,
    os::windows::{io::AsRawHandle, process::CommandExt},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{ERROR_PIPE_BUSY, HANDLE, HWND, LPARAM, WPARAM},
        System::Threading::{CREATE_NO_WINDOW, GetCurrentThreadId},
        UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, DispatchMessageW, GetDesktopWindow,
            GetForegroundWindow, GetMessageW, IsWindowVisible, MSG, PostThreadMessageW,
            TranslateMessage, WM_QUIT, WS_EX_TOOLWINDOW, WS_POPUP,
        },
    },
    core::w,
};
use wsldesktop_adapters::instance::SingleInstance;
use wsldesktop_core::{
    error::ErrorKind,
    instance::{ActivationRequest, ShutdownOutcome},
};

fn namespace() -> String {
    static ISSUED: AtomicU64 = AtomicU64::new(1);
    format!(
        "WSLDesktop.Contract.{}.{}",
        std::process::id(),
        ISSUED.fetch_add(1, Ordering::Relaxed)
    )
}

fn acquire(ns: &str) -> SingleInstance {
    SingleInstance::acquire(ns).unwrap().unwrap()
}

fn activation_request() -> ActivationRequest {
    ActivationRequest::new(r"C:\Apps\wsldesktop.exe", r"D:\Portable\data")
}

fn open_pipe(pipe_name: &str) -> File {
    OpenOptions::new()
        .read(true)
        .write(true)
        .open(pipe_name)
        .unwrap()
}

fn write_frame(client: &mut File, bytes: &[u8]) {
    client
        .write_all(&(bytes.len() as u32).to_le_bytes())
        .unwrap();
    client.write_all(bytes).unwrap();
}

fn read_byte(client: &mut File) -> u8 {
    let mut response = [0];
    client.read_exact(&mut response).unwrap();
    response[0]
}

pub fn run_shutdown_child_host() {
    let Some(ns) = std::env::var_os("WSLDESKTOP_INSTANCE_TEST_NAMESPACE") else {
        return;
    };
    let primary = acquire(ns.to_str().unwrap());
    println!("INSTANCE_READY");
    let requests = primary.shutdown_requests();
    let deadline = Instant::now() + Duration::from_secs(15);
    let request = loop {
        if let Ok(req) = requests.try_recv() {
            break req;
        }
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(1));
    };
    request
        .respond(ShutdownOutcome::Completed)
        .recv_blocking()
        .unwrap()
        .unwrap();
    drop(primary);
}

#[test]
fn shutdown_without_a_primary_instance_succeeds_without_creating_one() {
    let ns = namespace();
    assert_eq!(
        SingleInstance::shutdown_running(&ns).unwrap(),
        ShutdownOutcome::NotRunning
    );
    assert!(acquire(&ns).activation_requests().is_empty());
}

#[test]
fn a_completed_shutdown_waits_for_the_other_process_to_exit_before_returning_success() {
    let ns = namespace();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "installer_shutdown_child_host",
            "--ignored",
            "--nocapture",
        ])
        .env("WSLDESKTOP_INSTANCE_TEST_NAMESPACE", &ns)
        .creation_flags(CREATE_NO_WINDOW.0)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let stdout = child.stdout.take().unwrap();
    let (ready, result) = mpsc::channel();
    let reader = thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            if line.unwrap().contains("INSTANCE_READY") {
                let _ = ready.send(());
            }
        }
    });
    result.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!(
        SingleInstance::shutdown_running(&ns).unwrap(),
        ShutdownOutcome::Completed
    );
    assert!(child.try_wait().unwrap().unwrap().success());
    reader.join().unwrap();
    assert!(SingleInstance::acquire(&ns).unwrap().is_some());
}

#[test]
fn shutdown_delivers_each_outcome_and_receipt_without_releasing_a_blocked_instance() {
    for outcome in [
        ShutdownOutcome::Completed,
        ShutdownOutcome::NonInterruptible,
        ShutdownOutcome::DirtyDraft,
        ShutdownOutcome::ActiveTasks,
        ShutdownOutcome::Failed,
    ] {
        let ns = namespace();
        let primary = acquire(&ns);
        let receiver = primary.shutdown_requests();
        let dest = ns.clone();
        let client = thread::spawn(move || SingleInstance::shutdown_running(&dest));
        let request = receiver.recv_blocking().unwrap();
        assert!(!request.is_expired());
        request.respond(outcome).recv_blocking().unwrap().unwrap();
        assert_eq!(client.join().unwrap().unwrap(), outcome);
        assert!(SingleInstance::acquire(&ns).unwrap().is_none());
        assert!(primary.activation_requests().is_empty());
        drop(primary);
        assert!(receiver.is_closed());
        assert!(SingleInstance::acquire(&ns).unwrap().is_some());
    }
}

#[test]
fn a_shutdown_force_payload_is_rejected_before_reaching_the_primary() {
    let primary = acquire(&namespace());
    let mut client = open_pipe(primary.pipe_name());
    write_frame(
        &mut client,
        br#"{"schema_version":1,"operation":"shutdown-running","force":true}"#,
    );
    assert!(ShutdownOutcome::from_wire(read_byte(&mut client)).is_err());
    client.write_all(&[1]).unwrap();
    assert!(primary.shutdown_requests().is_empty());
    assert!(primary.activation_requests().is_empty());
}

#[test]
fn a_single_instance_lease_forwards_activation_and_releases_its_mutex_on_drop() {
    let ns = namespace();
    let primary = acquire(&ns);
    assert!(SingleInstance::acquire(&ns).unwrap().is_none());
    let request = ActivationRequest::new(r"C:\Apps\WSLDesktop\wsldesktop.exe", r"D:\Portable\data");
    SingleInstance::activate(&ns, &request).unwrap();
    let receiver = primary.activation_requests();
    assert_eq!(receiver.try_recv().unwrap(), request);
    drop(primary);
    assert!(receiver.is_closed());
    assert!(acquire(&ns).activation_requests().is_empty());
}

#[test]
fn activation_acknowledgement_remains_available_until_the_client_reads_it() {
    let primary = acquire(&namespace());
    let request = activation_request();
    let mut client = open_pipe(primary.pipe_name());
    write_frame(&mut client, &serde_json::to_vec(&request).unwrap());
    let receiver = primary.activation_requests();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(received) = receiver.try_recv() {
            assert_eq!(received, request);
            break;
        }
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(1));
    }
    thread::sleep(Duration::from_millis(20));
    assert_eq!(read_byte(&mut client), 1);
    client.write_all(&[1]).unwrap();
}

#[test]
fn the_pipe_has_a_protected_dacl_granting_only_the_current_user() {
    let primary = acquire(&namespace());
    let client = open_pipe(primary.pipe_name());
    assert_protected_dacl(HANDLE(client.as_raw_handle()), false, true);
}

#[test]
fn dropping_the_primary_cancels_a_client_that_has_not_finished_its_receipt() {
    let primary = acquire(&namespace());
    let mut client = open_pipe(primary.pipe_name());
    write_frame(
        &mut client,
        &serde_json::to_vec(&activation_request()).unwrap(),
    );
    assert_eq!(read_byte(&mut client), 1);
    let (finished, result) = mpsc::channel();
    let worker = thread::spawn(move || {
        drop(primary);
        let _ = finished.send(());
    });
    result.recv_timeout(Duration::from_secs(2)).unwrap();
    worker.join().unwrap();
    drop(client);
}

#[test]
fn an_oversized_message_is_rejected_and_the_next_client_can_still_activate() {
    let ns = namespace();
    let primary = acquire(&ns);
    let mut client = open_pipe(primary.pipe_name());
    client.write_all(&u32::MAX.to_le_bytes()).unwrap();
    assert_eq!(read_byte(&mut client), 0);
    client.write_all(&[1]).unwrap();
    drop(client);
    assert!(primary.activation_requests().is_empty());
    let request = activation_request();
    SingleInstance::activate(&ns, &request).unwrap();
    assert_eq!(primary.activation_requests().try_recv().unwrap(), request);
}

#[test]
fn disconnected_clients_do_not_stop_later_activation_requests() {
    let ns = namespace();
    let primary = acquire(&ns);
    let deadline = Instant::now() + Duration::from_secs(5);
    for _ in 0..100 {
        let client = loop {
            match OpenOptions::new()
                .read(true)
                .write(true)
                .open(primary.pipe_name())
            {
                Ok(client) => break client,
                Err(err) if err.raw_os_error() == Some(ERROR_PIPE_BUSY.0 as i32) => {
                    assert!(Instant::now() < deadline);
                    thread::yield_now();
                }
                Err(err) => panic!("primary stopped accepting clients: {err}"),
            }
        };
        drop(client);
    }
    let request = activation_request();
    SingleInstance::activate(&ns, &request).unwrap();
    assert_eq!(primary.activation_requests().try_recv().unwrap(), request);
}

#[test]
fn activation_waits_for_the_primary_to_finish_binding_its_pipe() {
    let ns = namespace();
    let request = activation_request();
    let (started, ready) = mpsc::channel();
    let (finished, result) = mpsc::channel();
    let (ns_copy, req_copy) = (ns.clone(), request.clone());
    let client = thread::spawn(move || {
        started.send(()).unwrap();
        finished
            .send(SingleInstance::activate(&ns_copy, &req_copy))
            .unwrap();
    });
    ready.recv_timeout(Duration::from_secs(2)).unwrap();
    thread::sleep(Duration::from_millis(20));
    let primary = acquire(&ns);
    result
        .recv_timeout(Duration::from_secs(6))
        .unwrap()
        .unwrap();
    client.join().unwrap();
    assert_eq!(primary.activation_requests().try_recv().unwrap(), request);
}

#[test]
fn reveal_shows_an_owned_hidden_window_without_taking_the_foreground() {
    let (sender, receiver) = mpsc::sync_channel(1);
    let worker = thread::spawn(move || {
        let window = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                w!("STATIC"),
                w!("WSLDesktop visibility contract"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                None,
                None,
            )
        }
        .unwrap();
        sender
            .send((window.0 as isize, unsafe { GetCurrentThreadId() }))
            .unwrap();
        let mut msg = MSG::default();
        while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        unsafe { DestroyWindow(window) }.unwrap();
    });
    let (handle, thread_id) = receiver.recv_timeout(Duration::from_secs(5)).unwrap();
    let window = HWND(handle as *mut std::ffi::c_void);
    let before = unsafe { IsWindowVisible(window) }.as_bool();
    let foreground = unsafe { GetForegroundWindow() };
    let result = wsldesktop_adapters::window::reveal(NonZeroIsize::new(handle).unwrap());
    let visible = unsafe { IsWindowVisible(window) }.as_bool();
    let foreground_after = unsafe { GetForegroundWindow() };
    unsafe { PostThreadMessageW(thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) }.unwrap();
    worker.join().unwrap();
    assert!(!before);
    result.unwrap();
    assert!(visible);
    assert_eq!(foreground, foreground_after);
}

#[test]
fn reveal_rejects_a_window_owned_by_another_process() {
    let handle = NonZeroIsize::new(unsafe { GetDesktopWindow() }.0 as isize).unwrap();
    assert_eq!(
        wsldesktop_adapters::window::reveal(handle)
            .unwrap_err()
            .kind(),
        &ErrorKind::CommandFailed
    );
}
