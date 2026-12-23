//! Measures the work for one picture. Run it with
//! `cargo test --profile fast -p taut-huddle speed -- --ignored --nocapture`.

use std::{hint::black_box, time::Instant};

use crate::{
    codec::{self, Goal},
    fake::Scene,
    picture::{Frame, Pool},
};

const COUNT: usize = 300;

/// Prints the middle and the slow end of some times in milliseconds.
fn print(what: &str, mut times: Vec<f64>) {
    times.sort_by(f64::total_cmp);
    let at = |part: usize| times[(times.len() - 1) * part / 100];
    println!("{what:<44} p50 {:5.2}  p99 {:5.2} ms", at(50), at(99));
}

fn time(run: impl FnOnce()) -> f64 {
    let start = Instant::now();
    run();
    start.elapsed().as_secs_f64() * 1e3
}

fn measure(name: &str, scene: Scene, (width, height): (usize, usize), fps: u32, kbps: u32) {
    let mut frame = Frame::default();
    frame.resize(width, height);
    let goal = Goal {
        width,
        height,
        fps,
        bits: kbps * 1000,
        screen: scene == Scene::Screen,
    };
    let mut encoder = codec::encoder(goal).unwrap();
    let mut noise = 1_u32;
    let (mut encoded, mut sizes) = (Vec::new(), 0);
    let times = (0..COUNT).map(|at| {
        scene.draw(&mut frame, at as f32 / fps as f32);
        if scene != Scene::Screen {
            // No camera gives an even colour.
            for value in &mut frame.data[0] {
                noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                *value = value.wrapping_add((noise >> 30) as u8);
            }
        }
        let mut data = Vec::new();
        let time = time(|| {
            encoder.encode(&frame, at == 0, &mut data).unwrap();
        });
        sizes += data.len();
        encoded.push(data);
        time
    });
    print(&format!("{name}: encode"), times.collect());
    let seconds = COUNT as f64 / f64::from(fps);
    println!("{name}: {:.0} kbit/s", sizes as f64 * 8e-3 / seconds);

    for needed in [width as u32, 300] {
        let mut decoder = codec::decoder().unwrap();
        let (pool, mut spare) = (Pool::default(), Default::default());
        let times = encoded.iter().filter(|data| !data.is_empty()).map(|data| {
            time(|| {
                let mut show = |planes: crate::picture::Planes<'_>| {
                    let picture = black_box(planes.pack(needed, &pool, &mut spare));
                    picture.pool.give(picture.planes);
                };
                decoder.decode(data, &mut show).unwrap();
            })
        });
        print(
            &format!("{name}: decode and pack for {needed} px"),
            times.collect(),
        );
    }
}

#[test]
#[ignore = "a measurement, not a check"]
fn speed_of_a_picture() {
    let face = Scene::Person([74, 98, 116]);
    measure("camera 1280x720", face, (1280, 720), 30, 1500);
    measure("screen 1920x1080", Scene::Screen, (1920, 1080), 15, 2500);
}
