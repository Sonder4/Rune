//! The flash card floating over the desktop.
//!
//! A borderless, topmost window the size of the monitor, drawn with per-pixel alpha: only
//! the card (and a small "Esc" hint) is visible, and the transparent rest lets clicks
//! through to whatever is below. The card flies out of Rune's window to the middle of the
//! screen, tilts toward the pointer wherever it is, turns when dragged, flips on a double
//! click and zooms with the wheel. Esc sends it back into Rune.
//!
//! It runs on its own thread with its own message loop, so the large card can render
//! without holding up Rune's window.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};

use crate::card::Card;
use crate::cardview::Handoff;

/// A card on screen: its center and width, in physical screen pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spot {
    pub x: f32,
    pub y: f32,
    pub width: f32,
}

#[derive(Clone, Copy, Debug)]
pub enum FloatEvent {
    /// The floating card is on screen; Rune can stop drawing its own copy.
    Out,
    /// The card has flown back into Rune, in this pose.
    Home(Handoff),
    /// The floating card is gone without coming back (Rune was hidden, or it failed).
    Gone,
}

#[cfg_attr(not(windows), allow(dead_code))]
enum Command {
    Open { card: Arc<Card>, path: PathBuf, from: Spot, pose: Handoff },
    Recall,
    Close,
}

pub struct Float {
    commands: Sender<Command>,
    events: Receiver<FloatEvent>,
    /// Where the card goes back to; `None` while Rune's card page is not on screen.
    home: Arc<Mutex<Option<Spot>>>,
}

impl Float {
    #[cfg(windows)]
    pub fn start() -> Option<Float> {
        let (commands, command_receiver) = mpsc::channel();
        let (event_sender, events) = mpsc::channel();
        let home = Arc::new(Mutex::new(None));
        let shared = Arc::clone(&home);
        std::thread::Builder::new()
            .name(String::from("rune-float"))
            .spawn(move || imp::run(command_receiver, event_sender, shared))
            .ok()?;
        Some(Float { commands, events, home })
    }

    #[cfg(not(windows))]
    pub fn start() -> Option<Float> {
        None
    }

    /// Lifts the card out of Rune, starting from `from` in the pose `pose`.
    pub fn open(&self, card: Arc<Card>, path: PathBuf, from: Spot, pose: Handoff) {
        let _ = self.commands.send(Command::Open { card, path, from, pose });
    }

    /// Sends the card back into Rune (or lets it fade when Rune is not showing it).
    pub fn recall(&self) {
        let _ = self.commands.send(Command::Recall);
    }

    /// Takes the card off the screen at once.
    pub fn close(&self) {
        let _ = self.commands.send(Command::Close);
    }

    pub fn set_home(&self, spot: Option<Spot>) {
        *self.home.lock().unwrap_or_else(|e| e.into_inner()) = spot;
    }

    pub fn poll(&self) -> Option<FloatEvent> {
        self.events.try_recv().ok()
    }
}

impl Drop for Float {
    fn drop(&mut self) {
        let _ = self.commands.send(Command::Close);
    }
}

#[cfg(windows)]
mod imp {
    use super::{Command, FloatEvent, Spot};
    use crate::card::{self, Card, CardFile, Pose};
    use crate::cardview::{Scene, POINTER_DOWN, POINTER_MOVE, POINTER_UP};
    use std::cell::RefCell;
    use std::ffi::c_void;
    use std::path::PathBuf;
    use std::sync::mpsc::{Receiver, Sender, TryRecvError};
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::{Duration, Instant};

    type Handle = *mut c_void;

    const CLASS: &str = "Rune.Float";
    /// Texture width for the big card: the layers' full resolution.
    const TEXTURE_WIDTH: usize = 1080;
    /// The card's height as a share of the monitor's.
    const CARD_HEIGHT: f32 = 0.5;
    const OUT_SECONDS: f32 = 0.62;
    const BACK_SECONDS: f32 = 0.46;
    const FADE_SECONDS: f32 = 0.32;
    /// The render buffer around a card `w` wide: room for the tilt, the edge and the shadow.
    const BOX_W: f32 = 1.72;
    const BOX_H: f32 = 1.80;

    const WS_POPUP: u32 = 0x8000_0000;
    const WS_EX_TOPMOST: u32 = 0x8;
    const WS_EX_TOOLWINDOW: u32 = 0x80;
    const WS_EX_LAYERED: u32 = 0x8_0000;
    const WS_EX_NOACTIVATE: u32 = 0x0800_0000;
    const CS_DBLCLKS: u32 = 0x8;
    const SW_SHOWNOACTIVATE: i32 = 4;
    const PM_REMOVE: u32 = 1;
    const QS_ALLINPUT: u32 = 0x04FF;
    const ULW_ALPHA: u32 = 2;
    const AC_SRC_ALPHA: u8 = 1;
    const MONITOR_DEFAULTTONEAREST: u32 = 2;
    const VK_ESCAPE: i32 = 0x1B;
    const IDC_HAND: usize = 32649;
    const MA_NOACTIVATE: isize = 3;

    const WM_MOUSEACTIVATE: u32 = 0x0021;
    const WM_LBUTTONDOWN: u32 = 0x0201;
    const WM_LBUTTONUP: u32 = 0x0202;
    const WM_LBUTTONDBLCLK: u32 = 0x0203;
    const WM_MOUSEWHEEL: u32 = 0x020A;
    const WM_CAPTURECHANGED: u32 = 0x0215;

    #[repr(C)]
    struct WndClassExW {
        size: u32,
        style: u32,
        proc_: extern "system" fn(Handle, u32, usize, isize) -> isize,
        class_extra: i32,
        window_extra: i32,
        instance: Handle,
        icon: Handle,
        cursor: Handle,
        background: Handle,
        menu_name: *const u16,
        class_name: *const u16,
        small_icon: Handle,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Point {
        x: i32,
        y: i32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Size {
        cx: i32,
        cy: i32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Rect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    #[repr(C)]
    struct Msg {
        window: Handle,
        message: u32,
        wparam: usize,
        lparam: isize,
        time: u32,
        point: Point,
        private: u32,
    }

    #[repr(C)]
    struct MonitorInfo {
        size: u32,
        monitor: Rect,
        work: Rect,
        flags: u32,
    }

    #[repr(C)]
    struct BlendFunction {
        op: u8,
        flags: u8,
        constant_alpha: u8,
        alpha_format: u8,
    }

    #[repr(C)]
    struct UpdateLayeredWindowInfo {
        size: u32,
        dc_dst: Handle,
        dst: *const Point,
        window_size: *const Size,
        dc_src: Handle,
        src: *const Point,
        key: u32,
        blend: *const BlendFunction,
        flags: u32,
        dirty: *const Rect,
    }

    #[repr(C)]
    struct BitmapInfoHeader {
        size: u32,
        width: i32,
        height: i32,
        planes: u16,
        bit_count: u16,
        compression: u32,
        size_image: u32,
        x_ppm: i32,
        y_ppm: i32,
        clr_used: u32,
        clr_important: u32,
    }

    #[repr(C)]
    struct BitmapInfo {
        header: BitmapInfoHeader,
        colors: [u32; 1],
    }

    #[repr(C)]
    struct PowerThrottling {
        version: u32,
        control: u32,
        state: u32,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleW(name: *const u16) -> Handle;
        fn GetCurrentProcess() -> Handle;
        fn SetProcessInformation(process: Handle, class: u32, info: *const c_void, size: u32) -> i32;
    }

    /// While the card floats Rune is never the foreground app (the overlay takes no
    /// focus), and Windows would run it on efficiency cores at low clocks: several times
    /// slower. `fast` opts out of that; afterwards Windows decides again.
    fn full_speed(fast: bool) {
        const PROCESS_POWER_THROTTLING: u32 = 4;
        const EXECUTION_SPEED: u32 = 1;
        let state = PowerThrottling { version: 1, control: if fast { EXECUTION_SPEED } else { 0 }, state: 0 };
        unsafe {
            SetProcessInformation(
                GetCurrentProcess(),
                PROCESS_POWER_THROTTLING,
                &state as *const PowerThrottling as *const c_void,
                std::mem::size_of::<PowerThrottling>() as u32,
            );
        }
    }

    #[link(name = "user32")]
    extern "system" {
        fn RegisterClassExW(class: *const WndClassExW) -> u16;
        fn CreateWindowExW(
            ex_style: u32,
            class: *const u16,
            title: *const u16,
            style: u32,
            x: i32,
            y: i32,
            width: i32,
            height: i32,
            parent: Handle,
            menu: Handle,
            instance: Handle,
            param: *const c_void,
        ) -> Handle;
        fn DestroyWindow(window: Handle) -> i32;
        fn ShowWindow(window: Handle, command: i32) -> i32;
        fn DefWindowProcW(window: Handle, message: u32, wparam: usize, lparam: isize) -> isize;
        fn PeekMessageW(msg: *mut Msg, window: Handle, min: u32, max: u32, remove: u32) -> i32;
        fn TranslateMessage(msg: *const Msg) -> i32;
        fn DispatchMessageW(msg: *const Msg) -> isize;
        fn MsgWaitForMultipleObjects(count: u32, handles: *const Handle, all: i32, millis: u32, mask: u32) -> u32;
        fn UpdateLayeredWindowIndirect(window: Handle, info: *const UpdateLayeredWindowInfo) -> i32;
        fn GetCursorPos(point: *mut Point) -> i32;
        fn GetAsyncKeyState(key: i32) -> i16;
        fn SetCapture(window: Handle) -> Handle;
        fn ReleaseCapture() -> i32;
        fn MonitorFromPoint(point: Point, flags: u32) -> Handle;
        fn GetMonitorInfoW(monitor: Handle, info: *mut MonitorInfo) -> i32;
        fn GetDpiForWindow(window: Handle) -> u32;
        fn LoadCursorW(instance: Handle, name: *const u16) -> Handle;
    }

    #[link(name = "gdi32")]
    extern "system" {
        fn CreateCompatibleDC(dc: Handle) -> Handle;
        fn DeleteDC(dc: Handle) -> i32;
        fn CreateDIBSection(
            dc: Handle,
            info: *const BitmapInfo,
            usage: u32,
            bits: *mut *mut u8,
            section: Handle,
            offset: u32,
        ) -> Handle;
        fn SelectObject(dc: Handle, object: Handle) -> Handle;
        fn DeleteObject(object: Handle) -> i32;
        fn CreateFontW(
            height: i32,
            width: i32,
            escapement: i32,
            orientation: i32,
            weight: i32,
            italic: u32,
            underline: u32,
            strike_out: u32,
            charset: u32,
            out_precision: u32,
            clip_precision: u32,
            quality: u32,
            pitch_and_family: u32,
            face: *const u16,
        ) -> Handle;
        fn SetBkMode(dc: Handle, mode: i32) -> i32;
        fn SetTextColor(dc: Handle, color: u32) -> u32;
        fn TextOutW(dc: Handle, x: i32, y: i32, text: *const u16, length: i32) -> i32;
        fn GetTextExtentPoint32W(dc: Handle, text: *const u16, length: i32, size: *mut Size) -> i32;
        fn GdiFlush() -> i32;
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    // -----------------------------------------------------------------------------------
    // Input, gathered by the window procedure and read by the frame loop.

    #[derive(Clone, Copy)]
    enum Input {
        Down,
        Up,
        Double,
        Wheel(f32),
        Lost,
    }

    thread_local! {
        static INPUT: RefCell<Vec<Input>> = const { RefCell::new(Vec::new()) };
    }

    fn push(input: Input) {
        INPUT.with(|queue| queue.borrow_mut().push(input));
    }

    extern "system" fn window_proc(window: Handle, message: u32, wparam: usize, lparam: isize) -> isize {
        match message {
            // Clicking the card must not take the focus from whatever the user was in.
            WM_MOUSEACTIVATE => return MA_NOACTIVATE,
            WM_LBUTTONDOWN => {
                unsafe { SetCapture(window) };
                push(Input::Down);
            }
            WM_LBUTTONUP => {
                push(Input::Up);
                unsafe { ReleaseCapture() };
            }
            WM_LBUTTONDBLCLK => push(Input::Double),
            WM_MOUSEWHEEL => push(Input::Wheel(((wparam >> 16) as u16 as i16) as f32 / 120.0)),
            WM_CAPTURECHANGED => push(Input::Lost),
            _ => return unsafe { DefWindowProcW(window, message, wparam, lparam) },
        }
        0
    }

    // -----------------------------------------------------------------------------------
    // Rectangles in the window's pixels.

    #[derive(Clone, Copy, Debug, PartialEq)]
    struct Area {
        x0: i32,
        y0: i32,
        x1: i32,
        y1: i32,
    }

    impl Area {
        fn empty(&self) -> bool {
            self.x1 <= self.x0 || self.y1 <= self.y0
        }

        fn clip(self, width: i32, height: i32) -> Area {
            Area { x0: self.x0.max(0), y0: self.y0.max(0), x1: self.x1.min(width), y1: self.y1.min(height) }
        }

        fn union(self, other: Area) -> Area {
            if self.empty() {
                return other;
            }
            if other.empty() {
                return self;
            }
            Area {
                x0: self.x0.min(other.x0),
                y0: self.y0.min(other.y0),
                x1: self.x1.max(other.x1),
                y1: self.y1.max(other.y1),
            }
        }

        fn meets(&self, other: &Area) -> bool {
            !self.empty()
                && !other.empty()
                && self.x0 < other.x1
                && other.x0 < self.x1
                && self.y0 < other.y1
                && other.y0 < self.y1
        }
    }

    const NOWHERE: Area = Area { x0: 0, y0: 0, x1: 0, y1: 0 };

    // -----------------------------------------------------------------------------------
    // The surface: a top-down BGRA DIB the size of the monitor.

    struct Surface {
        window: Handle,
        dc: Handle,
        bitmap: Handle,
        old: Handle,
        bits: *mut u8,
        origin: Point,
        width: i32,
        height: i32,
        work_bottom: i32,
        shown: bool,
    }

    impl Surface {
        fn create(around: Spot) -> Option<Surface> {
            unsafe {
                let monitor = MonitorFromPoint(
                    Point { x: around.x as i32, y: around.y as i32 },
                    MONITOR_DEFAULTTONEAREST,
                );
                let mut info = MonitorInfo {
                    size: std::mem::size_of::<MonitorInfo>() as u32,
                    monitor: Rect::default(),
                    work: Rect::default(),
                    flags: 0,
                };
                if monitor.is_null() || GetMonitorInfoW(monitor, &mut info) == 0 {
                    return None;
                }
                let area = info.monitor;
                let (width, height) = (area.right - area.left, area.bottom - area.top);
                if width <= 0 || height <= 0 {
                    return None;
                }
                let class = wide(CLASS);
                let window = CreateWindowExW(
                    WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                    class.as_ptr(),
                    class.as_ptr(),
                    WS_POPUP,
                    area.left,
                    area.top,
                    width,
                    height,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    GetModuleHandleW(std::ptr::null()),
                    std::ptr::null(),
                );
                if window.is_null() {
                    return None;
                }
                let dc = CreateCompatibleDC(std::ptr::null_mut());
                let (bitmap, bits) = dib(width, height);
                if dc.is_null() || bitmap.is_null() || bits.is_null() {
                    if !bitmap.is_null() {
                        DeleteObject(bitmap);
                    }
                    if !dc.is_null() {
                        DeleteDC(dc);
                    }
                    DestroyWindow(window);
                    return None;
                }
                let old = SelectObject(dc, bitmap);
                std::slice::from_raw_parts_mut(bits, (width * height * 4) as usize).fill(0);
                Some(Surface {
                    window,
                    dc,
                    bitmap,
                    old,
                    bits,
                    origin: Point { x: area.left, y: area.top },
                    width,
                    height,
                    work_bottom: info.work.bottom - area.top,
                    shown: false,
                })
            }
        }

        fn pixels(&mut self) -> &mut [u8] {
            unsafe { std::slice::from_raw_parts_mut(self.bits, (self.width * self.height * 4) as usize) }
        }

        fn clear(&mut self, area: Area) {
            let area = area.clip(self.width, self.height);
            if area.empty() {
                return;
            }
            let stride = self.width as usize * 4;
            let pixels = self.pixels();
            for y in area.y0..area.y1 {
                let row = y as usize * stride;
                pixels[row + area.x0 as usize * 4..row + area.x1 as usize * 4].fill(0);
            }
        }

        /// Shows what the DIB holds; only `dirty` has changed since the last call.
        fn present(&mut self, dirty: Area) {
            let dirty = dirty.clip(self.width, self.height);
            if self.shown && dirty.empty() {
                return;
            }
            let size = Size { cx: self.width, cy: self.height };
            let source = Point::default();
            let blend = BlendFunction { op: 0, flags: 0, constant_alpha: 255, alpha_format: AC_SRC_ALPHA };
            let rect = Rect { left: dirty.x0, top: dirty.y0, right: dirty.x1, bottom: dirty.y1 };
            let info = UpdateLayeredWindowInfo {
                size: std::mem::size_of::<UpdateLayeredWindowInfo>() as u32,
                dc_dst: std::ptr::null_mut(),
                dst: &self.origin,
                window_size: &size,
                dc_src: self.dc,
                src: &source,
                key: 0,
                blend: &blend,
                flags: ULW_ALPHA,
                dirty: if self.shown { &rect } else { std::ptr::null() },
            };
            unsafe {
                GdiFlush();
                UpdateLayeredWindowIndirect(self.window, &info);
                if !self.shown {
                    ShowWindow(self.window, SW_SHOWNOACTIVATE);
                    self.shown = true;
                }
            }
        }
    }

    impl Drop for Surface {
        fn drop(&mut self) {
            unsafe {
                SelectObject(self.dc, self.old);
                DeleteObject(self.bitmap);
                DeleteDC(self.dc);
                DestroyWindow(self.window);
            }
        }
    }

    /// A top-down 32-bit DIB section.
    unsafe fn dib(width: i32, height: i32) -> (Handle, *mut u8) {
        let info = BitmapInfo {
            header: BitmapInfoHeader {
                size: std::mem::size_of::<BitmapInfoHeader>() as u32,
                width,
                height: -height,
                planes: 1,
                bit_count: 32,
                compression: 0,
                size_image: 0,
                x_ppm: 0,
                y_ppm: 0,
                clr_used: 0,
                clr_important: 0,
            },
            colors: [0],
        };
        let mut bits: *mut u8 = std::ptr::null_mut();
        let bitmap = CreateDIBSection(std::ptr::null_mut(), &info, 0, &mut bits, std::ptr::null_mut(), 0);
        (bitmap, bits)
    }

    // -----------------------------------------------------------------------------------
    // The "Esc 退出" hint: a dark pill with a key cap, drawn once per session.

    struct Hint {
        pixels: Vec<u8>,
        width: i32,
        height: i32,
    }

    fn rounded_box(px: f32, py: f32, x0: f32, y0: f32, x1: f32, y1: f32, radius: f32) -> f32 {
        let (cx, cy) = ((x0 + x1) * 0.5, (y0 + y1) * 0.5);
        let (hx, hy) = ((x1 - x0) * 0.5 - radius, (y1 - y0) * 0.5 - radius);
        let (dx, dy) = ((px - cx).abs() - hx, (py - cy).abs() - hy);
        let outside = (dx.max(0.0).powi(2) + dy.max(0.0).powi(2)).sqrt();
        outside + dx.max(dy).min(0.0) - radius
    }

    /// Premultiplied BGRA `color` at `alpha` over `pixel`.
    fn over(pixel: &mut [u8], color: [f32; 3], alpha: f32) {
        if alpha <= 0.0 {
            return;
        }
        let keep = 1.0 - alpha;
        for (channel, value) in [color[2], color[1], color[0]].into_iter().enumerate() {
            pixel[channel] = (value * alpha + pixel[channel] as f32 * keep).round().min(255.0) as u8;
        }
        pixel[3] = (255.0 * alpha + pixel[3] as f32 * keep).round().min(255.0) as u8;
    }

    fn hint(dpi: u32) -> Option<Hint> {
        let d = dpi.max(96) as f32 / 96.0;
        let key = wide("Esc");
        let label = wide("退出");
        unsafe {
            let dc = CreateCompatibleDC(std::ptr::null_mut());
            if dc.is_null() {
                return None;
            }
            let face = wide("Microsoft YaHei UI");
            let font = |size: f32, weight: i32| {
                CreateFontW(-(size * d).round() as i32, 0, 0, 0, weight, 0, 0, 0, 1, 0, 0, 4, 0, face.as_ptr())
            };
            let key_font = font(12.0, 600);
            let label_font = font(13.0, 400);
            let measure = |font: Handle, text: &[u16]| {
                let mut size = Size::default();
                SelectObject(dc, font);
                GetTextExtentPoint32W(dc, text.as_ptr(), text.len() as i32 - 1, &mut size);
                size
            };
            let key_size = measure(key_font, &key);
            let label_size = measure(label_font, &label);

            let height = (36.0 * d).round() as i32;
            let cap_h = (22.0 * d).round() as i32;
            let cap_w = key_size.cx + (16.0 * d).round() as i32;
            let inset = (height - cap_h) / 2;
            let gap = (10.0 * d).round() as i32;
            let tail = (16.0 * d).round() as i32;
            let width = inset + cap_w + gap + label_size.cx + tail;

            let (bitmap, bits) = dib(width, height);
            if bitmap.is_null() || bits.is_null() {
                DeleteDC(dc);
                DeleteObject(key_font);
                DeleteObject(label_font);
                return None;
            }
            let old = SelectObject(dc, bitmap);
            SetBkMode(dc, 1);
            SetTextColor(dc, 0x00FF_FFFF);
            SelectObject(dc, key_font);
            TextOutW(
                dc,
                inset + (cap_w - key_size.cx) / 2,
                (height - key_size.cy) / 2,
                key.as_ptr(),
                key.len() as i32 - 1,
            );
            SelectObject(dc, label_font);
            TextOutW(
                dc,
                inset + cap_w + gap,
                (height - label_size.cy) / 2,
                label.as_ptr(),
                label.len() as i32 - 1,
            );
            GdiFlush();
            let count = (width * height * 4) as usize;
            let text = std::slice::from_raw_parts(bits, count).to_vec();
            SelectObject(dc, old);
            DeleteObject(bitmap);
            // The fonts are still selected into the DC; it has to go first.
            DeleteDC(dc);
            DeleteObject(key_font);
            DeleteObject(label_font);

            let mut pixels = vec![0u8; count];
            let (w, h) = (width as f32, height as f32);
            let (cx0, cy0) = (inset as f32, inset as f32);
            let (cx1, cy1) = (cx0 + cap_w as f32, cy0 + cap_h as f32);
            let label_x = (inset + cap_w + gap) as f32;
            for y in 0..height {
                for x in 0..width {
                    let i = ((y * width + x) * 4) as usize;
                    let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                    let pixel = &mut pixels[i..i + 4];
                    let pill = (0.5 - rounded_box(px, py, 0.0, 0.0, w, h, h * 0.5)).clamp(0.0, 1.0);
                    over(pixel, [20.0, 20.0, 20.0], 0.78 * pill);
                    let cap = rounded_box(px, py, cx0, cy0, cx1, cy1, 5.0 * d);
                    over(pixel, [255.0, 255.0, 255.0], 0.10 * (0.5 - cap).clamp(0.0, 1.0));
                    let ring = (0.5 - ((cap + 0.5 * d).abs() - 0.5 * d)).clamp(0.0, 1.0);
                    over(pixel, [255.0, 255.0, 255.0], 0.42 * ring);
                    let coverage = text[i].max(text[i + 1]).max(text[i + 2]) as f32 / 255.0;
                    let strength = if px >= label_x { 0.86 } else { 1.0 };
                    over(pixel, [255.0, 255.0, 255.0], coverage * strength * pill);
                }
            }
            Some(Hint { pixels, width, height })
        }
    }

    // -----------------------------------------------------------------------------------
    // Drawing the card into the surface.

    /// Catmull-Rom taps: four source indices and their weights for each target position.
    fn taps(count: usize, source_n: usize, scale: f32, offset: i32, start: i32) -> Vec<([usize; 4], [f32; 4])> {
        (0..count)
            .map(|i| {
                let u = ((start + i as i32 - offset) as f32 + 0.5) * scale - 0.5;
                let base = u.floor();
                let t = u - base;
                let (t2, t3) = (t * t, t * t * t);
                let weights = [
                    0.5 * (-t3 + 2.0 * t2 - t),
                    0.5 * (3.0 * t3 - 5.0 * t2 + 2.0),
                    0.5 * (-3.0 * t3 + 4.0 * t2 + t),
                    0.5 * (t3 - t2),
                ];
                let last = source_n as i32 - 1;
                let index = |k: i32| (base as i32 + k).clamp(0, last) as usize;
                ([index(-1), index(0), index(1), index(2)], weights)
            })
            .collect()
    }

    /// Scales the premultiplied RGBA `source` up to `full` (in surface pixels) and writes
    /// it as BGRA into the part of the surface inside `clip`. Catmull-Rom, in two passes.
    fn blit(
        source: &[u8],
        source_w: usize,
        source_h: usize,
        target: &mut [u8],
        target_w: usize,
        full: Area,
        clip: Area,
        threads: usize,
    ) {
        if clip.empty() || source_w == 0 || source_h == 0 {
            return;
        }
        let threads = threads.max(1);
        let span_w = (clip.x1 - clip.x0) as usize;
        let columns = taps(span_w, source_w, source_w as f32 / (full.x1 - full.x0) as f32, full.x0, clip.x0);
        let rows = taps(
            (clip.y1 - clip.y0) as usize,
            source_h,
            source_h as f32 / (full.y1 - full.y0) as f32,
            full.y0,
            clip.y0,
        );

        // Pass 1: every source row, resampled across to the target's columns.
        let mut across = vec![[0f32; 4]; source_h * span_w];
        let per = source_h.div_ceil(threads).max(1);
        thread::scope(|scope| {
            for (chunk, lines) in across.chunks_mut(per * span_w).enumerate() {
                let columns = &columns;
                scope.spawn(move || {
                    for (offset, line) in lines.chunks_mut(span_w).enumerate() {
                        let y = chunk * per + offset;
                        let row = &source[y * source_w * 4..(y + 1) * source_w * 4];
                        for (out, (index, weight)) in line.iter_mut().zip(columns) {
                            let mut sum = [0f32; 4];
                            for k in 0..4 {
                                let p = &row[index[k] * 4..index[k] * 4 + 4];
                                if p[3] == 0 {
                                    continue;
                                }
                                for c in 0..4 {
                                    sum[c] += p[c] as f32 * weight[k];
                                }
                            }
                            *out = sum;
                        }
                    }
                });
            }
        });

        // Pass 2: down the columns into the surface.
        let stride = target_w * 4;
        let lines = &mut target[clip.y0 as usize * stride..clip.y1 as usize * stride];
        let mut lines: Vec<&mut [u8]> = lines.chunks_mut(stride).collect();
        let per = lines.len().div_ceil(threads).max(1);
        let across = &across;
        thread::scope(|scope| {
            for (chunk, group) in lines.chunks_mut(per).enumerate() {
                let rows = &rows;
                scope.spawn(move || {
                    for (offset, line) in group.iter_mut().enumerate() {
                        let (index, weight) = &rows[chunk * per + offset];
                        let out = &mut line[clip.x0 as usize * 4..clip.x1 as usize * 4];
                        let taps = [
                            &across[index[0] * span_w..(index[0] + 1) * span_w],
                            &across[index[1] * span_w..(index[1] + 1) * span_w],
                            &across[index[2] * span_w..(index[2] + 1) * span_w],
                            &across[index[3] * span_w..(index[3] + 1) * span_w],
                        ];
                        for (x, pixel) in out.chunks_exact_mut(4).enumerate() {
                            let mut sum = [0f32; 4];
                            for k in 0..4 {
                                let p = &taps[k][x];
                                for c in 0..4 {
                                    sum[c] += p[c] * weight[k];
                                }
                            }
                            // Catmull-Rom overshoots; keep the color premultiplied.
                            let alpha = sum[3].clamp(0.0, 255.0);
                            let channel = |v: f32| (v.clamp(0.0, alpha) + 0.5) as u8;
                            pixel[0] = channel(sum[2]);
                            pixel[1] = channel(sum[1]);
                            pixel[2] = channel(sum[0]);
                            pixel[3] = (alpha + 0.5) as u8;
                        }
                    }
                });
            }
        });
    }

    /// `hint` at `alpha` over the surface at `at`.
    fn composite(target: &mut [u8], target_w: i32, target_h: i32, hint: &Hint, at: Area, alpha: f32) {
        let clip = at.clip(target_w, target_h);
        let a = (alpha.clamp(0.0, 1.0) * 256.0) as u32;
        if clip.empty() || a == 0 {
            return;
        }
        for y in clip.y0..clip.y1 {
            for x in clip.x0..clip.x1 {
                let s = (((y - at.y0) * hint.width + (x - at.x0)) * 4) as usize;
                let t = ((y * target_w + x) * 4) as usize;
                let source = &hint.pixels[s..s + 4];
                let sa = source[3] as u32 * a >> 8;
                if sa == 0 {
                    continue;
                }
                let keep = 255 - sa;
                for k in 0..4 {
                    let value = (source[k] as u32 * a >> 8) + (target[t + k] as u32 * keep + 127) / 255;
                    target[t + k] = value.min(255) as u8;
                }
            }
        }
    }

    // -----------------------------------------------------------------------------------
    // The session: one trip of the card out of Rune and back.

    #[derive(Clone, Copy)]
    enum Leg {
        Out { since: Instant, from: Spot },
        Stay,
        Back { since: Instant, from: Spot },
        Fade { since: Instant, from: Spot },
    }

    fn ease_out_cubic(u: f32) -> f32 {
        1.0 - (1.0 - u).powi(3)
    }

    fn ease_in_out_cubic(u: f32) -> f32 {
        if u < 0.5 {
            4.0 * u * u * u
        } else {
            1.0 - (-2.0 * u + 2.0).powi(3) / 2.0
        }
    }

    /// Overshoots a little before settling, like a card set down with a flick.
    fn ease_out_back(u: f32) -> f32 {
        let c1 = 1.1;
        let c3 = c1 + 1.0;
        1.0 + c3 * (u - 1.0).powi(3) + c1 * (u - 1.0).powi(2)
    }

    fn lerp(a: f32, b: f32, t: f32) -> f32 {
        a + (b - a) * t
    }

    struct Session {
        surface: Surface,
        card: Arc<Card>,
        sharp: Option<Receiver<Result<Card, String>>>,
        scene: Scene,
        /// The virtual area the pointer moves in, in surface pixels, centered on the card.
        span: (f32, f32),
        /// The card's width at zoom 1: half the monitor's height tall.
        base_width: f32,
        zoom: f32,
        zoom_target: f32,
        leg: Leg,
        /// The card's center and width on screen this frame.
        spot: Spot,
        fade: f32,
        drawn: Area,
        hint: Option<Hint>,
        hint_at: Area,
        hint_alpha: f32,
        hint_drawn: f32,
        buffer: Vec<u8>,
        threads: usize,
        /// Milliseconds per rendered pixel, learned as frames are drawn.
        cost: f32,
        /// The last frame was a full-resolution one of a card at rest.
        rested: bool,
        dirty: bool,
        last_pose: (f32, f32),
        cursor: Point,
        escape_down: bool,
        /// When the pointer last moved or the card was touched.
        last_input: Instant,
        log: Option<std::fs::File>,
    }

    impl Session {
        fn new(card: Arc<Card>, path: PathBuf, from: Spot, pose: crate::cardview::Handoff) -> Option<Session> {
            let surface = Surface::create(from)?;
            let dpi = unsafe { GetDpiForWindow(surface.window) };
            let base_width = surface.height as f32 * CARD_HEIGHT * 0.75;
            let span = (base_width * 2.2, base_width * 4.0 / 3.0 * 2.0);
            let (sender, sharp) = std::sync::mpsc::channel();
            thread::Builder::new()
                .name(String::from("rune-float-decode"))
                .spawn(move || {
                    let _ = sender.send(CardFile::read(&path).and_then(|file| Card::decode(&file, TEXTURE_WIDTH)));
                })
                .ok()?;
            let hint = hint(if dpi == 0 { 96 } else { dpi });
            let hint_at = hint
                .as_ref()
                .map(|hint| {
                    let d = dpi.max(96) as f32 / 96.0;
                    let x0 = (surface.width - hint.width) / 2;
                    let y0 = surface.work_bottom - (44.0 * d).round() as i32 - hint.height;
                    Area { x0, y0, x1: x0 + hint.width, y1: y0 + hint.height }
                })
                .unwrap_or(NOWHERE);
            let threads = thread::available_parallelism().map(|n| n.get()).unwrap_or(8).clamp(2, 16);
            let mut cursor = Point::default();
            unsafe { GetCursorPos(&mut cursor) };
            let mut scene = Scene::resume(span.0, span.1, pose);
            scene.pointer(POINTER_MOVE, span.0 * 0.5, span.1 * 0.5);
            Some(Session {
                surface,
                card,
                sharp: Some(sharp),
                scene,
                span,
                base_width,
                zoom: 1.0,
                zoom_target: 1.0,
                leg: Leg::Out { since: Instant::now(), from },
                spot: from,
                fade: 1.0,
                drawn: NOWHERE,
                hint,
                hint_at,
                hint_alpha: 0.0,
                hint_drawn: 0.0,
                buffer: Vec::new(),
                threads,
                cost: 2.0e-5,
                rested: false,
                dirty: true,
                last_pose: (pose.yaw, pose.pitch),
                cursor,
                escape_down: unsafe { GetAsyncKeyState(VK_ESCAPE) } as u16 & 0x8000 != 0,
                last_input: Instant::now(),
                log: std::env::var_os("RUNE_FLOAT_LOG").and_then(|path| std::fs::File::create(path).ok()),
            })
        }

        /// Where the card rests: the middle of the monitor, at the current zoom.
        fn center(&self) -> Spot {
            Spot {
                x: self.surface.origin.x as f32 + self.surface.width as f32 * 0.5,
                y: self.surface.origin.y as f32 + self.surface.height as f32 * 0.5,
                width: self.base_width * self.zoom,
            }
        }

        /// The pointer in the scene's coordinates.
        fn pointer_at(&self, point: Point) -> (f32, f32) {
            (
                self.span.0 * 0.5 + point.x as f32 - self.spot.x,
                self.span.1 * 0.5 + point.y as f32 - self.spot.y,
            )
        }

        fn recall(&mut self, home: Option<Spot>, why: &str) {
            if matches!(self.leg, Leg::Back { .. } | Leg::Fade { .. }) {
                return;
            }
            if let Some(log) = &mut self.log {
                use std::io::Write;
                let _ = writeln!(log, "recall: {why} home {}", home.is_some());
            }
            let now = Instant::now();
            // Let the card turn idly on the way back, as it does inside Rune.
            self.scene.pointer(3, 0.0, 0.0);
            self.leg = match home {
                Some(_) => Leg::Back { since: now, from: self.spot },
                None => Leg::Fade { since: now, from: self.spot },
            };
        }

        fn input(&mut self, input: Input) {
            if matches!(self.leg, Leg::Back { .. } | Leg::Fade { .. }) {
                return;
            }
            self.last_input = Instant::now();
            let (x, y) = self.pointer_at(self.cursor);
            match input {
                Input::Down => self.scene.pointer(POINTER_DOWN, x, y),
                Input::Up => self.scene.pointer(POINTER_UP, x, y),
                Input::Lost => {
                    if self.scene.dragging() {
                        self.scene.pointer(POINTER_UP, x, y);
                    }
                }
                Input::Double => self.scene.flip(),
                Input::Wheel(steps) => {
                    self.zoom_target = (self.zoom_target * 1.12f32.powf(steps)).clamp(0.6, 1.8);
                }
            }
        }

        /// Advances one frame. Returns what Rune should hear and whether the trip is over.
        fn step(&mut self, dt: f32, home: Option<Spot>) -> (Option<FloatEvent>, bool) {
            let now = Instant::now();
            let mut event = None;
            let mut done = false;

            let mut cursor = Point::default();
            unsafe { GetCursorPos(&mut cursor) };
            let moved = cursor.x != self.cursor.x || cursor.y != self.cursor.y;
            self.cursor = cursor;
            if moved {
                self.last_input = now;
            }

            let escape = unsafe { GetAsyncKeyState(VK_ESCAPE) } as u16 & 0x8000 != 0;
            if escape && !self.escape_down {
                self.recall(home, "escape");
            }
            self.escape_down = escape;

            let blend = 1.0 - (-12.0 * dt).exp();
            self.zoom += (self.zoom_target - self.zoom) * blend;
            if (self.zoom_target - self.zoom).abs() < 0.0005 {
                self.zoom = self.zoom_target;
            }

            match self.leg {
                Leg::Out { since, from } => {
                    let u = (now.duration_since(since).as_secs_f32() / OUT_SECONDS).min(1.0);
                    let to = self.center();
                    let p = ease_out_cubic(u);
                    self.spot = Spot {
                        x: lerp(from.x, to.x, p),
                        y: lerp(from.y, to.y, p),
                        width: lerp(from.width, to.width, ease_out_back(u)),
                    };
                    if u >= 1.0 {
                        self.leg = Leg::Stay;
                    }
                }
                Leg::Stay => self.spot = self.center(),
                Leg::Back { since, from } => {
                    let u = (now.duration_since(since).as_secs_f32() / BACK_SECONDS).min(1.0);
                    match home {
                        Some(to) => {
                            let p = ease_in_out_cubic(u);
                            self.spot = Spot {
                                x: lerp(from.x, to.x, p),
                                y: lerp(from.y, to.y, p),
                                width: lerp(from.width, to.width, p),
                            };
                            if u >= 1.0 {
                                event = Some(FloatEvent::Home(self.scene.handoff()));
                                done = true;
                            }
                        }
                        // Rune went away mid-flight.
                        None => self.leg = Leg::Fade { since: now, from: self.spot },
                    }
                }
                Leg::Fade { since, from } => {
                    let u = (now.duration_since(since).as_secs_f32() / FADE_SECONDS).min(1.0);
                    self.fade = 1.0 - ease_out_cubic(u);
                    self.spot = Spot { width: from.width * (1.0 - 0.12 * u), ..from };
                    if u >= 1.0 {
                        event = Some(FloatEvent::Gone);
                        done = true;
                    }
                }
            }

            let following = matches!(self.leg, Leg::Out { .. } | Leg::Stay);
            if following && (moved || matches!(self.leg, Leg::Out { .. })) {
                let (x, y) = self.pointer_at(cursor);
                self.scene.pointer(POINTER_MOVE, x, y);
            }
            self.scene.step(dt);

            let hint_target = match self.leg {
                Leg::Stay => 1.0,
                Leg::Out { since, .. } if now.duration_since(since).as_secs_f32() > OUT_SECONDS * 0.6 => 1.0,
                _ => 0.0,
            };
            self.hint_alpha += (hint_target - self.hint_alpha) * (1.0 - (-9.0 * dt).exp());
            if (hint_target - self.hint_alpha).abs() < 0.01 {
                self.hint_alpha = hint_target;
            }

            if let Some(receiver) = &self.sharp {
                match receiver.try_recv() {
                    Ok(Ok(card)) => {
                        self.card = Arc::new(card);
                        self.sharp = None;
                        self.dirty = true;
                    }
                    Ok(Err(_)) | Err(TryRecvError::Disconnected) => self.sharp = None,
                    Err(TryRecvError::Empty) => {}
                }
            }
            (event, done)
        }

        /// True when this frame looks different from the last one drawn.
        fn changing(&self) -> bool {
            self.dirty
                || !matches!(self.leg, Leg::Stay)
                || self.zoom != self.zoom_target
                || self.hint_alpha != self.hint_drawn
                || !self.scene.still()
                || !self.rested
        }

        fn draw(&mut self) {
            let mut pose: Pose = self.scene.pose();
            pose.alpha *= self.fade;
            let still = self.scene.still() && matches!(self.leg, Leg::Stay) && self.zoom == self.zoom_target;
            let shown_width = self.spot.width * pose.zoom;
            let full_w = (shown_width * BOX_W).ceil().max(8.0);
            let full_h = (shown_width * BOX_H).ceil().max(8.0);

            // While the pointer moves the card renders smaller and is scaled up, to keep
            // up with the hand. The moment the pointer rests every frame is drawn at full
            // resolution: the shimmer is slow enough to show at a lower frame rate.
            self.last_pose = (pose.yaw, pose.pitch);
            let calm = matches!(self.leg, Leg::Stay)
                && self.zoom == self.zoom_target
                && !self.scene.dragging()
                && self.last_input.elapsed() > Duration::from_millis(220);
            let scale = if still || calm {
                1.0
            } else {
                (26.0 / (self.cost * full_w * full_h)).sqrt().clamp(0.5, 1.0)
            };
            let render_w = (full_w * scale).round().max(8.0) as usize;
            let render_h = (full_h * scale).round().max(8.0) as usize;
            self.buffer.clear();
            self.buffer.resize(render_w * render_h * 4, 0);
            let started = Instant::now();
            card::render_with(
                &self.card,
                &pose,
                render_w,
                render_h,
                self.spot.width * render_w as f32 / full_w,
                &mut self.buffer,
                self.threads,
            );
            let spent = started.elapsed().as_secs_f32() * 1000.0;
            // One slow frame (another program busy for a moment) should not drop the
            // quality for the next second: spikes count for little, speed-ups for more.
            let measured = (spent / (render_w * render_h) as f32).min(self.cost * 1.6);
            let weight = if measured < self.cost { 0.3 } else { 0.1 };
            self.cost = (self.cost * (1.0 - weight) + measured * weight).clamp(1e-6, 1e-3);
            if let Some(log) = &mut self.log {
                use std::io::Write;
                let _ = writeln!(
                    log,
                    "scale {scale:.2} render {render_w}x{render_h} {spent:.1}ms card {:.0} calm {calm} still {still} sharp {}",
                    self.spot.width,
                    self.sharp.is_none()
                );
            }

            let x0 = (self.spot.x - self.surface.origin.x as f32 - full_w * 0.5).round() as i32;
            let y0 = (self.spot.y - self.surface.origin.y as f32 - full_h * 0.5).round() as i32;
            let full = Area { x0, y0, x1: x0 + full_w as i32, y1: y0 + full_h as i32 };
            let (width, height) = (self.surface.width, self.surface.height);
            let now_area = full.clip(width, height);
            let hint_touched = self.hint_alpha != self.hint_drawn
                || self.drawn.meets(&self.hint_at)
                || now_area.meets(&self.hint_at);

            self.surface.clear(self.drawn);
            if hint_touched {
                self.surface.clear(self.hint_at);
            }
            let threads = self.threads.min(8);
            let buffer = std::mem::take(&mut self.buffer);
            blit(&buffer, render_w, render_h, self.surface.pixels(), width as usize, full, now_area, threads);
            self.buffer = buffer;
            if hint_touched {
                if let Some(hint) = &self.hint {
                    composite(self.surface.pixels(), width, height, hint, self.hint_at, self.hint_alpha);
                }
            }
            let mut dirty = self.drawn.union(now_area);
            if hint_touched {
                dirty = dirty.union(self.hint_at.clip(width, height));
            }
            self.surface.present(dirty);
            self.drawn = now_area;
            self.hint_drawn = self.hint_alpha;
            self.rested = still;
            self.dirty = false;
        }
    }

    fn pump() {
        unsafe {
            let mut msg: Msg = std::mem::zeroed();
            while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    fn wait(until: Instant) {
        let now = Instant::now();
        if until <= now {
            return;
        }
        let millis = until.duration_since(now).as_millis().clamp(1, 100) as u32;
        unsafe {
            MsgWaitForMultipleObjects(0, std::ptr::null(), 0, millis, QS_ALLINPUT);
        }
    }

    fn register() {
        unsafe {
            let instance = GetModuleHandleW(std::ptr::null());
            let class_name = wide(CLASS);
            let class = WndClassExW {
                size: std::mem::size_of::<WndClassExW>() as u32,
                style: CS_DBLCLKS,
                proc_: window_proc,
                class_extra: 0,
                window_extra: 0,
                instance,
                icon: std::ptr::null_mut(),
                cursor: LoadCursorW(std::ptr::null_mut(), IDC_HAND as *const u16),
                background: std::ptr::null_mut(),
                menu_name: std::ptr::null(),
                class_name: class_name.as_ptr(),
                small_icon: std::ptr::null_mut(),
            };
            RegisterClassExW(&class);
        }
    }

    pub(super) fn run(commands: Receiver<Command>, events: Sender<FloatEvent>, home: Arc<Mutex<Option<Spot>>>) {
        register();
        let home_now = || *home.lock().unwrap_or_else(|e| e.into_inner());
        while let Ok(command) = commands.recv() {
            let Command::Open { card, path, from, pose } = command else {
                continue;
            };
            full_speed(true);
            let Some(mut session) = Session::new(card, path, from, pose) else {
                full_speed(false);
                let _ = events.send(FloatEvent::Gone);
                continue;
            };
            session.draw();
            let _ = events.send(FloatEvent::Out);
            let mut last = Instant::now();
            let mut next = last + Duration::from_millis(16);
            'trip: loop {
                pump();
                loop {
                    match commands.try_recv() {
                        Ok(Command::Recall) => session.recall(home_now(), "rune"),
                        Ok(Command::Close) | Err(TryRecvError::Disconnected) => {
                            let _ = events.send(FloatEvent::Gone);
                            break 'trip;
                        }
                        Ok(Command::Open { .. }) => {}
                        Err(TryRecvError::Empty) => break,
                    }
                }
                for input in INPUT.with(|queue| std::mem::take(&mut *queue.borrow_mut())) {
                    session.input(input);
                }
                let now = Instant::now();
                if now < next {
                    wait(next);
                    continue;
                }
                let dt = now.duration_since(last).as_secs_f32();
                last = now;
                let (event, done) = session.step(dt, home_now());
                if session.changing() {
                    session.draw();
                    next = now + Duration::from_millis(16);
                } else {
                    // Nothing moves: look at the pointer and the keyboard now and then.
                    next = now + Duration::from_millis(30);
                }
                if let Some(event) = event {
                    let _ = events.send(event);
                }
                if done {
                    // Rune draws the card again within a frame or two; hold this one until
                    // then so there is no gap.
                    let until = Instant::now() + Duration::from_millis(90);
                    while Instant::now() < until {
                        pump();
                        wait(until);
                    }
                    break;
                }
            }
            drop(session);
            pump();
            full_speed(false);
        }
    }
}
