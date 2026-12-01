use crate::sample::Reel;

const PROFILE: [(f64, f64, usize); 3] = [(0.00, 0.88, 7), (0.06, 1.20, 10), (0.11, 1.54, 13)];

pub struct Motion {
    start: usize,
    target: usize,
    delay: f64,
    stop: f64,
}

impl Motion {
    pub fn new(reel: &Reel, index: usize) -> Self {
        let (delay, stop, travel) = PROFILE[index];
        // Choose a visible starting stop independent of the sample's destination.
        let start = index % reel.labels.len();
        let first = start + travel;
        let remaining =
            (reel.target + reel.labels.len() - first % reel.labels.len()) % reel.labels.len();
        Self {
            start,
            target: first + remaining,
            delay,
            stop,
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

    pub fn stopped(&self, elapsed: f64) -> bool {
        elapsed >= self.stop
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sample::Draw;

    #[test]
    fn motion_advances_and_latches_in_order_at_every_target() {
        for seed in 0..64 {
            for (i, reel) in Draw::sample(seed).reels().iter().enumerate() {
                let motion = Motion::new(reel, i);
                let mut last = motion.position(0.0);
                for time in 1..200 {
                    let next = motion.position(time as f64 * 0.01);
                    assert!(next >= last);
                    last = next;
                }
                assert!(!motion.stopped(motion.stop - 0.001));
                assert!(motion.stopped(motion.stop));
                assert_eq!(last as usize % reel.labels.len(), reel.target);
            }
        }
        assert!(PROFILE.windows(2).all(|pair| pair[0].1 < pair[1].1));
    }
}
