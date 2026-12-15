use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use devpulse_core::{Clock, Scheduler};
use uuid::Uuid;

const TARGET: Uuid = Uuid::from_u128(83);

#[derive(Default, Clone)]
struct FakeClock(Arc<Mutex<Duration>>);

impl FakeClock {
    fn advance(&self, by: Duration) {
        *self.0.lock().unwrap() += by;
    }
}

impl Clock for FakeClock {
    fn now(&self) -> Duration {
        *self.0.lock().unwrap()
    }
}

fn secs(secs: u64) -> Duration {
    Duration::from_secs(secs)
}

#[test]
fn immediate_targets_run_once_on_admission_then_keep_cadence_and_backoff() {
    let clock = FakeClock::default();
    let mut scheduler = Scheduler::new(clock.clone());
    scheduler.sync_targets_immediate([(TARGET, secs(300))]);
    let first = scheduler.due_tasks().pop().unwrap();
    assert_eq!(first.target_id(), TARGET);
    assert!(scheduler.finish(first, true));
    clock.advance(secs(299));
    scheduler.sync_targets_immediate([(TARGET, secs(300))]);
    assert!(scheduler.due_tasks().is_empty());
    clock.advance(secs(1));
    let failed = scheduler.due_tasks().pop().unwrap();
    assert!(scheduler.finish(failed, false));
    clock.advance(secs(599));
    scheduler.sync_targets_immediate([(TARGET, secs(300))]);
    assert!(scheduler.due_tasks().is_empty());
    clock.advance(secs(151));
    assert_eq!(scheduler.due_tasks().len(), 1);
}

#[test]
fn leases_only_due_work_and_restarts_cadence_from_success() {
    let clock = FakeClock::default();
    let mut scheduler = Scheduler::new(clock.clone());
    scheduler.sync_targets([(TARGET, secs(10))]);

    clock.advance(secs(9));
    assert!(scheduler.due_tasks().is_empty());
    clock.advance(secs(1));
    let task = scheduler.due_tasks().pop().unwrap();
    assert_eq!(task.target_id(), TARGET);

    clock.advance(secs(25));
    assert!(scheduler.due_tasks().is_empty());
    assert!(scheduler.finish(task, true));
    clock.advance(secs(9));
    assert!(scheduler.due_tasks().is_empty());
    clock.advance(secs(1));

    assert_eq!(scheduler.due_tasks().len(), 1);
    assert!(!scheduler.finish(task, true));
}

#[test]
fn failures_back_off_with_deterministic_bounded_jitter_until_success() {
    let clock = FakeClock::default();
    let mut scheduler = Scheduler::new(clock.clone());
    scheduler.sync_targets([(TARGET, secs(100))]);
    clock.advance(secs(100));

    let first = scheduler.due_tasks().pop().unwrap();
    assert!(scheduler.finish(first, false));
    clock.advance(secs(199));
    assert!(scheduler.due_tasks().is_empty());
    clock.advance(secs(51));

    let second = scheduler.due_tasks().pop().unwrap();
    assert!(scheduler.finish(second, false));
    clock.advance(secs(399));
    assert!(scheduler.due_tasks().is_empty());
    clock.advance(secs(101));

    for (earliest, latest) in [
        (800, 1_000),
        (1_600, 2_000),
        (3_200, 3_600),
        (3_600, 3_600),
        (3_600, 3_600),
    ] {
        let task = scheduler.due_tasks().pop().unwrap();
        assert!(scheduler.finish(task, false));
        clock.advance(secs(earliest - 1));
        assert!(scheduler.due_tasks().is_empty());
        clock.advance(secs(latest - earliest + 1));
    }
    let last = scheduler.due_tasks().pop().unwrap();
    assert!(scheduler.finish(last, true));
    clock.advance(secs(100));
    assert_eq!(scheduler.due_tasks().len(), 1);
}

#[test]
fn jitter_is_reproducible_and_spreads_simultaneous_failures() {
    fn retry_time(id: Uuid) -> u64 {
        let clock = FakeClock::default();
        let mut scheduler = Scheduler::new(clock.clone());
        scheduler.sync_targets([(id, secs(1_000))]);
        clock.advance(secs(1_000));
        let task = scheduler.due_tasks().pop().unwrap();
        assert!(scheduler.finish(task, false));
        for seconds in 1..=2_500 {
            clock.advance(secs(1));
            if !scheduler.due_tasks().is_empty() {
                return seconds;
            }
        }
        panic!("retry did not become due");
    }

    let first = retry_time(TARGET);
    assert_eq!(retry_time(TARGET), first);
    assert!(
        (1..=10).any(|id| retry_time(Uuid::from_u128(id)) != first),
        "targets should not all retry together",
    );
}

#[test]
fn removing_and_readding_a_target_does_not_overlap_an_inflight_capture() {
    let clock = FakeClock::default();
    let mut scheduler = Scheduler::new(clock.clone());
    scheduler.sync_targets([(TARGET, secs(10))]);
    clock.advance(secs(10));
    let old = scheduler.due_tasks().pop().unwrap();

    scheduler.sync_targets([]);
    clock.advance(secs(40));
    assert!(scheduler.due_tasks().is_empty());
    scheduler.sync_targets([(TARGET, secs(2))]);
    clock.advance(secs(2));
    assert!(scheduler.due_tasks().is_empty());

    assert!(scheduler.finish(old, false));
    let new = scheduler.due_tasks().pop().unwrap();
    assert!(!scheduler.finish(old, true));
    assert!(scheduler.finish(new, true));
}

#[test]
fn a_changed_interval_restarts_the_schedule_and_zero_is_safely_clamped() {
    let clock = FakeClock::default();
    let mut scheduler = Scheduler::new(clock.clone());
    scheduler.sync_targets([(TARGET, secs(10))]);
    clock.advance(secs(5));
    scheduler.sync_targets([(TARGET, Duration::ZERO)]);
    assert!(scheduler.due_tasks().is_empty());
    clock.advance(secs(1));
    assert_eq!(scheduler.due_tasks().len(), 1);
}
