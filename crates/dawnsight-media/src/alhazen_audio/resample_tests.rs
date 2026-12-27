use super::*;
use std::cell::Cell;

fn same_samples(actual: &[f32], expected: &[f32]) {
    assert_eq!(actual.len(), expected.len());
    for (i, (a, b)) in actual.iter().zip(expected).enumerate() {
        assert_eq!(a.to_bits(), b.to_bits(), "sample {i}");
    }
}

#[test]
fn stereo_mix_appends_the_same_samples_as_the_channel_sum() {
    let mut input = vec![0.0, -0.0, -0.0, -0.0, 1.0, -1.0];
    input.extend((0..8192).map(|i| (i as f32 * 0.07).sin()));
    let mut mixed = vec![0.25];
    mix_to_mono(&input, 2, &mut mixed).unwrap();
    let mut expected = vec![0.25];
    expected.extend(
        input
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| pair.iter().copied().sum::<f32>() * 0.5),
    );
    same_samples(&mixed, &expected);
}

#[test]
fn exact_decimation_matches_weighted_bins() {
    let mut input = vec![
        -0.0,
        -0.0,
        -0.0,
        1.0,
        1e-8,
        -1.0,
        f32::MIN_POSITIVE,
        0.0,
        0.0,
    ];
    input.extend((0..48_000).map(|i| (i as f32 * 0.03).sin()));
    // Include incomplete edge bins, a non-integral rate, and a complete
    // capture whose requested length differs from the nominal rate.
    for (source, len) in [
        (48_000, 3),
        (48_000, 47_999),
        (48_000, 48_000),
        (48_000, 48_001),
        (44_100, 44_100),
    ] {
        let samples = &input[..len];
        for exact in [None, Some(16_000)] {
            let ratio = f64::from(source) / 16_000.0;
            let count = exact.unwrap_or_else(|| (len as f64 / ratio).round() as usize);
            let step = if exact.is_some() {
                len as f64 / count as f64
            } else {
                ratio
            };
            let expected = resample_general(samples, step, count, &|| false).unwrap();
            let actual = resample_cancellable(samples, source, 16_000, exact, &|| false).unwrap();
            same_samples(&actual, &expected);
        }
    }
    if let Some(rounds) = std::env::var("DAWNSIGHT_RESAMPLE_BENCH_ROUNDS")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|&n| n > 0)
    {
        compare_decimation(&input[..48_000].repeat(10), rounds.min(101));
    }
}

#[test]
fn decimation_checks_cancellation_after_the_first_block() {
    let samples = vec![0.5; 4097 * 3];
    let polls = Cell::new(0);
    let result = resample_cancellable(&samples, 48_000, 16_000, None, &|| {
        polls.set(polls.get() + 1);
        polls.get() == 2
    });
    assert!(result.is_err());
    assert_eq!(polls.get(), 2);
}

fn compare_decimation(input: &[f32], rounds: usize) {
    use std::{hint::black_box, time::Instant};
    let mut elapsed = [Vec::new(), Vec::new()];
    for i in 0..rounds {
        for which in [i % 2, 1 - i % 2] {
            let start = Instant::now();
            let output = if which == 0 {
                resample_general(input, 3.0, input.len() / 3, &|| false)
            } else {
                resample_cancellable(input, 48_000, 16_000, None, &|| false)
            }
            .unwrap();
            black_box(&output);
            elapsed[which].push(start.elapsed().as_micros());
        }
    }
    let [weighted, exact] = elapsed.map(|mut values| {
        values.sort_unstable();
        values[rounds / 2]
    });
    eprintln!(
        "48→16 kHz mono, 10 s, {rounds} rounds, median µs: weighted={weighted}, exact={exact}"
    );
}
