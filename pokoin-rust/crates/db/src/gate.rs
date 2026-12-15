//! A bounded door in front of one pool's database work: `slots` requests run at
//! once, a later one waits a bounded time for a free slot and is then shed
//! without ever touching the pool.
//!
//! Why: the catalogue pool (`state.db`, 16 connections on the Pi) is shared by
//! card-page, card-tiles, search-page and list, and one slow request that holds
//! connections does so at the expense of every other route. Measured on
//! production over one hour on 2026-11-19, 142 of the API's 177 errors were
//! `pool timed out while waiting for an open connection` — the pool's 3 s
//! acquire timeout firing for requests that queued behind slow search pages.
//! A gate bounds how much of the pool a route may take and sheds the overflow in
//! its own wait limit instead of making the pool wait 3 s for a connection.

use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// [`Gate::run`]'s answer when every slot was still busy when the wait limit ran
/// out. The future was never polled, so nothing it would have done happened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Busy {
    /// How long the request waited for a free slot before it was shed.
    pub waited_ms: u64,
}

/// `slots` futures hold a slot at once; a later caller waits up to `wait_limit`
/// and is shed after that. Counters for `GET /metrics`.
pub struct Gate {
    permits: Arc<Semaphore>,
    wait_limit: Duration,
    slots: u32,
    waited: AtomicU64,
    shed: AtomicU64,
}

impl Gate {
    /// A `slots` of 0 means one: a gate that admits nothing would shed every
    /// request, which is never what a deployment means to ask for.
    pub fn new(slots: u32, wait_limit: Duration) -> Self {
        let slots = slots.max(1);
        Self {
            permits: Arc::new(Semaphore::new(slots as usize)),
            wait_limit,
            slots,
            waited: AtomicU64::new(0),
            shed: AtomicU64::new(0),
        }
    }

    pub const fn slots(&self) -> u32 {
        self.slots
    }

    pub const fn wait_limit(&self) -> Duration {
        self.wait_limit
    }

    /// Requests that found every slot busy and had to wait, whether they then
    /// got in or were shed.
    pub fn waited(&self) -> u64 {
        self.waited.load(Ordering::Relaxed)
    }

    /// Requests that were shed because a slot stayed busy for the whole wait.
    pub fn shed(&self) -> u64 {
        self.shed.load(Ordering::Relaxed)
    }

    /// Run `fut` with a slot to itself, or return [`Busy`] without polling `fut`
    /// once. A free slot is taken immediately and never counted as a wait.
    pub async fn run<F: Future>(&self, fut: F) -> Result<F::Output, Busy> {
        if let Ok(permit) = self.permits.try_acquire() {
            let output = fut.await;
            drop(permit);
            return Ok(output);
        }
        self.waited.fetch_add(1, Ordering::Relaxed);
        let started = Instant::now();
        match tokio::time::timeout(self.wait_limit, self.permits.acquire()).await {
            Ok(Ok(permit)) => {
                let output = fut.await;
                drop(permit);
                Ok(output)
            }
            // The `Ok(Err)` arm is a closed semaphore; a gate is never closed.
            Ok(Err(_)) | Err(_) => {
                self.shed.fetch_add(1, Ordering::Relaxed);
                Err(Busy {
                    waited_ms: started.elapsed().as_millis() as u64,
                })
            }
        }
    }

    /// Take every slot and keep them, so a caller can stand where a full gate
    /// stands. Releasing the guard hands the slots back.
    pub async fn hold(&self) -> Held {
        let mut permits = Vec::with_capacity(self.slots as usize);
        for _ in 0..self.slots {
            match self.permits.clone().acquire_owned().await {
                Ok(permit) => permits.push(permit),
                Err(_closed) => break,
            }
        }
        Held { _permits: permits }
    }
}

/// The slots [`Gate::hold`] took; dropping it gives them back.
pub struct Held {
    _permits: Vec<OwnedSemaphorePermit>,
}
