use super::*;
use std::cell::Cell;

// Keep the entire signal here so the reference sum is independent of the
// ring layout. Removing one complete hop before adding the next is observable
// in the last bits of the loudness value.
fn reference(samples: &[f32], rate: u32) -> Vec<(f64, f64)> {
    let win = ((u64::from(rate) * 400) / 1000).max(1) as usize;
    let hop = ((u64::from(rate) * 100) / 1000).max(1) as usize;
    if rate == 0 || samples.len() < win {
        return Vec::new();
    }
    let mut stage1 = Biquad::new(
        1.53512485958697,
        -2.69169618940638,
        1.19839281085285,
        -1.69065929318241,
        0.73248077421585,
    );
    let mut stage2 = Biquad::new(1.0, -2.0, 1.0, -1.99004745483398, 0.99007225036621);
    let power: Vec<_> = samples
        .iter()
        .map(|&sample| {
            let y = stage2.process(stage1.process(f64::from(sample)));
            y * y
        })
        .collect();
    let mut sum: f64 = power[..win].iter().sum();
    let mut out = Vec::new();
    for end in (win..=power.len()).step_by(hop) {
        if end > win {
            for &value in &power[end - win - hop..end - win] {
                sum -= value;
            }
            for &value in &power[end - hop..end] {
                sum += value;
            }
            sum = sum.max(0.0);
        }
        let mean = sum / win as f64;
        let loudness = if mean > 1e-12 {
            -0.691 + 10.0 * mean.log10()
        } else {
            -70.0
        };
        out.push((end as f64 / f64::from(rate), loudness));
    }
    out
}

#[test]
fn ring_matches_reference_through_wraparound_and_partial_hops() {
    let input: Vec<_> = (0..96_003)
        .map(|i| {
            if i < 19_200 {
                0.0
            } else {
                (i as f32 * 0.03).sin()
            }
        })
        .collect();
    // At 103 Hz the 41-sample window wraps inside a 10-sample hop.
    for (rate, samples) in [
        (0, &input[..1]),
        (48_000, &input[..0]),
        (48_000, &input[..19_199]),
        (48_000, &input[..19_200]),
        (48_000, &input[..]),
        (103, &input[19_200..19_803]),
        (1, &input[19_200..19_212]),
    ] {
        let actual = momentary_loudness(samples, rate, &|| false).unwrap();
        let expected = reference(samples, rate);
        assert_eq!(actual.len(), expected.len());
        for ((at, level), (time, value)) in actual.into_iter().zip(expected) {
            assert_eq!(at.to_bits(), time.to_bits());
            assert_eq!(level.to_bits(), value.to_bits(), "{rate} Hz at {time} s");
        }
    }
}

#[test]
fn loudness_checks_for_cancellation_before_each_hop() {
    let polls = Cell::new(0);
    let result = momentary_loudness(&[0.25; 161], 103, &|| {
        polls.set(polls.get() + 1);
        polls.get() == 6
    });
    assert!(result.is_err());
    assert_eq!(polls.get(), 6);
}
