use super::Layout;
use super::card::{self, Card};
use super::dial::{Dial, View};
use super::dice::{self, Roll};
use super::view::{Frame, Palette, Reel, clean_label, clip, place};

/// How long settled dice stay visible before the instrument they enable.
const DICE_HOLD: f64 = 0.8;

pub struct Strip {
    pub key: u8,
    pub title: &'static str,
    pub labels: Vec<String>,
    pub selected: usize,
    pub follows: Option<usize>,
    pub held: bool,
}

#[derive(Default)]
pub struct Exhibit {
    pub strips: Vec<Strip>,
    pub dial: Option<Dial>,
    pub card: Option<Card>,
    /// Dice settle first; a wheel or card that depends on them follows.
    pub dice: Option<Roll>,
}

pub struct Scene {
    reels: Vec<Reel>,
    dial: Option<View>,
    card: Option<card::View>,
    dice: Option<dice::View>,
    observing: bool,
}

impl Scene {
    pub fn new(exhibit: Exhibit) -> Self {
        let mut reels: Vec<Reel> = Vec::with_capacity(exhibit.strips.len());
        for (index, strip) in exhibit.strips.into_iter().enumerate() {
            let opens_after = strip.follows.map(|prior| reels[prior].motion.stop());
            reels.push(Reel::new(strip, index, opens_after));
        }
        let dice = exhibit.dice.map(|roll| dice::View::new(roll, 0.0));
        let delay = reels
            .iter()
            .map(|reel| reel.motion.stop())
            // The next instrument starts when the settled dice give way to it,
            // so it never turns unseen.
            .chain(dice.as_ref().map(|dice| dice.stop() + DICE_HOLD))
            .fold(0.0, f64::max);
        let dial = exhibit.dial.map(|dial| View::new(dial, delay));
        let card = exhibit.card.map(|card| card::View::new(card, delay));
        Self {
            reels,
            dial,
            card,
            dice,
            observing: false,
        }
    }

    /// Present an outcome that was already committed elsewhere.
    pub fn observed(exhibit: Exhibit) -> Self {
        Self {
            observing: true,
            ..Self::new(exhibit)
        }
    }

    pub fn stop(&self) -> f64 {
        if let Some(card) = &self.card {
            return card.stop();
        }
        if self.dial.is_none()
            && let Some(dice) = &self.dice
        {
            return dice.stop();
        }
        self.dial.as_ref().map_or_else(
            || {
                self.reels
                    .iter()
                    .map(|reel| reel.motion.stop())
                    .fold(0.0, f64::max)
            },
            View::stop,
        )
    }

    pub fn selects(&self, key: u8) -> bool {
        self.reels.iter().any(|reel| reel.key == key)
            || self.dial.as_ref().and_then(|dial| dial.key()) == Some(key)
    }

    pub fn len(&self) -> usize {
        self.reels.len()
            + usize::from(self.dial.is_some())
            + usize::from(self.card.is_some())
            + usize::from(self.dice.is_some())
    }

    pub fn frame(
        &self,
        size: (u16, u16),
        elapsed: Option<f64>,
        title: &str,
        layout: Layout,
        palette: Palette,
    ) -> Frame {
        if let Some(dice) = &self.dice
            && self.reels.is_empty()
            && (self.dial.is_none() && self.card.is_none()
                || elapsed.is_none_or(|time| time < dice.stop() + DICE_HOLD))
        {
            return dice.frame(size, elapsed, palette, self.observing);
        }
        if let Some(card) = &self.card
            && (self.reels.is_empty() || elapsed.is_some_and(|time| time >= card.delay()))
        {
            return card.frame(size, elapsed, palette, self.observing);
        }
        if let Some(dial) = &self.dial
            && (self.reels.is_empty() || elapsed.is_some_and(|time| time >= dial.delay()))
        {
            return dial.frame(size, elapsed, palette, self.observing);
        }
        super::view::frame(
            size,
            &self.reels,
            elapsed,
            title,
            layout,
            palette,
            self.observing,
        )
    }

    pub fn review(
        &self,
        size: (u16, u16),
        attempt: u8,
        limit: u8,
        scroll: usize,
        notice: &str,
        palette: Palette,
    ) -> Frame {
        let width = usize::from(size.0.saturating_sub(1)).min(53);
        let mut choices = self
            .reels
            .iter()
            .map(|r| format_choice(Some(r.key), r.title, r.selected_label(), r.held))
            .collect::<Vec<_>>();
        if let Some(dial) = &self.dial {
            choices.push(format_choice(
                dial.key(),
                dial.title(),
                dial.selected_label(),
                dial.held(),
            ));
        }
        if let Some(card) = &self.card {
            choices.push(format_choice(None, "DECK", card.selected_label(), false));
        }
        if let Some(dice) = &self.dice {
            choices.push(format_choice(None, "DICE", &dice.selected_label(), false));
        }
        let visible = usize::from(size.1)
            .saturating_sub(4)
            .max(1)
            .min(choices.len());
        let start = scroll.min(choices.len().saturating_sub(visible));
        let past_limit = attempt == limit;
        let heading = format!("RDD / PROPOSAL  {attempt}/{limit}");
        let note = if notice.is_empty() {
            if past_limit {
                "Draw limit reached"
            } else if visible < choices.len() {
                "Up/Down  Review choices"
            } else {
                ""
            }
        } else {
            notice
        };
        let hints = if width >= 45 {
            "A Accept  R Redraw  P Replay  B Bypass"
        } else if width >= 24 {
            "A Accept  R/P/B  Esc"
        } else {
            "A Accept"
        };
        if size.1 <= 1 {
            return place(size, width, vec![clip(hints, width)]);
        }
        let mut lines = Vec::new();
        if size.1 >= 3 {
            lines.push(palette.bold(&clip(&heading, width)));
        }
        lines.extend(
            choices
                .into_iter()
                .skip(start)
                .take(visible)
                .map(|line| clip(&line, width)),
        );
        lines.push(palette.dim(&clip(hints, width)));
        if size.1 >= 4 && !note.is_empty() {
            lines.push(palette.dim(&clip(note, width)));
        }
        if size.1 >= 5 && (0..4).any(|key| self.selects(key)) {
            lines.push(palette.dim(&clip("Number Hold  * Held  Esc Cancel", width)));
        }
        place(size, width, lines)
    }
}

fn format_choice(key: Option<u8>, title: &str, label: &str, held: bool) -> String {
    let number = key.map_or(String::from(" "), |key| (key + 1).to_string());
    let mark = if held { '*' } else { ' ' };
    format!("{number} {title:8} {mark} {}", clean_label(label))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::view::Palette;

    #[test]
    fn a_following_wheel_starts_turning_when_it_first_appears() {
        let scene = Scene::new(Exhibit {
            dice: Some(Roll {
                title: "RECOVERY",
                faces: 100,
                values: vec![12],
                threshold: Some(40),
                probability: None,
                next: None,
            }),
            dial: Some(Dial {
                title: "RECOVERY",
                key: None,
                held: false,
                labels: vec!["A".into(), "B".into(), "C".into()],
                weights: vec![1, 1, 1],
                selected: 2,
            }),
            ..Exhibit::default()
        });
        let dice = scene.dice.as_ref().unwrap();
        let dial = scene.dial.as_ref().unwrap();
        let handoff = dice.stop() + DICE_HOLD;
        assert_eq!(dial.delay(), handoff);
        let palette = Palette::plain();
        let frame = |time: f64| {
            scene
                .frame((80, 24), Some(time), "", Layout::Auto, palette)
                .lines
                .join("\n")
        };
        assert!(frame(handoff - 0.01).contains("12 ≤ 40 · activates"));
        assert!(frame(handoff + 0.01).contains('▼'));
        assert_eq!(scene.stop(), dial.stop());
    }
}
