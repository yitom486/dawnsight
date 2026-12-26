//! One local, self-contained AVC track. The MP4 clock is always milliseconds.
//! Every sample is a sync sample. No source metadata or external references.

use super::avc;

const MATRIX: [u32; 9] = [1 << 16, 0, 0, 0, 1 << 16, 0, 0, 0, 1 << 30];

fn words(out: &mut Vec<u8>, words: &[u32]) {
    for word in words {
        out.extend(word.to_be_bytes());
    }
}

// Inputs are bounded by the largest preset (8 MiB, 60 frames, 20 seconds).
fn atom(out: &mut Vec<u8>, name: &[u8; 4], write: impl FnOnce(&mut Vec<u8>)) {
    let start = out.len();
    words(out, &[0]);
    out.extend(name);
    write(out);
    let len = (out.len() - start) as u32;
    out[start..start + 4].copy_from_slice(&len.to_be_bytes());
}

pub(super) struct Sample {
    pub(super) time: u32,
    pub(super) nal: Vec<u8>,
}

pub(super) fn movie(w: u32, h: u32, duration: u32, samples: &[Sample]) -> Vec<u8> {
    let mut out = Vec::new();
    atom(&mut out, b"ftyp", |o| {
        o.extend(b"isom\0\0\x02\0isomiso2avc1mp41");
    });
    let offset = out.len() as u32 + 8;
    atom(&mut out, b"mdat", |o| {
        for sample in samples {
            words(o, &[sample.nal.len() as u32]);
            o.extend(&sample.nal);
        }
    });
    atom(&mut out, b"moov", |o| {
        atom(o, b"mvhd", |o| {
            words(o, &[0, 0, 0, 1000, duration, 1 << 16, 1 << 24, 0, 0]);
            words(o, &MATRIX);
            words(o, &[0, 0, 0, 0, 0, 0, 2]);
        });
        atom(o, b"trak", |o| {
            atom(o, b"tkhd", |o| {
                words(o, &[7, 0, 0, 1, 0, duration, 0, 0, 0, 0]);
                words(o, &MATRIX);
                words(o, &[w << 16, h << 16]);
            });
            let delay = samples[0].time;
            let track_duration = duration - delay;
            if delay > 0 {
                // Leave the interval before the first authorized picture empty.
                // An empty edit keeps clients from treating it as a frame at t=0.
                atom(o, b"edts", |o| {
                    atom(o, b"elst", |o| {
                        words(
                            o,
                            &[0, 2, delay, u32::MAX, 1 << 16, track_duration, 0, 1 << 16],
                        );
                    });
                });
            }
            atom(o, b"mdia", |o| {
                atom(o, b"mdhd", |o| {
                    words(o, &[0, 0, 0, 1000, track_duration, 0x55c40000])
                });
                atom(o, b"hdlr", |o| {
                    words(o, &[0, 0]);
                    o.extend(b"vide");
                    o.extend([0; 13]);
                });
                atom(o, b"minf", |o| {
                    atom(o, b"vmhd", |o| words(o, &[1, 0, 0]));
                    atom(o, b"dinf", |o| {
                        atom(o, b"dref", |o| {
                            words(o, &[0, 1]);
                            atom(o, b"url ", |o| words(o, &[1]));
                        });
                    });
                    atom(o, b"stbl", |o| {
                        sample_table(o, w, h, duration, offset, samples)
                    });
                });
            });
        });
    });
    out
}

fn sample_table(o: &mut Vec<u8>, w: u32, h: u32, duration: u32, offset: u32, samples: &[Sample]) {
    atom(o, b"stsd", |o| {
        words(o, &[0, 1]);
        atom(o, b"avc1", |o| {
            words(o, &[0, 1, 0, 0, 0, 0, w << 16 | h, 72 << 16, 72 << 16, 0]);
            o.extend(1u16.to_be_bytes()); // frame count
            o.extend([0; 32]); // empty compressor name
            o.extend([0, 24, 0xff, 0xff]);
            atom(o, b"avcC", |o| o.extend(avc::config(w, h)));
        });
    });
    let count = samples.len() as u32;
    atom(o, b"stts", |o| {
        words(o, &[0, count]);
        for (i, sample) in samples.iter().enumerate() {
            let end = samples.get(i + 1).map_or(duration, |next| next.time);
            words(o, &[1, end - sample.time]);
        }
    });
    atom(o, b"stsc", |o| words(o, &[0, 1, 1, count, 1]));
    atom(o, b"stsz", |o| {
        words(o, &[0, 0, count]);
        for sample in samples {
            words(o, &[4 + sample.nal.len() as u32]);
        }
    });
    atom(o, b"stco", |o| words(o, &[0, 1, offset]));
}
