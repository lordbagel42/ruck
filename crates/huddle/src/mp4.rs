//! Writes a recording as an MP4 file, with Opus sound and H.264 pictures.

use std::time::Duration;

/// The sound of one packet.
pub const STEP: Duration = Duration::from_millis(20);
/// The same on the clock of the sound.
const STEP_SAMPLES: u32 = 960;
const RATE: u32 = 48_000;
/// The encoder's delay, which a player leaves out.
const DELAY: u16 = 312;

/// One encoded picture, as the encoder gives it.
pub struct Shot {
    pub data: Vec<u8>,
    pub at: Duration,
}

/// The pictures of a recording. The first one is whole.
#[derive(Default)]
pub struct Film {
    pub width: usize,
    pub height: usize,
    pub shots: Vec<Shot>,
}

pub fn write(sound: &[Vec<u8>], film: &Film) -> Vec<u8> {
    let length = STEP.as_millis() as u32 * sound.len() as u32;
    let mut samples = pictures(film, length);
    let heads = samples.heads.take();
    let sound_samples = sound.iter().enumerate().map(|(at, data)| Sample {
        at: at as u32 * STEP.as_millis() as u32,
        length: STEP_SAMPLES,
        whole: true,
        data: data.clone(),
    });
    let sound: Vec<Sample> = sound_samples.collect();
    let film = heads.map(|heads| (film, heads, &samples.list));

    let head = atom(
        b"ftyp",
        &[b"isom", &1_u32.to_be_bytes(), b"isomiso2avc1mp41"],
    );
    // Where each part lies depends only on the size of the table in front of them.
    let size = table(length, &sound, film.as_ref(), 0).0.len();
    let from = head.len() + size + 8;
    let (table, order) = table(length, &sound, film.as_ref(), from as u32);
    let data: Vec<&[u8]> = order.iter().map(|sample| &*sample.data).collect();
    [head, table, atom(b"mdat", &data)].concat()
}

struct Sample {
    /// In milliseconds.
    at: u32,
    /// On the clock of its own track.
    length: u32,
    whole: bool,
    data: Vec<u8>,
}

#[derive(Default)]
struct Pictures {
    list: Vec<Sample>,
    /// What a decoder needs first: the shape of the stream and of its pictures.
    heads: Option<[Vec<u8>; 2]>,
}

/// Gives each part of each picture its length in front, as this kind of file wants it.
fn pictures(film: &Film, length: u32) -> Pictures {
    let mut out = Pictures::default();
    let mut heads = [None, None];
    for shot in &film.shots {
        let mut data = Vec::with_capacity(shot.data.len());
        let mut whole = false;
        for part in parts(&shot.data) {
            match part[0] & 0x1f {
                7 => heads[0] = Some(part.to_vec()),
                8 => heads[1] = Some(part.to_vec()),
                kind => {
                    whole |= kind == 5;
                    data.extend((part.len() as u32).to_be_bytes());
                    data.extend(part);
                }
            }
        }
        // Nothing can show before the first whole picture.
        if data.is_empty() || out.list.is_empty() && !whole {
            continue;
        }
        let least = out.list.last().map_or(0, |last| last.at + 1);
        let at = if out.list.is_empty() {
            0
        } else {
            (shot.at.as_millis() as u32).max(least)
        };
        if let Some(last) = out.list.last_mut() {
            last.length = at - last.at;
        }
        out.list.push(Sample {
            at,
            length: 1,
            whole,
            data,
        });
    }
    if let Some(last) = out.list.last_mut() {
        last.length = length.saturating_sub(last.at).max(1);
        if let [Some(stream), Some(picture)] = heads {
            out.heads = Some([stream, picture]);
        }
    }
    out
}

/// The parts of an encoded picture, which lie between marks of the bytes 0, 0 and 1.
fn parts(data: &[u8]) -> impl Iterator<Item = &[u8]> {
    let marks = data.windows(3).enumerate();
    let starts: Vec<usize> = marks
        .filter(|(_, mark)| *mark == [0, 0, 1])
        .map(|(at, _)| at + 3)
        .collect();
    let ends = starts.clone().into_iter().skip(1).map(|next| next - 3);
    let ends: Vec<usize> = ends.chain([data.len()]).collect();
    starts
        .into_iter()
        .zip(ends)
        .map(move |(from, to)| {
            let part = &data[from..to];
            // A mark can have one more 0 in front.
            let zeros = part.iter().rev().take_while(|byte| **byte == 0).count();
            &part[..part.len() - zeros]
        })
        .filter(|part| !part.is_empty())
}

type Pictured<'a> = (&'a Film, [Vec<u8>; 2], &'a Vec<Sample>);

/// The table of the file, and the samples in the order that they lie in from the byte `from` on.
fn table<'a>(
    length: u32,
    sound: &'a [Sample],
    film: Option<&Pictured<'a>>,
    from: u32,
) -> (Vec<u8>, Vec<&'a Sample>) {
    let pictures: &[Sample] = film.map_or(&[], |(_, _, list)| list);
    let marked = |list: &'a [Sample], track: usize| list.iter().map(move |sample| (track, sample));
    let mut order: Vec<(usize, &Sample)> = marked(pictures, 0).chain(marked(sound, 1)).collect();
    order.sort_by_key(|(_, sample)| sample.at);
    let mut places = [Vec::new(), Vec::new()];
    let mut at = from;
    for (track, sample) in &order {
        places[*track].push(at);
        at += sample.data.len() as u32;
    }
    let [picture_places, sound_places] = places;

    let mut tracks = Vec::new();
    if let Some((film, heads, list)) = film {
        let size = [film.width as u32, film.height as u32];
        tracks.push(Track {
            kind: b"vide",
            size,
            rate: 1000,
            skip: 0,
            entry: picture_entry(size, heads),
            samples: list,
            places: picture_places,
        });
    }
    tracks.push(Track {
        kind: b"soun",
        size: [0; 2],
        rate: RATE,
        skip: u32::from(DELAY),
        entry: sound_entry(),
        samples: sound,
        places: sound_places,
    });
    let head = full(
        b"mvhd",
        0,
        &[
            &words(&[0, 0, 1000, length, 0x1_0000]),
            &0x0100_u16.to_be_bytes(),
            &[0; 10],
            &matrix(),
            &[0; 24],
            &words(&[tracks.len() as u32 + 1]),
        ],
    );
    let tracks = tracks.iter().enumerate();
    let tracks: Vec<u8> = tracks
        .flat_map(|(at, track)| track.write(at as u32 + 1, length))
        .collect();
    let order = order.into_iter().map(|(_, sample)| sample).collect();
    (atom(b"moov", &[&head, &tracks]), order)
}

struct Track<'a> {
    kind: &'static [u8; 4],
    size: [u32; 2],
    rate: u32,
    /// What a player leaves out at the start.
    skip: u32,
    entry: Vec<u8>,
    samples: &'a [Sample],
    /// Where each sample lies in the file.
    places: Vec<u32>,
}

impl Track<'_> {
    fn write(&self, id: u32, length: u32) -> Vec<u8> {
        let films = self.kind == b"vide";
        let volume: u16 = if films { 0 } else { 0x0100 };
        let head = full(
            b"tkhd",
            3,
            &[
                &words(&[0, 0, id, 0, length, 0, 0, 0]),
                &volume.to_be_bytes(),
                &[0; 2],
                &matrix(),
                &words(&self.size.map(|side| side << 16)),
            ],
        );
        let edit = full(b"elst", 0, &[&words(&[1, length, self.skip, 0x1_0000])]);
        let own = self.samples.iter().map(|sample| sample.length).sum::<u32>();
        // The language is not known.
        let clock = full(b"mdhd", 0, &[&words(&[0, 0, self.rate, own, 0x55c4_0000])]);
        let handler = full(b"hdlr", 0, &[&[0; 4], self.kind, &[0; 12], b"taut\0"]);
        let look = if films {
            full(b"vmhd", 1, &[&[0; 8]])
        } else {
            full(b"smhd", 0, &[&[0; 4]])
        };
        let here = full(b"dref", 0, &[&words(&[1]), &full(b"url ", 1, &[])]);
        let info = atom(
            b"minf",
            &[&look, &atom(b"dinf", &[&here]), &self.sample_table()],
        );
        let media = atom(b"mdia", &[&clock, &handler, &info]);
        atom(b"trak", &[&head, &atom(b"edts", &[&edit]), &media])
    }

    fn sample_table(&self) -> Vec<u8> {
        let count = self.samples.len() as u32;
        let mut lengths: Vec<u32> = Vec::new();
        for sample in self.samples {
            match lengths.last_chunk_mut::<2>() {
                Some([times, length]) if *length == sample.length => *times += 1,
                _ => lengths.extend([1, sample.length]),
            }
        }
        let wholes = self.samples.iter().zip(1_u32..);
        let wholes: Vec<u32> = wholes
            .filter(|(sample, _)| sample.whole)
            .map(|(_, at)| at)
            .collect();
        let sizes: Vec<u32> = self.samples.iter().map(|s| s.data.len() as u32).collect();
        let runs = lengths.len() as u32 / 2;
        let mut parts = vec![
            full(b"stsd", 0, &[&words(&[1]), &self.entry]),
            full(b"stts", 0, &[&words(&[runs]), &words(&lengths)]),
            // Each sample is a chunk of its own.
            full(b"stsc", 0, &[&words(&[1, 1, 1, 1])]),
            full(b"stsz", 0, &[&words(&[0, count]), &words(&sizes)]),
            full(b"stco", 0, &[&words(&[count]), &words(&self.places)]),
        ];
        if wholes.len() < self.samples.len() {
            let count = words(&[wholes.len() as u32]);
            parts.push(full(b"stss", 0, &[&count, &words(&wholes)]));
        }
        atom(b"stbl", &[&parts.concat()])
    }
}

fn picture_entry(size: [u32; 2], [stream, picture]: &[Vec<u8>; 2]) -> Vec<u8> {
    let mut config = vec![1, stream[1], stream[2], stream[3], 0xff, 0xe1];
    config.extend((stream.len() as u16).to_be_bytes());
    config.extend(stream);
    config.push(1);
    config.extend((picture.len() as u16).to_be_bytes());
    config.extend(picture);
    let sides = size.map(|side| (side as u16).to_be_bytes()).concat();
    let dense = words(&[0x48_0000, 0x48_0000, 0]);
    atom(
        b"avc1",
        &[
            &[0, 0, 0, 0, 0, 0, 0, 1],
            &[0; 16],
            &sides,
            &dense,
            &[0, 1],
            &[0; 32],
            &[0, 0x18, 0xff, 0xff],
            &atom(b"avcC", &[&config]),
        ],
    )
}

fn sound_entry() -> Vec<u8> {
    let config = [
        &[0, 1],
        &DELAY.to_be_bytes()[..],
        &RATE.to_be_bytes(),
        &[0, 0, 0],
    ];
    atom(
        b"Opus",
        &[
            &[0, 0, 0, 0, 0, 0, 0, 1],
            &[0; 8],
            &[0, 1, 0, 16, 0, 0, 0, 0],
            &words(&[RATE << 16]),
            &atom(b"dOps", &config),
        ],
    )
}

/// The picture as it is: not turned, not scaled.
fn matrix() -> Vec<u8> {
    words(&[0x1_0000, 0, 0, 0, 0x1_0000, 0, 0, 0, 0x4000_0000])
}

fn words(values: &[u32]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|value| value.to_be_bytes())
        .collect()
}

fn atom(name: &[u8; 4], parts: &[&[u8]]) -> Vec<u8> {
    let size = 8 + parts.iter().map(|part| part.len()).sum::<usize>();
    let mut out = Vec::with_capacity(size);
    out.extend((size as u32).to_be_bytes());
    out.extend(name);
    for part in parts {
        out.extend(*part);
    }
    out
}

fn full(name: &[u8; 4], flags: u32, parts: &[&[u8]]) -> Vec<u8> {
    let flags = flags.to_be_bytes();
    let mut all: Vec<&[u8]> = vec![&flags];
    all.extend(parts);
    atom(name, &all)
}
