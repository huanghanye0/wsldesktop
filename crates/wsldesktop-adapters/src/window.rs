#[cfg(windows)]
pub fn reveal(handle: std::num::NonZeroIsize) -> wsldesktop_core::error::DomainResult<()> {
    use windows::Win32::{
        Foundation::HWND,
        System::Threading::GetCurrentProcessId,
        UI::WindowsAndMessaging::{
            GetWindowThreadProcessId, IsWindowVisible, SW_SHOWNA, ShowWindow,
        },
    };
    use wsldesktop_core::error::{DomainError, ErrorKind};
    let window = HWND(handle.get() as *mut std::ffi::c_void);
    let mut owner = 0;
    unsafe {
        GetWindowThreadProcessId(window, Some(&mut owner));
    }
    if owner != unsafe { GetCurrentProcessId() } {
        return Err(DomainError::new(ErrorKind::CommandFailed));
    }
    if !unsafe { IsWindowVisible(window) }.as_bool() {
        unsafe {
            let _ = ShowWindow(window, SW_SHOWNA);
        }
    }
    if unsafe { IsWindowVisible(window) }.as_bool() {
        Ok(())
    } else {
        Err(DomainError::new(ErrorKind::CommandFailed))
    }
}
