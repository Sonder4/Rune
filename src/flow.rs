//! The main page's background: contour lines of a slowly drifting field, light gray on
//! white, with now and then one line a little darker running through. The lines thin out
//! around the header, the middle of the page and the self-check strip, so the page stays
//! quiet where there is something to read.
//!
//! The field is evaluated on a coarse grid and interpolated per pixel, so a frame at full
//! device resolution costs a few milliseconds of one core.

/// Grid spacing in device pixels.
const CELL: usize = 4;
/// Contour levels per unit of the field.
const LEVELS: f32 = 4.2;

/// Where the page wants the lines kept clear, in logical pixels.
#[derive(Clone, Copy, Debug)]
pub struct Look {
    /// Centre of the clear area around the drop zone or the launch button.
    pub center: (f32, f32),
    pub radius: f32,
    /// The header ends here; the lines fade in below it.
    pub top: f32,
    /// The self-check strip starts here; the lines fade out above it.
    pub bottom: f32,
}

#[derive(Default)]
pub struct Flow {
    time: f32,
    speed: f32,
    field: Vec<f32>,
    mask: Vec<f32>,
}

impl Flow {
    /// Advances the drift. `speed` 1 is the resting pace; the change is eased so the
    /// lines speed up and calm down smoothly.
    pub fn step(&mut self, dt: f32, speed: f32) {
        let dt = dt.min(0.25);
        if self.speed == 0.0 {
            self.speed = speed;
        }
        self.speed += (speed - self.speed) * (dt * 1.6).min(1.0);
        self.time += dt * self.speed;
    }

    /// Draws a frame of `width` x `height` device pixels (premultiplied RGBA, opaque).
    pub fn render(&mut self, width: usize, height: usize, scale: f32, look: &Look, out: &mut [u8]) {
        if width == 0 || height == 0 || out.len() < width * height * 4 {
            return;
        }
        let columns = width / CELL + 2;
        let rows = height / CELL + 2;
        self.field.resize(columns * rows, 0.0);
        self.mask.resize(columns * rows, 0.0);
        let t = self.time;
        for row in 0..rows {
            let y = (row * CELL) as f32 / scale;
            for column in 0..columns {
                let x = (column * CELL) as f32 / scale;
                let index = row * columns + column;
                self.field[index] = field(x, y, t) * LEVELS;
                self.mask[index] = mask(x, y, look);
            }
        }

        let half_width = 0.45 * scale.max(1.0);
        let cell = CELL as f32;
        let pulse_phase = t * 0.9;
        for row in 0..rows - 1 {
            let y0 = row * CELL;
            if y0 >= height {
                break;
            }
            for column in 0..columns - 1 {
                let x0 = column * CELL;
                if x0 >= width {
                    break;
                }
                let i = row * columns + column;
                let (f00, f10, f01, f11) = (
                    self.field[i],
                    self.field[i + 1],
                    self.field[i + columns],
                    self.field[i + columns + 1],
                );
                let (m00, m10, m01, m11) = (
                    self.mask[i],
                    self.mask[i + 1],
                    self.mask[i + columns],
                    self.mask[i + columns + 1],
                );
                // Within one cell the slope is close to constant.
                let gx = ((f10 - f00) + (f11 - f01)) * 0.5 / cell;
                let gy = ((f01 - f00) + (f11 - f10)) * 0.5 / cell;
                let slope = (gx * gx + gy * gy).sqrt().max(1e-4);
                let blank = m00 + m10 + m01 + m11 < 0.004;
                for dy in 0..CELL {
                    let y = y0 + dy;
                    if y >= height {
                        break;
                    }
                    let v = dy as f32 / cell;
                    let line = &mut out[(y * width + x0) * 4..];
                    for dx in 0..CELL.min(width - x0) {
                        let u = dx as f32 / cell;
                        let pixel = &mut line[dx * 4..dx * 4 + 4];
                        if blank {
                            pixel.copy_from_slice(&[255, 255, 255, 255]);
                            continue;
                        }
                        let top = f00 + (f10 - f00) * u;
                        let bottom = f01 + (f11 - f01) * u;
                        let value = top + (bottom - top) * v;
                        let nearest = value.round();
                        let distance = (value - nearest).abs() / slope;
                        let coverage = (half_width + 0.5 - distance).clamp(0.0, 1.0);
                        let mut ink = 0.0;
                        if coverage > 0.0 {
                            let top = m00 + (m10 - m00) * u;
                            let bottom = m01 + (m11 - m01) * u;
                            let fade = top + (bottom - top) * v;
                            // Each contour has its own phase; now and then one comes up darker.
                            let pulse = 0.5 + 0.5 * (nearest * 1.93 + pulse_phase).sin();
                            let pulse = pulse * pulse;
                            let pulse = pulse * pulse * pulse;
                            ink = coverage * fade * (0.10 + 0.20 * pulse);
                        }
                        let gray = (255.0 * (1.0 - ink)) as u8;
                        pixel.copy_from_slice(&[gray, gray, gray, 255]);
                    }
                }
            }
        }
    }
}

/// Three slow waves, each bent by another, give soft, flowing contours.
fn field(x: f32, y: f32, t: f32) -> f32 {
    let a = (x * 0.0105 + t * 0.19 + (y * 0.0075 - t * 0.11).sin() * 1.7).sin();
    let b = (y * 0.0092 - t * 0.15 + (x * 0.0068 + t * 0.08).sin() * 1.5).sin();
    let c = ((x - y) * 0.0046 + t * 0.05).sin();
    a * 0.5 + b * 0.42 + c * 0.38
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn mask(x: f32, y: f32, look: &Look) -> f32 {
    let (cx, cy) = look.center;
    let distance = ((x - cx).powi(2) + ((y - cy) * 0.9).powi(2)).sqrt();
    let around = smoothstep(look.radius * 0.7, look.radius * 1.35, distance);
    let below_header = smoothstep(look.top, look.top + 70.0, y);
    let above_strip = 1.0 - smoothstep(look.bottom - 70.0, look.bottom, y);
    around * below_header * above_strip
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_light_lines_on_white() {
        let look = Look {
            center: (210.0, 250.0),
            radius: 120.0,
            top: 60.0,
            bottom: 490.0,
        };
        let (width, height) = (420, 540);
        let mut out = vec![0u8; width * height * 4];
        let mut flow = Flow::default();
        flow.step(0.5, 1.0);
        flow.render(width, height, 1.0, &look, &mut out);
        assert!(out.chunks_exact(4).all(|pixel| pixel[3] == 255 && pixel[0] == pixel[1]));
        // Lines are drawn, never darker than a light gray, and the middle stays clear.
        let darkest = out.chunks_exact(4).map(|pixel| pixel[0]).min().unwrap();
        assert!(darkest < 250 && darkest > 150, "darkest {darkest}");
        let middle = (250 * width + 210) * 4;
        assert_eq!(&out[middle..middle + 4], &[255, 255, 255, 255]);
    }
}
