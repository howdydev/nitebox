//! Placeholder artwork, generated at runtime: abstract compositions of
//! gradients, discs, rings, bands and ridges. Deterministic per seed, so an
//! item always gets the same poster, thumbnail and backdrop.

use slint::{Rgba8Pixel, SharedPixelBuffer};

/// Composition variants.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Style {
    Horizon,
    Orbits,
    Bands,
    Mesh,
}

/// Where the focal shape goes: posters centre it, backdrops push it right so
/// the hero text on the left stays readable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Framing {
    Poster,
    Thumb,
    Backdrop,
}

#[derive(Clone, Copy)]
struct Rgb(f32, f32, f32);

impl Rgb {
    fn mix(self, o: Rgb, t: f32) -> Rgb {
        let t = t.clamp(0.0, 1.0);
        Rgb(
            self.0 + (o.0 - self.0) * t,
            self.1 + (o.1 - self.1) * t,
            self.2 + (o.2 - self.2) * t,
        )
    }
    fn scale(self, k: f32) -> Rgb {
        Rgb(self.0 * k, self.1 * k, self.2 * k)
    }
}

fn hsl(h: f32, s: f32, l: f32) -> Rgb {
    let h = h.rem_euclid(360.0) / 60.0;
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - (h % 2.0 - 1.0).abs());
    let (r, g, b) = match h as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = l - c / 2.0;
    Rgb(r + m, g + m, b + m)
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// SplitMix64: tiny deterministic PRNG.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }
    fn range(&mut self, a: f32, b: f32) -> f32 {
        a + (b - a) * self.unit()
    }
}

fn hash2(x: u32, y: u32, seed: u32) -> f32 {
    let mut h =
        x.wrapping_mul(0x8da6_b343) ^ y.wrapping_mul(0xd816_3841) ^ seed.wrapping_mul(0xcb1a_b31f);
    h ^= h >> 13;
    h = h.wrapping_mul(0x5bd1_e995);
    h ^= h >> 15;
    (h & 0xffff) as f32 / 65535.0
}

/// Render artwork for `seed` at `w` x `h` pixels.
pub fn render(seed: u64, w: u32, h: u32, framing: Framing) -> SharedPixelBuffer<Rgba8Pixel> {
    let mut rng = Rng(seed.wrapping_mul(0x2545_F491_4F6C_DD1D) ^ 0x5eed);
    let style = match rng.next() % 4 {
        0 => Style::Horizon,
        1 => Style::Orbits,
        2 => Style::Bands,
        _ => Style::Mesh,
    };
    let hue = rng.range(0.0, 360.0);
    let hue2 = hue + rng.range(25.0, 70.0) * if rng.unit() > 0.5 { 1.0 } else { -1.0 };
    let accent_hue = hue + rng.range(140.0, 220.0);
    let sky_top = hsl(hue, rng.range(0.45, 0.7), rng.range(0.13, 0.22));
    let sky_bottom = hsl(hue2, rng.range(0.5, 0.8), rng.range(0.28, 0.42));
    let glow = hsl(accent_hue, rng.range(0.65, 0.9), rng.range(0.6, 0.72));
    let shape2 = hsl(hue2 + 20.0, rng.range(0.4, 0.7), rng.range(0.45, 0.6));

    let aspect = w as f32 / h as f32;
    // Focal point in normalised (0..aspect, 0..1) coordinates.
    let (fx, fy) = match framing {
        Framing::Poster => (aspect * rng.range(0.35, 0.65), rng.range(0.28, 0.42)),
        Framing::Thumb => (aspect * rng.range(0.45, 0.7), rng.range(0.3, 0.5)),
        Framing::Backdrop => (aspect * rng.range(0.66, 0.78), rng.range(0.3, 0.45)),
    };
    let radius = match framing {
        Framing::Poster => rng.range(0.14, 0.22),
        _ => rng.range(0.2, 0.3),
    };
    // Ridge parameters (Horizon).
    let ridges: Vec<(f32, f32, f32, f32)> = (0..3)
        .map(|i| {
            (
                0.6 + i as f32 * 0.12,
                rng.range(3.0, 9.0),
                rng.range(0.0, std::f32::consts::TAU),
                rng.range(0.02, 0.05),
            )
        })
        .collect();
    // Mesh blobs.
    let blobs: Vec<(f32, f32, f32, Rgb)> = (0..4)
        .map(|i| {
            let c = match i {
                0 => glow,
                1 => shape2,
                2 => sky_bottom.scale(1.3),
                _ => hsl(hue + 90.0, 0.6, 0.45),
            };
            (
                rng.range(0.0, aspect),
                rng.range(0.0, 1.0),
                rng.range(0.25, 0.6),
                c,
            )
        })
        .collect();
    let band_angle = rng.range(-0.9, 0.9);
    let band_freq = rng.range(5.0, 11.0);
    let ring_freq = rng.range(14.0, 26.0);
    let grain = framing != Framing::Backdrop;
    let gseed = rng.next() as u32;

    let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(w, h);
    let px = buf.make_mut_slice();
    for y in 0..h {
        let v = (y as f32 + 0.5) / h as f32;
        for x in 0..w {
            let u = (x as f32 + 0.5) / h as f32;
            let mut c = sky_top.mix(sky_bottom, smoothstep(0.0, 1.0, v));
            let dx = u - fx;
            let dy = v - fy;
            let d = (dx * dx + dy * dy).sqrt();
            match style {
                Style::Horizon => {
                    // Glow, sun disc, then layered ridges in front.
                    c = c.mix(glow, 0.55 * (1.0 - smoothstep(0.0, radius * 3.0, d)));
                    c = c.mix(
                        glow.mix(Rgb(1.0, 0.97, 0.9), 0.35),
                        1.0 - smoothstep(radius - 0.004, radius + 0.004, d),
                    );
                    for (i, &(base, freq, phase, amp)) in ridges.iter().enumerate() {
                        let ridge = base
                            + amp * (u * freq + phase).sin()
                            + amp * 0.5 * (u * freq * 2.3 + phase * 1.7).sin();
                        if v > ridge {
                            let shade = 0.55 - i as f32 * 0.17;
                            c = sky_top
                                .mix(shape2, shade.max(0.05))
                                .scale(0.6 + 0.15 * (v - ridge));
                        }
                    }
                }
                Style::Orbits => {
                    c = c.mix(glow, 0.35 * (1.0 - smoothstep(0.0, radius * 4.0, d)));
                    let ring = ((d * ring_freq).fract() - 0.5).abs();
                    let ring_mask = (1.0 - smoothstep(0.02, 0.05, ring))
                        * (1.0 - smoothstep(radius * 1.2, radius * 4.5, d));
                    c = c.mix(shape2.mix(glow, 0.3), ring_mask * 0.7);
                    c = c.mix(
                        glow,
                        1.0 - smoothstep(radius * 0.5 - 0.004, radius * 0.5 + 0.004, d),
                    );
                }
                Style::Bands => {
                    let t = u * band_angle.cos() + v * band_angle.sin();
                    let band = (t * band_freq).fract();
                    let k = smoothstep(0.45, 0.5, band) - smoothstep(0.9, 0.95, band);
                    c = c.mix(shape2, k * 0.35);
                    c = c.mix(glow, 0.5 * (1.0 - smoothstep(0.0, radius * 2.5, d)));
                    c = c.mix(
                        glow.mix(Rgb(1.0, 1.0, 1.0), 0.2),
                        1.0 - smoothstep(radius * 0.8 - 0.004, radius * 0.8 + 0.004, d),
                    );
                }
                Style::Mesh => {
                    for &(bx, by, br, bc) in &blobs {
                        let bd = ((u - bx).powi(2) + (v - by).powi(2)).sqrt();
                        c = c.mix(bc, 0.75 * (1.0 - smoothstep(0.0, br, bd)));
                    }
                    let arc = (d - radius * 1.6).abs();
                    c = c.mix(
                        Rgb(1.0, 1.0, 1.0),
                        0.5 * (1.0 - smoothstep(0.002, 0.006, arc)),
                    );
                }
            }
            // Vignette.
            let cx = u / aspect - 0.5;
            let cy = v - 0.5;
            let vig = 1.0 - 0.55 * (cx * cx + cy * cy);
            c = c.scale(vig);
            let n = if grain {
                (hash2(x, y, gseed) - 0.5) * 0.035
            } else {
                0.0
            };
            let to8 = |f: f32| ((f + n).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            px[(y * w + x) as usize] = Rgba8Pixel {
                r: to8(c.0),
                g: to8(c.1),
                b: to8(c.2),
                a: 255,
            };
        }
    }
    buf
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deterministic_and_sized() {
        let a = render(7, 40, 60, Framing::Poster);
        let b = render(7, 40, 60, Framing::Poster);
        assert_eq!((a.width(), a.height()), (40, 60));
        assert_eq!(a.as_bytes(), b.as_bytes());
    }

    #[test]
    fn seeds_differ_and_images_are_not_flat() {
        let a = render(1, 48, 27, Framing::Backdrop);
        let b = render(2, 48, 27, Framing::Backdrop);
        assert_ne!(a.as_bytes(), b.as_bytes());
        let px = a.as_slice();
        let min = px
            .iter()
            .map(|p| p.r as u32 + p.g as u32 + p.b as u32)
            .min()
            .unwrap();
        let max = px
            .iter()
            .map(|p| p.r as u32 + p.g as u32 + p.b as u32)
            .max()
            .unwrap();
        assert!(max - min > 30, "image should have visible contrast");
        assert!(px.iter().all(|p| p.a == 255));
    }

    #[test]
    fn hsl_primaries() {
        let r = hsl(0.0, 1.0, 0.5);
        assert!((r.0 - 1.0).abs() < 1e-5 && r.1.abs() < 1e-5 && r.2.abs() < 1e-5);
        let g = hsl(120.0, 1.0, 0.5);
        assert!((g.1 - 1.0).abs() < 1e-5);
    }
}
