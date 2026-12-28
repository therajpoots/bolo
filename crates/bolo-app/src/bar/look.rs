//! What the bar looks like when Bolo draws it itself: a dark strip that hangs
//! from the edge of the screen, with a dot, the voice as bars, what will be made
//! of the words, the time, and the words so far. `.bar` in ui/styles/designs.css
//! shows the same in the settings and on other systems.
//!
//! Lengths are in units of the design, which are pixels at 100 %. Edges follow
//! from the distance to them, so the strip is sharp at any scale.

use bolo_platform::pane::Letters;

pub type Colour = [f32; 3];

const fn rgb(red: u8, green: u8, blue: u8) -> Colour {
    [red as f32 / 255.0, green as f32 / 255.0, blue as f32 / 255.0]
}

/// The colours of `.bar` in ui/styles/designs.css.
pub const LIVE: Colour = rgb(0xff, 0xb2, 0x2c);
pub const ALERT: Colour = rgb(0xff, 0x6b, 0x57);
pub const INK: Colour = rgb(0xe9, 0xed, 0xeb);
pub const INK_2: Colour = rgb(0xa4, 0xae, 0xaa);
pub const INK_3: Colour = rgb(0x7d, 0x88, 0x84);
pub const QUIET: Colour = rgb(0x3d, 0x45, 0x42);
pub const DONE: Colour = rgb(0x54, 0xc0, 0xab);
const GROUND: Colour = rgb(0x14, 0x17, 0x16);
const WHITE: Colour = [1.0; 3];

pub const WIDTH: f32 = 380.0;
/// The line with the dot, the voice and the facts.
const LINE: f32 = 38.0;
const PADDING: f32 = 14.0;
const GAP: f32 = 11.0;
const DOT: f32 = 8.0;
const ROUND: f32 = 11.0;
/// Of the voice.
pub const WAVE_HEIGHT: f32 = 22.0;
/// A bar of the voice is this wide.
pub const STROKE: f32 = 2.0;
/// Between the facts, and the least room for the time.
const FACT_GAP: f32 = 9.0;
const TIME_ROOM: f32 = 25.0;
pub const FACTS_SIZE: f32 = 12.0;
pub const WORDS_SIZE: f32 = 13.0;
/// The words reach a little into the line above them.
const WORDS_TOP: f32 = LINE - 3.0;
const WORDS_LINE: f32 = 19.0;
const WORDS_BELOW: f32 = 10.0;
/// Where the words fade out on the left, when there are more than fit.
const FADE: f32 = 26.0;
/// Around a message.
const MESSAGE_ABOVE: f32 = 9.0;
const MESSAGE_BELOW: f32 = 11.0;
/// The widest a message may be.
pub const MESSAGE_ROOM: f32 = WIDTH - 2.0 * PADDING - DOT - GAP;
/// Room around the strip for its shadow.
const SIDE: f32 = 22.0;
const AWAY: f32 = 28.0;
/// The strip goes on behind the edge of the screen. Its corners there are never seen.
const BEHIND: f32 = 40.0;

/// What the strip shows besides the dot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The voice and the facts.
    Line,
    /// The same, and the words so far below them.
    Words,
    /// A message instead of everything else.
    Message,
}

/// One bar of the voice.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stroke {
    /// From the left end of the voice, in units.
    pub x: f32,
    pub height: f32,
    pub colour: Colour,
}

/// What changes from one picture to the next.
pub struct Frame<'a> {
    pub dot: Colour,
    /// Grows with the voice, from 1 up.
    pub dot_size: f32,
    pub strokes: &'a [Stroke],
    pub mode: &'a Letters,
    pub boost: &'a Letters,
    pub time: &'a Letters,
    pub words: &'a Letters,
}

/// The strip in one size, with what does not change from picture to picture.
pub struct Panel {
    /// The whole picture with the shadow, in pixels.
    pub width: usize,
    pub height: usize,
    /// The strip itself, in pixels.
    pub strip_height: usize,
    pub kind: Kind,
    /// Pixels before the strip begins: its shadow on the left, and above it at
    /// the bottom of the screen.
    left: usize,
    top: usize,
    scale: f32,
    base: Vec<u32>,
    pixels: Vec<u32>,
}

impl Panel {
    /// `message` is drawn in once, with the colour of its dot.
    pub fn new(scale: f32, at_bottom: bool, kind: Kind, message: Option<(&Letters, Colour)>) -> Self {
        let pixels = |units: f32| (units * scale).round() as usize;
        let message_height = message.map_or(0.0, |(letters, _)| letters.height as f32 / scale);
        let tall = match kind {
            Kind::Line => LINE,
            Kind::Words => WORDS_TOP + WORDS_LINE + WORDS_BELOW,
            Kind::Message => MESSAGE_ABOVE + message_height.max(WORDS_LINE) + MESSAGE_BELOW,
        };
        let mut panel = Self {
            width: pixels(WIDTH + 2.0 * SIDE),
            height: pixels(tall + AWAY),
            strip_height: pixels(tall),
            kind,
            left: pixels(SIDE),
            top: if at_bottom { pixels(AWAY) } else { 0 },
            scale,
            base: Vec::new(),
            pixels: Vec::new(),
        };
        // The strip and its shadow, in strip units. At the top of the screen it
        // goes on above the picture, at the bottom below it.
        let (strip_top, strip_bottom, shadow_shift) = if at_bottom {
            (0.0, tall + BEHIND, -6.0)
        } else {
            (-BEHIND, tall, 6.0)
        };
        let mut base = Vec::with_capacity(panel.width * panel.height);
        for row in 0..panel.height {
            for column in 0..panel.width {
                let (x, y) = panel.unit(column, row);
                let edge = rounded_box(x, y, (0.0, strip_top, WIDTH, strip_bottom), ROUND);
                let inside = panel.cover(edge);
                // 0 6px 20px -4px in CSS: lower, a little smaller, and soft.
                let shadow = 0.5
                    * between(x, 4.0, WIDTH - 4.0, 10.0)
                    * between(y - shadow_shift, strip_top + 4.0, strip_bottom - 4.0, 10.0);
                let colour = mixed(GROUND, WHITE, 0.15 * line(edge, scale));
                let alpha = inside + shadow * (1.0 - inside);
                base.push(packed(colour.map(|value| value * inside), alpha));
            }
        }
        panel.base = base;
        if let Some((letters, dot)) = message {
            let mut pixels = std::mem::take(&mut panel.base);
            let first_line = MESSAGE_ABOVE + message_height.min(WORDS_LINE) / 2.0;
            panel.paint_dot(&mut pixels, first_line, dot, 1.0);
            let left = panel.column(PADDING + DOT + GAP);
            let top = panel.row(MESSAGE_ABOVE);
            panel.paint_letters(&mut pixels, letters, left, top, INK, None);
            panel.base = pixels;
        }
        panel.pixels = panel.base.clone();
        panel
    }

    /// The middle of a pixel, in units from the left upper corner of the strip.
    fn unit(&self, column: usize, row: usize) -> (f32, f32) {
        (
            (column as f32 + 0.5 - self.left as f32) / self.scale,
            (row as f32 + 0.5 - self.top as f32) / self.scale,
        )
    }

    fn column(&self, x: f32) -> i32 {
        self.left as i32 + (x * self.scale).round() as i32
    }

    fn row(&self, y: f32) -> i32 {
        self.top as i32 + (y * self.scale).round() as i32
    }

    /// How much of a pixel lies inside an edge that is so far away.
    fn cover(&self, distance: f32) -> f32 {
        (0.5 - distance * self.scale).clamp(0.0, 1.0)
    }

    /// From the left end of the strip to the place where the voice ends, so the
    /// voice knows how much room it has. In units.
    pub fn wave_room(&self, mode: &Letters, boost: &Letters, time: &Letters) -> f32 {
        let facts = self
            .facts(mode, boost, time)
            .map_or_else(|| self.column(WIDTH - PADDING), |(left, _)| left);
        let end = facts as f32 / self.scale - GAP - self.left as f32 / self.scale;
        (end - wave_left()).max(0.0)
    }

    /// Where the first of the facts begins, and where each one is drawn: the left
    /// pixel of mode, boost and time. `None` when there are none.
    fn facts(&self, mode: &Letters, boost: &Letters, time: &Letters) -> Option<(i32, [i32; 3])> {
        let gap = (FACT_GAP * self.scale).round() as i32;
        let mut right = self.column(WIDTH - PADDING);
        let mut places = [right; 3];
        let mut first = None;
        // From the right, like `.bar-facts` with `text-align: end` for the time.
        for (index, letters) in [time, boost, mode].into_iter().enumerate() {
            if letters.width == 0 {
                continue;
            }
            if first.is_some() {
                right -= gap;
            }
            let room = if index == 0 {
                letters.width.max((TIME_ROOM * self.scale).round() as usize)
            } else {
                letters.width
            };
            places[2 - index] = right - letters.width as i32;
            right -= room as i32;
            first = Some(right);
        }
        first.map(|first| (first, places))
    }

    /// The picture, pixel by pixel as `Pane` takes it.
    pub fn draw(&mut self, frame: &Frame<'_>) -> &[u32] {
        let mut pixels = std::mem::take(&mut self.pixels);
        pixels.copy_from_slice(&self.base);
        if self.kind != Kind::Message {
            self.paint_dot(&mut pixels, LINE / 2.0, frame.dot, frame.dot_size);
            let facts = self.facts(frame.mode, frame.boost, frame.time);
            let fact_row = |letters: &Letters| self.row(LINE / 2.0) - letters.height as i32 / 2;
            if let Some((_, places)) = facts {
                for ((letters, colour), left) in
                    [(frame.mode, INK_2), (frame.boost, INK_2), (frame.time, INK)]
                        .into_iter()
                        .zip(places)
                {
                    self.paint_letters(&mut pixels, letters, left, fact_row(letters), colour, None);
                }
            }
            let clip = (
                self.column(wave_left()),
                self.column(wave_left() + self.wave_room(frame.mode, frame.boost, frame.time)),
            );
            for stroke in frame.strokes {
                self.paint_stroke(&mut pixels, stroke, clip);
            }
            if self.kind == Kind::Words && frame.words.width > 0 {
                let right = self.column(WIDTH - PADDING);
                let start = self.column(PADDING);
                let top = self.row(WORDS_TOP + WORDS_LINE / 2.0) - frame.words.height as i32 / 2;
                let left = (right - frame.words.width as i32).min(start);
                // The newest words stay in view; the oldest fade out.
                let fade = (left < start).then(|| (start, (FADE * self.scale).round() as i32));
                self.paint_letters(&mut pixels, frame.words, left, top, INK, fade);
            }
        }
        self.pixels = pixels;
        &self.pixels
    }

    /// A round dot left of everything, its middle at `middle` units from the top.
    fn paint_dot(&self, pixels: &mut [u32], middle: f32, colour: Colour, size: f32) {
        let radius = DOT / 2.0 * size;
        let centre = (PADDING + DOT / 2.0, middle);
        let reach = radius + 1.0;
        for row in self.span_rows(centre.1 - reach, centre.1 + reach) {
            for column in self.span_columns(centre.0 - reach, centre.0 + reach) {
                let (x, y) = self.unit(column, row);
                let distance = (x - centre.0).hypot(y - centre.1) - radius;
                blend(
                    &mut pixels[row * self.width + column],
                    colour,
                    self.cover(distance),
                );
            }
        }
    }

    /// A bar of the voice with its edges on whole pixels, like `bar` in ui/scripts/wave.js.
    fn paint_stroke(&self, pixels: &mut [u32], stroke: &Stroke, clip: (i32, i32)) {
        let wide = (STROKE * self.scale).round().max(1.0);
        let tall = (stroke.height * self.scale).round().max(wide);
        let left = self.column(wave_left() + stroke.x) as f32;
        let room = WAVE_HEIGHT * self.scale;
        let top = self.row(LINE / 2.0) as f32 - room / 2.0 + ((room - tall) / 2.0).round();
        let round = wide / 2.0;
        let columns = (left.max(clip.0 as f32) as i32)..((left + wide).min(clip.1 as f32) as i32);
        for row in (top as i32)..((top + tall).ceil() as i32) {
            for column in columns.clone() {
                let (Ok(row), Ok(column)) = (usize::try_from(row), usize::try_from(column)) else {
                    continue;
                };
                if row >= self.height || column >= self.width {
                    continue;
                }
                let x = column as f32 + 0.5;
                let y = row as f32 + 0.5;
                let distance = rounded_box(x, y, (left, top, left + wide, top + tall), round);
                let cover = (0.5 - distance).clamp(0.0, 1.0);
                blend(&mut pixels[row * self.width + column], stroke.colour, cover);
            }
        }
    }

    /// Letters with their left upper corner at a pixel. `fade` is the column
    /// where they end on the left and how many pixels before it they fade out.
    fn paint_letters(
        &self,
        pixels: &mut [u32],
        letters: &Letters,
        left: i32,
        top: i32,
        colour: Colour,
        fade: Option<(i32, i32)>,
    ) {
        for row in 0..letters.height {
            let Ok(y) = usize::try_from(top + row as i32) else {
                continue;
            };
            if y >= self.height {
                break;
            }
            for column in 0..letters.width {
                let cover = letters.cover[row * letters.width + column];
                if cover == 0 {
                    continue;
                }
                let x = left + column as i32;
                let mut share = f32::from(cover) / 255.0;
                if let Some((start, length)) = fade {
                    if x < start {
                        continue;
                    }
                    share *= ((x - start) as f32 / length.max(1) as f32).min(1.0);
                }
                let Ok(x) = usize::try_from(x) else {
                    continue;
                };
                if x < self.width {
                    blend(&mut pixels[y * self.width + x], colour, share);
                }
            }
        }
    }

    fn span_rows(&self, from: f32, to: f32) -> std::ops::Range<usize> {
        let pixel = |units: f32| (self.top as f32 + units * self.scale).clamp(0.0, self.height as f32);
        pixel(from) as usize..pixel(to).ceil() as usize
    }

    fn span_columns(&self, from: f32, to: f32) -> std::ops::Range<usize> {
        let pixel = |units: f32| (self.left as f32 + units * self.scale).clamp(0.0, self.width as f32);
        pixel(from) as usize..pixel(to).ceil() as usize
    }
}

/// Where the voice begins, in units from the left end of the strip.
fn wave_left() -> f32 {
    PADDING + DOT + GAP
}

/// Distance to the edge of a box with round corners; negative inside.
fn rounded_box(x: f32, y: f32, (left, top, right, bottom): (f32, f32, f32, f32), round: f32) -> f32 {
    let round = round.min((right - left) / 2.0).min((bottom - top) / 2.0);
    let across = (x - (left + right) / 2.0).abs() - ((right - left) / 2.0 - round);
    let down = (y - (top + bottom) / 2.0).abs() - ((bottom - top) / 2.0 - round);
    across.max(0.0).hypot(down.max(0.0)) + across.max(down).min(0.0) - round
}

/// A blurred edge: 1 far inside, a half on it, 0 far outside.
fn soft(distance: f32, blur: f32) -> f32 {
    1.0 / (1.0 + (1.7 * distance / blur).exp())
}

/// The same for a stripe between two edges.
fn between(place: f32, from: f32, to: f32, blur: f32) -> f32 {
    soft(from - place, blur) - soft(to - place, blur)
}

/// A line of one unit just inside the edge.
fn line(edge: f32, scale: f32) -> f32 {
    let depth = -edge * scale;
    let width = scale.max(1.0);
    (depth + 0.5).clamp(0.0, 1.0) * (width - depth + 0.5).clamp(0.0, 1.0)
}

fn mixed(from: Colour, to: Colour, share: f32) -> Colour {
    std::array::from_fn(|i| from[i] + (to[i] - from[i]) * share)
}

/// Opacity, red, green and blue from the highest byte down; the colour is
/// already multiplied by the opacity.
fn packed(colour: Colour, cover: f32) -> u32 {
    let byte = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u32;
    let cover = byte(cover);
    let [red, green, blue] = colour.map(|value| byte(value).min(cover));
    cover << 24 | red << 16 | green << 8 | blue
}

/// Paint `colour` over a pixel of the strip, by `share`.
fn blend(pixel: &mut u32, colour: Colour, share: f32) {
    if share <= 0.0 {
        return;
    }
    let share = share.min(1.0);
    let cover = *pixel >> 24;
    let channel = |shift: u32, value: f32| {
        let before = ((*pixel >> shift) & 255) as f32;
        let wanted = value * cover as f32;
        ((before + (wanted - before) * share).round() as u32).min(cover)
    };
    *pixel = cover << 24 | channel(16, colour[0]) << 16 | channel(8, colour[1]) << 8 | channel(0, colour[2]);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn letters(width: usize, height: usize) -> Letters {
        Letters {
            width,
            height,
            cover: vec![255; width * height],
        }
    }

    fn pixel(panel: &Panel, pixels: &[u32], x: f32, y: f32) -> [u32; 4] {
        let column = panel.column(x) as usize;
        let row = panel.row(y) as usize;
        let pixel = pixels[row * panel.width + column];
        [pixel >> 24, pixel >> 16 & 255, pixel >> 8 & 255, pixel & 255]
    }

    fn frame<'a>(strokes: &'a [Stroke], facts: &'a Letters, empty: &'a Letters) -> Frame<'a> {
        Frame {
            dot: LIVE,
            dot_size: 1.0,
            strokes,
            mode: facts,
            boost: empty,
            time: facts,
            words: empty,
        }
    }

    #[test]
    fn the_strip_hangs_from_the_edge_and_its_shadow_is_seen() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let mut panel = Panel::new(scale, false, Kind::Line, None);
            let empty = Letters::default();
            let pixels = panel.draw(&frame(&[], &empty, &empty)).to_vec();
            assert_eq!(pixels.len(), panel.width * panel.height);
            assert_eq!(panel.width, ((WIDTH + 2.0 * SIDE) * scale).round() as usize);
            // Flush with the screen: the first row is the strip, without a gap.
            assert_eq!(pixel(&panel, &pixels, WIDTH / 2.0, 0.0)[0], 255);
            // The far corners are round.
            assert!(pixel(&panel, &pixels, 0.5, LINE - 0.5)[0] < 250);
            // Below it there is a shadow, which fades out.
            let under = pixel(&panel, &pixels, WIDTH / 2.0, LINE + 6.0)[0];
            assert!((40..200).contains(&under), "{under}");
            assert_eq!(pixels[(panel.height - 1) * panel.width] >> 24, 0, "corner");
        }
    }

    #[test]
    fn at_the_bottom_it_stands_on_the_edge() {
        let mut panel = Panel::new(1.25, true, Kind::Line, None);
        let empty = Letters::default();
        let pixels = panel.draw(&frame(&[], &empty, &empty)).to_vec();
        let last_row = (panel.height - 1) * panel.width + panel.width / 2;
        assert_eq!(pixels[last_row] >> 24, 255, "flush with the bottom");
        assert_eq!(pixels[0] >> 24, 0, "nothing in the corner above");
        assert_eq!(panel.top + panel.strip_height, panel.height);
    }

    #[test]
    fn the_voice_fits_between_the_dot_and_the_facts() {
        let mut panel = Panel::new(1.25, false, Kind::Line, None);
        let facts = letters(40, 14);
        let empty = Letters::default();
        let room = panel.wave_room(&facts, &empty, &facts);
        assert!(room > 200.0 && room < WIDTH - wave_left(), "{room}");
        // A stroke beyond the room is cut off, one inside it is drawn.
        let inside = Stroke {
            x: 10.0,
            height: WAVE_HEIGHT,
            colour: LIVE,
        };
        let outside = Stroke {
            x: room + 30.0,
            ..inside
        };
        let before = panel.draw(&frame(&[], &facts, &empty)).to_vec();
        let after = panel.draw(&frame(&[inside, outside], &facts, &empty)).to_vec();
        let [_, red, green, _] = pixel(&panel, &after, wave_left() + 11.0, LINE / 2.0);
        assert!(red > 200 && green > 140, "marigold: {red} {green}");
        assert_eq!(
            pixel(&panel, &before, wave_left() + room + 31.0, 4.0),
            pixel(&panel, &after, wave_left() + room + 31.0, 4.0)
        );
    }

    #[test]
    fn a_message_makes_the_strip_taller_and_is_drawn_once() {
        let one = Panel::new(1.25, false, Kind::Message, Some((&letters(200, 22), ALERT)));
        let two = Panel::new(1.25, false, Kind::Message, Some((&letters(300, 44), ALERT)));
        assert!(two.strip_height > one.strip_height + 15);
        let mut panel = two;
        let empty = Letters::default();
        let pixels = panel.draw(&frame(&[], &empty, &empty)).to_vec();
        let [_, red, green, blue] = pixel(
            &panel,
            &pixels,
            PADDING + DOT / 2.0,
            MESSAGE_ABOVE + WORDS_LINE / 2.0,
        );
        assert!(
            red > 200 && green < 140 && blue < 120,
            "the dot is red: {red} {green} {blue}"
        );
        let [_, red, ..] = pixel(&panel, &pixels, wave_left() + 20.0, MESSAGE_ABOVE + 12.0);
        assert!(red > 200, "white letters: {red}");
    }

    #[test]
    fn the_newest_words_stay_in_view() {
        let mut panel = Panel::new(1.0, false, Kind::Words, None);
        let words = letters(900, 18);
        let empty = Letters::default();
        let frame = Frame {
            words: &words,
            ..frame(&[], &empty, &empty)
        };
        let pixels = panel.draw(&frame).to_vec();
        let row = WORDS_TOP + WORDS_LINE / 2.0;
        assert!(pixel(&panel, &pixels, WIDTH - PADDING - 2.0, row)[1] > 200);
        assert!(pixel(&panel, &pixels, PADDING + 1.0, row)[1] < 60, "faded out");
        assert!(
            pixel(&panel, &pixels, 4.0, row)[1] < 40,
            "nothing beyond the padding"
        );
    }
}
