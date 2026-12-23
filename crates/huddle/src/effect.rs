//! Hides what is behind the person in the picture of a camera.
//!
//! A small network tells for each place how likely a person is there. It is MediaPipe's "selfie
//! segmentation" for wide pictures, one of the two networks that Slack's own client uses. See
//! `assets/README.md` for where it comes from.

use std::sync::{Arc, Mutex, PoisonError};

use fast_image_resize::{
    FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer,
    images::{Image, ImageRef},
};
use rten::{Model, NodeId, RunOptions, ThreadPool};
use rten_tensor::{AsView, Layout, NdTensor};

use crate::{
    codec::Error,
    picture::Frame,
    pixels::{self, Layout as Pixels},
};

const NETWORK: &[u8] = include_bytes!("../assets/selfie_segmentation_landscape.onnx");
/// The size of the picture that the network takes, and of its answer.
const WIDE: usize = 256;
const HIGH: usize = 144;
/// The likelihood from which a place begins to be a person, and from which it surely is one.
const EDGE: [f32; 2] = [0.3, 0.75];
/// How much of the old answer stays where the network is not sure, so that edges do not flicker.
const CALM: f32 = 0.7;
/// A blurred background is this much smaller than the picture, which nobody can see.
const COARSE: usize = 8;

/// What shows behind the person.
#[derive(Clone, Default)]
pub enum Backdrop {
    /// What the camera sees.
    #[default]
    Real,
    Blur,
    Picture(Arc<Frame>),
}

impl Backdrop {
    /// A picture from its pixels, 4 bytes for each.
    pub fn rgba(bytes: &[u8], [width, height]: [u32; 2]) -> Result<Self, Error> {
        let (width, height) = (width as usize, height as usize);
        let mut frame = Frame::default();
        pixels::convert(
            Pixels::Rgba,
            &[(bytes, width * 4)],
            (width, height),
            &mut frame,
        )?;
        Ok(Self::Picture(Arc::new(frame)))
    }
}

/// The choice of what shows behind the person. All films with a copy of it follow each change,
/// also while they run.
#[derive(Clone, Default)]
pub struct Scenery(Arc<Mutex<Backdrop>>);

impl Scenery {
    pub fn set(&self, backdrop: Backdrop) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = backdrop;
    }

    pub fn get(&self) -> Backdrop {
        let backdrop = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        backdrop.clone()
    }
}

/// The work for one camera.
pub struct Effect {
    network: Model,
    ends: [NodeId; 2],
    options: RunOptions,
    resizer: Resizer,
    /// The picture as the network takes it, before it becomes red, green and blue.
    small: [Vec<u8>; 3],
    /// How likely a person is in each place, calmed over time. Empty before the first answer.
    likely: Vec<f32>,
    /// The same as weights, in the size of the network, of the brightness and of the colours.
    mask: Vec<u8>,
    masks: [Vec<u8>; 2],
    behind: Frame,
    /// The picture that `behind` holds.
    shown: Option<Arc<Frame>>,
    coarse: Coarse,
}

/// What a blurred background needs.
#[derive(Default)]
struct Coarse {
    plane: Vec<u8>,
    mask: Vec<u8>,
    sum: Vec<f32>,
    weight: Vec<f32>,
    spare: Vec<f32>,
}

impl Effect {
    pub fn new() -> Result<Self, Error> {
        let network = Model::load_static_slice(NETWORK)?;
        let ends = [network.node_id("pixel_values")?, network.node_id("alphas")?];
        // More threads take more time of the processor for the same work.
        let threads = ThreadPool::with_num_threads(1);
        let options = RunOptions::default().with_thread_pool(Some(Arc::new(threads)));
        Ok(Self {
            network,
            ends,
            options,
            resizer: Resizer::new(),
            small: std::array::from_fn(|_| vec![0; WIDE * HIGH]),
            likely: Vec::new(),
            mask: vec![0; WIDE * HIGH],
            masks: Default::default(),
            behind: Frame::default(),
            shown: None,
            coarse: Coarse::default(),
        })
    }

    /// Changes the picture. If this fails, the picture can still show what is behind the person.
    pub fn apply(&mut self, frame: &mut Frame, backdrop: &Backdrop) -> Result<(), Error> {
        if matches!(backdrop, Backdrop::Real) {
            return Ok(());
        }
        self.look(frame)?;
        let sizes = [0, 1].map(|at| side(frame, at));
        for (mask, size) in self.masks.iter_mut().zip(sizes) {
            mask.resize(size.0 * size.1, 0);
            resize(
                &mut self.resizer,
                (&self.mask, (WIDE, HIGH)),
                (mask, size),
                None,
            )?;
        }
        match backdrop {
            Backdrop::Real => {}
            Backdrop::Blur => self.blur(frame)?,
            Backdrop::Picture(picture) => self.place(frame, picture)?,
        }
        for at in 0..3 {
            let mask = &self.masks[at.min(1)];
            let behind = &self.behind.data[at];
            for ((front, back), part) in frame.data[at].iter_mut().zip(behind).zip(mask) {
                let part = u32::from(*part) + u32::from(*part >> 7);
                let sum = u32::from(*front) * part + u32::from(*back) * (256 - part);
                *front = (sum >> 8) as u8;
            }
        }
        Ok(())
    }

    /// Finds the person.
    fn look(&mut self, frame: &Frame) -> Result<(), Error> {
        for at in 0..3 {
            let from = (&frame.data[at][..], side(frame, at));
            resize(
                &mut self.resizer,
                from,
                (&mut self.small[at], (WIDE, HIGH)),
                None,
            )?;
        }
        let mut input = vec![0.0; 3 * WIDE * HIGH];
        let (red, rest) = input.split_at_mut(WIDE * HIGH);
        let (green, blue) = rest.split_at_mut(WIDE * HIGH);
        let [bright, one, two] = &self.small;
        for at in 0..WIDE * HIGH {
            let y = (f32::from(bright[at]) - 16.0) * (1.0 / 219.0);
            let u = (f32::from(one[at]) - 128.0) * (1.0 / 224.0);
            let v = (f32::from(two[at]) - 128.0) * (1.0 / 224.0);
            red[at] = (y + 1.402 * v).clamp(0.0, 1.0);
            green[at] = (y - 0.344 * u - 0.714 * v).clamp(0.0, 1.0);
            blue[at] = (y + 1.772 * u).clamp(0.0, 1.0);
        }
        let input = NdTensor::from_data([1, 3, HIGH, WIDE], input);
        let [from, to] = self.ends;
        let options = Some(self.options.clone());
        let [answer] = self
            .network
            .run_n(vec![(from, input.into())], [to], options)?;
        let answer: NdTensor<f32, 4> = answer.try_into()?;
        if answer.shape() != [1, 1, HIGH, WIDE] {
            return Err("the network answers in another shape".into());
        }
        let answer = answer.iter().copied();
        if self.likely.is_empty() {
            self.likely.extend(answer);
        } else {
            for (old, new) in self.likely.iter_mut().zip(answer) {
                // 1 where the network does not know, and 0 where it is sure.
                let doubt = 4.0 * new * (1.0 - new);
                *old = new + (*old - new) * CALM * doubt * doubt;
            }
        }
        for (out, likely) in self.mask.iter_mut().zip(&self.likely) {
            let part = ((likely - EDGE[0]) / (EDGE[1] - EDGE[0])).clamp(0.0, 1.0);
            *out = (part * part * (3.0 - 2.0 * part) * 255.0) as u8;
        }
        Ok(())
    }

    /// Puts a picture behind the person, which fills the place and keeps its shape.
    fn place(&mut self, frame: &Frame, picture: &Arc<Frame>) -> Result<(), Error> {
        let size = (frame.width, frame.height);
        let same = (self.behind.width, self.behind.height) == size;
        if same
            && self
                .shown
                .as_ref()
                .is_some_and(|it| Arc::ptr_eq(it, picture))
        {
            return Ok(());
        }
        self.behind.resize(size.0, size.1);
        for at in 0..3 {
            let to = side(&self.behind, at);
            let from = (&picture.data[at][..], side(picture, at));
            resize(
                &mut self.resizer,
                from,
                (&mut self.behind.data[at], to),
                Some((0.5, 0.5)),
            )?;
        }
        self.shown = Some(picture.clone());
        Ok(())
    }

    /// Blurs what is behind the person. The person does not count, or they would shine.
    fn blur(&mut self, frame: &Frame) -> Result<(), Error> {
        self.shown = None;
        self.behind.resize(frame.width, frame.height);
        let work = &mut self.coarse;
        for at in 0..3 {
            let full = side(frame, at);
            let coarse = if at == 0 { COARSE } else { COARSE / 2 };
            let size = ((full.0 / coarse).max(1), (full.1 / coarse).max(1));
            let count = size.0 * size.1;
            for plane in [&mut work.plane, &mut work.mask] {
                plane.resize(count, 0);
            }
            let from = (&frame.data[at][..], full);
            resize(&mut self.resizer, from, (&mut work.plane, size), None)?;
            let mask = (&self.mask[..], (WIDE, HIGH));
            resize(&mut self.resizer, mask, (&mut work.mask, size), None)?;
            // A little of the person counts, for places far from all that is behind them.
            let weights = work.mask.iter().map(|part| 256.0 - f32::from(*part));
            work.weight.clear();
            work.weight.extend(weights);
            work.sum.clear();
            let values = work.plane.iter().zip(&work.weight);
            work.sum
                .extend(values.map(|(value, weight)| f32::from(*value) * weight));
            for plane in [&mut work.sum, &mut work.weight] {
                for _ in 0..3 {
                    soften(plane, &mut work.spare, size);
                }
            }
            for ((out, sum), weight) in work.plane.iter_mut().zip(&work.sum).zip(&work.weight) {
                *out = (sum / weight + 0.5) as u8;
            }
            let from = (&work.plane[..], size);
            resize(
                &mut self.resizer,
                from,
                (&mut self.behind.data[at], full),
                None,
            )?;
        }
        Ok(())
    }
}

/// How many places to each side one step of the blur takes in.
const REACH: usize = 2;

/// Gives each place the mean of its neighbours, along the lines and then along the columns.
fn soften(plane: &mut [f32], spare: &mut Vec<f32>, (width, height): (usize, usize)) {
    let mean = 1.0 / (2 * REACH + 1) as f32;
    spare.clear();
    for line in plane.chunks_exact(width) {
        let get = |at: isize| line[at.clamp(0, width as isize - 1) as usize];
        let reach = REACH as isize;
        let mut sum: f32 = (-reach..=reach).map(get).sum();
        for at in 0..width as isize {
            spare.push(sum * mean);
            sum += get(at + reach + 1) - get(at - reach);
        }
    }
    let line = |at: isize| {
        let at = at.clamp(0, height as isize - 1) as usize;
        &spare[at * width..(at + 1) * width]
    };
    for (at, out) in plane.chunks_exact_mut(width).enumerate() {
        out.fill(0.0);
        for from in 0..=2 * REACH {
            let from = line(at as isize + from as isize - REACH as isize);
            for (out, value) in out.iter_mut().zip(from) {
                *out += value * mean;
            }
        }
    }
}

/// The size of one plane: the brightness, or one of the colours.
fn side(frame: &Frame, at: usize) -> (usize, usize) {
    let part = if at == 0 { 1 } else { 2 };
    (frame.width / part, frame.height / part)
}

type Size = (usize, usize);

/// Changes the size of a plane. With `middle`, the plane keeps its shape and loses its edges.
fn resize(
    resizer: &mut Resizer,
    (from, size): (&[u8], Size),
    (to, wanted): (&mut [u8], Size),
    middle: Option<(f64, f64)>,
) -> Result<(), Error> {
    let options = ResizeOptions::new().resize_alg(ResizeAlg::Convolution(FilterType::Bilinear));
    let options = if middle.is_some() {
        options.fit_into_destination(middle)
    } else {
        options
    };
    let from = ImageRef::new(size.0 as u32, size.1 as u32, from, PixelType::U8)?;
    let mut to = Image::from_slice_u8(wanted.0 as u32, wanted.1 as u32, to, PixelType::U8)?;
    resizer.resize(&from, &mut to, &options)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The user can count on this: what the camera sees around them does not leave the computer.
    #[test]
    fn a_picture_hides_the_room() {
        let mut frame = Frame::default();
        frame.resize(320, 180);
        for (at, bright) in frame.data[0].iter_mut().enumerate() {
            *bright = if at % 7 < 3 { 40 } else { 90 };
        }
        let green = [0, 200, 0, 255].repeat(64 * 64);
        let backdrop = Backdrop::rgba(&green, [64, 64]).unwrap();
        let Backdrop::Picture(green) = &backdrop else {
            panic!("no picture");
        };
        let mut effect = Effect::new().unwrap();
        effect.apply(&mut frame, &backdrop).unwrap();
        for at in 0..3 {
            let wanted = green.data[at][0];
            let near = frame.data[at].iter().filter(|it| it.abs_diff(wanted) < 6);
            assert!(near.count() * 100 > frame.data[at].len() * 98, "plane {at}");
        }
    }

    /// Writes what the effect makes of a photograph: `PHOTO=in.jpg OUT=out cargo test ...`.
    #[test]
    #[ignore = "needs a photograph"]
    fn photograph() {
        let load = |name: &str| {
            let bytes = std::fs::read(std::env::var(name).unwrap()).unwrap();
            let mut frame = Frame::default();
            pixels::convert(Pixels::Jpeg, &[(&bytes, 0)], (0, 0), &mut frame).unwrap();
            Arc::new(frame)
        };
        let (photo, back) = (load("PHOTO"), Backdrop::Picture(load("BACK")));
        for (name, backdrop) in [("blur", Backdrop::Blur), ("picture", back)] {
            let mut effect = Effect::new().unwrap();
            let mut times = Vec::new();
            let mut out = Frame::default();
            for _ in 0..100 {
                out = (*photo).clone();
                let start = std::time::Instant::now();
                effect.apply(&mut out, &backdrop).unwrap();
                times.push(start.elapsed().as_secs_f64() * 1e3);
            }
            times.sort_by(f64::total_cmp);
            println!("{name}: p50 {:.2} p95 {:.2} ms", times[50], times[95]);
            let path = format!("{}-{name}.yuv", std::env::var("OUT").unwrap());
            std::fs::write(path, out.data.concat()).unwrap();
            println!("{}x{}", out.width, out.height);
        }
    }
}
