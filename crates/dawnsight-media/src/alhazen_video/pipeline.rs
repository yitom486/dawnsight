//! Overlap rendering a selected CPU picture with decoding the next one.
//! The decoder and the cancellation callback stay on their owner thread.
use super::{DecodedFrame, MediaError};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;

pub(super) struct Selection {
    /// None repeats the previous result if EOF follows the final picture.
    pub picture: Option<DecodedFrame>,
    pub copies: usize,
}

pub(super) type Emit<'a, E> = dyn FnMut(Selection) -> Result<(), E> + 'a;

fn stopped() -> MediaError {
    MediaError::internal(Some("still renderer stopped"))
}

pub(super) fn run<T, E: From<MediaError> + Send>(
    parallel: bool,
    check: impl Fn() -> Result<(), MediaError>,
    decode: impl FnOnce(&mut Emit<'_, E>, &dyn Fn() -> Result<(), MediaError>) -> Result<T, E>,
    mut render: impl FnMut(Selection) -> Result<(), E> + Send,
) -> Result<T, E> {
    if !parallel {
        return decode(&mut render, &check);
    }
    let failed = AtomicBool::new(false);
    let mut decode = Some(decode);
    // A rendezvous hands off ownership without queuing more full-size frames.
    // Only take the decoder once the worker starts, so thread creation failure
    // can fall back to the exact same synchronous loop.
    let result = thread::scope(|scope| {
        let (tx, rx) = mpsc::sync_channel(0);
        let consume = &mut render;
        let flag = &failed;
        let worker = thread::Builder::new()
            .name("still-render".into())
            .spawn_scoped(scope, move || {
                rx.into_iter()
                    .try_for_each(consume)
                    .inspect_err(|_| flag.store(true, Ordering::Relaxed))
            })
            .ok()?;
        let selected = decode.take()?(
            &mut |frame| tx.send(frame).map_err(|_| E::from(stopped())),
            &|| {
                if failed.load(Ordering::Relaxed) {
                    Err(stopped())
                } else {
                    check()
                }
            },
        );
        drop(tx);
        // Join even on cancellation. A budget failure takes precedence over
        // the resulting channel disconnect on the decode side.
        Some(match worker.join() {
            Ok(Ok(())) => selected,
            Ok(Err(err)) => Err(err),
            Err(_) => Err(stopped().into()),
        })
    });
    match result {
        Some(result) => result,
        None => decode.ok_or_else(stopped)?(&mut render, &check),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame_capture::stills::StillError;
    use std::time::Duration;

    fn sample(copies: usize) -> Selection {
        Selection {
            picture: None,
            copies,
        }
    }

    #[test]
    fn decoder_can_continue_while_renderer_works_and_joins_on_cancel() {
        let owner = thread::current().id();
        let (tx, rx) = mpsc::channel();
        let mut finished = false;
        let done = &mut finished;
        let result: Result<(), MediaError> = run(
            true,
            || {
                assert_eq!(thread::current().id(), owner);
                Err(stopped())
            },
            |emit, check| {
                emit(sample(1))?;
                tx.send(()).unwrap();
                check()
            },
            move |_| {
                assert_ne!(thread::current().id(), owner);
                rx.recv_timeout(Duration::from_secs(5)).unwrap();
                *done = true;
                Ok(())
            },
        );
        assert!(result.is_err());
        assert!(finished);
    }

    #[test]
    fn budget_error_wins_over_disconnect_and_stops_later_renders() {
        for parallel in [false, true] {
            let mut rendered = Vec::new();
            let result = run(
                parallel,
                || Ok(()),
                |emit, _| {
                    emit(sample(2))?;
                    emit(sample(3))?;
                    emit(sample(4))
                },
                |item| {
                    rendered.push(item.copies);
                    if item.copies == 3 {
                        return Err(StillError::Budget);
                    }
                    Ok(())
                },
            );
            assert!(matches!(result, Err(StillError::Budget)));
            assert_eq!(rendered, [2, 3]);
        }
    }
}
