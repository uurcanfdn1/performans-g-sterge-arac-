//! Native Windows notification area; never hide the UI until Explorer accepts the icon.
use eframe::egui;
use std::{cell::RefCell, sync::mpsc::{self, Receiver, Sender}};
use windows::{
    core::{PCWSTR, w},
    Win32::{
        Foundation::{HWND, HINSTANCE, WPARAM, LPARAM, LRESULT, POINT},
        System::LibraryLoader::GetModuleHandleW,
        UI::{Shell::*, WindowsAndMessaging::*},
    },
};

const CALLBACK: u32 = WM_APP + 17;
const ICON_ID: u32 = 1;
const OPEN: u32 = 1;
const EXIT: u32 = 2;

#[derive(Clone, Copy)]
pub enum Action { Open, Exit }

struct State {
    hwnd: HWND,
    icon: HICON,
    restart: u32,
    sender: Sender<Action>,
    ctx: egui::Context,
}
thread_local! { static STATE: RefCell<Option<State>> = const { RefCell::new(None) }; }

pub struct Tray {
    hwnd: HWND,
    events: Receiver<Action>,
}

fn data(hwnd: HWND, icon: HICON) -> NOTIFYICONDATAW {
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd, uID: ICON_ID,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_STATE,
        uCallbackMessage: CALLBACK,
        hIcon: icon,
        dwStateMask: NIS_HIDDEN,
        ..Default::default()
    };
    for (dest, value) in nid.szTip.iter_mut().zip("Performans".encode_utf16()) { *dest = value; }
    nid
}

fn signal(action: Action) {
    STATE.with(|slot| {
        if let Some(state) = slot.borrow().as_ref() {
            let _ = state.sender.send(action);
            state.ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
    });
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // Only our notification-icon messages are accepted; no external command payloads.
    let restart = STATE.with(|slot| slot.borrow().as_ref().map(|s| (s.restart, s.icon)));
    if let Some((restart, icon)) = restart {
        if msg == restart {
            unsafe { let _ = Shell_NotifyIconW(NIM_ADD, &data(hwnd, icon)); }
            return LRESULT(0);
        }
    }
    if msg == CALLBACK && wp.0 == ICON_ID as usize {
        match lp.0 as u32 {
            WM_LBUTTONDBLCLK => signal(Action::Open),
            WM_RBUTTONUP => unsafe {
                let mut pos = POINT::default();
                if GetCursorPos(&mut pos).is_ok() {
                    if let Ok(menu) = CreatePopupMenu() {
                        let _ = AppendMenuW(menu, MF_STRING, OPEN as usize, w!("Aç"));
                        let _ = AppendMenuW(menu, MF_STRING, EXIT as usize, w!("Tamamen kapat"));
                        let _ = SetForegroundWindow(hwnd);
                        let selected = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON,
                            pos.x, pos.y, None, hwnd, None).0 as u32;
                        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
                        let _ = DestroyMenu(menu);
                        match selected { OPEN => signal(Action::Open), EXIT => signal(Action::Exit), _ => {} }
                    }
                }
            },
            _ => {}
        }
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

impl Tray {
    pub fn new(ctx: &egui::Context) -> Result<Self, String> {
        let (sender, events) = mpsc::channel();
        unsafe {
            let module = GetModuleHandleW(PCWSTR::null()).map_err(|e| e.to_string())?;
            let instance = HINSTANCE(module.0);
            // Resource 1 is the multi-resolution icon embedded by winres.
            let icon = LoadIconW(Some(instance), PCWSTR(1usize as *const u16)).map_err(|e| e.to_string())?;
            let class = w!("PerformansNotificationWindow");
            let wc = WNDCLASSW { lpfnWndProc: Some(window_proc), hInstance: instance, lpszClassName: class, ..Default::default() };
            RegisterClassW(&wc);
            let hwnd = CreateWindowExW(WS_EX_TOOLWINDOW, class, w!("Performans tepsi"), WS_OVERLAPPED,
                0,0,0,0,None,None,Some(instance),None).map_err(|e| e.to_string())?;
            let restart = RegisterWindowMessageW(w!("TaskbarCreated"));
            // Explorer needs to send these two UI notifications to our elevated app.
            let _ = ChangeWindowMessageFilterEx(hwnd, CALLBACK, MSGFLT_ALLOW, None);
            let _ = ChangeWindowMessageFilterEx(hwnd, restart, MSGFLT_ALLOW, None);
            STATE.with(|slot| *slot.borrow_mut() = Some(State { hwnd, icon, restart, sender, ctx: ctx.clone() }));
            let tray = Self { hwnd, events };
            let _ = tray.ensure_registered();
            Ok(tray)
        }
    }

    pub fn ensure_registered(&self) -> bool {
        STATE.with(|slot| {
            let state = slot.borrow();
            let Some(state) = state.as_ref() else { return false; };
            let nid = data(state.hwnd, state.icon);
            unsafe {
                Shell_NotifyIconW(NIM_MODIFY, &nid).as_bool() ||
                Shell_NotifyIconW(NIM_ADD, &nid).as_bool()
            }
        })
    }
    pub fn next(&self) -> Option<Action> { self.events.try_recv().ok() }
}

impl Drop for Tray {
    fn drop(&mut self) {
        STATE.with(|slot| {
            if let Some(state) = slot.borrow_mut().take() {
                unsafe { let _ = Shell_NotifyIconW(NIM_DELETE, &data(self.hwnd, state.icon)); }
            }
        });
        unsafe { let _ = DestroyWindow(self.hwnd); }
    }
}
