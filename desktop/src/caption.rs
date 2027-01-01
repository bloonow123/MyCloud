//! Only the maximize button needs native non-client hit testing. The WebView
//! owns the rest of the caption; Tauri still owns the window's resize borders.
use windows_sys::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::Gdi::PtInRect,
        System::SystemServices::{SS_BLACKRECT, SS_NOTIFY},
        UI::{
            Input::KeyboardAndMouse::{
                GetCapture, ReleaseCapture, SetCapture, TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT,
                TrackMouseEvent,
            },
            Shell::{DefSubclassProc, SetWindowSubclass},
            WindowsAndMessaging::*,
        },
    },
    core::w,
};

unsafe extern "system" fn hit_target(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    // SAFETY: this subclass is attached only to our caption child. No Rust
    // storage is retained by Windows; destruction follows the owner window.
    unsafe {
        match msg {
            WM_NCHITTEST => return HTMAXBUTTON as _,
            WM_NCMOUSEMOVE => {
                let mut tracking = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE | TME_NONCLIENT,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                TrackMouseEvent(&mut tracking);
                SetLayeredWindowAttributes(hwnd, 0, 17, LWA_ALPHA);
            }
            WM_NCMOUSELEAVE => {
                SetLayeredWindowAttributes(hwnd, 0, 1, LWA_ALPHA);
            }
            WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK => {
                SetCapture(hwnd);
                return 0;
            }
            WM_LBUTTONUP if GetCapture() == hwnd => {
                ReleaseCapture();
                let mut bounds = RECT::default();
                let mut point = POINT::default();
                let parent = GetParent(hwnd);
                if !parent.is_null()
                    && GetWindowRect(hwnd, &mut bounds) != 0
                    && GetCursorPos(&mut point) != 0
                    && PtInRect(&bounds, point) != 0
                {
                    let action = if IsZoomed(parent) != 0 {
                        SC_RESTORE
                    } else {
                        SC_MAXIMIZE
                    };
                    PostMessageW(parent, WM_SYSCOMMAND, action as _, 0);
                }
                return 0;
            }
            _ => {}
        }
        DefSubclassProc(hwnd, msg, wp, lp)
    }
}

// Synchronous Tauri commands run on the UI thread, as required for subclassing.
#[tauri::command]
pub fn snap_button(window: tauri::WebviewWindow, right: i32, width: i32, height: i32) {
    let Ok(handle) = window.hwnd() else { return };
    position(handle.0, right, width, height);
}

fn position(parent: HWND, right: i32, width: i32, height: i32) {
    // SAFETY: use a standard child control in this window only. A non-zero
    // alpha lets Windows hit-test it while the underlying icon stays visible.
    unsafe {
        let class = w!("STATIC");
        let name = w!("MyCloud.Snap");
        let mut child = FindWindowExW(parent, std::ptr::null_mut(), class, name);
        if height == 0 {
            if !child.is_null() {
                ShowWindow(child, SW_HIDE);
            }
            return;
        }
        let mut bounds = RECT::default();
        if GetClientRect(parent, &mut bounds) == 0
            || !(1..=bounds.right).contains(&width)
            || !(0..=bounds.right - width).contains(&right)
            || !(1..=bounds.bottom).contains(&height)
        {
            return;
        }
        if child.is_null() {
            child = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_NOACTIVATE,
                class,
                name,
                WS_CHILD | WS_CLIPSIBLINGS | SS_BLACKRECT | SS_NOTIFY,
                0,
                0,
                0,
                0,
                parent,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null(),
            );
            if child.is_null() {
                return;
            }
            if SetLayeredWindowAttributes(child, 0, 1, LWA_ALPHA) == 0
                || SetWindowSubclass(child, Some(hit_target), 1, 0) == 0
            {
                DestroyWindow(child);
                return;
            }
        }
        // Leave the upper edge for resizing a restored window.
        let top = if IsZoomed(parent) != 0 { 0 } else { height / 6 };
        SetWindowPos(
            child,
            HWND_TOP,
            bounds.right - right - width,
            top,
            width,
            height - top,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }
}

#[cfg(test)]
#[test]
fn native_snap_target_tracks_size_and_modals() {
    // A hidden test window exercises Win32 hit testing without showing a UI
    // or relying on a particular taskbar or the user's Snap settings.
    use std::ptr::{null, null_mut};
    struct Owner(HWND);
    impl Drop for Owner {
        fn drop(&mut self) {
            // SAFETY: created on this thread, owns all of its child controls.
            unsafe {
                DestroyWindow(self.0);
            }
        }
    }
    // SAFETY: only the hidden window created here is queried. All messages
    // and pointers are local and synchronous.
    unsafe {
        let owner = Owner(CreateWindowExW(
            0,
            w!("STATIC"),
            null(),
            WS_POPUP,
            0,
            0,
            1000,
            600,
            null_mut(),
            null_mut(),
            null_mut(),
            null(),
        ));
        assert!(!owner.0.is_null());
        position(owner.0, 46, 46, 45);
        let child = GetWindow(owner.0, GW_CHILD);
        assert!(!child.is_null());
        assert_eq!(
            SendMessageW(child, WM_NCHITTEST, 0, 0),
            HTMAXBUTTON as isize
        );
        let mut rect = RECT::default();
        assert_ne!(GetWindowRect(child, &mut rect), 0);
        assert_eq!((rect.left, rect.right, rect.bottom), (908, 954, 45));
        position(owner.0, 0, 0, 0);
        assert_eq!(GetWindowLongW(child, GWL_STYLE) as u32 & WS_VISIBLE, 0);
        position(owner.0, 69, 69, 68);
        assert_eq!(GetWindow(owner.0, GW_CHILD), child);
        assert!(GetWindow(child, GW_HWNDNEXT).is_null());
        assert_ne!(GetWindowLongW(child, GWL_STYLE) as u32 & WS_VISIBLE, 0);
        assert_ne!(GetWindowRect(child, &mut rect), 0);
        assert_eq!((rect.left, rect.right, rect.bottom), (862, 931, 68));
    }
}
