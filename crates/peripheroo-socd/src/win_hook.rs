//! Windows `WH_KEYBOARD_LL` + `SendInput` backend for universal SOCD.
//!
//! Works on EVERY plugged-in keyboard (including E-YOOSO Hz-61 / 7153_AUSXHERGB)
//! without modifying device firmware NVM. Includes an instant emergency kill
//! hotkey (`Ctrl+Alt+Pause`) handled directly in the hook callback.

use crate::engine::{ResolvedPair, SocdEngine, SynthEvent};
use anyhow::{bail, Result};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::{self, JoinHandle};

const WH_KEYBOARD_LL: i32 = 13;
const WM_KEYDOWN: usize = 0x0100;
const WM_KEYUP: usize = 0x0101;
const WM_SYSKEYDOWN: usize = 0x0104;
const WM_SYSKEYUP: usize = 0x0105;
const WM_QUIT: u32 = 0x0012;

const LLKHF_EXTENDED: u32 = 0x01;
const LLKHF_INJECTED: u32 = 0x10;

const INPUT_KEYBOARD: u32 = 1;
const KEYEVENTF_EXTENDEDKEY: u32 = 0x0001;
const KEYEVENTF_KEYUP: u32 = 0x0002;
const KEYEVENTF_SCANCODE: u32 = 0x0008;

const VK_PAUSE: u32 = 0x13;
const VK_CONTROL: i32 = 0x11;
const VK_MENU: i32 = 0x12;

#[repr(C)]
struct KbdLlHookStruct {
    vk_code: u32,
    scan_code: u32,
    flags: u32,
    time: u32,
    extra_info: usize,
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
struct KeybdInput {
    w_vk: u16,
    w_scan: u16,
    dw_flags: u32,
    time: u32,
    dw_extra_info: usize,
}

#[repr(C)]
struct Input {
    input_type: u32,
    ki: KeybdInput,
    #[cfg(target_pointer_width = "64")]
    _pad: [u8; 8], // Match sizeof(MOUSEINPUT) on x64 (INPUT union = 40 bytes)
}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<Input>() == 40);
#[cfg(target_pointer_width = "32")]
const _: () = assert!(std::mem::size_of::<Input>() == 28);

type HookProc = unsafe extern "system" fn(code: i32, w_param: usize, l_param: isize) -> isize;

#[link(name = "user32")]
extern "system" {
    fn SetWindowsHookExW(
        id_hook: i32,
        lpfn: HookProc,
        hmod: *mut c_void,
        thread_id: u32,
    ) -> *mut c_void;
    fn UnhookWindowsHookEx(hhk: *mut c_void) -> i32;
    fn CallNextHookEx(hhk: *mut c_void, code: i32, w_param: usize, l_param: isize) -> isize;
    fn GetMessageW(msg: *mut Msg, hwnd: *mut c_void, min: u32, max: u32) -> i32;
    fn PostThreadMessageW(thread_id: u32, msg: u32, w_param: usize, l_param: isize) -> i32;
    fn SendInput(c_inputs: u32, p_inputs: *const Input, cb_size: i32) -> u32;
    fn GetAsyncKeyState(vkey: i32) -> i16;
}

#[link(name = "kernel32")]
extern "system" {
    fn GetCurrentThreadId() -> u32;
}

struct HookGlobals {
    engine: Mutex<Option<SocdEngine>>,
    kill_flag: AtomicBool,
    thread_id: AtomicU32,
}

static GLOBALS: OnceLock<Arc<HookGlobals>> = OnceLock::new();

fn globals() -> &'static Arc<HookGlobals> {
    GLOBALS.get_or_init(|| {
        Arc::new(HookGlobals {
            engine: Mutex::new(None),
            kill_flag: AtomicBool::new(false),
            thread_id: AtomicU32::new(0),
        })
    })
}

fn send_events(events: &[SynthEvent]) {
    if events.is_empty() {
        return;
    }
    let mut inputs = Vec::with_capacity(events.len());
    for ev in events {
        let mut flags = KEYEVENTF_SCANCODE;
        if ev.key.extended {
            flags |= KEYEVENTF_EXTENDEDKEY;
        }
        if !ev.down {
            flags |= KEYEVENTF_KEYUP;
        }
        inputs.push(Input {
            input_type: INPUT_KEYBOARD,
            ki: KeybdInput {
                w_vk: 0,
                w_scan: ev.key.scan,
                dw_flags: flags,
                time: 0,
                dw_extra_info: 0,
            },
            #[cfg(target_pointer_width = "64")]
            _pad: [0u8; 8],
        });
    }
    unsafe {
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            std::mem::size_of::<Input>() as i32,
        );
    }
}

unsafe extern "system" fn ll_keyboard_proc(code: i32, w_param: usize, l_param: isize) -> isize {
    if code >= 0 && l_param != 0 {
        let info = &*(l_param as *const KbdLlHookStruct);
        // Never intercept our own (or other software's) injected events.
        if (info.flags & LLKHF_INJECTED) == 0 {
            let is_down = w_param == WM_KEYDOWN || w_param == WM_SYSKEYDOWN;
            let is_up = w_param == WM_KEYUP || w_param == WM_SYSKEYUP;

            // Instant emergency kill switch: Ctrl+Alt+Pause
            if is_down && info.vk_code == VK_PAUSE {
                let ctrl = (GetAsyncKeyState(VK_CONTROL) as u16 & 0x8000) != 0;
                let alt = (GetAsyncKeyState(VK_MENU) as u16 & 0x8000) != 0;
                if ctrl && alt {
                    let g = globals();
                    g.kill_flag.store(true, Ordering::SeqCst);
                    let to_release = g
                        .engine
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .as_mut()
                        .map(SocdEngine::release_synthesized)
                        .unwrap_or_default();
                    send_events(&to_release);
                    let tid = g.thread_id.load(Ordering::SeqCst);
                    if tid != 0 {
                        PostThreadMessageW(tid, WM_QUIT, 0, 0);
                    }
                    return 1;
                }
            }

            if is_down || is_up {
                let scan = (info.scan_code & 0xFF) as u16;
                let extended = (info.flags & LLKHF_EXTENDED) != 0;
                let key = crate::keys::ScanKey::new(scan, extended);
                let outcome = globals()
                    .engine
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .as_mut()
                    .map(|eng| eng.handle_key(key, is_down));

                if let Some(o) = outcome {
                    if !o.emit.is_empty() {
                        send_events(&o.emit);
                    }
                    if o.swallow {
                        return 1;
                    }
                }
            }
        }
    }
    CallNextHookEx(std::ptr::null_mut(), code, w_param, l_param)
}

pub struct HookHandle {
    thread_id: u32,
    join: Option<JoinHandle<()>>,
}

impl HookHandle {
    pub fn start(pairs: &[ResolvedPair]) -> Result<Self> {
        let g = globals();
        g.kill_flag.store(false, Ordering::SeqCst);
        {
            let mut slot = g.engine.lock().unwrap_or_else(|e| e.into_inner());
            *slot = Some(SocdEngine::new(pairs));
        }

        let (tx, rx) = std::sync::mpsc::channel::<Result<u32>>();
        let join = thread::Builder::new()
            .name("peripheroo-socd-hook".into())
            .spawn(move || unsafe {
                let tid = GetCurrentThreadId();
                globals().thread_id.store(tid, Ordering::SeqCst);
                let hook = SetWindowsHookExW(WH_KEYBOARD_LL, ll_keyboard_proc, std::ptr::null_mut(), 0);
                if hook.is_null() {
                    let _ = tx.send(Err(anyhow::anyhow!(
                        "SetWindowsHookExW(WH_KEYBOARD_LL) failed (check OS security / permissions)"
                    )));
                    return;
                }
                let _ = tx.send(Ok(tid));

                let mut msg = std::mem::zeroed::<Msg>();
                while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {}

                UnhookWindowsHookEx(hook);
                let g = globals();
                g.thread_id.store(0, Ordering::SeqCst);
                let to_release = g
                    .engine
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take()
                    .map(|mut e| e.release_synthesized())
                    .unwrap_or_default();
                send_events(&to_release);
            })?;

        match rx.recv() {
            Ok(Ok(tid)) => Ok(Self {
                thread_id: tid,
                join: Some(join),
            }),
            Ok(Err(e)) => {
                let _ = join.join();
                let mut slot = g.engine.lock().unwrap_or_else(|e| e.into_inner());
                *slot = None;
                bail!(e);
            }
            Err(_) => {
                let _ = join.join();
                let mut slot = g.engine.lock().unwrap_or_else(|e| e.into_inner());
                *slot = None;
                bail!("SOCD hook thread exited unexpectedly during startup");
            }
        }
    }

    pub fn is_alive(&self) -> bool {
        self.join
            .as_ref()
            .is_some_and(|j| !j.is_finished())
            && !globals().kill_flag.load(Ordering::SeqCst)
    }

    pub fn was_killed(&self) -> bool {
        globals().kill_flag.load(Ordering::SeqCst)
    }

    pub fn stop(&mut self) {
        if self.thread_id != 0 {
            unsafe {
                PostThreadMessageW(self.thread_id, WM_QUIT, 0, 0);
            }
            self.thread_id = 0;
        }
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

impl Drop for HookHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

pub fn reset_kill_flag() {
    globals().kill_flag.store(false, Ordering::SeqCst);
}
