use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

use uuid::Uuid;

const MIN_INTERVAL: Duration = Duration::from_secs(1);
const MAX_BACKOFF: Duration = Duration::from_secs(60 * 60);

pub trait Clock {
    /// Monotonic time relative to any fixed point chosen by the clock.
    fn now(&self) -> Duration;
}

pub struct SystemClock(Instant);

impl Default for SystemClock {
    fn default() -> Self {
        Self(Instant::now())
    }
}

impl Clock for SystemClock {
    fn now(&self) -> Duration {
        self.0.elapsed()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScheduledTask {
    target_id: Uuid,
    sequence: u64,
}

impl ScheduledTask {
    pub fn target_id(self) -> Uuid {
        self.target_id
    }
}

pub struct Scheduler<C = SystemClock> {
    clock: C,
    targets: BTreeMap<Uuid, Target>,
    sequence: u64,
}

struct Target {
    interval: Duration,
    next_due: Duration,
    enabled: bool,
    failures: u8,
    lease: Option<Lease>,
}

struct Lease {
    sequence: u64,
    rescheduled: bool,
}

impl Default for Scheduler<SystemClock> {
    fn default() -> Self {
        Self::new(SystemClock::default())
    }
}

impl<C: Clock> Scheduler<C> {
    pub fn new(clock: C) -> Self {
        Self {
            clock,
            targets: BTreeMap::new(),
            sequence: 0,
        }
    }

    /// Only supplied targets remain enabled; new or changed ones wait one interval.
    pub fn sync_targets(&mut self, targets: impl IntoIterator<Item = (Uuid, Duration)>) {
        self.sync(targets, false);
    }

    /// New or changed targets become due immediately; existing cadence and backoff are retained.
    pub fn sync_targets_immediate(&mut self, targets: impl IntoIterator<Item = (Uuid, Duration)>) {
        self.sync(targets, true);
    }

    fn sync(&mut self, targets: impl IntoIterator<Item = (Uuid, Duration)>, immediate: bool) {
        let now = self.clock.now();
        let targets = targets.into_iter().collect::<BTreeMap<_, _>>();

        self.targets.retain(|id, state| {
            if targets.contains_key(id) {
                return true;
            }
            state.enabled = false;
            state.lease.is_some()
        });

        for (id, interval) in targets {
            let interval = interval.max(MIN_INTERVAL);
            let next_due = if immediate {
                now
            } else {
                now.saturating_add(interval)
            };
            let state = self.targets.entry(id).or_insert_with(|| Target {
                interval,
                next_due,
                enabled: true,
                failures: 0,
                lease: None,
            });

            if !state.enabled || state.interval != interval {
                state.enabled = true;
                state.interval = interval;
                state.next_due = next_due;
                state.failures = 0;
                if let Some(lease) = &mut state.lease {
                    lease.rescheduled = true;
                }
            }
        }
    }

    /// Claims each due target once. The caller must finish every returned lease.
    pub fn due_tasks(&mut self) -> Vec<ScheduledTask> {
        let now = self.clock.now();
        let mut due = Vec::new();
        for (&target_id, state) in &mut self.targets {
            if !state.enabled || state.lease.is_some() || now < state.next_due {
                continue;
            }
            self.sequence = self.sequence.wrapping_add(1);
            state.lease = Some(Lease {
                sequence: self.sequence,
                rescheduled: false,
            });
            due.push(ScheduledTask {
                target_id,
                sequence: self.sequence,
            });
        }
        due
    }

    pub fn finish(&mut self, task: ScheduledTask, success: bool) -> bool {
        let Some(state) = self.targets.get_mut(&task.target_id) else {
            return false;
        };
        let Some(lease) = &state.lease else {
            return false;
        };
        if lease.sequence != task.sequence {
            return false;
        }
        let rescheduled = lease.rescheduled;
        state.lease = None;

        if !state.enabled {
            self.targets.remove(&task.target_id);
        } else if !rescheduled {
            let delay = if success {
                state.failures = 0;
                state.interval
            } else {
                state.failures = state.failures.saturating_add(1);
                retry_delay(task.target_id, state.interval, state.failures)
            };
            state.next_due = self.clock.now().saturating_add(delay);
        }
        true
    }
}

fn retry_delay(id: Uuid, interval: Duration, failures: u8) -> Duration {
    let multiplier = 1_u32 << failures.min(31);
    let cap = MAX_BACKOFF.max(interval);
    let base = interval.saturating_mul(multiplier).min(cap);
    // Spread retries by up to 25% without moving them earlier or past the cap.
    let jitter = (base / 4096) * retry_seed(id, failures);
    base.saturating_add(jitter).min(cap)
}

fn retry_seed(id: Uuid, failures: u8) -> u32 {
    let id = id.as_u128();
    let mut seed = id as u64 ^ ((id >> 64) as u64).rotate_left(23) ^ u64::from(failures);
    seed = (seed ^ (seed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    seed = (seed ^ (seed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    ((seed ^ (seed >> 31)) % 1025) as u32
}
