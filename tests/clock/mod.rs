use replicant_engine::clock::{ActiveTime, Clock, TestClock};
use std::time::Duration;

#[test]
fn pauses_freeze_active_time_and_updates_are_idempotent() {
    let clock = TestClock::default();
    let mut time = ActiveTime::new(&clock);
    clock.advance(Duration::from_secs(4 * 3600));
    time.pause(&clock);
    time.pause(&clock);
    clock.advance(Duration::from_secs(2 * 3600));
    assert_eq!(time.update(&clock).as_secs(), 4 * 3600);
    time.resume(&clock);
    time.resume(&clock);
    clock.advance(Duration::from_secs(4 * 3600));
    assert_eq!(clock.now().as_secs(), 10 * 3600);
    assert_eq!(time.update(&clock).as_secs(), 8 * 3600);
    assert_eq!(time.update(&clock).as_secs(), 8 * 3600);
}

#[test]
fn backward_clock_does_not_repeat_elapsed_time() {
    struct Fixed(Duration);
    impl Clock for Fixed {
        fn now(&self) -> Duration {
            self.0
        }
    }
    let mut time = ActiveTime::new(&Fixed(Duration::from_secs(10)));
    assert_eq!(time.update(&Fixed(Duration::from_secs(20))).as_secs(), 10);
    assert_eq!(time.update(&Fixed(Duration::from_secs(5))).as_secs(), 10);
    assert_eq!(time.update(&Fixed(Duration::from_secs(21))).as_secs(), 11);
}
