//! Turns the pictures of cameras and screens into I420.

use yuv::{
    BufferStoreMut, YuvConversionMode, YuvPackedImage, YuvPlanarImageMut, YuvRange,
    YuvStandardMatrix,
};
use zune_jpeg::{
    JpegDecoder,
    zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions},
};

use crate::{codec::Error, picture::Frame};

/// How the pixels of a picture lie in memory. Only PipeWire gives them all.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub enum Layout {
    I420,
    Nv12,
    Yuy2,
    Bgra,
    Rgba,
    Rgb,
    Bgr,
    Jpeg,
}

/// The bytes of a picture and the length of its lines. The planes of a picture can lie apart.
pub type Part<'a> = (&'a [u8], usize);

/// Writes a picture into `frame`, which gets its size. The sides become even.
pub fn convert(
    layout: Layout,
    parts: &[Part],
    (width, height): (usize, usize),
    frame: &mut Frame,
) -> Result<(), Error> {
    let Some(&(bytes, stride)) = parts.first() else {
        return Err("a picture without bytes".into());
    };
    if layout == Layout::Jpeg {
        return unpack(bytes, frame);
    }
    frame.resize(width, height);
    let (width, height) = (frame.width, frame.height);
    let least = match layout {
        Layout::I420 | Layout::Nv12 => width,
        Layout::Yuy2 => width * 2,
        Layout::Bgra | Layout::Rgba => width * 4,
        Layout::Rgb | Layout::Bgr | Layout::Jpeg => width * 3,
    };
    let stride = if stride == 0 { least } else { stride };
    if stride < least || bytes.len() < stride * (height - 1) + least {
        return Err("a picture that is too short".into());
    }
    match layout {
        Layout::I420 | Layout::Nv12 => {
            planar(layout == Layout::Nv12, parts, stride, frame).ok_or("a plane is too short")?;
        }
        Layout::Yuy2 => {
            let packed = YuvPackedImage {
                yuy: bytes,
                yuy_stride: stride as u32,
                width: width as u32,
                height: height as u32,
            };
            yuv::yuyv422_to_yuv420(&mut target(frame), &packed)?;
        }
        _ => pack(layout, bytes, stride, frame)?,
    }
    Ok(())
}

fn pack(layout: Layout, bytes: &[u8], stride: usize, frame: &mut Frame) -> Result<(), Error> {
    let run = match layout {
        Layout::Bgra => yuv::bgra_to_yuv420,
        Layout::Rgba => yuv::rgba_to_yuv420,
        Layout::Bgr => yuv::bgr_to_yuv420,
        _ => yuv::rgb_to_yuv420,
    };
    run(
        &mut target(frame),
        bytes,
        stride as u32,
        YuvRange::Limited,
        YuvStandardMatrix::Bt601,
        YuvConversionMode::Balanced,
    )?;
    Ok(())
}

fn target(frame: &mut Frame) -> YuvPlanarImageMut<'_, u8> {
    let (width, height) = (frame.width as u32, frame.height as u32);
    let [y, u, v] = &mut frame.data;
    YuvPlanarImageMut {
        y_plane: BufferStoreMut::Borrowed(y),
        y_stride: width,
        u_plane: BufferStoreMut::Borrowed(u),
        u_stride: width / 2,
        v_plane: BufferStoreMut::Borrowed(v),
        v_stride: width / 2,
        width,
        height,
    }
}

/// Copies planes that lie apart, or one after the other.
fn planar(pairs: bool, parts: &[Part], stride: usize, frame: &mut Frame) -> Option<()> {
    let (width, height) = (frame.width, frame.height);
    let (first, _) = parts[0];
    let half = if pairs { stride } else { stride / 2 };
    let planes = if pairs { 1 } else { 2 };
    let chroma = |at: usize| match parts.get(1 + at) {
        Some(&(bytes, own)) => Some((bytes, if own == 0 { half } else { own })),
        None => Some((
            first.get(stride * height + half * (height / 2) * at..)?,
            half,
        )),
    };
    let copy = |to: &mut [u8], wide: usize, from: &[u8], stride: usize| {
        for (out, line) in to.chunks_exact_mut(wide).zip(from.chunks(stride)) {
            out.copy_from_slice(line.get(..wide)?);
        }
        Some(())
    };
    let [y, u, v] = &mut frame.data;
    copy(y, width, first, stride)?;
    if planes == 2 {
        for (at, to) in [u, v].into_iter().enumerate() {
            let (bytes, stride) = chroma(at)?;
            if bytes.len() < stride * (height / 2 - 1) + width / 2 {
                return None;
            }
            copy(to, width / 2, bytes, stride)?;
        }
        return Some(());
    }
    let (bytes, stride) = chroma(0)?;
    let lines = u
        .chunks_exact_mut(width / 2)
        .zip(v.chunks_exact_mut(width / 2));
    let mut from = bytes.chunks(stride);
    for (u, v) in lines {
        let line = from.next()?.get(..width)?;
        for ((u, v), [blue, red]) in u.iter_mut().zip(v).zip(line.as_chunks::<2>().0) {
            (*u, *v) = (*blue, *red);
        }
    }
    Some(())
}

fn unpack(bytes: &[u8], frame: &mut Frame) -> Result<(), Error> {
    let options = DecoderOptions::new_fast().jpeg_set_out_colorspace(ColorSpace::RGB);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(bytes), options);
    let pixels = decoder.decode().map_err(|error| format!("{error:?}"))?;
    let (width, height) = decoder.dimensions().ok_or("a picture without a size")?;
    frame.resize(width, height);
    pack(Layout::Rgb, &pixels, width * 3, frame)
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIDTH: usize = 8;
    const HEIGHT: usize = 4;

    /// Red on the left and blue on the right, with gaps after the lines.
    fn painted(order: [usize; 3], size: usize, gap: usize) -> (Vec<u8>, usize) {
        let mut out = Vec::new();
        for _ in 0..HEIGHT {
            for x in 0..WIDTH {
                let rgb = if x < WIDTH / 2 {
                    [255, 0, 0]
                } else {
                    [0, 0, 255]
                };
                let mut pixel = vec![255; size];
                for (at, value) in order.into_iter().zip(rgb) {
                    pixel[at] = value;
                }
                out.extend(pixel);
            }
            out.extend(vec![77; gap]);
        }
        (out, WIDTH * size + gap)
    }

    /// The values of BT.601 in video range for red and for blue.
    fn check(frame: &Frame, what: Layout) {
        assert_eq!((frame.width, frame.height), (WIDTH, HEIGHT), "{what:?}");
        let near = |value: u8, wanted: u8| value.abs_diff(wanted) <= 2;
        let [y, u, v] = &frame.data;
        for line in y.chunks(WIDTH) {
            assert!(near(line[0], 81) && near(line[7], 41), "{what:?} {line:?}");
        }
        for (u, v) in u.chunks(WIDTH / 2).zip(v.chunks(WIDTH / 2)) {
            assert!(near(u[0], 90) && near(v[0], 240), "{what:?} {u:?} {v:?}");
            assert!(near(u[3], 240) && near(v[3], 110), "{what:?} {u:?} {v:?}");
        }
    }

    #[test]
    fn every_layout_gives_the_same_colours() {
        let size = (WIDTH, HEIGHT);
        let mut frame = Frame::default();
        for (layout, order, bytes) in [
            (Layout::Rgba, [0, 1, 2], 4),
            (Layout::Bgra, [2, 1, 0], 4),
            (Layout::Rgb, [0, 1, 2], 3),
            (Layout::Bgr, [2, 1, 0], 3),
        ] {
            let (data, stride) = painted(order, bytes, 12);
            convert(layout, &[(&data, stride)], size, &mut frame).unwrap();
            check(&frame, layout);
        }
        let line = |y: [u8; 2], uv: [[u8; 2]; 2]| {
            let half = |at: usize| [y[at], uv[at][0], y[at], uv[at][1]].repeat(2);
            [half(0), half(1), vec![9; 4]].concat()
        };
        let data = line([81, 41], [[90, 240], [240, 110]]).repeat(HEIGHT);
        convert(Layout::Yuy2, &[(&data, 20)], size, &mut frame).unwrap();
        check(&frame, Layout::Yuy2);
    }

    #[test]
    fn planes_can_lie_together_or_apart() {
        let row = |left: u8, right: u8, half: usize| [vec![left; half], vec![right; half]].concat();
        let y = row(81, 41, 4).repeat(HEIGHT);
        let (u, v) = (row(90, 240, 2).repeat(2), row(240, 110, 2).repeat(2));
        let uv = [[90, 240].repeat(2), [240, 110].repeat(2)]
            .concat()
            .repeat(2);
        let mut frame = Frame::default();
        let size = (WIDTH, HEIGHT);
        let whole = [y.clone(), u.clone(), v.clone()].concat();
        convert(Layout::I420, &[(&whole, 8)], size, &mut frame).unwrap();
        check(&frame, Layout::I420);
        convert(Layout::I420, &[(&y, 8), (&u, 4), (&v, 4)], size, &mut frame).unwrap();
        check(&frame, Layout::I420);
        convert(Layout::Nv12, &[(&y, 8), (&uv, 8)], size, &mut frame).unwrap();
        check(&frame, Layout::Nv12);
        let whole = [y.clone(), uv].concat();
        convert(Layout::Nv12, &[(&whole, 8)], size, &mut frame).unwrap();
        check(&frame, Layout::Nv12);
        assert!(convert(Layout::Nv12, &[(&y, 8)], size, &mut frame).is_err());
        assert!(convert(Layout::Rgba, &[(&y, 32)], size, &mut frame).is_err());
    }
}
