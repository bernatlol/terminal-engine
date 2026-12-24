//! Where the sound is, from the count of what the mixer has taken.
//!
//! A sound card asks for samples in pieces and well before they are heard, so the count goes in
//! jumps. The clock stays one jump behind it and moves evenly through that jump, which is close to
//! what is being heard and never goes back.

use std::time::Duration;

/// Longest jump that is smoothed over, in seconds.
const LONGEST: f64 = 0.2;

#[derive(Debug, Default)]
pub(crate) struct Clock {
    seen: u64,
    jump: u64,
    at: Duration,
    out: f64,
}

impl Clock {
    /// The frame being heard at `now`, when `taken` frames of `rate` per second have been taken.
    pub(crate) fn frames(&mut self, taken: u64, now: Duration, rate: u32) -> f64 {
        if taken != self.seen {
            let most = (f64::from(rate) * LONGEST) as u64;
            self.jump = taken.saturating_sub(self.seen).min(most);
            self.seen = taken;
            self.at = now;
        }
        let moved = now.saturating_sub(self.at).as_secs_f64() * f64::from(rate);
        let heard = (self.seen - self.jump) as f64 + moved.min(self.jump as f64);
        self.out = self.out.max(heard);
        self.out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_clock_moves_evenly_between_the_jumps_of_a_sound_card() {
        let ms = Duration::from_millis;
        let mut clock = Clock::default();
        assert_eq!(clock.frames(0, ms(0), 1000), 0.0);
        // 100 frames are taken at once: they are heard over the next 100 ms.
        assert_eq!(clock.frames(100, ms(10), 1000), 0.0);
        assert_eq!(clock.frames(100, ms(60), 1000), 50.0);
        assert_eq!(clock.frames(100, ms(500), 1000), 100.0);
        assert_eq!(clock.frames(200, ms(510), 1000), 100.0);
        assert_eq!(clock.frames(200, ms(540), 1000), 130.0);
        // A huge first piece does not leave the clock far behind.
        let mut clock = Clock::default();
        assert_eq!(clock.frames(1000, ms(0), 1000), 800.0);
    }
}
