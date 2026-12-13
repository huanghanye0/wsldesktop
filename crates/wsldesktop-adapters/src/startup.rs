use crate::write_io;
use std::{
    fs::{File, OpenOptions},
    io::Write,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};
use wsldesktop_core::{app_data_dir::AppDataDir, error::DomainResult};

struct Probe {
    file: Option<File>,
    path: Option<PathBuf>,
}
impl Drop for Probe {
    fn drop(&mut self) {
        self.file.take();
        if let Some(path) = self.path.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

pub fn prepare_data_dir(root: &AppDataDir) -> DomainResult<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    root.prepare()?;
    let issued = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let path = root.path().join(format!(
        ".wsldesktop-write-{}-{issued}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let fail = |error| write_io(root.path(), error);
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(fail)?;
    let mut probe = Probe {
        file: Some(file),
        path: Some(path),
    };
    let file = probe.file.as_mut().unwrap();
    file.write_all(b"1")
        .and_then(|_| file.sync_all())
        .map_err(fail)?;
    probe.file.take();
    std::fs::remove_file(probe.path.take().unwrap()).map_err(fail)
}

pub fn show_startup_error(title: &str, message: &str) {
    #[cfg(windows)]
    {
        use crate::command::windows::wide_str;
        use windows::{
            Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW},
            core::PCWSTR,
        };
        let title = wide_str(title);
        let message = wide_str(message);
        unsafe {
            MessageBoxW(
                None,
                PCWSTR(message.as_ptr()),
                PCWSTR(title.as_ptr()),
                MB_OK | MB_ICONERROR,
            );
        }
    }
    #[cfg(not(windows))]
    eprintln!("{title}: {message}");
}
