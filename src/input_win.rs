use std::collections::HashSet;
use std::ffi::c_void;
use std::mem::size_of;
use std::ptr::{null, null_mut};
use std::io;
use std::sync::{Mutex, mpsc};
use std::time::Instant;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, KEYBDINPUT, MOUSEINPUT,
};
use windows_sys::Win32::UI::Input::{
    GetRawInputData, RegisterRawInputDevices, HRAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetCursorPos, GetMessageW, GetSystemMetrics,
    RegisterClassW, TranslateMessage, HWND_MESSAGE, MSG, WM_INPUT, WNDCLASSW,
};

use crate::model::{MouseBtn, Target};
use crate::timeline::Ev;

const RID_INPUT: u32 = 0x1000_0003;
const OWN_INPUT: u32 = 0x544D_4143;
const RIDEV_INPUTSINK: u32 = 0x0000_0100;
const RIDEV_REMOVE: u32 = 0x0000_0001;
const MOUSE_USAGE: u16 = 2;
const KEYBOARD_USAGE: u16 = 6;

const INPUT_MOUSE: u32 = 0;
const INPUT_KEYBOARD: u32 = 1;

const KEYEVENTF_EXTENDEDKEY: u32 = 0x0001;
const KEYEVENTF_KEYUP: u32 = 0x0002;
const KEYEVENTF_SCANCODE: u32 = 0x0008;

const MOUSEEVENTF_MOVE: u32 = 0x0001;
const MOUSEEVENTF_LEFTDOWN: u32 = 0x0002;
const MOUSEEVENTF_LEFTUP: u32 = 0x0004;
const MOUSEEVENTF_RIGHTDOWN: u32 = 0x0008;
const MOUSEEVENTF_RIGHTUP: u32 = 0x0010;
const MOUSEEVENTF_MIDDLEDOWN: u32 = 0x0020;
const MOUSEEVENTF_MIDDLEUP: u32 = 0x0040;
const MOUSEEVENTF_XDOWN: u32 = 0x0080;
const MOUSEEVENTF_XUP: u32 = 0x0100;
const MOUSEEVENTF_WHEEL: u32 = 0x0800;
const MOUSEEVENTF_VIRTUALDESK: u32 = 0x4000;
const MOUSEEVENTF_ABSOLUTE: u32 = 0x8000;

#[derive(Clone, Copy, Debug)]
pub enum RawEv {
    Key { t: Instant, scan: u16, ext: bool, vk: u16, down: bool },
    Move { t: Instant, dx: i32, dy: i32, x: i32, y: i32 },
    Btn { t: Instant, btn: MouseBtn, down: bool, x: i32, y: i32 },
    Wheel { t: Instant, delta: i32, x: i32, y: i32 }
}

type Sink = Box<dyn Fn(RawEv) + Send>;

static SINK: Mutex<Option<Sink>> = Mutex::new(None);

fn emit(ev: RawEv) {
    if let Ok(guard) = SINK.lock() {
        if let Some(f) = guard.as_ref() {
            f(ev);
        }
    }
}

pub struct RawInputListener(HWND);

impl RawInputListener {
    pub fn subscribe_mouse(&self) -> io::Result<()> {
        register_device(MOUSE_USAGE, RIDEV_INPUTSINK, self.0)
    }

    pub fn unsubscribe_mouse(&self) -> io::Result<()> {
        register_device(MOUSE_USAGE, RIDEV_REMOVE, 0)
    }
}

fn register_device(usage: u16, flags: u32, hwnd: HWND) -> io::Result<()> {
    let device = RAWINPUTDEVICE {
        usUsagePage: 1,
        usUsage: usage,
        dwFlags: flags,
        hwndTarget: hwnd,
    };
    if unsafe { RegisterRawInputDevices(&device, 1, size_of::<RAWINPUTDEVICE>() as u32) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub fn spawn_listener<F: Fn(RawEv) + Send + 'static>(sink: F) -> io::Result<RawInputListener> {
    *SINK.lock().unwrap() = Some(Box::new(sink));
    let (ready, listener) = mpsc::sync_channel(1);
    std::thread::spawn(|| unsafe {
        run_loop(ready);
    });
    listener.recv().map_err(|_| io::Error::other("Raw Input thread stopped"))?
}

unsafe fn run_loop(ready: mpsc::SyncSender<io::Result<RawInputListener>>) {
    let hinst = GetModuleHandleW(null());
    let class: Vec<u16> = "TinyMacroRawInput\0".encode_utf16().collect();

    let mut wc: WNDCLASSW = std::mem::zeroed();
    wc.lpfnWndProc = Some(wndproc);
    wc.hInstance = hinst;
    wc.lpszClassName = class.as_ptr();
    RegisterClassW(&wc);

    let hwnd = CreateWindowExW(
        0,
        class.as_ptr(),
        class.as_ptr(),
        0,
        0,
        0,
        0,
        0,
        HWND_MESSAGE,
        0,
        hinst,
        null(),
    );
    if hwnd == 0 {
        let _ = ready.send(Err(io::Error::last_os_error()));
        return;
    }

    if let Err(e) = register_device(KEYBOARD_USAGE, RIDEV_INPUTSINK, hwnd) {
        let _ = ready.send(Err(e));
        return;
    }
    if ready.send(Ok(RawInputListener(hwnd))).is_err() {
        return;
    }

    let mut msg: MSG = std::mem::zeroed();
    while GetMessageW(&mut msg, 0, 0, 0) > 0 {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_INPUT {
        handle_raw(lparam as HRAWINPUT);
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

fn u16_at(b: &[u8], i: usize) -> u16 {
    u16::from_ne_bytes([b[i], b[i + 1]])
}

fn i32_at(b: &[u8], i: usize) -> i32 {
    i32::from_ne_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}

unsafe fn cursor() -> (i32, i32) {
    let mut p = POINT { x: 0, y: 0 };
    GetCursorPos(&mut p);
    (p.x, p.y)
}

unsafe fn handle_raw(h: HRAWINPUT) {
    let hdr = size_of::<RAWINPUTHEADER>() as u32;
    let mut size: u32 = 0;
    GetRawInputData(h, RID_INPUT, null_mut(), &mut size, hdr);
    if size == 0 {
        return;
    }
    let mut buf = vec![0u8; size as usize];
    let got = GetRawInputData(h, RID_INPUT, buf.as_mut_ptr() as *mut c_void, &mut size, hdr);
    if got == u32::MAX || got as usize > buf.len() {
        return;
    }
    let off = hdr as usize;
    let now = Instant::now();
    let kind = u32::from_ne_bytes([buf[0], buf[1], buf[2], buf[3]]);

    if kind == 0 {
        if buf.len() < off + 24 || i32_at(&buf, off + 20) as u32 == OWN_INPUT {
            return;
        }
        let flags = u16_at(&buf, off);
        let bflags = u16_at(&buf, off + 4);
        let bdata = u16_at(&buf, off + 6) as i16 as i32;
        let dx = i32_at(&buf, off + 12);
        let dy = i32_at(&buf, off + 16);
        let (cx, cy) = cursor();

        if flags & 1 != 0 {
            emit(RawEv::Move { t: now, dx: 0, dy: 0, x: cx, y: cy });
        } else if dx != 0 || dy != 0 {
            emit(RawEv::Move { t: now, dx, dy, x: cx, y: cy });
        }

        const BUTTONS: [(u16, MouseBtn, bool); 10] = [
            (0x0001, MouseBtn::Left, true),
            (0x0002, MouseBtn::Left, false),
            (0x0004, MouseBtn::Right, true),
            (0x0008, MouseBtn::Right, false),
            (0x0010, MouseBtn::Middle, true),
            (0x0020, MouseBtn::Middle, false),
            (0x0040, MouseBtn::X1, true),
            (0x0080, MouseBtn::X1, false),
            (0x0100, MouseBtn::X2, true),
            (0x0200, MouseBtn::X2, false),
        ];
        for (bit, btn, down) in BUTTONS {
            if bflags & bit != 0 {
                emit(RawEv::Btn { t: now, btn, down, x: cx, y: cy });
            }
        }
        if bflags & 0x0400 != 0 {
            emit(RawEv::Wheel { t: now, delta: bdata, x: cx, y: cy });
        }
    } else if kind == 1 {
        if buf.len() < off + 16 || i32_at(&buf, off + 12) as u32 == OWN_INPUT {
            return;
        }
        let make = u16_at(&buf, off);
        let kflags = u16_at(&buf, off + 2);
        let vk = u16_at(&buf, off + 6);
        if vk == 0xFF || make == 0 || kflags & 4 != 0 {
            return;
        }
        let ext = kflags & 2 != 0;
        if ext && (make == 0x2A || make == 0x36) {
            return;
        }
        emit(RawEv::Key { t: now, scan: make, ext, vk, down: kflags & 1 == 0 });
    }
}

fn send(inputs: &[INPUT]) {
    unsafe {
        SendInput(inputs.len() as u32, inputs.as_ptr(), size_of::<INPUT>() as i32);
    }
}

fn send_key(scan: u16, ext: bool, down: bool) {
    let mut flags = KEYEVENTF_SCANCODE;
    if !down {
        flags |= KEYEVENTF_KEYUP;
    }
    if ext {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    let inp = INPUT {
        r#type: INPUT_KEYBOARD as _,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT { wVk: 0, wScan: scan as _, dwFlags: flags as _, time: 0, dwExtraInfo: OWN_INPUT as _ },
        },
    };
    send(&[inp]);
}

fn send_mouse(dx: i32, dy: i32, data: i32, flags: u32) {
    let inp = INPUT {
        r#type: INPUT_MOUSE as _,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: dx as _,
                dy: dy as _,
                mouseData: data as _,
                dwFlags: flags as _,
                time: 0,
                dwExtraInfo: OWN_INPUT as _,
            },
        },
    };
    send(&[inp]);
}

fn send_button(b: MouseBtn, down: bool) {
    let (flag, data) = match (b, down) {
        (MouseBtn::Left, true) => (MOUSEEVENTF_LEFTDOWN, 0),
        (MouseBtn::Left, false) => (MOUSEEVENTF_LEFTUP, 0),
        (MouseBtn::Right, true) => (MOUSEEVENTF_RIGHTDOWN, 0),
        (MouseBtn::Right, false) => (MOUSEEVENTF_RIGHTUP, 0),
        (MouseBtn::Middle, true) => (MOUSEEVENTF_MIDDLEDOWN, 0),
        (MouseBtn::Middle, false) => (MOUSEEVENTF_MIDDLEUP, 0),
        (MouseBtn::X1, true) => (MOUSEEVENTF_XDOWN, 1),
        (MouseBtn::X1, false) => (MOUSEEVENTF_XUP, 1),
        (MouseBtn::X2, true) => (MOUSEEVENTF_XDOWN, 2),
        (MouseBtn::X2, false) => (MOUSEEVENTF_XUP, 2),
    };
    send_mouse(0, 0, data, flag);
}

fn send_abs(x: i32, y: i32) {
    let (vx, vy, vw, vh) = unsafe {
        (GetSystemMetrics(76), GetSystemMetrics(77), GetSystemMetrics(78).max(2), GetSystemMetrics(79).max(2))
    };
    let nx = (((x - vx) as i64 * 65535) / ((vw - 1) as i64)).clamp(0, 65535) as i32;
    let ny = (((y - vy) as i64 * 65535) / ((vh - 1) as i64)).clamp(0, 65535) as i32;
    send_mouse(nx, ny, 0, MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK);
}

pub struct Injector {
    keys: HashSet<(u16, bool)>,
    btns: HashSet<MouseBtn>,
}

impl Injector {
    pub fn new() -> Self {
        Injector { keys: HashSet::new(), btns: HashSet::new() }
    }

    pub fn apply(&mut self, ev: &Ev) {
        match *ev {
            Ev::Down(Target::Key { scan, ext }) => {
                send_key(scan, ext, true);
                self.keys.insert((scan, ext));
            }
            Ev::Up(Target::Key { scan, ext }) => {
                send_key(scan, ext, false);
                self.keys.remove(&(scan, ext));
            }
            Ev::Down(Target::Mouse(b)) | Ev::Button { btn: b, down: true } => {
                send_button(b, true);
                self.btns.insert(b);
            }
            Ev::Up(Target::Mouse(b)) | Ev::Button { btn: b, down: false } => {
                send_button(b, false);
                self.btns.remove(&b);
            }
            Ev::Wheel(d) => send_mouse(0, 0, d, MOUSEEVENTF_WHEEL),
            Ev::MoveRel(dx, dy) => send_mouse(dx, dy, 0, MOUSEEVENTF_MOVE),
            Ev::MoveAbs(x, y) => send_abs(x, y),
        }
    }

    pub fn release_all(&mut self) {
        for (scan, ext) in self.keys.drain() {
            send_key(scan, ext, false);
        }
        for b in self.btns.drain() {
            send_button(b, false);
        }
    }
}

impl Drop for Injector {
    fn drop(&mut self) {
        self.release_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::UI::Input::GetRegisteredRawInputDevices;

    fn registered_usages() -> Vec<u16> {
        let size = size_of::<RAWINPUTDEVICE>() as u32;
        let mut count = 0;
        assert_eq!(unsafe { GetRegisteredRawInputDevices(null_mut(), &mut count, size) }, 0);
        let mut devices = vec![unsafe { std::mem::zeroed::<RAWINPUTDEVICE>() }; count as usize];
        let read = unsafe { GetRegisteredRawInputDevices(devices.as_mut_ptr(), &mut count, size) };
        assert_ne!(read, u32::MAX);
        devices.truncate(read as usize);
        devices.into_iter().filter(|d| d.usUsagePage == 1).map(|d| d.usUsage).collect()
    }

    #[test]
    fn mouse_registration_can_be_toggled_without_losing_keyboard() {
        let listener = spawn_listener(|_| {}).unwrap();
        assert_eq!(registered_usages(), [KEYBOARD_USAGE]);
        for _ in 0..2 {
            listener.subscribe_mouse().unwrap();
            let mut active = registered_usages();
            active.sort_unstable();
            assert_eq!(active, [MOUSE_USAGE, KEYBOARD_USAGE]);
            listener.unsubscribe_mouse().unwrap();
            assert_eq!(registered_usages(), [KEYBOARD_USAGE]);
        }
    }
}
