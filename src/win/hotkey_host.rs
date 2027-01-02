//! The global hotkeys, on ONE thread of its own with a hidden window (`RegisterHotKey` posts to a window's queue). There is no tray
//! icon and no menu: HyperSnip has none, so a resident process is only this thread and whatever windows are open. A hotkey press goes
//! to the application over a channel, with which one it was ([`Event`]).

use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::thread::JoinHandle;

use futures::channel::mpsc::UnboundedSender;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, HOT_KEY_MODIFIERS, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, MSG, PostMessageW, PostQuitMessage, RegisterClassW, TranslateMessage, WM_APP,
    WM_CLOSE, WM_DESTROY, WM_HOTKEY, WNDCLASSW, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::{HSTRING, PCWSTR};

use crate::hotkey::{self, Hotkey, Which};

/// Clears the latched "pressed since last call" bit for keys that the capture field polls directly.
pub fn clear_polled_keys() {
    // SAFETY: GetAsyncKeyState takes any virtual-key code and has no side effects beyond clearing the least-significant bit.
    unsafe {
        for &vk in hotkey::POLL_VKS {
            let _ = GetAsyncKeyState(vk as i32);
        }
    }
}

/// Returns a hotkey if one of [`hotkey::POLL_VKS`] (PrintScreen, ScrollLock, Pause) was pressed.
pub fn poll_hotkey() -> Option<Hotkey> {
    // SAFETY: GetAsyncKeyState is safe to call for any virtual-key code.
    unsafe {
        let vk = hotkey::POLL_VKS.iter().copied().find(|&vk| (GetAsyncKeyState(vk as i32) as u16 & 0x8001) != 0)?;
        let mut mods = 0;
        if GetAsyncKeyState(i32::from(VK_CONTROL.0)) < 0 {
            mods |= hotkey::CTRL;
        }
        if GetAsyncKeyState(i32::from(VK_MENU.0)) < 0 {
            mods |= hotkey::ALT;
        }
        if GetAsyncKeyState(i32::from(VK_SHIFT.0)) < 0 {
            mods |= hotkey::SHIFT;
        }
        if GetAsyncKeyState(i32::from(VK_LWIN.0)) < 0 || GetAsyncKeyState(i32::from(VK_RWIN.0)) < 0 {
            mods |= hotkey::WIN;
        }
        Some(Hotkey { mods, vk })
    }
}

const WM_APPLY_HOTKEY: u32 = WM_APP + 2;

/// What the thread tells the application.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Pressed(Which),
    /// A change of the hotkeys is done: [`HotkeyHost::taken_elsewhere`] may answer otherwise now.
    Applied,
}

/// One entry for each hotkey, in the order of [`Which::ALL`].
type Each<T> = [T; Which::ALL.len()];

struct Keys {
    wanted: Each<Option<Hotkey>>,
    /// All of them are taken off for now (a field of the settings window waits for keys).
    paused: bool,
    /// Wanted, and refused by Windows.
    refused: Each<bool>,
}

static SENDER: OnceLock<UnboundedSender<Event>> = OnceLock::new();
static HWND_OF: AtomicIsize = AtomicIsize::new(0);
static KEYS: Mutex<Keys> = Mutex::new(Keys { wanted: [None; Which::ALL.len()], paused: false, refused: [false; Which::ALL.len()] });

fn keys() -> std::sync::MutexGuard<'static, Keys> {
    KEYS.lock().unwrap_or_else(|p| p.into_inner())
}

/// The id a hotkey is registered under.
fn id_of(which: Which) -> i32 {
    which as i32 + 1
}

fn of_id(id: usize) -> Option<Which> {
    Which::ALL.into_iter().find(|w| id_of(*w) as usize == id)
}

fn send(event: Event) {
    if let Some(tx) = SENDER.get() {
        let _ = tx.unbounded_send(event);
    }
}

/// The thread. Dropping it takes the hotkeys away.
pub struct HotkeyHost {
    thread: Option<JoinHandle<()>>,
}

impl HotkeyHost {
    /// Starts the thread. `None` when it could not be started (HyperSnip then has no hotkey, and says so in the log).
    pub fn start(tx: UnboundedSender<Event>, wanted: Each<Option<Hotkey>>) -> Option<HotkeyHost> {
        let _ = SENDER.set(tx);
        keys().wanted = wanted;
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<bool>();
        let thread = std::thread::Builder::new()
            .name("hypersnip-hotkey".into())
            .spawn(move || run(ready_tx))
            .map_err(|e| log::warn!("the hotkey thread could not be started: {e}"))
            .ok()?;
        match ready_rx.recv_timeout(std::time::Duration::from_secs(3)) {
            Ok(true) => Some(HotkeyHost { thread: Some(thread) }),
            _ => {
                log::warn!("the hotkey window could not be made");
                None
            }
        }
    }

    /// The hotkeys changed in the settings: registered again (or taken off for `None`).
    pub fn set_hotkeys(&self, wanted: Each<Option<Hotkey>>) {
        keys().wanted = wanted;
        self.apply();
    }

    /// Takes all hotkeys off for a while, or puts them back: Windows gives the keys of a registered one to nobody else, not even to the
    /// field that waits for them.
    pub fn pause(&self, on: bool) {
        keys().paused = on;
        self.apply();
    }

    fn apply(&self) {
        let hwnd = HWND_OF.load(Ordering::Acquire);
        if hwnd != 0 {
            // SAFETY: a message to our own window
            unsafe {
                let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_APPLY_HOTKEY, WPARAM(0), LPARAM(0));
            }
        }
    }

    /// Whether another program has the keys of this hotkey (as far as the last change is done, see [`Event::Applied`]).
    pub fn taken_elsewhere(&self, which: Which) -> bool {
        keys().refused[which as usize]
    }
}

impl Drop for HotkeyHost {
    fn drop(&mut self) {
        let hwnd = HWND_OF.swap(0, Ordering::AcqRel);
        if hwnd != 0 {
            // SAFETY: a message to our own window; the thread takes the hotkeys away and ends
            unsafe {
                let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn module() -> windows::Win32::Foundation::HINSTANCE {
    // SAFETY: the module of this process
    let m = unsafe { GetModuleHandleW(None) }.unwrap_or_default();
    windows::Win32::Foundation::HINSTANCE(m.0)
}

fn take_off(hwnd: HWND) {
    for which in Which::ALL {
        // SAFETY: our own window and our own ids
        unsafe {
            let _ = UnregisterHotKey(Some(hwnd), id_of(which));
        }
    }
}

fn apply_hotkeys(hwnd: HWND) {
    // (all of them first: two hotkeys may have changed places)
    take_off(hwnd);
    let wanted = {
        let k = keys();
        if k.paused { [None; Which::ALL.len()] } else { k.wanted }
    };
    let refused = Which::ALL.map(|which| {
        let Some(h) = wanted[which as usize] else { return false };
        // SAFETY: our own window and our own id. (No auto-repeat: a held key is one snip, not a stream of them.)
        let ok = unsafe { RegisterHotKey(Some(hwnd), id_of(which), HOT_KEY_MODIFIERS(h.mods) | MOD_NOREPEAT, h.vk) }.is_ok();
        if !ok {
            log::warn!("the hotkey {} is taken by another program", h.text());
        }
        !ok
    });
    keys().refused = refused;
    send(Event::Applied);
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_HOTKEY => {
            if let Some(which) = of_id(wp.0) {
                send(Event::Pressed(which));
            }
            LRESULT(0)
        }
        WM_APPLY_HOTKEY => {
            apply_hotkeys(hwnd);
            LRESULT(0)
        }
        WM_CLOSE => {
            // SAFETY: our own window
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            take_off(hwnd);
            // SAFETY: ends this thread's own message loop
            unsafe {
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        // SAFETY: the default procedure for what is not ours
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

fn run(ready: std::sync::mpsc::Sender<bool>) {
    let class = HSTRING::from("HyperSnipHotkey");
    // SAFETY: a window class and a hidden window of this thread, a message loop that ends at WM_QUIT
    unsafe {
        let hinst = module();
        let wc = WNDCLASSW { lpfnWndProc: Some(window_proc), hInstance: hinst, lpszClassName: PCWSTR(class.as_ptr()), ..Default::default() };
        if RegisterClassW(&wc) == 0 {
            let _ = ready.send(false);
            return;
        }
        let hwnd = match CreateWindowExW(WS_EX_TOOLWINDOW, PCWSTR(class.as_ptr()), PCWSTR(class.as_ptr()), WS_POPUP, 0, 0, 0, 0, None, None, Some(hinst), None) {
            Ok(h) => h,
            Err(_) => {
                let _ = ready.send(false);
                return;
            }
        };
        HWND_OF.store(hwnd.0 as isize, Ordering::Release);
        apply_hotkeys(hwnd);
        let _ = ready.send(true);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_press_is_the_hotkey_it_was_registered_as() {
        for which in Which::ALL {
            assert_eq!(of_id(id_of(which) as usize), Some(which));
        }
        assert_eq!((of_id(0), of_id(Which::ALL.len() + 1)), (None, None));
    }
}
