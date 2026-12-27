//! Pure Win32 system tray icon & single-instance wakeup window for Peripheroo.
//!
//! Lets `peripheroo.exe` keep Universal SOCD running silently with no open
//! window, reopen cleanly on tray click or second-instance launch, toggle SOCD
//! from the right-click menu, and quit cleanly.

#[cfg(target_os = "windows")]
pub mod imp {
    use eyooso_web::SocdService;
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::sync::{Arc, Mutex, OnceLock};
    use std::thread::{self, JoinHandle};
    use tao::event_loop::EventLoopProxy;

    #[derive(Debug, Clone, Copy)]
    pub enum TrayEvent {
        ShowWindow,
        ToggleSocd,
        Quit,
    }

    const CLASS_NAME: &str = "PeripherooTrayWindowClass";
    const WM_APP: u32 = 0x8000;
    const WM_TRAY_ICON: u32 = WM_APP + 101;
    const WM_SHOW_EXISTING: u32 = WM_APP + 102;
    const WM_UPDATE_TIP: u32 = WM_APP + 103;
    const WM_CLOSE: u32 = 0x0010;
    const WM_DESTROY: u32 = 0x0002;
    const WM_LBUTTONUP: isize = 0x0202;
    const WM_LBUTTONDBLCLK: isize = 0x0203;
    const WM_RBUTTONUP: isize = 0x0205;

    const NIM_ADD: u32 = 0x0000_0000;
    const NIM_MODIFY: u32 = 0x0000_0001;
    const NIM_DELETE: u32 = 0x0000_0002;
    const NIF_MESSAGE: u32 = 0x0000_0001;
    const NIF_ICON: u32 = 0x0000_0002;
    const NIF_TIP: u32 = 0x0000_0004;
    const NIF_INFO: u32 = 0x0000_0010;
    const NIIF_INFO: u32 = 0x0000_0001;

    const MF_STRING: u32 = 0x0000_0000;
    const MF_SEPARATOR: u32 = 0x0000_0800;
    const MF_CHECKED: u32 = 0x0000_0008;
    const TPM_RIGHTBUTTON: u32 = 0x0002;
    const TPM_RETURNCMD: u32 = 0x0100;
    const TPM_NONOTIFY: u32 = 0x0080;

    const ID_OPEN: u32 = 1001;
    const ID_TOGGLE_SOCD: u32 = 1002;
    const ID_QUIT: u32 = 1003;

    #[repr(C)]
    struct WndClassW {
        style: u32,
        lpfn_wnd_proc: Option<unsafe extern "system" fn(*mut c_void, u32, usize, isize) -> isize>,
        cb_cls_extra: i32,
        cb_wnd_extra: i32,
        h_instance: *mut c_void,
        h_icon: *mut c_void,
        h_cursor: *mut c_void,
        hbr_background: *mut c_void,
        lpsz_menu_name: *const u16,
        lpsz_class_name: *const u16,
    }

    #[repr(C)]
    struct Point {
        x: i32,
        y: i32,
    }

    #[repr(C)]
    struct Msg {
        hwnd: *mut c_void,
        message: u32,
        w_param: usize,
        l_param: isize,
        time: u32,
        pt: Point,
    }

    #[repr(C)]
    struct NotifyIconDataW {
        cb_size: u32,
        h_wnd: *mut c_void,
        u_id: u32,
        u_flags: u32,
        u_callback_message: u32,
        h_icon: *mut c_void,
        sz_tip: [u16; 128],
        dw_state: u32,
        dw_state_mask: u32,
        sz_info: [u16; 256],
        u_timeout_or_version: u32,
        sz_info_title: [u16; 64],
        dw_info_flags: u32,
        guid_item: [u8; 16],
        h_balloon_icon: *mut c_void,
    }

    #[link(name = "user32")]
    extern "system" {
        fn RegisterClassW(wc: *const WndClassW) -> u16;
        fn CreateWindowExW(
            ex_style: u32,
            class_name: *const u16,
            window_name: *const u16,
            style: u32,
            x: i32,
            y: i32,
            width: i32,
            height: i32,
            parent: *mut c_void,
            menu: *mut c_void,
            instance: *mut c_void,
            param: *mut c_void,
        ) -> *mut c_void;
        fn DestroyWindow(hwnd: *mut c_void) -> i32;
        fn DefWindowProcW(hwnd: *mut c_void, msg: u32, wp: usize, lp: isize) -> isize;
        fn GetMessageW(msg: *mut Msg, hwnd: *mut c_void, min: u32, max: u32) -> i32;
        fn TranslateMessage(msg: *const Msg) -> i32;
        fn DispatchMessageW(msg: *const Msg) -> isize;
        fn PostMessageW(hwnd: *mut c_void, msg: u32, wp: usize, lp: isize) -> i32;
        fn PostQuitMessage(exit_code: i32);
        fn FindWindowW(class_name: *const u16, window_name: *const u16) -> *mut c_void;
        fn RegisterWindowMessageW(string: *const u16) -> u32;
        fn CreatePopupMenu() -> *mut c_void;
        fn AppendMenuW(hmenu: *mut c_void, flags: u32, id: usize, item: *const u16) -> i32;
        fn TrackPopupMenu(
            hmenu: *mut c_void,
            flags: u32,
            x: i32,
            y: i32,
            reserved: i32,
            hwnd: *mut c_void,
            rect: *const c_void,
        ) -> i32;
        fn DestroyMenu(hmenu: *mut c_void) -> i32;
        fn GetCursorPos(pt: *mut Point) -> i32;
        fn SetForegroundWindow(hwnd: *mut c_void) -> i32;
        fn CreateIcon(
            h_instance: *mut c_void,
            width: i32,
            height: i32,
            planes: u8,
            bits_per_pixel: u8,
            and_bits: *const u8,
            xor_bits: *const u8,
        ) -> *mut c_void;
        fn DestroyIcon(hicon: *mut c_void) -> i32;
    }

    #[link(name = "shell32")]
    extern "system" {
        fn Shell_NotifyIconW(dw_message: u32, lp_data: *mut NotifyIconDataW) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleW(module_name: *const u16) -> *mut c_void;
    }

    fn to_wide(s: &str) -> Vec<u16> {
        std::ffi::OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    fn copy_wide<const N: usize>(dst: &mut [u16; N], s: &str) {
        dst.fill(0);
        for (i, ch) in s.encode_utf16().take(N - 1).enumerate() {
            dst[i] = ch;
        }
    }

    /// Build a crisp 32x32 BGRA Win32 HICON matching Peripheroo's sage app icon.
    unsafe fn create_sage_hicon() -> *mut c_void {
        const N: usize = 32;
        let mut xor_bits = vec![0u8; N * N * 4]; // BGRA
        let mut and_bits = vec![0xFFu8; (N * N) / 8];
        let bg = [0x50u8, 0x6fu8, 0x5cu8, 0xffu8]; // BGRA sage
        let fg = [0xf2u8, 0xf6u8, 0xf6u8, 0xffu8]; // BGRA ivory

        let put = |buf: &mut [u8], mask: &mut [u8], x: usize, y: usize, c: [u8; 4]| {
            if x < N && y < N {
                let i = (y * N + x) * 4;
                buf[i..i + 4].copy_from_slice(&c);
                let bit = y * N + x;
                mask[bit / 8] &= !(1 << (7 - (bit % 8)));
            }
        };

        let r = 7.0f32;
        for y in 0..N {
            for x in 0..N {
                let fx = (x as f32 + 0.5).max(r).min(N as f32 - r);
                let fy = (y as f32 + 0.5).max(r).min(N as f32 - r);
                let dx = x as f32 + 0.5 - fx;
                let dy = y as f32 + 0.5 - fy;
                if dx * dx + dy * dy <= r * r {
                    put(&mut xor_bits, &mut and_bits, x, y, bg);
                }
            }
        }
        for x in 6..26 {
            put(&mut xor_bits, &mut and_bits, x, 10, fg);
            put(&mut xor_bits, &mut and_bits, x, 11, fg);
            put(&mut xor_bits, &mut and_bits, x, 21, fg);
            put(&mut xor_bits, &mut and_bits, x, 22, fg);
        }
        for y in 10..=22 {
            put(&mut xor_bits, &mut and_bits, 6, y, fg);
            put(&mut xor_bits, &mut and_bits, 7, y, fg);
            put(&mut xor_bits, &mut and_bits, 24, y, fg);
            put(&mut xor_bits, &mut and_bits, 25, y, fg);
        }
        for kx in [10, 14, 18, 21] {
            put(&mut xor_bits, &mut and_bits, kx, 14, fg);
            put(&mut xor_bits, &mut and_bits, kx + 1, 14, fg);
            put(&mut xor_bits, &mut and_bits, kx, 15, fg);
            put(&mut xor_bits, &mut and_bits, kx + 1, 15, fg);
        }
        for x in 11..21 {
            put(&mut xor_bits, &mut and_bits, x, 18, fg);
            put(&mut xor_bits, &mut and_bits, x, 19, fg);
        }

        CreateIcon(
            GetModuleHandleW(std::ptr::null()),
            N as i32,
            N as i32,
            1,
            32,
            and_bits.as_ptr(),
            xor_bits.as_ptr(),
        )
    }

    struct Shared {
        proxy: EventLoopProxy<TrayEvent>,
        socd: Arc<SocdService>,
        taskbar_msg: u32,
        pending_balloon: Mutex<Option<(String, String)>>,
        hicon: usize,
    }

    static SHARED: OnceLock<Shared> = OnceLock::new();

    unsafe fn current_nid(hwnd: *mut c_void, hicon: *mut c_void) -> NotifyIconDataW {
        let mut nid: NotifyIconDataW = std::mem::zeroed();
        nid.cb_size = std::mem::size_of::<NotifyIconDataW>() as u32;
        nid.h_wnd = hwnd;
        nid.u_id = 1;
        nid.u_callback_message = WM_TRAY_ICON;
        nid.h_icon = hicon;
        nid.u_flags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        let tip = if let Some(s) = SHARED.get() {
            let st = s.socd.status();
            if st.enabled {
                format!("Peripheroo — SOCD Active ({} pair{})", st.active_pairs.len(), if st.active_pairs.len() == 1 { "" } else { "s" })
            } else {
                "Peripheroo — Running in background (SOCD Off)".to_string()
            }
        } else {
            "Peripheroo — Peripheral Hub".to_string()
        };
        copy_wide(&mut nid.sz_tip, &tip);
        nid
    }

    unsafe fn show_menu(hwnd: *mut c_void) {
        let Some(shared) = SHARED.get() else {
            return;
        };
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return;
        }
        let socd_on = shared.socd.status().enabled;
        let lbl_open = to_wide("Open Peripheroo");
        let lbl_socd = to_wide(if socd_on {
            "Snap Tap (SOCD) — Active"
        } else {
            "Snap Tap (SOCD) — Off"
        });
        let lbl_quit = to_wide("Quit Peripheroo");
        AppendMenuW(menu, MF_STRING, ID_OPEN as usize, lbl_open.as_ptr());
        AppendMenuW(
            menu,
            MF_STRING | if socd_on { MF_CHECKED } else { 0 },
            ID_TOGGLE_SOCD as usize,
            lbl_socd.as_ptr(),
        );
        AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
        AppendMenuW(menu, MF_STRING, ID_QUIT as usize, lbl_quit.as_ptr());

        let mut pt = Point { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(
            menu,
            TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY,
            pt.x,
            pt.y,
            0,
            hwnd,
            std::ptr::null(),
        ) as u32;
        DestroyMenu(menu);

        match cmd {
            ID_OPEN => {
                let _ = shared.proxy.send_event(TrayEvent::ShowWindow);
            }
            ID_TOGGLE_SOCD => {
                let _ = shared.proxy.send_event(TrayEvent::ToggleSocd);
            }
            ID_QUIT => {
                let _ = shared.proxy.send_event(TrayEvent::Quit);
            }
            _ => {}
        }
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: *mut c_void,
        msg: u32,
        wp: usize,
        lp: isize,
    ) -> isize {
        if let Some(shared) = SHARED.get() {
            if msg == WM_TRAY_ICON {
                match lp {
                    WM_LBUTTONUP | WM_LBUTTONDBLCLK => {
                        let _ = shared.proxy.send_event(TrayEvent::ShowWindow);
                    }
                    WM_RBUTTONUP => show_menu(hwnd),
                    _ => {}
                }
                return 0;
            }
            if msg == WM_SHOW_EXISTING {
                let _ = shared.proxy.send_event(TrayEvent::ShowWindow);
                return 0;
            }
            if msg == WM_UPDATE_TIP {
                let mut nid = current_nid(hwnd, shared.hicon as *mut c_void);
                if let Some((title, body)) = shared
                    .pending_balloon
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take()
                {
                    nid.u_flags |= NIF_INFO;
                    nid.dw_info_flags = NIIF_INFO;
                    copy_wide(&mut nid.sz_info_title, &title);
                    copy_wide(&mut nid.sz_info, &body);
                }
                Shell_NotifyIconW(NIM_MODIFY, &mut nid);
                return 0;
            }
            if shared.taskbar_msg != 0 && msg == shared.taskbar_msg {
                let mut nid = current_nid(hwnd, shared.hicon as *mut c_void);
                Shell_NotifyIconW(NIM_ADD, &mut nid);
                return 0;
            }
        }
        if msg == WM_CLOSE {
            DestroyWindow(hwnd);
            return 0;
        }
        if msg == WM_DESTROY {
            if let Some(shared) = SHARED.get() {
                let mut nid = current_nid(hwnd, shared.hicon as *mut c_void);
                Shell_NotifyIconW(NIM_DELETE, &mut nid);
            }
            PostQuitMessage(0);
            return 0;
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }

    /// Wake an already-running Peripheroo tray instance (returns true if found).
    pub fn notify_existing_instance() -> bool {
        let cls = to_wide(CLASS_NAME);
        unsafe {
            let hwnd = FindWindowW(cls.as_ptr(), std::ptr::null());
            if hwnd.is_null() {
                return false;
            }
            PostMessageW(hwnd, WM_SHOW_EXISTING, 0, 0);
            true
        }
    }

    pub struct TrayHandle {
        hwnd: usize,
        join: Option<JoinHandle<()>>,
    }

    impl TrayHandle {
        pub fn start(proxy: EventLoopProxy<TrayEvent>, socd: Arc<SocdService>) -> Option<Self> {
            let taskbar_msg = unsafe {
                let m = to_wide("TaskbarCreated");
                RegisterWindowMessageW(m.as_ptr())
            };
            let hicon_addr = unsafe { create_sage_hicon() as usize };
            let _ = SHARED.set(Shared {
                proxy,
                socd,
                taskbar_msg,
                pending_balloon: Mutex::new(None),
                hicon: hicon_addr,
            });

            let (tx, rx) = std::sync::mpsc::channel::<usize>();
            let join = thread::Builder::new()
                .name("peripheroo-tray".into())
                .spawn(move || unsafe {
                    let hicon = hicon_addr as *mut c_void;
                    let hinst = GetModuleHandleW(std::ptr::null());
                    let cls = to_wide(CLASS_NAME);
                    let wc = WndClassW {
                        style: 0,
                        lpfn_wnd_proc: Some(wnd_proc),
                        cb_cls_extra: 0,
                        cb_wnd_extra: 0,
                        h_instance: hinst,
                        h_icon: hicon,
                        h_cursor: std::ptr::null_mut(),
                        hbr_background: std::ptr::null_mut(),
                        lpsz_menu_name: std::ptr::null(),
                        lpsz_class_name: cls.as_ptr(),
                    };
                    RegisterClassW(&wc);
                    let hwnd = CreateWindowExW(
                        0,
                        cls.as_ptr(),
                        cls.as_ptr(),
                        0,
                        0,
                        0,
                        0,
                        0,
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                        hinst,
                        std::ptr::null_mut(),
                    );
                    if hwnd.is_null() {
                        let _ = tx.send(0);
                        return;
                    }
                    let mut nid = current_nid(hwnd, hicon);
                    Shell_NotifyIconW(NIM_ADD, &mut nid);
                    let _ = tx.send(hwnd as usize);

                    let mut msg: Msg = std::mem::zeroed();
                    while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                        TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                    if !hicon.is_null() {
                        DestroyIcon(hicon);
                    }
                })
                .ok()?;

            let hwnd = rx.recv().ok()?;
            if hwnd == 0 {
                let _ = join.join();
                return None;
            }
            Some(Self {
                hwnd,
                join: Some(join),
            })
        }

        pub fn update_tooltip(&self) {
            if self.hwnd != 0 {
                unsafe {
                    PostMessageW(self.hwnd as *mut c_void, WM_UPDATE_TIP, 0, 0);
                }
            }
        }

        pub fn show_balloon(&self, title: &str, body: &str) {
            if let Some(s) = SHARED.get() {
                *s.pending_balloon.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some((title.to_string(), body.to_string()));
            }
            self.update_tooltip();
        }
    }

    impl Drop for TrayHandle {
        fn drop(&mut self) {
            if self.hwnd != 0 {
                unsafe {
                    PostMessageW(self.hwnd as *mut c_void, WM_CLOSE, 0, 0);
                }
                self.hwnd = 0;
            }
            if let Some(j) = self.join.take() {
                let _ = j.join();
            }
        }
    }
}
