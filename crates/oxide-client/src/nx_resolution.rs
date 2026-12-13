//! Opt-in Switch adaptive resolution. No network or physics changes.
#[derive(Default)]
pub(crate) struct Governor {
    seconds: f64,
    frames: u32,
    wait_ms: f64,
    good_windows: u8,
}

impl Governor {
    pub(crate) fn reset(&mut self) {
        *self = Self::default();
    }

    pub(crate) fn observe(&mut self, seconds: f64, wait_ms: f64, scale: u8, target: u16) -> Option<u8> {
        // Ignore suspension, debugger pauses, and very long one-off stalls.
        if !seconds.is_finite() || seconds <= 0. || seconds > 0.5 || !wait_ms.is_finite() || target == 0 {
            self.reset();
            return None;
        }
        self.seconds += seconds;
        self.frames += 1;
        self.wait_ms += wait_ms.max(0.);
        if self.seconds < 2.0 {
            return None;
        }
        let mean = self.seconds * 1000. / f64::from(self.frames);
        let wait = self.wait_ms / f64::from(self.frames);
        let budget = 1000. / f64::from(target);
        self.seconds = 0.;
        self.frames = 0;
        self.wait_ms = 0.;
        // Surface/present waits are only a proxy for GPU pressure, not GPU timestamps.
        if mean > budget * 1.15 && wait >= 3.0 {
            self.good_windows = 0;
            return match scale { 100 => Some(85), 85 => Some(70), 70 => Some(55), _ => None };
        }
        if mean <= budget * 1.05 && wait < 3.0 {
            self.good_windows = self.good_windows.saturating_add(1);
            if self.good_windows >= 3 {
                self.good_windows = 0;
                return match scale { 55 => Some(70), 70 => Some(85), 85 => Some(100), _ => None };
            }
        } else {
            self.good_windows = 0;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reduces_after_sustained_waits() {
        let mut g = Governor::default();
        let mut scale = 100;
        for _ in 0..61 {
            if let Some(s) = g.observe(0.034, 17., scale, 60) { scale = s; }
        }
        assert_eq!(scale, 85);
    }
    #[test]
    fn does_not_reduce_for_cpu_only_load() {
        let mut g = Governor::default();
        for _ in 0..120 { assert_eq!(g.observe(0.034, 0.2, 85, 60), None); }
    }
    #[test]
    fn recovers_slowly() {
        let mut g = Governor::default();
        let mut scale = 55;
        for _ in 0..300 { assert_eq!(g.observe(0.016, 0.5, scale, 60), None); }
        for _ in 0..100 {
            if let Some(s) = g.observe(0.016, 0.5, scale, 60) { scale = s; }
        }
        assert_eq!(scale, 70);
    }
    #[test]
    fn respects_30_fps_cap() {
        let mut g = Governor::default();
        for _ in 0..120 { assert_eq!(g.observe(0.0333, 10., 85, 30), None); }
    }
}
