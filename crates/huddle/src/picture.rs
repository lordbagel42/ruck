//! Pictures in memory. Codecs and cameras work with three planes (I420), and a graphics card takes
//! two (NV12), so a picture changes its form once, where it leaves this crate.

use std::{
    sync::{Arc, Mutex, PoisonError},
    time::Instant,
};

/// A picture to show, as NV12 in video range with the colours of BT.601. Its sides are even.
pub struct Picture {
    pub width: u32,
    pub height: u32,
    /// The brightness of each pixel, then the two colour values of each square of four.
    pub planes: [Vec<u8>; 2],
    /// Where the planes go when the picture is on the screen.
    pub pool: Pool,
}

/// A place on the screen that shows a video. Other threads call it, and it must return quickly.
pub trait Show: Send + Sync {
    /// How many pixels wide the place is. 0 means that nobody sees it now.
    fn width(&self) -> u32;
    fn show(&self, picture: Picture);
}

/// Planes that wait for the next picture, so that a video does not allocate for each one.
#[derive(Clone, Default)]
pub struct Pool(Arc<Mutex<Vec<[Vec<u8>; 2]>>>);

impl Pool {
    fn take(&self) -> [Vec<u8>; 2] {
        let mut free = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        free.pop().unwrap_or_default()
    }

    pub fn give(&self, planes: [Vec<u8>; 2]) {
        let mut free = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if free.len() < 4 {
            free.push(planes);
        }
    }
}

/// Somebody else's I420 picture.
#[derive(Clone, Copy)]
pub struct Planes<'a> {
    pub width: usize,
    pub height: usize,
    pub data: [&'a [u8]; 3],
    /// The bytes from one line to the next, for the brightness and for the colours.
    pub strides: [usize; 2],
}

impl Planes<'_> {
    /// The picture as the graphics card takes it. A picture of at least twice the width that is
    /// needed becomes half as large first, which looks better and moves fewer bytes.
    pub fn pack(self, needed: u32, pool: &Pool, spare: &mut [Frame; 2]) -> Picture {
        let [one, two] = spare;
        if self.width < 2 * needed.max(64) as usize {
            return self.nv12(pool);
        }
        self.halve(one);
        let (mut from, mut to) = (one, two);
        while from.width >= 2 * needed.max(64) as usize {
            from.planes().halve(to);
            std::mem::swap(&mut from, &mut to);
        }
        from.planes().nv12(pool)
    }

    fn nv12(self, pool: &Pool) -> Picture {
        let (width, height) = (self.width & !1, self.height & !1);
        let mut planes = pool.take();
        let [bright, colour] = &mut planes;
        bright.clear();
        for line in self.data[0].chunks(self.strides[0]).take(height) {
            bright.extend_from_slice(&line[..width]);
        }
        colour.resize(width * height / 2, 0);
        let [_, blue, red] = self.data.map(|plane| plane.chunks(self.strides[1]));
        for ((out, blue), red) in colour.chunks_exact_mut(width.max(1)).zip(blue).zip(red) {
            let values = blue[..width / 2].iter().zip(&red[..width / 2]);
            for (pair, (blue, red)) in out.as_chunks_mut::<2>().0.iter_mut().zip(values) {
                *pair = [*blue, *red];
            }
        }
        Picture {
            width: width as u32,
            height: height as u32,
            planes,
            pool: pool.clone(),
        }
    }

    fn halve(self, to: &mut Frame) {
        to.resize(self.width / 2, self.height / 2);
        for at in 0..3 {
            let (stride, wide) = if at == 0 {
                (self.strides[0], to.width)
            } else {
                (self.strides[1], to.width / 2)
            };
            let lines = self.data[at].chunks(stride);
            let below = lines.clone().skip(1).step_by(2);
            let pairs = lines.step_by(2).zip(below);
            for (out, (a, b)) in to.data[at].chunks_exact_mut(wide.max(1)).zip(pairs) {
                let (a, b) = (a.as_chunks::<2>().0, b.as_chunks::<2>().0);
                for ((out, a), b) in out.iter_mut().zip(a).zip(b) {
                    let sum = a
                        .iter()
                        .chain(b)
                        .map(|value| u16::from(*value))
                        .sum::<u16>();
                    *out = ((sum + 2) >> 2) as u8;
                }
            }
        }
    }
}

/// An I420 picture of our own, without gaps between its lines. Its sides are even.
#[derive(Clone)]
pub struct Frame {
    pub width: usize,
    pub height: usize,
    pub data: [Vec<u8>; 3],
    /// When the camera took it.
    pub at: Instant,
}

impl Default for Frame {
    fn default() -> Self {
        Self {
            width: 0,
            height: 0,
            data: Default::default(),
            at: Instant::now(),
        }
    }
}

impl Frame {
    /// Changes the size. The content is undefined after this.
    pub fn resize(&mut self, width: usize, height: usize) {
        (self.width, self.height) = (width & !1, height & !1);
        let size = self.width * self.height;
        for (plane, size) in self.data.iter_mut().zip([size, size / 4, size / 4]) {
            plane.resize(size, 0);
        }
    }

    pub fn planes(&self) -> Planes<'_> {
        Planes {
            width: self.width,
            height: self.height,
            data: [&self.data[0], &self.data[1], &self.data[2]],
            strides: [self.width, self.width / 2],
        }
    }

    /// Fills a rectangle with a colour. The parts outside of the picture do not count.
    pub fn fill(&mut self, [x, y, w, h]: [i32; 4], colour: [u8; 3]) {
        self.lines(y, h, colour, |_| Some((x, x + w)));
    }

    pub fn circle(&mut self, [x, y]: [i32; 2], radius: i32, colour: [u8; 3]) {
        self.lines(y - radius, 2 * radius, colour, |line| {
            let up = line - y;
            let half = ((radius * radius - up * up).max(0) as f32).sqrt() as i32;
            Some((x - half, x + half))
        });
    }

    /// Fills lines from the left to the right end that `ends` gives for each.
    fn lines(
        &mut self,
        from: i32,
        count: i32,
        colour: [u8; 3],
        ends: impl Fn(i32) -> Option<(i32, i32)>,
    ) {
        let [r, g, b] = colour.map(f32::from);
        let bright = 16.0 + (65.738 * r + 129.057 * g + 25.064 * b) / 256.0;
        let blue = 128.0 + (-37.945 * r - 74.494 * g + 112.439 * b) / 256.0;
        let red = 128.0 + (112.439 * r - 94.154 * g - 18.285 * b) / 256.0;
        let (width, height) = (self.width, self.height as i32);
        for line in from.max(0)..(from + count).min(height) {
            let Some((left, right)) = ends(line) else {
                continue;
            };
            let left = left.clamp(0, width as i32) as usize;
            let right = (right.clamp(0, width as i32) as usize).max(left);
            let start = line as usize * width;
            self.data[0][start + left..start + right].fill(bright as u8);
            if line % 2 == 0 {
                let start = line as usize / 2 * (width / 2);
                self.data[1][start + left / 2..start + right / 2].fill(blue as u8);
                self.data[2][start + left / 2..start + right / 2].fill(red as u8);
            }
        }
    }
}

/// The largest size with even sides and the same shape that fits into `most`.
pub fn fit((width, height): (usize, usize), most: (usize, usize)) -> (usize, usize) {
    let scale = (most.0 as f64 / width as f64).min(most.1 as f64 / height as f64);
    if scale >= 1.0 {
        return (width & !1, height & !1);
    }
    let side = |side: usize| ((side as f64 * scale / 2.0).round() as usize * 2).max(2);
    (side(width), side(height))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture with a different value in each place, and gaps after its lines.
    fn striped(width: usize, height: usize, gap: usize) -> ([Vec<u8>; 3], [usize; 2]) {
        let plane = |width: usize, height: usize, from: usize| {
            let mut out = Vec::new();
            for y in 0..height {
                out.extend((0..width).map(|x| (from + x * 4 + y * 40) as u8));
                out.extend(vec![255; gap]);
            }
            out
        };
        let (w, h) = (width / 2, height / 2);
        let data = [plane(width, height, 0), plane(w, h, 3), plane(w, h, 7)];
        (data, [width + gap, w + gap])
    }

    #[test]
    fn packing_drops_gaps_and_pairs_the_colours() {
        let (data, strides) = striped(6, 4, 3);
        let planes = Planes {
            width: 6,
            height: 4,
            data: [&data[0], &data[1], &data[2]],
            strides,
        };
        let picture = planes.pack(6, &Pool::default(), &mut Default::default());
        assert_eq!((picture.width, picture.height), (6, 4));
        assert_eq!(
            picture.planes[0][..12],
            [0, 4, 8, 12, 16, 20, 40, 44, 48, 52, 56, 60]
        );
        assert_eq!(
            picture.planes[1],
            [3, 7, 7, 11, 11, 15, 43, 47, 47, 51, 51, 55]
        );
    }

    #[test]
    fn a_picture_for_a_small_place_becomes_small() {
        let mut frame = Frame::default();
        frame.resize(1280, 720);
        frame.fill([0, 0, 640, 720], [255; 3]);
        frame.fill([640, 0, 640, 720], [0; 3]);
        let spare = &mut Default::default();
        let small = frame.planes().pack(300, &Pool::default(), spare);
        assert_eq!((small.width, small.height), (320, 180));
        assert_eq!(
            small.planes[0][..320].iter().filter(|y| **y == 235).count(),
            160
        );
        let large = frame.planes().pack(1200, &Pool::default(), spare);
        assert_eq!((large.width, large.height), (1280, 720));
    }

    #[test]
    fn a_large_screen_fits_and_keeps_its_shape() {
        let most = (1920, 1080);
        assert_eq!(fit((1920, 1080), most), (1920, 1080));
        assert_eq!(fit((3840, 1600), most), (1920, 800));
        assert_eq!(fit((1000, 3000), most), (360, 1080));
        assert_eq!(fit((641, 481), most), (640, 480));
    }
}
