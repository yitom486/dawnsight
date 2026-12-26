//! Probing can block on DNS or slow servers. Stop waiting at the deadline and
//! keep a permit until the actual request exits, even after caller timeout.
use super::PlayerError;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    mpsc,
};
use std::time::Instant;

static PROBES: AtomicUsize = AtomicUsize::new(0);
struct Probe;
impl Drop for Probe {
    fn drop(&mut self) {
        PROBES.fetch_sub(1, Ordering::Relaxed);
    }
}

pub(in crate::alhazen_backend) fn launch<T: Send + 'static>(
    send: mpsc::Sender<Result<T, PlayerError>>,
    work: impl FnOnce() -> Result<T, PlayerError> + Send + 'static,
) -> Result<(), PlayerError> {
    PROBES
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
            (n < 4).then_some(n + 1)
        })
        .map_err(|_| PlayerError::load(Some("too many outstanding media probes")))?;
    let permit = Probe;
    std::thread::Builder::new()
        .name("online-media-probe".into())
        .spawn(move || {
            let result = work();
            drop(permit);
            let _ = send.send(result);
        })
        .map_err(|_| PlayerError::internal(Some("could not start media probe")))?;
    Ok(())
}

pub(in crate::alhazen_backend) fn receive<T>(
    recv: &mpsc::Receiver<Result<T, PlayerError>>,
    deadline: Instant,
) -> Result<T, PlayerError> {
    recv.recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .map_err(|_| PlayerError::load(Some("online media probe incomplete")))?
}
