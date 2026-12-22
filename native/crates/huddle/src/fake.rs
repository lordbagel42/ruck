//! A made-up camera and a made-up screen, which draw a picture that moves.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use crate::{
    codec::Error,
    film::{Feed, Source},
    picture::Frame,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scene {
    /// Somebody in front of a wall of this colour.
    Person([u8; 3]),
    /// An editor in which somebody writes.
    Screen,
}

impl Scene {
    pub(crate) fn source(self, (width, height): (usize, usize), fps: u32) -> Drawn {
        Drawn {
            scene: self,
            size: (width, height),
            step: Duration::from_secs(1) / fps.max(1),
        }
    }

    /// Draws the picture at a time in seconds.
    pub fn draw(self, frame: &mut Frame, time: f32) {
        let (width, height) = (frame.width as i32, frame.height as i32);
        // All sizes are parts of the height, so that each size shows the same picture.
        let part = |of: f32| (of * height as f32) as i32;
        match self {
            Self::Person(wall) => {
                frame.fill([0, 0, width, height], wall);
                let dark = wall.map(|value| value / 2);
                // A window in the wall with the sky behind it.
                frame.fill([width / 14, part(0.1), part(0.36), part(0.4)], [240; 3]);
                let sky = [part(0.32), part(0.36)];
                frame.fill(
                    [width / 14 + part(0.02), part(0.12), sky[0], sky[1]],
                    [140, 190, 235],
                );
                let sun = width / 14 + part(0.08 + 0.02 * (time * 0.7).sin());
                frame.circle([sun, part(0.22)], part(0.05), [255, 235, 160]);
                let sway = part(0.03 * (time * 1.3).sin());
                let nod = part(0.012 * (time * 2.1).sin());
                let (x, y) = (width / 2 + sway, part(0.45) + nod);
                frame.circle([width / 2 + sway / 2, part(1.08)], part(0.42), dark);
                frame.fill([x - part(0.07), y, part(0.14), part(0.3)], [205, 160, 130]);
                frame.circle([x, y - part(0.03)], part(0.215), [70, 50, 45]);
                frame.circle([x, y + part(0.02)], part(0.19), [225, 180, 150]);
                for side in [-1, 1] {
                    let blinks = time % 3.0 < 0.12;
                    let eye = [x + side * part(0.07), y];
                    let size = if blinks { part(0.006) } else { part(0.022) };
                    frame.circle(eye, size, [40, 30, 30]);
                }
                let mouth = part(0.012 + 0.012 * (time * 7.0).sin().abs());
                let left = x - part(0.05);
                frame.fill([left, y + part(0.1), part(0.1), mouth], [150, 70, 70]);
            }
            Self::Screen => {
                frame.fill([0, 0, width, height], [30, 33, 39]);
                frame.fill([0, 0, width, part(0.045)], [48, 52, 61]);
                for (at, colour) in [[236, 106, 94], [244, 191, 79], [97, 197, 84]]
                    .into_iter()
                    .enumerate()
                {
                    let x = part(0.025 + 0.025 * at as f32);
                    frame.circle([x, part(0.0225)], part(0.0075), colour);
                }
                let side = part(0.3);
                frame.fill([0, part(0.045), side, height], [37, 40, 47]);
                for at in 0..14 {
                    let y = part(0.08 + 0.036 * at as f32);
                    let long = part(0.08 + 0.01 * (at * 7 % 11) as f32);
                    let own = if at == 4 {
                        [120, 170, 240]
                    } else {
                        [120, 125, 135]
                    };
                    frame.fill([part(0.04), y, long, part(0.012)], own);
                }
                let inks = [
                    [198, 120, 221],
                    [97, 175, 239],
                    [152, 195, 121],
                    [171, 178, 191],
                ];
                let writes = time * 9.0;
                for line in 0..26_usize {
                    let y = part(0.08 + 0.034 * line as f32);
                    frame.fill(
                        [side + part(0.02), y, part(0.018), part(0.012)],
                        [80, 85, 95],
                    );
                    let mut x = side + part(0.07 + 0.03 * (line * 5 % 4) as f32);
                    for word in 0..2 + line * 7 % 5 {
                        let at = (line * 6 + word) as f32;
                        // The last lines appear word by word, then start again.
                        if line >= 18 && at - 108.0 > writes % 60.0 {
                            break;
                        }
                        let long = part(0.03 + 0.013 * ((line * 3 + word * 5) % 7) as f32);
                        let ink = inks[(line + word * 3) % 4];
                        frame.fill([x, y, long, part(0.014)], ink);
                        x += long + part(0.015);
                    }
                    if line == 18 && time % 1.0 < 0.5 {
                        frame.fill([x, y - part(0.004), part(0.003), part(0.022)], [255; 3]);
                    }
                }
            }
        }
    }
}

pub(crate) struct Drawn {
    scene: Scene,
    size: (usize, usize),
    step: Duration,
}

impl Source for Drawn {
    fn run(self: Box<Self>, feed: &Arc<Feed>) -> Result<(), Error> {
        let start = Instant::now();
        let mut next = start;
        while feed.wanted() {
            feed.put(|frame| {
                frame.resize(self.size.0, self.size.1);
                self.scene.draw(frame, start.elapsed().as_secs_f32());
                Ok(())
            });
            next += self.step;
            if !feed.rest(next.saturating_duration_since(Instant::now())) {
                break;
            }
        }
        Ok(())
    }
}
