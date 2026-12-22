//! When keys really went down and up. egui hands key events over once per
//! frame without a time, so during a play a separate thread listens to the
//! keyboard (Windows raw input) and notes the moment of every change of the
//! play keys. egui still decides which presses count; this only dates them.

use std::collections::VecDeque;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use eframe::egui::Key;

/// A key going down or up. `scan` is the set 1 scan code, 0xE000 added for
/// extended keys.
#[derive(Clone, Copy, Debug)]
pub struct Stamp {
    pub scan: u16,
    pub down: bool,
    pub at: Instant,
}

/// Entries older than this were never seen by egui (typed in another window).
const STALE: Duration = Duration::from_millis(500);
/// An event egui reported first claims an entry this close to it.
const LATE: Duration = Duration::from_millis(20);

#[derive(Default)]
struct Matcher {
    log: VecDeque<Stamp>,
    /// Events egui had before the listener did.
    owed: Vec<(Key, bool, Instant)>,
}

impl Matcher {
    fn add(&mut self, s: Stamp) {
        let gap = |at: Instant| s.at.max(at) - s.at.min(at);
        let owed = self
            .owed
            .iter()
            .position(|&(k, d, at)| d == s.down && scans(k).contains(&s.scan) && gap(at) < LATE);
        match owed {
            Some(i) => {
                self.owed.remove(i);
            }
            None => self.log.push_back(s),
        }
    }

    /// The moment of the change egui reports now: the oldest one not used yet.
    fn take(&mut self, key: Key, down: bool, now: Instant) -> Option<Instant> {
        self.log
            .retain(|s| now.saturating_duration_since(s.at) < STALE);
        self.owed
            .retain(|(_, _, at)| now.saturating_duration_since(*at) < LATE);
        let codes = scans(key);
        let hit = self
            .log
            .iter()
            .position(|s| s.down == down && codes.contains(&s.scan));
        let Some(i) = hit else {
            if !codes.is_empty() {
                self.owed.push((key, down, now));
            }
            return None;
        };
        let at = self.log[i].at;
        let mut n = 0;
        self.log.retain(|s| {
            n += 1;
            n > i + 1 || !codes.contains(&s.scan)
        });
        Some(at.min(now))
    }
}

/// Listens while it exists (only during a play).
pub struct KeyTimes {
    rx: mpsc::Receiver<Stamp>,
    matcher: Matcher,
    #[cfg(windows)]
    thread: u32,
}

impl KeyTimes {
    /// The time of a key change egui reports in this frame (`now`), or None
    /// when the listener has nothing for it.
    pub fn take(&mut self, key: Key, down: bool, now: Instant) -> Option<Instant> {
        while let Ok(s) = self.rx.try_recv() {
            self.matcher.add(s);
        }
        self.matcher.take(key, down, now)
    }

    /// Forget everything so far (josu isn't the active window).
    pub fn clear(&mut self) {
        while self.rx.try_recv().is_ok() {}
        self.matcher = Matcher::default();
    }
}

#[cfg(test)]
impl KeyTimes {
    /// One that has already heard `stamps`.
    pub fn heard(stamps: &[Stamp]) -> KeyTimes {
        let mut k = KeyTimes::start(&[]).unwrap();
        stamps.iter().for_each(|s| k.matcher.add(*s));
        k
    }
}

#[cfg(not(windows))]
impl KeyTimes {
    pub fn start(_keys: &[Key]) -> Option<KeyTimes> {
        None
    }
}

#[cfg(windows)]
impl Drop for KeyTimes {
    fn drop(&mut self) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{PostThreadMessageW, WM_QUIT};
        unsafe {
            PostThreadMessageW(self.thread, WM_QUIT, 0, 0);
        }
    }
}

#[cfg(windows)]
impl KeyTimes {
    /// Listen for `keys` only; every other key is ignored.
    pub fn start(keys: &[Key]) -> Option<KeyTimes> {
        Self::listen(keys.iter().flat_map(|k| scans(*k)).copied().collect())
    }

    fn listen(watch: Vec<u16>) -> Option<KeyTimes> {
        let (tx, rx) = mpsc::channel();
        let (id_tx, id_rx) = mpsc::channel();
        std::thread::spawn(move || unsafe { listen(&watch, &tx, &id_tx) });
        let thread = id_rx.recv_timeout(Duration::from_secs(1)).ok()?;
        Some(KeyTimes {
            rx,
            matcher: Matcher::default(),
            thread,
        })
    }
}

#[cfg(windows)]
unsafe fn listen(watch: &[u16], tx: &mpsc::Sender<Stamp>, ready: &mpsc::Sender<u32>) {
    use std::mem::{size_of, zeroed};
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, GetCurrentThreadId, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL,
    };
    use windows_sys::Win32::UI::Input::{
        GetRawInputData, RegisterRawInputDevices, RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER,
        RIDEV_INPUTSINK, RID_INPUT, RIM_TYPEKEYBOARD,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, DispatchMessageW, GetMessageW, HWND_MESSAGE, MSG,
        RI_KEY_BREAK, RI_KEY_E0, WM_INPUT,
    };

    // It only runs for microseconds per key, and must not wait behind other work.
    SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
    let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
    let hwnd = CreateWindowExW(
        0,
        class.as_ptr(),
        null(),
        0,
        0,
        0,
        0,
        0,
        HWND_MESSAGE,
        null_mut(),
        null_mut(),
        null(),
    );
    if hwnd.is_null() {
        return;
    }
    let dev = RAWINPUTDEVICE {
        usUsagePage: 1, // generic desktop
        usUsage: 6,     // keyboard
        dwFlags: RIDEV_INPUTSINK,
        hwndTarget: hwnd,
    };
    if RegisterRawInputDevices(&dev, 1, size_of::<RAWINPUTDEVICE>() as u32) != 0 {
        let _ = ready.send(GetCurrentThreadId());
        let mut held: Vec<u16> = Vec::new();
        let mut msg: MSG = zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            if msg.message == WM_INPUT {
                let at = Instant::now();
                let mut raw: RAWINPUT = zeroed();
                let mut size = size_of::<RAWINPUT>() as u32;
                let n = GetRawInputData(
                    msg.lParam as _,
                    RID_INPUT,
                    &mut raw as *mut RAWINPUT as *mut _,
                    &mut size,
                    size_of::<RAWINPUTHEADER>() as u32,
                );
                if n != u32::MAX && raw.header.dwType == RIM_TYPEKEYBOARD {
                    let kb = raw.data.keyboard;
                    let flags = kb.Flags as u32;
                    let ext = if flags & RI_KEY_E0 != 0 { 0xE000 } else { 0 };
                    let scan = kb.MakeCode | ext;
                    let down = flags & RI_KEY_BREAK == 0;
                    // A held key repeats; only the first counts.
                    if watch.contains(&scan) && held.contains(&scan) != down {
                        if down {
                            held.push(scan);
                        } else {
                            held.retain(|s| *s != scan);
                        }
                        if tx.send(Stamp { scan, down, at }).is_err() {
                            break;
                        }
                    }
                }
            }
            DispatchMessageW(&msg);
        }
    }
    DestroyWindow(hwnd);
}

/// Scan codes of the physical keys egui calls `key` (numpad included).
fn scans(key: Key) -> &'static [u16] {
    use Key::*;
    match key {
        Escape => &[0x01],
        Num1 => &[0x02, 0x4F],
        Num2 => &[0x03, 0x50],
        Num3 => &[0x04, 0x51],
        Num4 => &[0x05, 0x4B],
        Num5 => &[0x06, 0x4C],
        Num6 => &[0x07, 0x4D],
        Num7 => &[0x08, 0x47],
        Num8 => &[0x09, 0x48],
        Num9 => &[0x0A, 0x49],
        Num0 => &[0x0B, 0x52],
        Minus => &[0x0C, 0x4A],
        Equals => &[0x0D],
        Backspace => &[0x0E],
        Tab => &[0x0F],
        Q => &[0x10],
        W => &[0x11],
        E => &[0x12],
        R => &[0x13],
        T => &[0x14],
        Y => &[0x15],
        U => &[0x16],
        I => &[0x17],
        O => &[0x18],
        P => &[0x19],
        OpenBracket => &[0x1A],
        CloseBracket => &[0x1B],
        Enter => &[0x1C, 0xE01C],
        A => &[0x1E],
        S => &[0x1F],
        D => &[0x20],
        F => &[0x21],
        G => &[0x22],
        H => &[0x23],
        J => &[0x24],
        K => &[0x25],
        L => &[0x26],
        Semicolon => &[0x27],
        Quote => &[0x28],
        Backtick => &[0x29],
        Backslash => &[0x2B],
        Z => &[0x2C],
        X => &[0x2D],
        C => &[0x2E],
        V => &[0x2F],
        B => &[0x30],
        N => &[0x31],
        M => &[0x32],
        Comma => &[0x33],
        Period => &[0x34],
        Slash => &[0x35, 0xE035],
        Space => &[0x39],
        Plus => &[0x4E],
        ArrowUp => &[0xE048],
        ArrowLeft => &[0xE04B],
        ArrowRight => &[0xE04D],
        ArrowDown => &[0xE050],
        Home => &[0xE047],
        PageUp => &[0xE049],
        End => &[0xE04F],
        PageDown => &[0xE051],
        Insert => &[0xE052],
        Delete => &[0xE053],
        _ => &[],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_in_order() {
        let t0 = Instant::now();
        let ms = |n: u64| t0 + Duration::from_millis(n);
        let mut m = Matcher::default();
        let add = |m: &mut Matcher, scan, down, at| m.add(Stamp { scan, down, at });
        // Two taps of D and one of F inside one long frame.
        add(&mut m, 0x20, true, ms(1));
        add(&mut m, 0x21, true, ms(5));
        add(&mut m, 0x20, false, ms(30));
        add(&mut m, 0x20, true, ms(60));
        assert_eq!(m.take(Key::D, true, ms(70)), Some(ms(1)));
        assert_eq!(m.take(Key::F, true, ms(70)), Some(ms(5)));
        assert_eq!(m.take(Key::D, false, ms(70)), Some(ms(30)));
        assert_eq!(m.take(Key::D, true, ms(70)), Some(ms(60)));
        // egui first: the entry that comes in late isn't left for the next tap.
        assert_eq!(m.take(Key::D, false, ms(100)), None);
        add(&mut m, 0x20, false, ms(100));
        add(&mut m, 0x20, true, ms(150));
        add(&mut m, 0x20, false, ms(180));
        assert_eq!(m.take(Key::D, true, ms(181)), Some(ms(150)));
        assert_eq!(m.take(Key::D, false, ms(181)), Some(ms(180)));
        // Old entries are never used.
        add(&mut m, 0x20, true, ms(200));
        assert_eq!(m.take(Key::D, true, ms(900)), None);
    }

    /// Really taps F13 (does nothing in most programs) and checks the
    /// listener: JOSU_TEST_KEYS=1 with --nocapture.
    #[cfg(windows)]
    #[test]
    fn hears_the_keyboard() {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
        if std::env::var_os("JOSU_TEST_KEYS").is_none() {
            return;
        }
        const F13: u16 = 0x64;
        // A second listener takes over from the first, as when retrying.
        let old = KeyTimes::listen(vec![F13]).unwrap();
        let k = KeyTimes::listen(vec![F13]).unwrap();
        drop(old);
        std::thread::sleep(Duration::from_millis(50));
        let mut lags = Vec::new();
        for i in 0..200 {
            let down = i % 2 == 0;
            let mut input: INPUT = unsafe { std::mem::zeroed() };
            input.r#type = INPUT_KEYBOARD;
            input.Anonymous.ki.wScan = F13;
            input.Anonymous.ki.dwFlags =
                KEYEVENTF_SCANCODE | if down { 0 } else { KEYEVENTF_KEYUP };
            let sent = Instant::now();
            unsafe { SendInput(1, &input, std::mem::size_of::<INPUT>() as i32) };
            let s = k.rx.recv_timeout(Duration::from_secs(1)).expect("no event");
            assert_eq!((s.scan, s.down), (F13, down));
            lags.push(s.at.saturating_duration_since(sent).as_secs_f64() * 1000.0);
            std::thread::sleep(Duration::from_millis(2));
        }
        lags.sort_by(f64::total_cmp);
        println!(
            "key lag ms: median {:.3}, worst {:.3}",
            lags[100], lags[199]
        );
        assert!(lags[100] < 1.0);
    }
}
