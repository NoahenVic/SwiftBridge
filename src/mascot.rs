//! The SwiftBridge mascot: the two contrails from the icon, drawn in braille
//! dots so they can be animated in a terminal.
//!
//! Each terminal cell holds a 2x4 grid of braille dots, which gives enough
//! resolution to draw smooth curves in a few rows of text.
//!
//! There are two ways to use it. `frame` draws one still pose. `Actor` is the
//! living mascot: it has a mood, moves between moods without a jump, and is
//! advanced a little every frame with `tick`.
//!
//! New moods and motion are tried out in the mascot lab (`cargo mascot`)
//! before the CLI uses them, so a few items here are used only by the lab.
#![allow(dead_code)]

use std::f32::consts::{PI, TAU};

type Point = (f32, f32);
pub type Rgb = (u8, u8, u8);
pub type Palette = [Rgb; 4];

/// Size of the mascot in terminal cells.
pub const COLS: usize = 18;
pub const ROWS: usize = 5;

/// Width of a spinner frame in terminal cells.
pub const SPINNER_CELLS: usize = 4;

/// How long the fly-in takes.
pub const FLY_IN_SECONDS: f32 = 2.0;
const FLY_OUT_SECONDS: f32 = 1.1;

/// How quickly colours follow a change of mood. Smaller is quicker.
const COLOR_SECONDS: f32 = 0.22;
/// How long the trail takes to collapse on failure, and to recover.
const FALL_SECONDS: f32 = 1.3;
const HEAL_SECONDS: f32 = 0.8;
const SPARKLE_SECONDS: f32 = 1.5;

const WHITE: Rgb = (255, 255, 255);
/// What a collapsing trail darkens towards.
const EMBER: Rgb = (70, 14, 20);
const CLOUD: Rgb = (84, 104, 132);

/// What the mascot is feeling, which sets its colours and how it behaves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mood {
    /// Nothing special is happening.
    Calm,
    /// Waiting on something slow, such as a runner in GitHub's queue.
    Waiting,
    /// Something worked.
    Success,
    /// Something failed.
    Failure,
}

impl Mood {
    pub const ALL: [Mood; 4] = [Mood::Calm, Mood::Waiting, Mood::Success, Mood::Failure];

    pub fn name(self) -> &'static str {
        match self {
            Mood::Calm => "calm",
            Mood::Waiting => "waiting",
            Mood::Success => "success",
            Mood::Failure => "failure",
        }
    }

    /// Trail colours from its oldest part to its newest.
    pub fn palette(self) -> Palette {
        match self {
            Mood::Calm => [(0, 110, 240), (38, 170, 255), (150, 215, 255), WHITE],
            Mood::Waiting => [(176, 104, 0), (240, 168, 36), (255, 216, 128), WHITE],
            Mood::Success => [(0, 138, 72), (44, 204, 112), (158, 240, 186), WHITE],
            Mood::Failure => [
                (150, 22, 34),
                (232, 54, 54),
                (255, 128, 108),
                (255, 208, 198),
            ],
        }
    }

    /// The mood's main colour, for text shown beside the mascot.
    pub fn accent(self) -> Rgb {
        self.palette()[1]
    }
}

/// How the mascot is drawn at one moment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    /// The trail is drawn from `start` to `progress` of its length (0 tail,
    /// 1 tip). Raising `progress` flies it in; raising `start` flies it out.
    pub start: f32,
    pub progress: f32,
    /// Where along the trail a single white highlight sits.
    pub glow: Option<f32>,
    /// Phase (0..1) of highlights that keep running up the trail.
    pub flow: Option<f32>,
    /// 0 intact, 1 sagging with pieces missing.
    pub droop: f32,
    /// Phase (0..1) of the sparkles round the tip.
    pub sparkle: Option<f32>,
    /// -1..1: lifts or lowers the tip by a dot, for a slow breathing motion.
    pub bob: f32,
}

impl Pose {
    pub const REST: Pose = Pose {
        start: 0.0,
        progress: 1.0,
        glow: None,
        flow: None,
        droop: 0.0,
        sparkle: None,
        bob: 0.0,
    };

    /// Part-way through being drawn, with the newest part glowing.
    pub fn flying(progress: f32) -> Pose {
        Pose {
            progress,
            glow: (progress < 1.0).then_some(progress),
            ..Pose::REST
        }
    }
}

/// Slow start, slow finish.
pub fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

/// The fly-in at time `t` (0 start, 1 end).
pub fn fly_in(t: f32) -> Pose {
    Pose::flying(ease(t))
}

/// An idle highlight that runs up the trail every few seconds. Returns where
/// it is `seconds` into idling, or `None` between runs.
pub fn shimmer(seconds: f32) -> Option<f32> {
    const EVERY: f32 = 3.4;
    const RUN: f32 = 1.3;
    let t = seconds.rem_euclid(EVERY);
    (t < RUN).then(|| -0.2 + 1.4 * t / RUN)
}

/// One curve of the mascot. `from..to` is the share of the whole trail it
/// covers, which doubles as the moment in the fly-in when it is drawn.
struct Stroke {
    curve: [Point; 4],
    from: f32,
    to: f32,
}

/// Two tails that start bottom-left and merge, then one trail that climbs and
/// hooks back at the top, as in the icon. Coordinates are 0..1, y downwards.
const STROKES: [Stroke; 3] = [
    Stroke {
        curve: [(0.02, 0.68), (0.30, 0.56), (0.55, 0.46), (0.72, 0.33)],
        from: 0.0,
        to: 0.6,
    },
    Stroke {
        curve: [(0.20, 0.98), (0.34, 0.74), (0.50, 0.50), (0.72, 0.33)],
        from: 0.0,
        to: 0.6,
    },
    Stroke {
        curve: [(0.72, 0.33), (0.88, 0.21), (0.99, 0.02), (0.68, 0.03)],
        from: 0.6,
        to: 1.0,
    },
];

/// Cells round the tip where sparkles appear, with a phase offset each.
const SPARKLES: [(usize, usize, f32); 4] = [(17, 0, 0.0), (10, 0, 0.3), (17, 2, 0.55), (8, 1, 0.8)];

/// A cloud that drifts behind the mascot: its shape in dots, the dot row of
/// its top, its speed in dots per second, and where in its lane it starts.
struct Cloud {
    shape: &'static [&'static str],
    top: i32,
    speed: f32,
    offset: f32,
}

const CLOUDS: [Cloud; 3] = [
    Cloud {
        shape: &["..####...", ".#######.", "#########"],
        top: 0,
        speed: 1.5,
        offset: 6.0,
    },
    Cloud {
        shape: &[".###.", "#####"],
        top: 16,
        speed: 2.6,
        offset: 24.0,
    },
    Cloud {
        shape: &["..###..", "#######"],
        top: 8,
        speed: 0.9,
        offset: 40.0,
    },
];

#[derive(Clone, Copy)]
struct Cell {
    glyph: char,
    color: Rgb,
}

/// A grid of braille dots. Each lit dot remembers how far along the trail it is.
struct Canvas {
    cols: usize,
    rows: usize,
    dots: Vec<Option<f32>>,
}

impl Canvas {
    fn new(cols: usize, rows: usize) -> Self {
        Canvas {
            cols,
            rows,
            dots: vec![None; cols * 2 * rows * 4],
        }
    }

    fn width(&self) -> usize {
        self.cols * 2
    }

    fn height(&self) -> usize {
        self.rows * 4
    }

    fn set(&mut self, x: i32, y: i32, along: f32) {
        if x < 0 || y < 0 || x as usize >= self.width() || y as usize >= self.height() {
            return;
        }
        let index = y as usize * self.width() + x as usize;
        let slot = &mut self.dots[index];
        *slot = Some(slot.map_or(along, |old| old.max(along)));
    }

    /// Turns the grid into rows of braille cells. Each cell is tinted by the
    /// newest dot it contains; empty cells are `None`.
    fn cells(&self, color: &dyn Fn(f32) -> Rgb) -> Vec<Vec<Option<Cell>>> {
        // Braille dot bits, indexed by [row][column] inside a cell.
        const BITS: [[u32; 2]; 4] = [[0x01, 0x08], [0x02, 0x10], [0x04, 0x20], [0x40, 0x80]];

        (0..self.rows)
            .map(|row| {
                (0..self.cols)
                    .map(|col| {
                        let mut bits = 0;
                        let mut newest: Option<f32> = None;
                        for (dy, row_bits) in BITS.iter().enumerate() {
                            for (dx, bit) in row_bits.iter().enumerate() {
                                let index = (row * 4 + dy) * self.width() + col * 2 + dx;
                                if let Some(along) = self.dots[index] {
                                    bits |= bit;
                                    newest = Some(newest.map_or(along, |n| n.max(along)));
                                }
                            }
                        }
                        newest.map(|along| Cell {
                            glyph: char::from_u32(0x2800 + bits).unwrap_or(' '),
                            color: color(along),
                        })
                    })
                    .collect()
            })
            .collect()
    }
}

/// Writes rows of cells as text, with 24-bit colour codes when `colored`.
fn to_lines(cells: &[Vec<Option<Cell>>], colored: bool) -> Vec<String> {
    cells
        .iter()
        .map(|row| {
            let mut line = String::new();
            for cell in row {
                match cell {
                    None => line.push(' '),
                    Some(cell) if colored => {
                        let (r, g, b) = cell.color;
                        line.push_str(&format!("\x1b[38;2;{r};{g};{b}m{}", cell.glyph));
                    }
                    Some(cell) => line.push(cell.glyph),
                }
            }
            if colored {
                line.push_str("\x1b[0m");
            }
            line
        })
        .collect()
}

fn bezier(curve: &[Point; 4], t: f32) -> Point {
    let u = 1.0 - t;
    let weights = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
    let mut point = (0.0, 0.0);
    for (weight, (x, y)) in weights.iter().zip(curve) {
        point.0 += weight * x;
        point.1 += weight * y;
    }
    point
}

pub fn mix(from: Rgb, to: Rgb, amount: f32) -> Rgb {
    let amount = amount.clamp(0.0, 1.0);
    let channel = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * amount).round() as u8;
    (
        channel(from.0, to.0),
        channel(from.1, to.1),
        channel(from.2, to.2),
    )
}

/// A palette's colour at a point `along` the trail (0 tail, 1 tip).
fn gradient(palette: &Palette, along: f32) -> Rgb {
    let scaled = along.clamp(0.0, 1.0) * (palette.len() - 1) as f32;
    let index = (scaled.floor() as usize).min(palette.len() - 2);
    mix(palette[index], palette[index + 1], scaled - index as f32)
}

/// Draws the trail in a pose.
fn draw(canvas: &mut Canvas, pose: Pose) {
    const STEPS: usize = 160;
    let (max_x, max_y) = ((canvas.width() - 1) as f32, (canvas.height() - 1) as f32);

    for stroke in &STROKES {
        let span = stroke.to - stroke.from;
        let first = ((pose.start - stroke.from) / span).clamp(0.0, 1.0);
        let last = ((pose.progress - stroke.from) / span).clamp(0.0, 1.0);
        if last <= first {
            continue;
        }
        for step in (STEPS as f32 * first) as usize..=(STEPS as f32 * last) as usize {
            let t = step as f32 / STEPS as f32;
            let (x, y) = bezier(&stroke.curve, t);
            let along = stroke.from + span * t;
            let (dot_x, dot_y) = ((x * max_x).round() as i32, (y * max_y).round() as i32);

            if pose.droop > 0.0 {
                // A fixed scatter per dot, so the same dots drop out on every
                // frame, and more of them towards the tip.
                let scatter = (dot_x as i64 * 73_856_093) ^ (dot_y as i64 * 19_349_663);
                let chance = scatter.rem_euclid(100) as f32 / 100.0;
                if chance < pose.droop * (0.12 + 0.5 * along) {
                    continue;
                }
            }
            // Both sagging and breathing move the tip most and the tails not at all.
            let lift = along * along;
            let shift = (pose.droop * lift * 7.0 + pose.bob * lift).round() as i32;

            canvas.set(dot_x, dot_y + shift, along);
            // The tails are wide and the trail thins out towards its tip.
            if along < 0.4 {
                canvas.set(dot_x, dot_y + shift + 1, along);
            }
        }
    }
}

/// Draws the clouds where they have drifted to after `seconds`.
fn draw_clouds(canvas: &mut Canvas, seconds: f32) {
    let width = canvas.width() as f32;
    for cloud in &CLOUDS {
        let cloud_width = cloud.shape[0].len() as f32;
        // Each cloud crosses right to left, then waits off-screen for a bit.
        let lane = width + cloud_width + 12.0;
        let left = width - (seconds * cloud.speed + cloud.offset).rem_euclid(lane);
        for (dy, row) in cloud.shape.iter().enumerate() {
            for (dx, dot) in row.chars().enumerate() {
                if dot == '#' {
                    canvas.set(left.round() as i32 + dx as i32, cloud.top + dy as i32, 0.0);
                }
            }
        }
    }
}

/// Draws the mascot. `clouds` is the time used to place the drifting clouds.
fn render(palette: &Palette, pose: Pose, clouds: Option<f32>, colored: bool) -> Vec<String> {
    let mut canvas = Canvas::new(COLS, ROWS);
    draw(&mut canvas, pose);

    let color = |along: f32| {
        let mut light: f32 = 0.0;
        if let Some(glow) = pose.glow {
            light = light.max(1.0 - (glow - along).abs() / 0.16);
        }
        if let Some(phase) = pose.flow {
            // Bands of light half a trail apart, moving towards the tip.
            let wave = (TAU * (along / 0.5 - phase)).cos().max(0.0);
            light = light.max(wave.powi(3) * 0.75);
        }
        let lit = mix(gradient(palette, along), WHITE, light);
        mix(lit, EMBER, pose.droop * 0.5)
    };
    let mut cells = canvas.cells(&color);

    if let Some(seconds) = clouds {
        let mut sky = Canvas::new(COLS, ROWS);
        draw_clouds(&mut sky, seconds);
        let tint = mix(CLOUD, palette[1], 0.2);
        // Clouds only show through cells the trail leaves empty.
        for (row, behind) in cells.iter_mut().zip(sky.cells(&|_| tint)) {
            for (cell, cloud) in row.iter_mut().zip(behind) {
                if cell.is_none() {
                    *cell = cloud;
                }
            }
        }
    }

    if let Some(phase) = pose.sparkle {
        const TWINKLE: [char; 6] = [' ', '·', '✧', '✦', '✧', '·'];
        for (col, row, offset) in SPARKLES {
            let turn = (phase * 2.0 + offset).fract();
            let glyph = TWINKLE[(turn * TWINKLE.len() as f32) as usize % TWINKLE.len()];
            if glyph != ' ' {
                let color = if glyph == '✦' { WHITE } else { palette[2] };
                cells[row][col] = Some(Cell { glyph, color });
            }
        }
    }
    to_lines(&cells, colored)
}

/// The mascot in a mood and pose. Every returned row is `COLS` cells wide.
pub fn frame(mood: Mood, pose: Pose, colored: bool) -> Vec<String> {
    render(&mood.palette(), pose, None, colored)
}

/// Frames of a small contrail climbing from left to right, for spinners.
/// Every frame is `SPINNER_CELLS` cells wide; the last one is empty.
pub fn spinner_frames(mood: Mood, colored: bool) -> Vec<String> {
    spinner_frames_in(&mood.palette(), colored)
}

fn spinner_frames_in(palette: &Palette, colored: bool) -> Vec<String> {
    /// Height of the trail (0 is the top dot row) at each dot column.
    const CLIMB: [i32; SPINNER_CELLS * 2] = [3, 3, 3, 2, 2, 1, 1, 0];
    const TAIL: i32 = 6;

    let mut frames = Vec::new();
    for head in 0..(CLIMB.len() as i32 + TAIL) {
        let mut canvas = Canvas::new(SPINNER_CELLS, 1);
        for back in 0..TAIL {
            let x = head - back;
            if x >= 0 && (x as usize) < CLIMB.len() {
                let along = 1.0 - back as f32 / (TAIL - 1) as f32;
                canvas.set(x, CLIMB[x as usize], along);
            }
        }
        let cells = canvas.cells(&|along| gradient(palette, along));
        frames.extend(to_lines(&cells, colored));
    }
    frames
}

/// Text with a soft band of light passing over it, as status lines in Claude
/// Code and Codex do. `phase` (0..1) is how far the band has travelled.
pub fn shimmer_text(text: &str, base: Rgb, phase: f32, colored: bool) -> String {
    if !colored {
        return text.to_string();
    }
    const BAND: f32 = 4.0;
    // Start and end the sweep off the ends of the text.
    let length = text.chars().count() as f32;
    let centre = -BAND + (length + 2.0 * BAND) * phase.rem_euclid(1.0);

    let mut out = String::new();
    for (i, ch) in text.chars().enumerate() {
        let distance = (i as f32 - centre).abs();
        let light = if distance < BAND {
            0.5 * (1.0 + (PI * distance / BAND).cos())
        } else {
            0.0
        };
        let (r, g, b) = mix(base, WHITE, light * 0.9);
        out.push_str(&format!("\x1b[38;2;{r};{g};{b}m{ch}"));
    }
    out.push_str("\x1b[0m");
    out
}

/// Whether the trail is on screen, arriving or leaving.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Flight {
    Here,
    /// Flying in; the value runs 0..1.
    Arriving(f32),
    /// Flying out; the value runs 0..1.
    Leaving(f32),
    Gone,
}

/// The living mascot. Give it a mood and call `tick` every frame; it works
/// out the motion, and changes of mood blend instead of jumping.
pub struct Actor {
    mood: Mood,
    /// The colours on screen right now, which chase the mood's palette.
    colors: [[f32; 3]; 4],
    flight: Flight,
    working: bool,
    /// Seconds until the mood's own effect (sparkles, collapse) may start.
    hold: f32,
    /// 0 intact, 1 collapsed. Moves at a steady rate; eased when drawn.
    droop: f32,
    /// Seconds since the sparkles began.
    sparkle: Option<f32>,
    /// Seconds since anything last happened, for the idle shimmer.
    idle: f32,
    /// Seconds alive, for motion that never stops.
    time: f32,
    pub shimmer: bool,
    pub breathing: bool,
    pub clouds: bool,
}

impl Actor {
    /// A mascot that is about to fly in.
    pub fn new(mood: Mood) -> Actor {
        Actor {
            mood,
            colors: mood
                .palette()
                .map(|(r, g, b)| [r as f32, g as f32, b as f32]),
            flight: Flight::Arriving(0.0),
            working: false,
            hold: FLY_IN_SECONDS,
            droop: 0.0,
            sparkle: None,
            idle: 0.0,
            time: 0.0,
            shimmer: true,
            breathing: true,
            clouds: true,
        }
    }

    /// A mascot that is already on screen and at rest.
    pub fn resting(mood: Mood) -> Actor {
        Actor {
            flight: Flight::Here,
            hold: 0.0,
            droop: if mood == Mood::Failure { 1.0 } else { 0.0 },
            ..Actor::new(mood)
        }
    }

    pub fn mood(&self) -> Mood {
        self.mood
    }

    /// True while something is still changing: a fly-in or fly-out, a fade of
    /// colours, a collapse or recovery, or sparkles.
    pub fn is_busy(&self) -> bool {
        let target = if self.mood == Mood::Failure { 1.0 } else { 0.0 };
        let fading = self
            .colors
            .iter()
            .zip(self.mood.palette())
            .any(|(now, (r, g, b))| {
                now.iter()
                    .zip([r, g, b])
                    .any(|(channel, to)| (channel - to as f32).abs() > 2.0)
            });
        self.flight != Flight::Here
            || self.hold > 0.0
            || self.droop != target
            || self.sparkle.is_some()
            || fading
    }

    /// The mascot as a still picture: where it has got to, without motion that
    /// would look wrong frozen (highlights, breathing, clouds, sparkles).
    pub fn still(&self, colored: bool) -> Vec<String> {
        let pose = Pose {
            droop: self.droop * self.droop,
            ..Pose::REST
        };
        render(&self.palette(), pose, None, colored)
    }

    pub fn is_working(&self) -> bool {
        self.working
    }

    /// Changes mood. Colours fade across, a collapsed trail picks itself up
    /// (or an intact one collapses), and success adds sparkles; nothing is
    /// redrawn from scratch.
    pub fn set_mood(&mut self, mood: Mood) {
        if mood == self.mood {
            return;
        }
        self.mood = mood;
        self.idle = 0.0;
        // Let the colours start to turn before the shape reacts.
        self.hold = self.hold.max(0.2);
        self.sparkle = (mood == Mood::Success).then_some(0.0);
    }

    /// While working, light keeps running up the trail.
    pub fn set_working(&mut self, working: bool) {
        self.working = working;
        self.idle = 0.0;
    }

    pub fn fly_in(&mut self) {
        self.flight = Flight::Arriving(0.0);
    }

    pub fn fly_out(&mut self) {
        if self.flight != Flight::Gone {
            self.flight = Flight::Leaving(0.0);
        }
    }

    /// Plays the current mood from the top: fly in, then its own effect.
    pub fn replay(&mut self) {
        self.flight = Flight::Arriving(0.0);
        self.droop = 0.0;
        self.hold = FLY_IN_SECONDS + 0.3;
        self.sparkle = (self.mood == Mood::Success).then_some(0.0);
    }

    /// Advances the animation by `seconds`.
    pub fn tick(&mut self, seconds: f32) {
        self.time += seconds;
        self.idle += seconds;

        // Colours close a fixed share of the gap each moment, so a fade
        // starts briskly and settles gently whatever it started from.
        let share = 1.0 - (-seconds / COLOR_SECONDS).exp();
        for (now, (r, g, b)) in self.colors.iter_mut().zip(self.mood.palette()) {
            for (channel, target) in now.iter_mut().zip([r, g, b]) {
                *channel += (target as f32 - *channel) * share;
            }
        }

        self.flight = match self.flight {
            Flight::Arriving(t) if t + seconds / FLY_IN_SECONDS >= 1.0 => {
                self.idle = 0.0;
                Flight::Here
            }
            Flight::Arriving(t) => Flight::Arriving(t + seconds / FLY_IN_SECONDS),
            Flight::Leaving(t) if t + seconds / FLY_OUT_SECONDS >= 1.0 => Flight::Gone,
            Flight::Leaving(t) => Flight::Leaving(t + seconds / FLY_OUT_SECONDS),
            still => still,
        };

        if self.hold > 0.0 {
            self.hold -= seconds;
            return;
        }
        if self.mood == Mood::Failure {
            self.droop = (self.droop + seconds / FALL_SECONDS).min(1.0);
        } else {
            self.droop = (self.droop - seconds / HEAL_SECONDS).max(0.0);
        }
        self.sparkle = self
            .sparkle
            .map(|since| since + seconds)
            .filter(|since| *since < SPARKLE_SECONDS);
    }

    /// True once a fly-out has finished and nothing is left on screen.
    pub fn is_gone(&self) -> bool {
        self.flight == Flight::Gone
    }

    pub fn palette(&self) -> Palette {
        self.colors
            .map(|[r, g, b]| (r.round() as u8, g.round() as u8, b.round() as u8))
    }

    /// The colour for text beside the mascot, blended like the mascot itself.
    pub fn accent(&self) -> Rgb {
        self.palette()[1]
    }

    pub fn pose(&self) -> Pose {
        let (start, progress, flying_glow) = match self.flight {
            Flight::Here => (0.0, 1.0, None),
            Flight::Arriving(t) => (0.0, ease(t), Some(ease(t))),
            Flight::Leaving(t) => (ease(t), 1.0, Some(ease(t))),
            Flight::Gone => (1.0, 1.0, None),
        };
        let settled = self.flight == Flight::Here;
        let idle_glow = if settled && self.shimmer && !self.working {
            shimmer(self.idle)
        } else {
            None
        };
        Pose {
            start,
            progress,
            glow: flying_glow.or(idle_glow),
            flow: (settled && self.working).then(|| (self.time * 0.8).fract()),
            // Falling speeds up like something dropped; recovering eases back.
            droop: self.droop * self.droop,
            sparkle: self
                .sparkle
                .filter(|_| self.hold <= 0.0)
                .map(|since| since / SPARKLE_SECONDS),
            bob: if self.breathing && settled {
                (self.time * TAU / 4.0).sin()
            } else {
                0.0
            },
        }
    }

    /// The mascot as it looks right now. Every row is `COLS` cells wide.
    pub fn lines(&self, colored: bool) -> Vec<String> {
        let clouds = self.clouds.then_some(self.time);
        render(&self.palette(), self.pose(), clouds, colored)
    }

    /// Spinner frames in the colours on screen right now.
    pub fn spinner_frames(&self, colored: bool) -> Vec<String> {
        spinner_frames_in(&self.palette(), colored)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lit_dots(pose: Pose) -> usize {
        let mut canvas = Canvas::new(COLS, ROWS);
        draw(&mut canvas, pose);
        canvas.dots.iter().filter(|dot| dot.is_some()).count()
    }

    fn run(actor: &mut Actor, seconds: f32) {
        for _ in 0..(seconds / 0.03) as usize {
            actor.tick(0.03);
        }
    }

    #[test]
    fn mascot_grows_as_it_flies_in_and_shrinks_as_it_flies_out() {
        assert_eq!(lit_dots(Pose::flying(0.0)), 0);
        assert!(lit_dots(Pose::flying(0.3)) < lit_dots(Pose::flying(0.6)));
        assert!(lit_dots(Pose::flying(0.6)) < lit_dots(Pose::REST));

        let leaving = |start: f32| Pose {
            start,
            ..Pose::REST
        };
        assert!(lit_dots(leaving(0.5)) < lit_dots(Pose::REST));
        assert_eq!(lit_dots(leaving(1.0)), 0);
    }

    #[test]
    fn a_drooping_mascot_loses_dots_but_not_all_of_them() {
        let whole = lit_dots(Pose::REST);
        let broken = lit_dots(Pose {
            droop: 1.0,
            ..Pose::REST
        });
        assert!(broken < whole);
        assert!(broken > whole / 3);
    }

    #[test]
    fn an_actor_always_draws_the_same_size() {
        for mood in Mood::ALL {
            let mut actor = Actor::new(Mood::Calm);
            actor.set_working(mood == Mood::Waiting);
            for step in 0..300 {
                if step == 90 {
                    actor.set_mood(mood);
                }
                if step == 220 {
                    actor.fly_out();
                }
                actor.tick(0.03);
                let rows = actor.lines(false);
                assert_eq!(rows.len(), ROWS);
                for row in rows {
                    assert_eq!(row.chars().count(), COLS, "{mood:?} at step {step}");
                }
            }
            assert!(actor.is_gone());
        }
    }

    #[test]
    fn a_change_of_mood_blends_instead_of_jumping() {
        let mut actor = Actor::new(Mood::Calm);
        run(&mut actor, 3.0);
        actor.set_mood(Mood::Failure);

        // One frame later the colour has moved, but only a little.
        actor.tick(0.03);
        let (calm, failure) = (Mood::Calm.accent(), Mood::Failure.accent());
        let now = actor.accent();
        assert_ne!(now, calm);
        assert!(
            (now.0 as i32 - calm.0 as i32).abs() < (failure.0 as i32 - calm.0 as i32).abs() / 3
        );
        // And the trail is still whole: it collapses gradually.
        assert_eq!(actor.pose().droop, 0.0);
        assert_eq!(actor.pose().progress, 1.0);

        run(&mut actor, 3.0);
        assert_eq!(actor.accent(), failure);
        assert_eq!(actor.pose().droop, 1.0);

        // Leaving failure, it recovers gradually too.
        actor.set_mood(Mood::Success);
        run(&mut actor, 0.5);
        let droop = actor.pose().droop;
        assert!(droop > 0.0 && droop < 1.0);
        assert!(actor.pose().sparkle.is_some());
        run(&mut actor, 3.0);
        assert_eq!(actor.pose().droop, 0.0);
        assert_eq!(actor.pose().sparkle, None);
    }

    #[test]
    fn working_runs_light_up_the_trail() {
        let mut actor = Actor::new(Mood::Calm);
        run(&mut actor, 3.0);
        assert_eq!(actor.pose().flow, None);
        actor.set_working(true);
        actor.tick(0.03);
        assert!(actor.pose().flow.is_some());
        assert_eq!(actor.pose().glow, None);
    }

    #[test]
    fn shimmer_runs_then_rests() {
        assert!(shimmer(0.5).is_some());
        assert!(shimmer(2.0).is_none());
        assert!(shimmer(3.9).is_some());
    }

    #[test]
    fn shimmer_text_keeps_the_text() {
        assert_eq!(shimmer_text("Compile", (10, 20, 30), 0.4, false), "Compile");
        let lit = shimmer_text("Compile", (10, 20, 30), 0.4, true);
        let plain: String = lit
            .split('\x1b')
            .map(|part| part.split_once('m').map_or(part, |(_, rest)| rest))
            .collect();
        assert_eq!(plain, "Compile");
    }

    #[test]
    fn spinner_frames_have_a_fixed_width() {
        for mood in Mood::ALL {
            let frames = spinner_frames(mood, false);
            assert!(frames.len() > 8);
            for frame in &frames {
                assert_eq!(frame.chars().count(), SPINNER_CELLS);
            }
            assert_eq!(frames.last().map(String::as_str), Some("    "));
        }
    }

    /// Prints some poses, to judge the shapes: `cargo test -- --nocapture shapes`.
    #[test]
    fn shapes() {
        let mut actor = Actor::new(Mood::Calm);
        run(&mut actor, 5.0);
        println!("calm, with clouds");
        for row in actor.lines(false) {
            println!("[{row}]");
        }
        actor.set_mood(Mood::Failure);
        run(&mut actor, 0.9);
        println!("failure, 0.9s after the change");
        for row in actor.lines(false) {
            println!("[{row}]");
        }
        actor.fly_out();
        run(&mut actor, 0.5);
        println!("flying out");
        for row in actor.lines(false) {
            println!("[{row}]");
        }
    }
}
