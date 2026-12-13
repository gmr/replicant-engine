//! Injected clocks and active-time accounting. Persistence belongs to M1.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub trait Clock {
    fn now(&self) -> Duration;
}

pub struct MonotonicClock(Instant);

impl Default for MonotonicClock {
    fn default() -> Self {
        Self(Instant::now())
    }
}

impl Clock for MonotonicClock {
    fn now(&self) -> Duration {
        self.0.elapsed()
    }
}

#[derive(Clone, Default)]
pub struct TestClock(Arc<Mutex<Duration>>);

impl TestClock {
    pub fn advance(&self, elapsed: Duration) {
        let mut now = self.0.lock().expect("test clock poisoned");
        *now = now.checked_add(elapsed).expect("test clock overflow");
    }
}

impl Clock for TestClock {
    fn now(&self) -> Duration {
        *self.0.lock().expect("test clock poisoned")
    }
}

pub struct ActiveTime {
    last: Duration,
    elapsed: Duration,
    paused: bool,
}

impl ActiveTime {
    pub fn new(clock: &impl Clock) -> Self {
        Self {
            last: clock.now(),
            elapsed: Duration::ZERO,
            paused: false,
        }
    }

    pub fn update(&mut self, clock: &impl Clock) -> Duration {
        let now = clock.now().max(self.last);
        if !self.paused {
            self.elapsed += now - self.last;
        }
        self.last = now;
        self.elapsed
    }

    pub fn pause(&mut self, clock: &impl Clock) {
        self.update(clock);
        self.paused = true;
    }
    pub fn resume(&mut self, clock: &impl Clock) {
        self.update(clock);
        self.paused = false;
    }
}
