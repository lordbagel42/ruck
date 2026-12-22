//! Pictures drawn from a number, so the server needs no binary files.

use std::collections::HashMap;
use std::sync::{LazyLock, mpsc};

use axum::body::Bytes;
use tokio::sync::oneshot;

/// A small deterministic random source.
#[derive(Clone)]
pub struct Rng(pub u64);

impl Rng {
    pub fn draw(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    pub fn below(&mut self, limit: usize) -> usize {
        (self.draw() % limit.max(1) as u64) as usize
    }

    pub fn chance(&mut self, percent: u64) -> bool {
        self.draw() % 100 < percent
    }

    pub fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }
}

pub fn hash(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

fn hsl(hue: f32, saturation: f32, light: f32) -> [f32; 3] {
    let chroma = (1.0 - (2.0 * light - 1.0).abs()) * saturation;
    let channel = |offset: f32| {
        let at = (hue * 6.0 + offset).rem_euclid(6.0);
        let level = (2.0 - (at - 3.0).abs()).clamp(0.0, 1.0);
        light - chroma / 2.0 + chroma * (1.0 - level)
    };
    [channel(3.0), channel(1.0), channel(5.0)]
}

fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    let t = t.clamp(0.0, 1.0);
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

/// A mirrored block pattern on a flat colour.
pub fn avatar(seed: &str) -> Vec<u8> {
    let mut rng = Rng(hash(seed));
    let hue = rng.below(360) as f32 / 360.0;
    let back = hsl(hue, 0.45, 0.32);
    let front = hsl(hue + 0.08, 0.7, 0.72);
    let cells = rng.draw();
    let size = 144;
    png(size, size, |x, y| {
        let (column, row) = ((x * 6 / size) as i32, y * 6 / size);
        let column = if column > 2 { 5 - column } else { column } as u32;
        let on = cells >> (row * 3 + column) & 1 == 1;
        let [r, g, b] = if on { front } else { back };
        [r, g, b, 1.0]
    })
}

/// How many drawn pictures to keep.
const KEPT: usize = 256;

/// The picture with this name, drawn on a thread that leaves most of the time to others. A real
/// server has its own computer, so a busy one here must not slow the app that the tests measure.
pub async fn aside(name: String, draw: impl FnOnce() -> Vec<u8> + Send + 'static) -> Bytes {
    type Job = Box<dyn FnOnce(&mut HashMap<String, Bytes>) + Send>;
    static PAINTER: LazyLock<mpsc::Sender<Job>> = LazyLock::new(|| {
        let (jobs, queue) = mpsc::channel::<Job>();
        std::thread::spawn(move || {
            #[cfg(target_os = "linux")]
            rustix::process::setpriority_process(None, 10).ok();
            let mut kept = HashMap::new();
            queue.into_iter().for_each(|job| job(&mut kept));
        });
        jobs
    });
    let (done, picture) = oneshot::channel();
    let job = move |kept: &mut HashMap<String, Bytes>| {
        if kept.len() > KEPT {
            kept.clear();
        }
        let picture = kept.entry(name).or_insert_with(|| draw().into());
        done.send(picture.clone()).ok();
    };
    PAINTER.send(Box::new(job)).ok();
    picture.await.unwrap_or_default()
}

/// A landscape: a sky, a sun and three rows of hills.
pub fn scene(seed: &str, width: u32, height: u32) -> Vec<u8> {
    let mut rng = Rng(hash(seed));
    let hue = rng.below(360) as f32 / 360.0;
    let (top, bottom) = (hsl(hue, 0.55, 0.28), hsl(hue + 0.12, 0.8, 0.72));
    let sun = (
        0.2 + rng.below(60) as f32 / 100.0,
        0.25 + rng.below(25) as f32 / 100.0,
    );
    let phase: [f32; 3] = std::array::from_fn(|_| rng.below(628) as f32 / 100.0);
    let aspect = width as f32 / height as f32;
    png(width, height, |x, y| {
        let (u, v) = (x as f32 / width as f32, y as f32 / height as f32);
        let mut color = mix(top, bottom, v * 1.3);
        let distance = ((u - sun.0) * aspect).hypot(v - sun.1);
        color = mix([1.0, 0.95, 0.8], color, (distance - 0.09) * 60.0);
        for (layer, phase) in phase.iter().enumerate() {
            let depth = layer as f32;
            let ridge = 0.62
                + depth * 0.12
                + (u * (5.0 + depth * 3.0) + phase).sin() * 0.06
                + (u * (13.0 - depth * 2.0) + phase * 2.0).sin() * 0.025;
            let hill = hsl(hue + 0.05 * depth, 0.4, 0.34 - depth * 0.09);
            color = mix(color, hill, (v - ridge) * height as f32);
        }
        [color[0], color[1], color[2], 1.0]
    })
}

/// Two soft lights on a dark ground, which is what a huddle has behind it at first.
pub fn gradient(seed: &str, width: u32, height: u32) -> Vec<u8> {
    let number = seed
        .bytes()
        .last()
        .map_or(0, |last| last.wrapping_sub(b'0') % 10);
    let hue = 0.03 + f32::from(number) * 0.1;
    let ground = hsl(hue, 0.45, 0.16);
    let lights = [
        (0.1, 0.0, hsl(hue - 0.12, 0.45, 0.36)),
        (0.95, 1.0, hsl(hue + 0.1, 0.45, 0.34)),
    ];
    png(width, height, |x, y| {
        let (u, v) = (x as f32 / width as f32, y as f32 / height as f32);
        let color = lights.iter().fold(ground, |color, (x, y, light)| {
            let near = (1.0 - (u - x).hypot(v - y)).max(0.0);
            mix(color, *light, near * near * (3.0 - 2.0 * near))
        });
        [color[0], color[1], color[2], 1.0]
    })
}

/// A custom emoji: a face with two eyes on a transparent ground.
pub fn emoji(name: &str) -> Vec<u8> {
    let mut rng = Rng(hash(name));
    let hue = rng.below(360) as f32 / 360.0;
    let (light, dark) = (hsl(hue, 0.85, 0.68), hsl(hue + 0.05, 0.7, 0.45));
    let corner = 0.12 + rng.below(38) as f32 / 100.0;
    let smile = rng.below(100) as f32 / 100.0;
    let size = 96;
    png(size, size, |x, y| {
        let (u, v) = (
            (x as f32 + 0.5) / size as f32 - 0.5,
            (y as f32 + 0.5) / size as f32 - 0.5,
        );
        let inside = |x: f32, y: f32, half: f32, corner: f32| {
            let (dx, dy) = (
                (x.abs() - half + corner).max(0.0),
                (y.abs() - half + corner).max(0.0),
            );
            ((corner - dx.hypot(dy)) * size as f32).clamp(0.0, 1.0)
        };
        let alpha = inside(u, v, 0.46, corner.min(0.45));
        let mut color = mix(light, dark, v + 0.5);
        for side in [-0.16, 0.16] {
            let eye = (0.07 - (u - side).hypot(v + 0.08)) * size as f32;
            color = mix(color, [0.1, 0.08, 0.12], eye);
        }
        let curve = 0.14 + smile * (0.06 - u * u * 1.6);
        let mouth = (0.03 - (v - curve).abs()).min(0.2 - u.abs()) * size as f32;
        color = mix(color, [0.1, 0.08, 0.12], mouth);
        [color[0], color[1], color[2], alpha]
    })
}

/// Encodes a PNG without compression.
fn png(width: u32, height: u32, pixel: impl Fn(u32, u32) -> [f32; 4]) -> Vec<u8> {
    let mut raw = Vec::with_capacity((width as usize * 4 + 1) * height as usize);
    for y in 0..height {
        raw.push(0);
        for x in 0..width {
            raw.extend(pixel(x, y).map(|channel| (channel.clamp(0.0, 1.0) * 255.0).round() as u8));
        }
    }
    let mut zlib = vec![0x78, 0x01];
    let mut chunks = raw.chunks(0xffff).peekable();
    while let Some(chunk) = chunks.next() {
        zlib.push(u8::from(chunks.peek().is_none()));
        zlib.extend((chunk.len() as u16).to_le_bytes());
        zlib.extend((!(chunk.len() as u16)).to_le_bytes());
        zlib.extend(chunk);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for byte in &raw {
        a = (a + u32::from(*byte)) % 65_521;
        b = (b + a) % 65_521;
    }
    zlib.extend((b << 16 | a).to_be_bytes());

    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut header = Vec::new();
    header.extend(width.to_be_bytes());
    header.extend(height.to_be_bytes());
    header.extend([8, 6, 0, 0, 0]);
    for (kind, data) in [
        (b"IHDR", header.as_slice()),
        (b"IDAT", &zlib),
        (b"IEND", &[]),
    ] {
        out.extend((data.len() as u32).to_be_bytes());
        let start = out.len();
        out.extend(kind);
        out.extend(data);
        let crc = crc32(&out[start..]);
        out.extend(crc.to_be_bytes());
    }
    out
}

fn crc32(bytes: &[u8]) -> u32 {
    let table: [u32; 256] = std::array::from_fn(|index| {
        (0..8).fold(index as u32, |crc, _| {
            if crc & 1 == 1 {
                0xEDB8_8320 ^ (crc >> 1)
            } else {
                crc >> 1
            }
        })
    });
    !bytes.iter().fold(!0u32, |crc, byte| {
        table[((crc ^ u32::from(*byte)) & 0xff) as usize] ^ (crc >> 8)
    })
}

/// A turning ring, to check that animated pictures move.
pub fn spinner() -> Vec<u8> {
    const SIZE: u16 = 64;
    const FRAMES: u32 = 16;
    // Clear, then three blues.
    let inks = [
        [0; 3],
        [0x1d, 0x4e, 0x89],
        [0x36, 0xc5, 0xf0],
        [0xd8, 0xf4, 0xff],
    ];
    moving([SIZE; 2], inks, FRAMES, true, |frame, x, y| {
        let turn = frame as f32 / FRAMES as f32;
        let half = f32::from(SIZE) / 2.0;
        let (x, y) = (x + 0.5 - half, y + 0.5 - half);
        if !(17.0..29.0).contains(&x.hypot(y)) {
            return 0;
        }
        let angle = (y.atan2(x) / std::f32::consts::TAU - turn).rem_euclid(1.0);
        1 + (angle * 3.0) as u32
    })
}

/// A ball that jumps over the ground, in place of the films that people pick.
pub fn jump(seed: &str, width: u16, height: u16) -> Vec<u8> {
    const FRAMES: u32 = 12;
    let ink = |part: &str| {
        let hue = (hash(&format!("{seed}{part}")) % 360) as f32 / 360.0;
        hsl(hue, 0.55, 0.6).map(|part| (part * 255.0) as u8)
    };
    let inks = [ink("sky"), ink("ground"), [0xff; 3], [0x1d, 0x1c, 0x1d]];
    let (wide, high) = (f32::from(width), f32::from(height));
    let radius = wide.min(high) * 0.16;
    moving([width, height], inks, FRAMES, false, |frame, x, y| {
        let time = frame as f32 / FRAMES as f32;
        let up = (time * std::f32::consts::TAU / 2.0).sin();
        let ground = high * 0.8;
        let far = (x - wide / 2.0).hypot(y - (ground - radius - up * high * 0.4));
        if far < radius - 3.0 {
            2
        } else if far < radius {
            3
        } else {
            u32::from(y > ground)
        }
    })
}

/// A GIF with four colours. The first one is clear if `clear` says so.
fn moving(
    [width, height]: [u16; 2],
    inks: [[u8; 3]; 4],
    frames: u32,
    clear: bool,
    pixel: impl Fn(u32, f32, f32) -> u32,
) -> Vec<u8> {
    let mut out = b"GIF89a".to_vec();
    out.extend(width.to_le_bytes());
    out.extend(height.to_le_bytes());
    out.extend([0b1000_0001, 0, 0]);
    out.extend(inks.concat());
    out.extend(b"\x21\xff\x0bNETSCAPE2.0\x03\x01\x00\x00\x00");
    for frame in 0..frames {
        let clear = 0b0000_1000 | u8::from(clear);
        out.extend([0x21, 0xf9, 4, clear, 5, 0, 0, 0]);
        out.push(0x2c);
        out.extend([0; 4]);
        out.extend(width.to_le_bytes());
        out.extend(height.to_le_bytes());
        out.push(0);
        // Every code is 3 bits; a clear code before the table grows keeps it so.
        let (mut bits, mut used, mut data) = (0u32, 0, Vec::new());
        let mut push = |code: u32| {
            bits |= code << used;
            used += 3;
            while used >= 8 {
                data.push(bits as u8);
                bits >>= 8;
                used -= 8;
            }
        };
        let wide = usize::from(width);
        for index in 0..wide * usize::from(height) {
            if index % 2 == 0 {
                push(4);
            }
            push(pixel(frame, (index % wide) as f32, (index / wide) as f32));
        }
        push(5);
        push(0);
        push(0);
        out.push(2);
        for chunk in data.chunks(255) {
            out.push(chunk.len() as u8);
            out.extend(chunk);
        }
        out.push(0);
    }
    out.push(0x3b);
    out
}
