use super::*;
use dawnsight_core::media_source::FileRevision;
use serde_json::json;
use std::path::Path;
use std::{sync::mpsc, thread, time::Instant};

const TIMEOUT: Duration = Duration::from_secs(5);

fn snapshot(updated: u64) -> DawnsightMcpSnapshot {
    serde_json::from_value(json!({
        "anchor":{"mediaPath":"fixture", "positionMs":0, "sentAtMs":1},
        "capabilities":{"visionCapable":true}, "updatedAtMs":updated
    }))
    .unwrap()
}

fn scope(updated: u64) -> ChatScope {
    let revision = FileRevision::read(Path::new("Cargo.toml")).unwrap();
    ChatScope {
        turn: ChatTurn::local(&snapshot(updated)).unwrap(),
        context: revision.clone(),
        media_change: Some((1, 0)),
        media: revision,
    }
}

fn window(history: &FrameHistory) -> Window<'_> {
    history.observe(1, Some(&snapshot(1)));
    history.open(scope(1)).unwrap()
}

#[test]
fn delayed_observation_and_open_cannot_evict_a_newer_turn() {
    let history = FrameHistory::default();
    let old = window(&history);
    history.observe(3, Some(&snapshot(2)));
    let mut active = history.open(scope(2)).unwrap();
    history.observe(2, Some(&snapshot(1)));
    assert!(history.open(scope(1)).is_err());
    assert!(Arc::ptr_eq(
        &active.scope,
        &history.open(scope(2)).unwrap().scope
    ));
    let opts = super::super::options(&json!({})).unwrap();
    active
        .lookup(&[100, 200], opts, &AtomicBool::new(false))
        .unwrap();
    assert!(active.sequence.is_some());
    drop(old);
    history.observe(4, None);
    assert!(history.open(scope(2)).is_err());
}

#[test]
fn missing_change_stamp_neither_starts_a_sequence_nor_blocks_readers() {
    let history = FrameHistory::default();
    history.observe(1, Some(&snapshot(1)));
    let open = || {
        let mut unstamped = scope(1);
        unstamped.media_change = None;
        history.open(unstamped).unwrap()
    };
    let opts = super::super::options(&json!({})).unwrap();
    let cancel = AtomicBool::new(false);
    let mut first = open();
    first.lookup(&[100, 200], opts, &cancel).unwrap();
    assert!(first.sequence.is_none());
    assert!(history.lock().cache.as_ref().unwrap().pending.is_empty());
    load(
        Some(&mut open()),
        &[100, 200],
        opts,
        &cancel,
        |times, _, sequence| {
            assert!(sequence.is_none());
            assert_eq!(times, &[100, 200]);
            Ok(vec![vec![1], vec![2]])
        },
    )
    .unwrap();
}

// The batch has one reference from the producer, one from the cache and one
// from each blocked reader. Avoid relying on sleep or thread start order.
fn wait_for_readers(owner: &Window<'_>, count: usize) {
    let batch = owner.batch.as_ref().unwrap();
    let start = Instant::now();
    while Arc::strong_count(batch) < 2 + count {
        assert!(
            start.elapsed() < TIMEOUT,
            "reader did not join pending batch"
        );
        thread::yield_now();
    }
}

#[test]
fn only_one_sequence_starts_for_single_or_batched_misses() {
    let opts = super::super::options(&json!({})).unwrap();
    let cancel = AtomicBool::new(false);
    for cold in [&[100_u64][..], &[100, 200][..]] {
        let history = FrameHistory::default();
        let mut owner = window(&history);
        owner.lookup(cold, opts, &cancel).unwrap();
        assert!(owner.sequence.is_some());
        let mut parallel = window(&history);
        parallel.lookup(&[300, 400], opts, &cancel).unwrap();
        assert!(parallel.sequence.is_none());
        drop(parallel);
        // Simulate successful publication. A later batch can borrow the owner.
        history.lock().cache.as_mut().unwrap().sequence = owner.sequence.take();
        drop(owner);
        let mut warm = window(&history);
        warm.lookup(&[500, 600], opts, &cancel).unwrap();
        assert!(warm.sequence.is_some());
    }
}

#[test]
fn hits_leave_the_decoder_idle_and_partial_batches_charge_cached_bytes() {
    let history = FrameHistory::default();
    let opts = super::super::options(&json!({})).unwrap();
    let cancel = AtomicBool::new(false);
    let mut owner = window(&history);
    owner.lookup(&[100, 200], opts, &cancel).unwrap();
    {
        let mut state = history.lock();
        let cache = state.cache.as_mut().unwrap();
        cache.sequence = owner.sequence.take();
        cache.entries.extend([100, 200].map(|at| Entry {
            at,
            options: opts,
            image: Arc::from([1, 2]),
        }));
    }
    drop(owner);
    let mut hit = window(&history);
    load(Some(&mut hit), &[100, 200], opts, &cancel, |_, _, _| {
        panic!("decoded a full hit")
    })
    .unwrap();
    assert!(hit.sequence.is_none());
    let result = load(
        Some(&mut window(&history)),
        &[200, 300, 400],
        opts,
        &cancel,
        |missing, budget, sequence| {
            assert_eq!(missing, &[300, 400]);
            assert_eq!(budget, MAX_BYTES - 2);
            assert!(sequence.is_some());
            Err(StillError::Budget)
        },
    );
    assert!(matches!(result, Err(StillError::Budget)));
    let state = history.lock();
    let cache = state.cache.as_ref().unwrap();
    assert_eq!(cache.entries.len(), 2);
    assert!(cache.pending.is_empty());
    assert!(cache.sequence.is_none());
}

#[test]
fn concurrent_readers_reuse_only_the_matching_points_and_charge_their_bytes() {
    let history = FrameHistory::default();
    let opts = super::super::options(&json!({})).unwrap();
    let cancel = AtomicBool::new(false);
    thread::scope(|s| {
        let mut owner = window(&history);
        let frame = load(Some(&mut owner), &[100], opts, &cancel, |_, _, _| {
            Ok(vec![vec![1]])
        })
        .unwrap();
        let same = s.spawn(|| {
            load(
                Some(&mut window(&history)),
                &[100],
                opts,
                &cancel,
                |_, _, _| panic!("decoded a duplicate"),
            )
            .unwrap()
        });
        let overlap = s.spawn(|| {
            load(
                Some(&mut window(&history)),
                &[100, 200],
                opts,
                &cancel,
                |missing, budget, _| {
                    assert_eq!(missing, &[200]);
                    assert_eq!(budget, MAX_BYTES - 1);
                    Ok(vec![vec![2]])
                },
            )
            .unwrap()
        });
        wait_for_readers(&owner, 2);
        // Simulate the validated insertion in finish without setting the process-wide snapshot path.
        history
            .lock()
            .cache
            .as_mut()
            .unwrap()
            .entries
            .push_back(Entry {
                at: 100,
                options: opts,
                image: frame[0].clone(),
            });
        drop(owner);
        assert_eq!(same.join().unwrap(), frame);
        let both = overlap.join().unwrap();
        assert_eq!(&*both[0], &[1]);
        assert_eq!(&*both[1], &[2]);
    });
}

#[test]
fn cancelled_reader_leaves_owner_intact_and_failed_owner_allows_retry() {
    let history = FrameHistory::default();
    let opts = super::super::options(&json!({})).unwrap();
    let reader_cancel = AtomicBool::new(false);
    let owner_cancel = AtomicBool::new(false);
    let (tx, rx) = mpsc::channel();
    thread::scope(|s| {
        let mut owner = window(&history);
        let result = load(Some(&mut owner), &[100], opts, &owner_cancel, |_, _, _| {
            Err(StillError::Capture)
        });
        assert!(result.is_err());
        s.spawn(|| {
            let result = load(
                Some(&mut window(&history)),
                &[100],
                opts,
                &reader_cancel,
                |_, _, _| panic!("cancelled reader decoded"),
            );
            tx.send(result).unwrap();
        });
        wait_for_readers(&owner, 1);
        reader_cancel.store(true, Ordering::Release);
        assert!(rx.recv_timeout(TIMEOUT).unwrap().is_err());
        assert!(!owner_cancel.load(Ordering::Acquire));
        let retry = s.spawn(|| {
            load(
                Some(&mut window(&history)),
                &[100],
                opts,
                &AtomicBool::new(false),
                |_, _, _| Ok(vec![vec![3]]),
            )
            .unwrap()
        });
        wait_for_readers(&owner, 1);
        drop(owner);
        assert_eq!(&*retry.join().unwrap()[0], &[3]);
    });
}

#[test]
fn other_render_options_run_independently_and_revocation_invalidates_waiters() {
    let history = FrameHistory::default();
    let opts = super::super::options(&json!({})).unwrap();
    let png = super::super::options(&json!({"format":"png"})).unwrap();
    let cancel = AtomicBool::new(false);
    let (tx, rx) = mpsc::channel();
    thread::scope(|s| {
        let mut owner = window(&history);
        owner.lookup(&[100], opts, &cancel).unwrap();
        s.spawn(|| {
            let other = load(
                Some(&mut window(&history)),
                &[100],
                png,
                &cancel,
                |_, _, _| Ok(vec![vec![4]]),
            );
            tx.send(other).unwrap();
            let waiting = load(
                Some(&mut window(&history)),
                &[100],
                opts,
                &cancel,
                |_, _, _| panic!("revoked reader decoded"),
            );
            tx.send(waiting).unwrap();
        });
        assert_eq!(&*rx.recv_timeout(TIMEOUT).unwrap().unwrap()[0], &[4]);
        wait_for_readers(&owner, 1);
        history.observe(2, None);
        assert!(rx.recv_timeout(TIMEOUT).unwrap().is_err());
    });
}
