//! Cameras and screens on Linux, which both come over PipeWire. The desktop portal asks the user
//! which screen or window to share.

use std::{
    cell::{Cell, RefCell},
    io::Cursor,
    os::fd::OwnedFd,
    path::PathBuf,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use ashpd::desktop::{
    PersistMode,
    screencast::{CursorMode, Screencast, SelectSourcesOptions, SourceType},
};
use pipewire::{
    context::ContextRc,
    core::CoreRc,
    loop_::Timeout,
    main_loop::MainLoopRc,
    node::Node,
    properties::properties,
    spa::{
        buffer::meta::{MetaVideoCrop, Metadata},
        param::{
            ParamType,
            format::{FormatProperties, MediaSubtype, MediaType},
            format_utils::parse_format,
            video::{VideoFormat, VideoInfoRaw},
        },
        pod::{
            ChoiceValue, Object, Pod, Property, Value, deserialize::PodDeserializer, object,
            property, serialize::PodSerializer,
        },
        utils::{Choice, ChoiceEnum, ChoiceFlags, Direction, Fraction, Id, Rectangle, SpaTypes},
    },
    stream::{StreamBox, StreamFlags, StreamState},
    types::ObjectType,
};

use crate::{
    Device,
    codec::Error,
    film::{Feed, Film, Input, Missing, Source},
    pixels::{self, Layout, Part},
};

/// How often the thread looks whether somebody still wants pictures.
const LOOK: Duration = Duration::from_millis(50);
/// How long PipeWire may take to tell what it has.
const ANSWER: Duration = Duration::from_secs(2);
/// How long the first picture may take. Some cameras need seconds to start.
const FIRST: Duration = Duration::from_secs(10);

pub struct Capture(pub Film);

impl Source for Capture {
    fn run(self: Box<Self>, feed: &Arc<Feed>) -> Result<(), Error> {
        match &self.0.input {
            Input::Screen(_) => {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?;
                // The cast lasts as long as the connection to the portal.
                let Some((_portal, remote, node)) = runtime.block_on(ask(feed))? else {
                    return Ok(());
                };
                let wire = Wire::new(Some(remote))?;
                wire.film(node, any_formats(&self.0), &self.0, feed)
            }
            Input::Camera(id) => {
                if !is_there() {
                    return Err(Missing.into());
                }
                let wire = Wire::new(None)?;
                let nodes = wire.cameras();
                let node = nodes
                    .iter()
                    .find(|camera| Some(&camera.device.id) == id.as_ref())
                    .or_else(|| nodes.first())
                    .ok_or(Missing)?;
                let formats = wire.best_formats(node, &self.0);
                wire.film(node.id, formats, &self.0, feed)
            }
            Input::Fake(_) | Input::Mix(_) => Ok(()),
        }
    }
}

/// The cameras of this machine. Asking the system can take a while.
pub fn cameras() -> Vec<Device> {
    if !is_there() {
        return Vec::new();
    }
    let found = Wire::new(None).map(|wire| wire.cameras());
    let cameras = found.unwrap_or_default().into_iter();
    cameras.map(|camera| camera.device).collect()
}

/// Whether PipeWire runs. The library complains on the terminal when it finds nothing, so it does
/// not start for a computer without PipeWire.
fn is_there() -> bool {
    let own = ["PIPEWIRE_RUNTIME_DIR", "XDG_RUNTIME_DIR"];
    let own = own.into_iter().find_map(std::env::var_os);
    let mut places = own
        .map(PathBuf::from)
        .into_iter()
        .chain(["/run/pipewire".into()]);
    std::env::var_os("PIPEWIRE_REMOTE").is_some()
        || places.any(|place| place.join("pipewire-0").exists())
}

type Cast = (Screencast, OwnedFd, u32);

/// Lets the user choose a screen or a window. There is none when they close the question, or when
/// nobody waits for the answer any more.
async fn ask(feed: &Feed) -> Result<Option<Cast>, Error> {
    let question = async {
        let portal = Screencast::new().await?;
        let session = portal.create_session(Default::default()).await?;
        let cursor = portal.available_cursor_modes().await.unwrap_or_default();
        let cursor = if cursor.contains(CursorMode::EMBEDDED) {
            CursorMode::EMBEDDED
        } else {
            CursorMode::HIDDEN
        };
        let options = SelectSourcesOptions::default()
            .set_cursor_mode(cursor)
            .set_sources(SourceType::MONITOR | SourceType::WINDOW)
            .set_multiple(false)
            .set_persist_mode(PersistMode::DoNot);
        portal.select_sources(&session, options).await?.response()?;
        let start = portal.start(&session, None, Default::default());
        let chosen = match start.await?.response() {
            Err(ashpd::Error::Response(ashpd::desktop::ResponseError::Cancelled)) => {
                return Ok(None);
            }
            chosen => chosen?,
        };
        let Some(stream) = chosen.streams().first() else {
            return Ok(None);
        };
        let node = stream.pipe_wire_node_id();
        let remote = portal
            .open_pipe_wire_remote(&session, Default::default())
            .await?;
        Ok(Some((portal, remote, node)))
    };
    let mut question = std::pin::pin!(question);
    loop {
        tokio::select! {
            answer = &mut question => return answer,
            () = tokio::time::sleep(LOOK) => {
                if !feed.wanted() {
                    return Ok(None);
                }
            }
        }
    }
}

struct Camera {
    id: u32,
    device: Device,
    node: Node,
}

/// A connection to PipeWire.
struct Wire {
    main: MainLoopRc,
    core: CoreRc,
}

impl Wire {
    fn new(remote: Option<OwnedFd>) -> Result<Self, Error> {
        pipewire::init();
        let main = MainLoopRc::new(None)?;
        let context = ContextRc::new(&main, None)?;
        let core = match remote {
            Some(remote) => context.connect_fd_rc(remote, None)?,
            None => context.connect_rc(None)?,
        };
        Ok(Self { main, core })
    }

    /// Waits until PipeWire answered everything that we asked.
    fn settle(&self) {
        let done = Rc::new(Cell::new(false));
        let mark = done.clone();
        let Ok(asked) = self.core.sync(0) else { return };
        let _listener = self
            .core
            .add_listener_local()
            .done(move |_, answer| mark.set(mark.get() || answer == asked))
            .register();
        let start = Instant::now();
        while !done.get() && start.elapsed() < ANSWER {
            self.main.loop_().iterate(Timeout::Finite(LOOK));
        }
    }

    fn cameras(&self) -> Vec<Camera> {
        let Ok(registry) = self.core.get_registry_rc() else {
            return Vec::new();
        };
        let found = Rc::new(RefCell::new(Vec::new()));
        let (list, names) = (found.clone(), registry.clone());
        let _listener = registry
            .add_listener_local()
            .global(move |object| {
                let Some(props) = object.props.filter(|_| object.type_ == ObjectType::Node) else {
                    return;
                };
                if props.get("media.class") != Some("Video/Source") {
                    return;
                }
                let name = props.get("node.name").unwrap_or_default();
                let shown = ["node.description", "node.nick"];
                let shown = shown.into_iter().find_map(|key| props.get(key));
                if let Ok(node) = names.bind(object) {
                    list.borrow_mut().push(Camera {
                        id: object.id,
                        device: Device {
                            id: name.to_owned(),
                            name: shown.unwrap_or(name).to_owned(),
                        },
                        node,
                    });
                }
            })
            .register();
        self.settle();
        found.take()
    }

    /// The format of a camera that comes closest to what we want.
    fn best_formats(&self, camera: &Camera, film: &Film) -> Vec<Object> {
        let formats = Rc::new(RefCell::new(Vec::<Offer>::new()));
        let (list, wanted) = (formats.clone(), film.clone());
        let _listener = camera
            .node
            .add_listener_local()
            .param(move |_, _, _, _, param| {
                list.borrow_mut()
                    .extend(param.and_then(|param| read_format(param, &wanted)));
            })
            .register();
        let all = u32::MAX;
        camera
            .node
            .enum_params(0, Some(ParamType::EnumFormat), 0, all);
        self.settle();
        let formats = formats.borrow();
        let best = formats.iter().max_by_key(|offer| offer.score(film));
        best.map_or_else(|| any_formats(film), |best| vec![best.object()])
    }

    /// Takes pictures until nobody wants them.
    fn film(
        &self,
        node: u32,
        formats: Vec<Object>,
        film: &Film,
        feed: &Arc<Feed>,
    ) -> Result<(), Error> {
        let stream = StreamBox::new(
            &self.core,
            "Taut Native huddle",
            properties! {
                *pipewire::keys::MEDIA_TYPE => "Video",
                *pipewire::keys::MEDIA_CATEGORY => "Capture",
                *pipewire::keys::MEDIA_ROLE => if film.is_screen() { "Screen" } else { "Camera" },
            },
        )?;
        let end = Rc::new(RefCell::new(None));
        let (ends, feed) = (end.clone(), feed.clone());
        let pictures = feed.clone();
        // A little less than the time between two pictures, because they do not come evenly.
        let step = Duration::from_millis(850) / film.fps.max(1);
        let last = Rc::new(Cell::new(None::<Instant>));
        let (start, seen) = (Instant::now(), last.clone());
        let _listener = stream
            .add_local_listener_with_user_data(None::<Shape>)
            .state_changed(move |_, _, old, new| match new {
                StreamState::Error(error) => *ends.borrow_mut() = Some(Err(error)),
                // The camera is gone, or the user ended the cast on the desktop.
                StreamState::Unconnected | StreamState::Paused if old == StreamState::Streaming => {
                    *ends.borrow_mut() = Some(Ok(()));
                }
                _ => {}
            })
            .param_changed(|_, shape, id, param| {
                if id == ParamType::Format.as_raw() {
                    *shape = param.and_then(Shape::read);
                }
            })
            .process(move |stream, shape| {
                // Only the newest picture counts.
                let Some(mut buffer) = std::iter::from_fn(|| stream.dequeue_buffer()).last() else {
                    return;
                };
                let Some(shape) = shape else { return };
                if last.get().is_some_and(|last| last.elapsed() < step) {
                    return;
                }
                let crop = buffer.find_meta::<MetaVideoCrop>();
                let crop = crop.map(MetaVideoCrop::meta_region);
                let crop = crop.filter(|crop| crop.is_valid()).map(|crop| {
                    let (at, size) = (crop.position(), crop.size());
                    let place = [at.x.max(0) as u32, at.y.max(0) as u32];
                    [place[0], place[1], size.width, size.height].map(|side| side as usize)
                });
                let parts: Vec<Part> = buffer
                    .datas_mut()
                    .iter_mut()
                    .filter_map(|data| {
                        let chunk = data.chunk();
                        let (from, size) = (chunk.offset() as usize, chunk.size() as usize);
                        let stride = chunk.stride().max(0) as usize;
                        let bytes = data.data()?.get(from..from + size)?;
                        (!bytes.is_empty()).then_some((bytes, stride))
                    })
                    .collect();
                if !parts.is_empty() {
                    last.set(Some(Instant::now()));
                    shape.put(&parts, crop, &pictures);
                }
            })
            .register()?;
        let mut params: Vec<_> = formats.into_iter().map(write).collect();
        params.push(write(Object {
            type_: SpaTypes::ObjectParamMeta.as_raw(),
            id: ParamType::Meta.as_raw(),
            properties: vec![
                // SPA_PARAM_META_type and SPA_PARAM_META_size.
                Property::new(1, Value::Id(Id(<MetaVideoCrop as Metadata>::META_TYPE))),
                Property::new(2, Value::Int(size_of::<MetaVideoCrop>() as i32)),
            ],
        }));
        let mut params: Vec<&Pod> = params
            .iter()
            .filter_map(|bytes| Pod::from_bytes(bytes))
            .collect();
        stream.connect(
            Direction::Input,
            Some(node),
            StreamFlags::AUTOCONNECT | StreamFlags::MAP_BUFFERS | StreamFlags::DONT_RECONNECT,
            &mut params,
        )?;
        while feed.wanted() {
            self.main.loop_().iterate(Timeout::Finite(LOOK));
            if let Some(end) = end.take() {
                return end.map_err(Into::into);
            }
            if seen.get().is_none() && start.elapsed() > FIRST {
                return Err("No picture came".into());
            }
        }
        Ok(())
    }
}

fn write(object: Object) -> Vec<u8> {
    let bytes = PodSerializer::serialize(Cursor::new(Vec::new()), &Value::Object(object));
    // Writing into memory cannot fail.
    bytes.map_or_else(|_| Vec::new(), |(cursor, _)| cursor.into_inner())
}

// ---- formats ----

/// The formats that we can read, the ones that need the least work first.
const LAYOUTS: [(VideoFormat, Layout); 9] = [
    (VideoFormat::I420, Layout::I420),
    (VideoFormat::NV12, Layout::Nv12),
    (VideoFormat::YUY2, Layout::Yuy2),
    (VideoFormat::BGRx, Layout::Bgra),
    (VideoFormat::BGRA, Layout::Bgra),
    (VideoFormat::RGBx, Layout::Rgba),
    (VideoFormat::RGBA, Layout::Rgba),
    (VideoFormat::RGB, Layout::Rgb),
    (VideoFormat::BGR, Layout::Bgr),
];

fn layout(format: Id) -> Option<Layout> {
    let known = LAYOUTS.iter().find(|(raw, _)| raw.as_raw() == format.0);
    known.map(|(_, layout)| *layout)
}

/// Any size, and the other side chooses. With `slow`, it may only give as many pictures as we need,
/// which saves its work, but some sources have one rate only.
fn any_format(film: &Film, slow: bool) -> Object {
    let (width, height) = (film.most.0 as u32, film.most.1 as u32);
    let fps = Fraction {
        num: film.fps,
        denom: 1,
    };
    let most = Fraction {
        num: 1000,
        denom: 1,
    };
    let mut object = object!(
        SpaTypes::ObjectParamFormat,
        ParamType::EnumFormat,
        property!(FormatProperties::MediaType, Id, MediaType::Video),
        property!(FormatProperties::MediaSubtype, Id, MediaSubtype::Raw),
        property!(
            FormatProperties::VideoSize,
            Choice,
            Range,
            Rectangle,
            Rectangle { width, height },
            Rectangle {
                width: 2,
                height: 2
            },
            Rectangle {
                width: 16384,
                height: 16384
            }
        ),
        property!(
            FormatProperties::VideoFramerate,
            Choice,
            Range,
            Fraction,
            fps,
            Fraction { num: 0, denom: 1 },
            if slow { fps } else { most }
        ),
    );
    if slow {
        let rate = property!(
            FormatProperties::VideoMaxFramerate,
            Choice,
            Range,
            Fraction,
            fps,
            Fraction { num: 1, denom: 1 },
            fps
        );
        object.properties.push(rate);
    }
    let ids: Vec<Id> = LAYOUTS.iter().map(|(raw, _)| Id(raw.as_raw())).collect();
    let formats = ChoiceEnum::Enum {
        default: Id(VideoFormat::BGRx.as_raw()),
        alternatives: ids,
    };
    object.properties.push(Property::new(
        FormatProperties::VideoFormat.as_raw(),
        Value::Choice(ChoiceValue::Id(Choice(ChoiceFlags::empty(), formats))),
    ));
    object
}

fn any_formats(film: &Film) -> Vec<Object> {
    vec![any_format(film, true), any_format(film, false)]
}

/// A format that a camera offers.
#[derive(Clone, Copy, Debug)]
struct Offer {
    /// None for JPEG.
    raw: Option<Id>,
    size: Rectangle,
    rate: Fraction,
}

impl Offer {
    /// The larger, the better: fast enough first, then the size, then the work to read it.
    fn score(&self, film: &Film) -> (bool, u64, bool) {
        let area = |width: u32, height: u32| u64::from(width) * u64::from(height);
        let (own, most) = (
            area(self.size.width, self.size.height),
            area(film.most.0 as u32, film.most.1 as u32),
        );
        // A picture that is too large only costs time.
        let size = if own > most { most * most / own } else { own };
        let fast = u64::from(self.rate.num) >= 20 * u64::from(self.rate.denom.max(1));
        (fast, size, self.raw.is_some())
    }

    fn object(self) -> Object {
        let kind = if self.raw.is_some() {
            MediaSubtype::Raw
        } else {
            MediaSubtype::Mjpg
        };
        let mut object = object!(
            SpaTypes::ObjectParamFormat,
            ParamType::EnumFormat,
            property!(FormatProperties::MediaType, Id, MediaType::Video),
            property!(FormatProperties::MediaSubtype, Id, kind),
            property!(FormatProperties::VideoSize, Rectangle, self.size),
            property!(FormatProperties::VideoFramerate, Fraction, self.rate),
        );
        if let Some(raw) = self.raw {
            let key = FormatProperties::VideoFormat.as_raw();
            object.properties.push(Property::new(key, Value::Id(raw)));
        }
        object
    }
}

/// The best of what one entry in a camera's list offers.
fn read_format(param: &Pod, film: &Film) -> Option<Offer> {
    let (_, value) = PodDeserializer::deserialize_any_from(param.as_bytes()).ok()?;
    let Value::Object(object) = value else {
        return None;
    };
    let find = |key: FormatProperties| {
        let mut properties = object.properties.iter();
        let found = properties.find(|property| property.key == key.as_raw());
        found.map(|property| &property.value)
    };
    let Value::Id(kind) = find(FormatProperties::MediaSubtype)? else {
        return None;
    };
    let raw = if kind.0 == MediaSubtype::Raw.as_raw() {
        let formats = match find(FormatProperties::VideoFormat)? {
            Value::Id(format) => vec![*format],
            Value::Choice(ChoiceValue::Id(choice)) => choices(&choice.1),
            _ => return None,
        };
        Some(formats.into_iter().find(|id| layout(*id).is_some())?)
    } else if kind.0 == MediaSubtype::Mjpg.as_raw() {
        None
    } else {
        return None;
    };
    let size = match find(FormatProperties::VideoSize)? {
        Value::Rectangle(size) => *size,
        Value::Choice(ChoiceValue::Rectangle(Choice(_, choice))) => match choice {
            ChoiceEnum::Range { min, max, .. } | ChoiceEnum::Step { min, max, .. } => Rectangle {
                width: (film.most.0 as u32).clamp(min.width, max.width),
                height: (film.most.1 as u32).clamp(min.height, max.height),
            },
            choice => {
                let score = |size: &Rectangle| {
                    let rate = Fraction { num: 30, denom: 1 };
                    Offer {
                        raw,
                        size: *size,
                        rate,
                    }
                    .score(film)
                };
                choices(choice).into_iter().max_by_key(score)?
            }
        },
        _ => return None,
    };
    let speed = |rate: &Fraction| f64::from(rate.num) / f64::from(rate.denom.max(1));
    let most = f64::from(film.fps) + 0.5;
    let rate = match find(FormatProperties::VideoFramerate) {
        Some(Value::Fraction(rate)) => *rate,
        Some(Value::Choice(ChoiceValue::Fraction(Choice(_, choice)))) => match choice {
            ChoiceEnum::Range { min, max, .. } | ChoiceEnum::Step { min, max, .. } => {
                let wanted = Fraction {
                    num: film.fps,
                    denom: 1,
                };
                if speed(max) < speed(&wanted) {
                    *max
                } else if speed(min) > speed(&wanted) {
                    *min
                } else {
                    wanted
                }
            }
            choice => {
                // The fastest that is not too fast, or the slowest.
                let score = |rate: &Fraction| {
                    let speed = speed(rate);
                    if speed <= most { speed } else { -speed }
                };
                let rates = choices(choice).into_iter();
                rates.max_by(|a, b| score(a).total_cmp(&score(b)))?
            }
        },
        _ => return None,
    };
    Some(Offer { raw, size, rate })
}

fn choices<T: pipewire::spa::pod::CanonicalFixedSizedPod + Copy>(choice: &ChoiceEnum<T>) -> Vec<T> {
    match choice {
        ChoiceEnum::None(value) => vec![*value],
        ChoiceEnum::Enum {
            default,
            alternatives,
        } if alternatives.is_empty() => vec![*default],
        ChoiceEnum::Enum { alternatives, .. } => alternatives.clone(),
        _ => Vec::new(),
    }
}

/// How the pictures of a stream lie in memory.
#[derive(Clone, Copy, Debug)]
struct Shape {
    layout: Layout,
    size: (usize, usize),
}

impl Shape {
    fn read(param: &Pod) -> Option<Self> {
        let (_, kind) = parse_format(param).ok()?;
        if kind == MediaSubtype::Mjpg {
            return Some(Self {
                layout: Layout::Jpeg,
                size: (0, 0),
            });
        }
        let mut info = VideoInfoRaw::new();
        info.parse(param).ok()?;
        let size = info.size();
        Some(Self {
            layout: layout(Id(info.format().as_raw()))?,
            size: (size.width as usize, size.height as usize),
        })
    }

    /// Hands a picture on. `crop` says which part of it counts, which is so for windows.
    fn put(self, parts: &[Part], crop: Option<[usize; 4]>, feed: &Feed) {
        let (mut parts, mut size) = (parts.to_vec(), self.size);
        if let Some([x, y, width, height]) = crop
            && matches!(self.layout, Layout::Bgra | Layout::Rgba)
            && let Some((bytes, stride)) = parts.first_mut()
            && x + width <= size.0
            && y + height <= size.1
            && let Some(rest) = bytes.get(y * *stride + x * 4..)
        {
            *bytes = rest;
            size = (width, height);
        }
        feed.put(|frame| pixels::convert(self.layout, &parts, size, frame));
    }
}
