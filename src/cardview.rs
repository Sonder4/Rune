//! Motion for the flash card page: the idle orbit, pointer tilt, drag and flip, the
//! redeem spin, and confetti. Pure state stepped by the window's frame timer; drawing
//! the card itself is `card::render`.

use std::f32::consts::{PI, TAU};

use crate::card::Pose;

/// Pointer events from the canvas, as sent by the Slint `TouchArea`.
pub const POINTER_MOVE: i32 = 0;
pub const POINTER_DOWN: i32 = 1;
pub const POINTER_UP: i32 = 2;
// Anything else (3) means the pointer left the card.

/// Something the window must react to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// The redeem spin has come to rest on the front with this result.
    Settled { success: bool },
    /// The card has played its exit and is gone.
    ExitDone,
}

#[derive(Clone, Copy)]
struct Drag {
    x: f32,
    y: f32,
    yaw: f32,
    pitch: f32,
    moved: bool,
}

#[derive(Clone, Copy)]
enum Motion {
    Free,
    /// Spinning while the key is checked; `result` arrives from the worker.
    Spin { since: f32, speed: f32, result: Option<bool> },
    /// Coming to rest after the spin.
    Settle { since: f32, from: f32, to: f32, length: f32, success: bool },
    Exit { since: f32 },
}

/// Enough of a scene's pose to carry the card from one view into another.
#[derive(Clone, Copy, Debug)]
pub struct Handoff {
    pub yaw: f32,
    pub pitch: f32,
    pub face: f32,
    pub orbit: f32,
}

pub struct Scene {
    width: f32,
    height: f32,
    clock: f32,
    orbit: f32,
    face: f32,
    yaw: f32,
    pitch: f32,
    target_yaw: f32,
    target_pitch: f32,
    hover: Option<(f32, f32)>,
    drag: Option<Drag>,
    flip_until: f32,
    motion: Motion,
    /// When the card appeared; the intro plays from here.
    shown_at: Option<f32>,
    pop_at: Option<f32>,
    shake_at: Option<f32>,
    /// The idle orbit runs until this clock time, then eases to a stop so an unattended
    /// card costs nothing to show.
    awake_until: f32,
    /// How fast scene time runs, 0 (resting) to 1.
    pace: f32,
}

/// Seconds the idle orbit keeps going after the card appears or is touched.
const AWAKE_AFTER_SHOW: f32 = 7.0;
const AWAKE_AFTER_INPUT: f32 = 4.0;

impl Scene {
    pub fn new(width: f32, height: f32) -> Self {
        Self {
            width,
            height,
            clock: 0.0,
            orbit: 0.0,
            face: 0.0,
            yaw: -70.0,
            pitch: 0.0,
            target_yaw: 0.0,
            target_pitch: 0.0,
            hover: None,
            drag: None,
            flip_until: 0.0,
            motion: Motion::Free,
            shown_at: None,
            pop_at: None,
            shake_at: None,
            awake_until: 0.0,
            pace: 1.0,
        }
    }

    /// A scene that takes over another one's pose, its intro already played.
    pub fn resume(width: f32, height: f32, from: Handoff) -> Self {
        let mut scene = Self::new(width, height);
        scene.yaw = from.yaw;
        scene.pitch = from.pitch;
        scene.target_yaw = from.yaw;
        scene.target_pitch = from.pitch;
        scene.face = from.face;
        scene.orbit = from.orbit;
        scene.shown_at = Some(-10.0);
        scene.wake(AWAKE_AFTER_INPUT);
        scene
    }

    pub fn handoff(&self) -> Handoff {
        Handoff { yaw: self.yaw, pitch: self.pitch, face: self.face, orbit: self.orbit }
    }

    /// True while the pointer holds the card.
    pub fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    /// Starts the intro; called once the card has decoded.
    pub fn show(&mut self) {
        self.shown_at = Some(self.clock);
        self.yaw = self.face - 70.0;
        self.pitch = 6.0;
        self.wake(AWAKE_AFTER_SHOW);
    }

    fn wake(&mut self, seconds: f32) {
        self.awake_until = self.awake_until.max(self.clock + seconds);
    }

    /// True when nothing moves: the last frame drawn can stay on screen as it is.
    pub fn still(&self) -> bool {
        let now = self.clock;
        let settling = |at: Option<f32>, length: f32| at.is_some_and(|at| now - at < length);
        self.pace == 0.0
            && !self.busy()
            && self.drag.is_none()
            && (self.target_yaw - self.yaw).abs() < 0.02
            && (self.target_pitch - self.pitch).abs() < 0.02
            && !settling(self.shown_at, 0.8)
            && !settling(self.pop_at, 0.6)
            && !settling(self.shake_at, 1.0)
    }

    pub fn busy(&self) -> bool {
        !matches!(self.motion, Motion::Free)
    }

    pub fn pointer(&mut self, kind: i32, x: f32, y: f32) {
        if self.busy() {
            self.drag = None;
            return;
        }
        self.wake(AWAKE_AFTER_INPUT);
        match kind {
            POINTER_DOWN => {
                self.drag = Some(Drag { x, y, yaw: self.yaw, pitch: self.pitch, moved: false });
            }
            POINTER_MOVE => {
                self.hover = Some((x, y));
                if let Some(drag) = &mut self.drag {
                    let (dx, dy) = (x - drag.x, y - drag.y);
                    drag.moved |= dx.abs() + dy.abs() > 4.0;
                    let span = (self.width * 0.6).min(self.height * 0.5).max(1.0);
                    self.target_yaw = drag.yaw + 180.0 * dx / span;
                    self.target_pitch = (drag.pitch - dy * 0.12).clamp(-19.0, 19.0);
                }
            }
            POINTER_UP => {
                if let Some(drag) = self.drag.take() {
                    if drag.moved {
                        self.face = (self.target_yaw / 180.0).round() * 180.0;
                        self.flip_until = self.clock + 0.9;
                    }
                }
            }
            _ => {
                self.hover = None;
                if let Some(drag) = self.drag.take() {
                    if drag.moved {
                        self.face = (self.target_yaw / 180.0).round() * 180.0;
                    }
                }
            }
        }
    }

    pub fn flip(&mut self) {
        if self.busy() {
            return;
        }
        self.face += 180.0;
        self.flip_until = self.clock + 0.9;
        self.wake(AWAKE_AFTER_INPUT);
    }

    /// The key check has started: the card spins faster and faster.
    pub fn spin(&mut self) {
        self.drag = None;
        self.shake_at = None;
        self.motion = Motion::Spin { since: self.clock, speed: 0.0, result: None };
    }

    /// The key check has finished; the spin winds down onto the front.
    pub fn resolve(&mut self, success: bool) {
        if let Motion::Spin { result, .. } = &mut self.motion {
            *result = Some(success);
        }
    }

    /// The card leaves the page.
    pub fn exit(&mut self) {
        self.drag = None;
        self.motion = Motion::Exit { since: self.clock };
    }

    pub fn step(&mut self, dt: f32) -> Option<Event> {
        let dt = dt.clamp(0.0, 0.1);
        self.clock += dt;
        let now = self.clock;
        // The orbit and the shimmer slow to a stop when nobody is looking, and pick up
        // again on the next touch.
        let awake = now < self.awake_until || self.busy() || self.drag.is_some();
        let target = if awake { 1.0 } else { 0.0 };
        self.pace += (target - self.pace) * (1.0 - (-2.4 * dt).exp());
        if !awake && self.pace < 0.004 {
            self.pace = 0.0;
        }
        self.orbit += dt * TAU / 5.2 * self.pace;
        let mut event = None;

        match self.motion {
            Motion::Spin { since, speed, result } => {
                let age = now - since;
                let speed = (speed + 1500.0 * dt).min(1080.0);
                self.yaw += speed * dt;
                self.pitch += (0.0 - self.pitch) * (1.0 - (-6.0 * dt).exp());
                self.motion = Motion::Spin { since, speed, result };
                if let Some(success) = result {
                    if age >= 1.1 && speed >= 1000.0 {
                        // easeOutCubic starts at 3x its average speed, so the length below
                        // keeps the hand-over smooth.
                        let to = ((self.yaw + speed * 0.45) / 360.0).ceil() * 360.0;
                        let length = 3.0 * (to - self.yaw) / speed;
                        self.motion = Motion::Settle { since: now, from: self.yaw, to, length, success };
                    }
                }
            }
            Motion::Settle { since, from, to, length, success } => {
                let u = ((now - since) / length).min(1.0);
                self.yaw = from + (to - from) * ease_out_cubic(u);
                self.pitch += (0.0 - self.pitch) * (1.0 - (-6.0 * dt).exp());
                if u >= 1.0 {
                    self.face = to;
                    self.target_yaw = to;
                    self.motion = Motion::Free;
                    self.wake(AWAKE_AFTER_INPUT);
                    if success {
                        self.pop_at = Some(now);
                    } else {
                        self.shake_at = Some(now);
                    }
                    event = Some(Event::Settled { success });
                }
            }
            Motion::Exit { since } => {
                self.follow(dt, 9.0);
                if now - since >= 0.5 {
                    event = Some(Event::ExitDone);
                }
            }
            Motion::Free => {
                let k = if self.drag.is_some() {
                    22.0
                } else if now < self.flip_until {
                    5.5
                } else {
                    9.0
                };
                self.follow(dt, k);
            }
        }
        event
    }

    fn follow(&mut self, dt: f32, k: f32) {
        if self.drag.is_none() {
            match self.hover {
                Some((x, y)) if self.clock >= self.flip_until => {
                    let nx = (x / self.width.max(1.0)) * 2.0 - 1.0;
                    let ny = (y / self.height.max(1.0)) * 2.0 - 1.0;
                    self.target_yaw = self.face + (nx * 30.0).clamp(-30.0, 30.0);
                    self.target_pitch = (-ny * 19.0).clamp(-19.0, 19.0);
                }
                _ => {
                    self.target_yaw = self.face + 24.0 * self.orbit.sin();
                    self.target_pitch = 11.5 * (2.0 * self.orbit).sin();
                }
            }
        }
        let blend = 1.0 - (-k * dt).exp();
        self.yaw += (self.target_yaw - self.yaw) * blend;
        self.pitch += (self.target_pitch - self.pitch) * blend;
    }

    pub fn pose(&self) -> Pose {
        let now = self.clock;
        let intro = self.shown_at.map(|at| now - at).unwrap_or(0.0);
        let mut zoom = 0.86 + 0.14 * ease_out_back((intro / 0.7).min(1.0));
        let mut alpha = ease_out_cubic((intro / 0.45).min(1.0));
        if self.shown_at.is_none() {
            alpha = 0.0;
        }
        let mut flash = 0.0;
        let mut yaw = self.yaw;

        if let Some(at) = self.pop_at {
            let u = now - at;
            if u < 0.6 {
                flash = 0.55 * (-u / 0.12).exp();
                zoom *= 1.0 + 0.06 * (PI * (u / 0.35).min(1.0)).sin();
            }
        }
        if let Some(at) = self.shake_at {
            let u = now - at;
            if u < 1.0 {
                yaw += 7.0 * (38.0 * u).sin() * (-5.5 * u).exp();
            }
        }
        if let Motion::Exit { since } = self.motion {
            let u = ease_in_cubic(((now - since) / 0.5).min(1.0));
            zoom *= 1.0 - 0.4 * u;
            alpha *= 1.0 - u;
        }
        Pose { yaw, pitch: self.pitch, time: self.orbit, zoom, alpha, flash }
    }

    /// True once the card has been shown.
    pub fn visible(&self) -> bool {
        self.shown_at.is_some()
    }
}

fn ease_out_cubic(u: f32) -> f32 {
    1.0 - (1.0 - u).powi(3)
}

fn ease_in_cubic(u: f32) -> f32 {
    u * u * u
}

fn ease_out_back(u: f32) -> f32 {
    let c1 = 1.70158;
    let c3 = c1 + 1.0;
    1.0 + c3 * (u - 1.0).powi(3) + c1 * (u - 1.0).powi(2)
}

// ---------------------------------------------------------------------------------------
// Confetti

struct Piece {
    x: f32,
    y: f32,
    vx: f32,
    vy: f32,
    w: f32,
    h: f32,
    rot: f32,
    spin: f32,
    flip: f32,
    flip_speed: f32,
    sway: f32,
    round: bool,
    color: [u8; 3],
    age: f32,
    life: f32,
}

/// Paper confetti in window coordinates (logical pixels).
#[derive(Default)]
pub struct Confetti {
    pieces: Vec<Piece>,
    seed: u32,
}

/// Black, grays and nothing else: confetti for the main page.
pub const MONO: [[u8; 3]; 4] = [[17, 17, 17], [58, 58, 58], [107, 107, 107], [176, 176, 176]];

impl Confetti {
    pub fn active(&self) -> bool {
        !self.pieces.is_empty()
    }

    fn random(&mut self) -> f32 {
        // xorshift; the look only needs variety.
        let mut x = self.seed.wrapping_add(0x9E37_79B9);
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.seed = x;
        (x >> 8) as f32 / (1u32 << 24) as f32
    }

    /// Two cannons at the lower corners of a `width` x `height` area firing inward and up.
    pub fn burst(&mut self, width: f32, height: f32, count: usize, colors: &[[u8; 3]]) {
        if self.seed == 0 {
            self.seed = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.subsec_nanos() | 1)
                .unwrap_or(7);
        }
        let colors: &[[u8; 3]] = if colors.is_empty() { &MONO } else { colors };
        for index in 0..count {
            let left = index % 2 == 0;
            let x = if left { -6.0 } else { width + 6.0 };
            let y = height * (0.72 + 0.12 * self.random());
            // Up and inward, 50..80 degrees above the horizontal.
            let angle = (50.0 + 30.0 * self.random()).to_radians();
            let speed = 520.0 + 420.0 * self.random();
            let direction = if left { 1.0 } else { -1.0 };
            let round = self.random() < 0.22;
            let size = 5.0 + 4.0 * self.random();
            let color = colors[(self.random() * colors.len() as f32) as usize % colors.len()];
            let piece = Piece {
                x,
                y,
                vx: direction * angle.cos() * speed,
                vy: -angle.sin() * speed,
                w: if round { size * 0.8 } else { size },
                h: if round { size * 0.8 } else { size * (0.45 + 0.25 * self.random()) },
                rot: TAU * self.random(),
                spin: (self.random() - 0.5) * 14.0,
                flip: TAU * self.random(),
                flip_speed: 6.0 + 8.0 * self.random(),
                sway: TAU * self.random(),
                round,
                color,
                age: -0.12 * self.random(),
                life: 2.6 + 1.2 * self.random(),
            };
            self.pieces.push(piece);
        }
    }

    pub fn step(&mut self, dt: f32, height: f32) {
        let dt = dt.clamp(0.0, 0.05);
        for piece in &mut self.pieces {
            piece.age += dt;
            if piece.age < 0.0 {
                continue;
            }
            // Paper: gravity, strong air drag and a little flutter.
            let drag = (-2.2 * dt).exp();
            piece.vx *= drag;
            piece.vy = piece.vy * drag + 900.0 * dt;
            piece.vy = piece.vy.min(260.0);
            piece.x += (piece.vx + 38.0 * (piece.age * 5.0 + piece.sway).sin()) * dt;
            piece.y += piece.vy * dt;
            piece.rot += piece.spin * dt;
            piece.flip += piece.flip_speed * dt;
        }
        self.pieces.retain(|piece| piece.age < piece.life && piece.y < height + 30.0);
    }

    /// Draws into a premultiplied RGBA buffer of `width` x `height` device pixels;
    /// `scale` is device pixels per logical pixel.
    pub fn render(&self, width: usize, height: usize, scale: f32, out: &mut [u8]) {
        out.fill(0);
        for piece in &self.pieces {
            if piece.age < 0.0 {
                continue;
            }
            let fade = ((piece.life - piece.age) / 0.6).clamp(0.0, 1.0);
            let squash = piece.flip.cos().abs().max(0.12);
            // Paper turning away from the light reads slightly darker.
            let shade = 0.82 + 0.18 * squash;
            let hx = piece.w * 0.5 * scale;
            let hy = piece.h * 0.5 * scale * squash;
            let (cx, cy) = (piece.x * scale, piece.y * scale);
            let (s, c) = piece.rot.sin_cos();
            let reach = hx.max(hy) + 1.5;
            let x0 = ((cx - reach).floor().max(0.0)) as usize;
            let x1 = ((cx + reach).ceil().min(width as f32)) as usize;
            let y0 = ((cy - reach).floor().max(0.0)) as usize;
            let y1 = ((cy + reach).ceil().min(height as f32)) as usize;
            let color = piece.color.map(|channel| channel as f32 * shade);
            for py in y0..y1 {
                for px in x0..x1 {
                    let (dx, dy) = (px as f32 + 0.5 - cx, py as f32 + 0.5 - cy);
                    let (lx, ly) = (dx * c + dy * s, -dx * s + dy * c);
                    let distance = if piece.round {
                        // Ellipse, approximated in the scaled space.
                        let k = (lx / hx.max(0.5)).hypot(ly / hy.max(0.5));
                        (k - 1.0) * hx.min(hy).max(0.5)
                    } else {
                        let qx = lx.abs() - hx;
                        let qy = ly.abs() - hy;
                        qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0)
                    };
                    let coverage = (0.5 - distance).clamp(0.0, 1.0) * fade;
                    if coverage <= 0.0 {
                        continue;
                    }
                    let at = (py * width + px) * 4;
                    let keep = 1.0 - coverage;
                    for channel in 0..3 {
                        out[at + channel] =
                            (color[channel] * coverage + out[at + channel] as f32 * keep) as u8;
                    }
                    out[at + 3] = (255.0 * coverage + out[at + 3] as f32 * keep) as u8;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redeem_spin_settles_on_the_front() {
        let mut scene = Scene::new(420.0, 360.0);
        scene.show();
        scene.spin();
        let mut settled = None;
        for frame in 0..600 {
            if frame == 30 {
                scene.resolve(true);
            }
            if let Some(Event::Settled { success }) = scene.step(1.0 / 60.0) {
                settled = Some(success);
                break;
            }
        }
        assert_eq!(settled, Some(true));
        let yaw = scene.pose().yaw;
        assert!((yaw / 360.0 - (yaw / 360.0).round()).abs() < 1e-3, "yaw {yaw}");
        assert!(yaw >= 720.0);
    }

    #[test]
    fn idle_card_comes_to_rest_and_wakes_on_touch() {
        let mut scene = Scene::new(420.0, 360.0);
        scene.show();
        let rest = (0..60 * 20).position(|_| {
            scene.step(1.0 / 60.0);
            scene.still()
        });
        let rest = rest.expect("the card never came to rest") as f32 / 60.0;
        assert!(rest > AWAKE_AFTER_SHOW && rest < AWAKE_AFTER_SHOW + 6.0, "rested after {rest}s");
        let time = scene.pose().time;
        scene.step(1.0 / 60.0);
        assert_eq!(scene.pose().time, time);
        scene.pointer(POINTER_MOVE, 300.0, 100.0);
        scene.step(1.0 / 60.0);
        assert!(!scene.still());
    }

    #[test]
    fn exit_finishes() {
        let mut scene = Scene::new(420.0, 360.0);
        scene.show();
        scene.exit();
        let done = (0..60).any(|_| scene.step(1.0 / 60.0) == Some(Event::ExitDone));
        assert!(done);
        assert!(scene.pose().alpha < 0.05);
    }

    #[test]
    fn confetti_falls_away() {
        let mut confetti = Confetti::default();
        confetti.burst(420.0, 540.0, 80, &MONO);
        let mut buffer = vec![0u8; 42 * 54 * 4];
        confetti.render(42, 54, 0.1, &mut buffer);
        for _ in 0..400 {
            confetti.step(1.0 / 60.0, 540.0);
        }
        assert!(!confetti.active());
    }
}
