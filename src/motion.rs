pub struct Motion {
    start: usize,
    target: usize,
    delay: f64,
    stop: f64,
}

impl Motion {
    pub fn new(count: usize, selected: usize, index: usize, opens_after: Option<f64>) -> Self {
        let delay = opens_after.unwrap_or(index as f64 * 0.05);
        let stop = 0.88 + index as f64 * 0.36;
        let travel = if opens_after.is_some() {
            3
        } else {
            7 + index * 3
        };
        // Choose a visible starting stop independent of the sample's destination.
        let start = index % count;
        let first = start + travel;
        let remaining = (selected + count - first % count) % count;
        Self {
            start,
            target: first + remaining,
            delay,
            stop,
        }
    }

    pub fn fixed(selected: usize) -> Self {
        Self {
            start: selected,
            target: selected,
            delay: 0.0,
            stop: 0.0,
        }
    }

    pub fn position(&self, elapsed: f64) -> f64 {
        if self.stopped(elapsed) {
            return self.target as f64;
        }
        let time = ((elapsed - self.delay) / (self.stop - self.delay)).clamp(0.0, 1.0);
        // Integrate a trapezoidal speed profile. A longer braking segment makes
        // individual stops legible as the reel approaches the selection line.
        let acceleration = 0.20;
        let brake = 0.52;
        let distance = if time < acceleration {
            time * time / (2.0 * acceleration)
        } else if time < brake {
            time - acceleration / 2.0
        } else {
            let remaining = 1.0 - time;
            (1.0 + brake - acceleration) / 2.0 - remaining * remaining / (2.0 * (1.0 - brake))
        };
        let total = (1.0 + brake - acceleration) / 2.0;
        self.start as f64 + (self.target - self.start) as f64 * distance / total
    }

    pub fn stop(&self) -> f64 {
        self.stop
    }

    pub fn stopped(&self, elapsed: f64) -> bool {
        elapsed >= self.stop
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn motion_advances_and_latches_for_every_reel() {
        let mut prior = None;
        for index in 0..5 {
            for selected in 0..13 {
                let motion = Motion::new(13, selected, index, prior);
                let mut last = motion.position(0.0);
                for tick in 1..300 {
                    let position = motion.position(tick as f64 * 0.01);
                    assert!(position >= last);
                    last = position;
                }
                assert!(!motion.stopped(motion.stop() - 0.001));
                assert_eq!(last as usize % 13, selected);
                assert!(motion.stop() > prior.unwrap_or(0.0));
            }
            prior = Some(Motion::new(2, 1, index, prior).stop());
        }
    }
}
