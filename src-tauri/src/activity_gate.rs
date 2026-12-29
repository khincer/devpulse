use std::{
    collections::HashMap,
    sync::{Arc, Weak},
};

use tokio::sync::{Mutex, OwnedMutexGuard, watch};
use uuid::Uuid;

const INTERRUPTIONS: usize = 3;

/// Lets one operation at a time use a project's folder. Withdrawing trust, moving, and removing
/// a project hold the same gate, so nothing is still running in the folder when they return.
#[derive(Default)]
pub(crate) struct ActivityGates(Mutex<HashMap<Uuid, Gate>>);

struct Gate {
    lock: Weak<Mutex<()>>,
    waiting: Arc<watch::Sender<usize>>,
}

impl ActivityGates {
    pub(crate) async fn lock(&self, id: Uuid) -> OwnedMutexGuard<()> {
        self.enter(id).await.0
    }

    /// Runs long, repeatable work with the gate held. When something else needs the gate, the work
    /// is dropped, the others go first, and it starts again. After a few interruptions it keeps
    /// the gate, so it always finishes.
    pub(crate) async fn run_yielding<T, F>(&self, id: Uuid, mut work: impl FnMut() -> F) -> T
    where
        F: Future<Output = T>,
    {
        for _ in 0..INTERRUPTIONS {
            let (_guard, waiting) = self.enter(id).await;
            let mut waiting = waiting.subscribe();
            tokio::select! {
                biased;
                _ = waiting.wait_for(|count| *count > 0) => {}
                result = work() => return result,
            }
        }
        let _guard = self.lock(id).await;
        work().await
    }

    async fn enter(&self, id: Uuid) -> (OwnedMutexGuard<()>, Arc<watch::Sender<usize>>) {
        let mut gates = self.0.lock().await;
        gates.retain(|_, gate| gate.lock.strong_count() > 0);
        let existing = gates
            .get(&id)
            .and_then(|gate| Some((gate.lock.upgrade()?, gate.waiting.clone())));
        let (lock, waiting) = existing.unwrap_or_else(|| {
            let lock = Arc::new(Mutex::new(()));
            let waiting = Arc::new(watch::Sender::new(0));
            gates.insert(
                id,
                Gate {
                    lock: Arc::downgrade(&lock),
                    waiting: waiting.clone(),
                },
            );
            (lock, waiting)
        });
        drop(gates);
        let place = Waiting::new(&waiting);
        let guard = lock.lock_owned().await;
        drop(place);
        (guard, waiting)
    }
}

/// Counts one waiting operation, also when its wait is abandoned.
struct Waiting<'a>(&'a watch::Sender<usize>);

impl<'a> Waiting<'a> {
    fn new(count: &'a watch::Sender<usize>) -> Self {
        count.send_modify(|count| *count += 1);
        Self(count)
    }
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.0.send_modify(|count| *count -= 1);
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, future::pending, time::Duration};

    use tokio::time::{sleep, timeout};

    use super::*;

    const SOON: Duration = Duration::from_secs(5);

    #[tokio::test]
    async fn long_work_steps_aside_for_a_waiting_operation_and_then_finishes() {
        let gates = ActivityGates::default();
        let id = Uuid::new_v4();
        let attempts = Cell::new(0);
        let other_ran = Cell::new(false);
        let long = gates.run_yielding(id, || {
            attempts.set(attempts.get() + 1);
            let first = attempts.get() == 1;
            async move {
                if first {
                    pending::<()>().await;
                }
            }
        });
        let other = async {
            while attempts.get() == 0 {
                sleep(Duration::from_millis(1)).await;
            }
            let _guard = gates.lock(id).await;
            other_ran.set(true);
        };
        timeout(SOON, async { tokio::join!(long, other) })
            .await
            .expect("the waiting operation must not wait for the long work");
        assert!(other_ran.get());
        assert_eq!(attempts.get(), 2);
    }

    #[tokio::test]
    async fn interrupted_work_is_dropped_before_the_gate_opens() {
        struct Running<'a>(&'a Cell<bool>);
        impl Drop for Running<'_> {
            fn drop(&mut self) {
                self.0.set(false);
            }
        }
        let gates = ActivityGates::default();
        let id = Uuid::new_v4();
        let (running, attempts) = (Cell::new(false), Cell::new(0));
        let long = gates.run_yielding(id, || {
            attempts.set(attempts.get() + 1);
            let first = attempts.get() == 1;
            let running = &running;
            async move {
                if first {
                    running.set(true);
                    let _running = Running(running);
                    pending::<()>().await;
                }
            }
        });
        let other = async {
            while !running.get() {
                sleep(Duration::from_millis(1)).await;
            }
            let _guard = gates.lock(id).await;
            assert!(!running.get());
        };
        timeout(SOON, async { tokio::join!(long, other) })
            .await
            .expect("the waiting operation must not wait for the long work");
    }

    #[tokio::test]
    async fn constant_interruptions_do_not_starve_the_work() {
        let gates = ActivityGates::default();
        let id = Uuid::new_v4();
        let done = Cell::new(false);
        let long = async {
            gates
                .run_yielding(id, || sleep(Duration::from_millis(40)))
                .await;
            done.set(true);
        };
        let others = async {
            while !done.get() {
                drop(gates.lock(id).await);
                sleep(Duration::from_millis(2)).await;
            }
        };
        timeout(SOON, async { tokio::join!(long, others) })
            .await
            .expect("the work must finish");
    }

    #[tokio::test]
    async fn an_abandoned_wait_and_other_projects_do_not_interrupt() {
        let gates = ActivityGates::default();
        let id = Uuid::new_v4();
        let guard = gates.lock(id).await;
        assert!(
            timeout(Duration::from_millis(5), gates.lock(id))
                .await
                .is_err()
        );
        let _other_project = gates.lock(Uuid::new_v4()).await;
        drop(guard);
        let attempts = Cell::new(0);
        gates
            .run_yielding(id, || {
                attempts.set(attempts.get() + 1);
                sleep(Duration::from_millis(20))
            })
            .await;
        assert_eq!(attempts.get(), 1);
    }
}
