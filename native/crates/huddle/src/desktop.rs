//! Cameras and screens on macOS and Windows.

use std::{
    sync::{
        Arc,
        mpsc::{RecvTimeoutError, channel},
    },
    time::{Duration, Instant},
};

use nokhwa::{
    Camera,
    utils::{
        ApiBackend, CameraFormat, CameraInfo, FrameFormat, RequestedFormat, RequestedFormatType,
    },
};
use xcap::{FrameBufferPool, Monitor, VideoRecorderOptions};

use crate::{
    audio::Device,
    codec::Error,
    film::{Feed, Film, Input, Source},
    pixels::{Layout, convert},
};

/// How long a screen may take until its first picture.
const FIRST: Duration = Duration::from_secs(10);
/// How often a source that gives nothing looks whether somebody still wants it.
const LOOK: Duration = Duration::from_millis(200);

/// The kinds of pictures that Taut can read.
const KINDS: [FrameFormat; 5] = [
    FrameFormat::NV12,
    FrameFormat::YUYV,
    FrameFormat::RAWRGB,
    FrameFormat::RAWBGR,
    FrameFormat::MJPEG,
];

pub struct Capture(pub Film);

impl Source for Capture {
    fn run(self: Box<Self>, feed: &Arc<Feed>) -> Result<(), Error> {
        match &self.0.input {
            Input::Camera(id) => camera(id.as_deref(), &self.0, feed),
            Input::Screen(id) => screen(id.as_deref(), &self.0, feed),
            Input::Fake(_) => Err("a made-up picture needs no device".into()),
        }
    }
}

/// The name that stays the same when the user connects another camera.
fn id(info: &CameraInfo) -> String {
    let id = info.misc();
    if id.is_empty() { info.human_name() } else { id }
}

fn found() -> Vec<CameraInfo> {
    nokhwa::query(ApiBackend::Auto).unwrap_or_default()
}

pub fn cameras() -> Vec<Device> {
    let named = |info: CameraInfo| Device {
        id: id(&info),
        name: info.human_name(),
    };
    found().into_iter().map(named).collect()
}

pub fn screens() -> Vec<Device> {
    let named = |(at, monitor): (usize, Monitor)| {
        let name = monitor.friendly_name().or_else(|_| monitor.name());
        Some(Device {
            id: monitor.id().ok()?.to_string(),
            name: name.unwrap_or_else(|_| format!("Screen {}", at + 1)),
        })
    };
    let all = Monitor::all().unwrap_or_default();
    all.into_iter().enumerate().filter_map(named).collect()
}

/// Asks the user to let Taut use the camera, and tells whether somebody still waits for it. Only
/// macOS asks, and only once.
fn ask(feed: &Feed) -> Result<bool, Error> {
    if nokhwa::nokhwa_check() {
        return Ok(true);
    }
    let (tell, told) = channel();
    nokhwa::nokhwa_initialize(move |allowed| {
        let _ = tell.send(allowed);
    });
    while feed.wanted() {
        match told.recv_timeout(LOOK) {
            Ok(true) => return Ok(true),
            Err(RecvTimeoutError::Timeout) => {}
            _ => return Err("Taut has no permission to use the camera".into()),
        }
    }
    Ok(false)
}

/// The format nearest to what the film needs. A camera often gives few pictures of a large size
/// without compression, so the rate counts before the kind.
fn nearest(formats: &[CameraFormat], film: &Film) -> Option<CameraFormat> {
    let far = |format: &CameraFormat| {
        let (width, height) = film.most;
        let size = format.width().abs_diff(width as u32) + format.height().abs_diff(height as u32);
        let slow = film.fps.saturating_sub(format.frame_rate());
        let fast = format.frame_rate().saturating_sub(film.fps);
        (size, slow, fast, format.format() == FrameFormat::MJPEG)
    };
    let known = formats.iter().filter(|it| layout(it.format()).is_some());
    known.min_by_key(|format| far(format)).copied()
}

fn layout(format: FrameFormat) -> Option<Layout> {
    Some(match format {
        FrameFormat::MJPEG => Layout::Jpeg,
        FrameFormat::YUYV => Layout::Yuy2,
        FrameFormat::NV12 => Layout::Nv12,
        FrameFormat::RAWRGB => Layout::Rgb,
        FrameFormat::RAWBGR => Layout::Bgr,
        FrameFormat::GRAY => return None,
    })
}

fn camera(wanted: Option<&str>, film: &Film, feed: &Arc<Feed>) -> Result<(), Error> {
    let mut cameras = found();
    let at = cameras
        .iter()
        .position(|info| Some(id(info).as_str()) == wanted);
    if cameras.is_empty() {
        return Err("There is no camera".into());
    }
    if !ask(feed)? {
        return Ok(());
    }
    let info = cameras.swap_remove(at.unwrap_or(0));
    let any = RequestedFormat::with_formats(RequestedFormatType::None, &KINDS);
    let mut camera = Camera::new(info.index().clone(), any)?;
    if let Some(format) = nearest(&camera.compatible_camera_formats()?, film) {
        let exact = RequestedFormatType::Exact(format);
        camera.set_camera_requset(RequestedFormat::with_formats(exact, &KINDS))?;
    }
    camera.open_stream()?;
    while feed.wanted() {
        let picture = camera.frame()?;
        let (size, bytes) = (picture.resolution(), picture.buffer());
        let (width, height) = (size.width() as usize, size.height() as usize);
        let format = picture.source_frame_format();
        let layout = layout(format).ok_or("The camera has no colours")?;
        // Lines can have a gap at their end.
        let lines = match layout {
            Layout::Nv12 => height * 3 / 2,
            _ => height,
        };
        let stride = bytes.len() / lines.max(1);
        let split = (stride * height).min(bytes.len());
        let parts = match layout {
            Layout::Nv12 => vec![(&bytes[..split], stride), (&bytes[split..], stride)],
            _ => vec![(bytes, stride)],
        };
        feed.put(|frame| convert(layout, &parts, (width, height), frame));
    }
    Ok(camera.stop_stream()?)
}

fn screen(wanted: Option<&str>, film: &Film, feed: &Arc<Feed>) -> Result<(), Error> {
    let mut all = Monitor::all()?;
    let is = |monitor: &Monitor| match wanted {
        Some(wanted) => monitor.id().is_ok_and(|id| id.to_string() == wanted),
        None => monitor.is_primary().unwrap_or(false),
    };
    let at = all.iter().position(is).unwrap_or(0);
    if all.is_empty() {
        return Err("There is no screen".into());
    }
    let pool = FrameBufferPool::new(3);
    let options = VideoRecorderOptions::default()
        .fps(film.fps)
        .excludes_own_windows(false)
        .buffer_pool(pool.clone());
    let (recorder, pictures) = all.swap_remove(at).video_recorder_with_options(options)?;
    recorder.start()?;
    let begun = Instant::now();
    let mut came = false;
    while feed.wanted() {
        match pictures.recv_timeout(LOOK) {
            Ok(picture) => {
                came = true;
                let size = (picture.width as usize, picture.height as usize);
                let part = (&picture.raw[..], size.0 * 4);
                feed.put(|frame| convert(Layout::Rgba, &[part], size, frame));
                pool.recycle(picture.raw);
            }
            // A screen where nothing moves gives no pictures.
            Err(RecvTimeoutError::Timeout) if came || begun.elapsed() < FIRST => {}
            Err(RecvTimeoutError::Timeout) => return Err("The screen gives no pictures".into()),
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        }
    }
    Ok(recorder.stop()?)
}
