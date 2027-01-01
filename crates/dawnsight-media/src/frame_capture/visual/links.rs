//! Local appearance cues across a large visual change. These comparisons
//! relate regions of the four exported images, never entities or identities.
use super::{HEIGHT, RGB_BYTES, WIDTH};

const RADIUS: usize = 3;
const SIDE: usize = 2 * RADIUS + 1;
const VALUES: usize = SIDE * SIDE * 3;
const MAX_POINTS: usize = 48;
type Frame = [u8; RGB_BYTES];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct VisualLink {
    /// Zero-based index in the four images. Coordinates are percentages
    /// from the upper left, independent of the full-resolution aspect ratio.
    pub earlier_index: usize,
    pub earlier_xy: [u8; 2],
    pub later_xy: [u8; 2],
}

#[derive(Clone, Copy)]
struct Point {
    x: i32,
    y: i32,
}

impl Point {
    fn distance(self, other: Self) -> i32 {
        (self.x - other.x).abs().max((self.y - other.y).abs())
    }

    fn percent(self) -> [u8; 2] {
        [
            ((self.x * 100 + 50) / WIDTH as i32) as u8,
            ((self.y * 100 + 50) / HEIGHT as i32) as u8,
        ]
    }
}

struct Feature {
    point: Point,
    patch: [u8; VALUES],
}

// Prefer corners over long edges. A corner has contrast along both axes
// within a small neighbourhood, even on monochrome footage.
fn features(rgb: &Frame) -> Vec<Feature> {
    let pixels = rgb.as_chunks::<3>().0;
    let mut corners = Vec::new();
    for y in RADIUS..HEIGHT - RADIUS {
        for x in RADIUS..WIDTH - RADIUS {
            let center = y * WIDTH + x;
            let contrast = |stride: usize| -> u32 {
                let mut sum = 0;
                for i in [center - WIDTH, center, center + WIDTH] {
                    for j in i - 1..=i + 1 {
                        for (left, right) in pixels[j - stride].into_iter().zip(pixels[j + stride])
                        {
                            sum += u32::from(left.abs_diff(right));
                        }
                    }
                }
                sum
            };
            let strength = contrast(1).min(contrast(WIDTH));
            if strength >= 27 * 24 {
                corners.push((
                    strength,
                    Point {
                        x: x as i32,
                        y: y as i32,
                    },
                ));
            }
        }
    }
    corners.sort_by_key(|&(strength, _)| std::cmp::Reverse(strength));
    let mut result: Vec<Feature> = Vec::new();
    for (_, point) in corners {
        if result
            .iter()
            .any(|f| f.point.distance(point) <= RADIUS as i32)
        {
            continue;
        }
        let mut patch = [0; VALUES];
        for (dy, row) in patch
            .as_chunks_mut::<{ SIDE * 3 }>()
            .0
            .iter_mut()
            .enumerate()
        {
            let start = ((point.y as usize + dy - RADIUS) * WIDTH + point.x as usize - RADIUS) * 3;
            row.copy_from_slice(&rgb[start..start + SIDE * 3]);
        }
        result.push(Feature { point, patch });
        if result.len() == MAX_POINTS {
            break;
        }
    }
    result
}

#[derive(Clone, Copy, Default)]
struct Nearest {
    best: Option<(usize, usize)>,
    second: Option<usize>,
}

impl Nearest {
    fn consider(&mut self, index: usize, cost: usize) {
        if self.best.is_none_or(|(_, best)| cost < best) {
            self.second = self.best.map(|(_, old)| old);
            self.best = Some((index, cost));
        } else if self.second.is_none_or(|old| cost < old) {
            self.second = Some(cost);
        }
    }

    fn unique(&self) -> Option<usize> {
        let (index, best) = self.best?;
        let second = self.second?;
        // Require both absolute similarity and a clear margin over lookalikes.
        (best <= VALUES * 16 && (best + 2 * VALUES) * 4 < second * 3).then_some(index)
    }
}

#[derive(Clone, Copy)]
struct Pair {
    from: Point,
    to: Point,
}

impl Pair {
    fn shift(self) -> Point {
        Point {
            x: self.to.x - self.from.x,
            y: self.to.y - self.from.y,
        }
    }
}

fn mutual_pairs(left: &[Feature], right: &[Feature]) -> Vec<Pair> {
    let mut forward = [Nearest::default(); MAX_POINTS];
    let mut reverse = [Nearest::default(); MAX_POINTS];
    for (i, a) in left.iter().enumerate() {
        for (j, b) in right.iter().enumerate() {
            let cost = a
                .patch
                .iter()
                .zip(&b.patch)
                .map(|(x, y)| usize::from(x.abs_diff(*y)))
                .sum();
            forward[i].consider(j, cost);
            reverse[j].consider(i, cost);
        }
    }
    left.iter()
        .enumerate()
        .filter_map(|(i, a)| {
            let j = forward[i].unique()?;
            (reverse[j].unique() == Some(i)).then_some(Pair {
                from: a.point,
                to: right[j].point,
            })
        })
        .collect()
}

// Reject a global pan or repeated shot: the same shift explains most of
// the overlapping picture. A local detail alone cannot explain the view.
fn global_shift(a: &Frame, b: &Frame, shift: Point) -> bool {
    let mut overlap = 0;
    let mut similar = 0;
    for y in 0..HEIGHT as i32 {
        for x in 0..WIDTH as i32 {
            let (u, v) = (x + shift.x, y + shift.y);
            if !(0..WIDTH as i32).contains(&u) || !(0..HEIGHT as i32).contains(&v) {
                continue;
            }
            let i = (y as usize * WIDTH + x as usize) * 3;
            let j = (v as usize * WIDTH + u as usize) * 3;
            overlap += 1;
            similar += i32::from((0..3).all(|c| a[i + c].abs_diff(b[j + c]) < 28));
        }
    }
    similar * 4 >= overlap * 3
}

struct Match {
    pair: Pair,
    support: usize,
}

fn compare(a: &Frame, b: &Frame, left: &[Feature], right: &[Feature]) -> Option<Match> {
    let pairs = mutual_pairs(left, right);
    let mut best = None;
    let mut support = 2;
    for anchor in &pairs {
        let group = pairs
            .iter()
            .filter(|p| {
                p.from.distance(anchor.from) <= 12 && p.shift().distance(anchor.shift()) <= 2
            })
            .collect::<Vec<_>>();
        if group.len() <= support {
            continue;
        }
        // A single repeated edge, bar or line of text is not enough.
        let spread = group.iter().any(|p| {
            group.iter().any(|q| {
                let area = |origin: Point, u: Point, v: Point| {
                    ((u.x - origin.x) * (v.y - origin.y) - (u.y - origin.y) * (v.x - origin.x))
                        .abs()
                };
                area(anchor.from, p.from, q.from) >= 16 && area(anchor.to, p.to, q.to) >= 16
            })
        });
        if !spread {
            continue;
        }
        let center = |get: fn(&Pair) -> Point| Point {
            x: group.iter().map(|p| get(p).x).sum::<i32>() / group.len() as i32,
            y: group.iter().map(|p| get(p).y).sum::<i32>() / group.len() as i32,
        };
        best = Some(Pair {
            from: center(|p| p.from),
            to: center(|p| p.to),
        });
        support = group.len();
    }
    best.filter(|pair| !global_shift(a, b, pair.shift()))
        .map(|pair| Match { pair, support })
}

pub(super) fn find(frames: [&Frame; 4], changes: [bool; 4]) -> [Option<VisualLink>; 4] {
    let mut links = [None; 4];
    if !changes.contains(&true) {
        return links;
    }
    let points = frames.map(features);
    // Try neighbours first. Bridge an intervening view only where it adds
    // evidence, and never repeat a hint for the same transition.
    let mut covered = [false; 4];
    for gap in 1..4 {
        for later in gap..4 {
            let earlier = later - gap;
            if links[later].is_some() || !(earlier + 1..=later).any(|i| changes[i] && !covered[i]) {
                continue;
            }
            if let Some(Match { pair, .. }) = compare(
                frames[earlier],
                frames[later],
                &points[earlier],
                &points[later],
            ) {
                links[later] = Some(VisualLink {
                    earlier_index: earlier,
                    earlier_xy: pair.from.percent(),
                    later_xy: pair.to.percent(),
                });
                covered[earlier + 1..=later].fill(true);
            }
        }
    }
    links
}

/// Compare the current view with a historical candidate, using the same
/// ambiguity and geometry checks as the four-image comparison. A repeated
/// whole view is useful for recall even though V3 suppresses pan hints.
pub(super) struct Reference<'a> {
    frame: &'a Frame,
    points: Vec<Feature>,
}

impl<'a> Reference<'a> {
    pub(super) fn new(frame: &'a Frame) -> Self {
        Self {
            frame,
            points: features(frame),
        }
    }

    pub(super) fn score(&self, earlier: &Frame) -> Option<(usize, super::Similarity)> {
        if self.points.len() < 3 {
            return None;
        }
        let left = features(earlier);
        if left.len() < 3 {
            return None;
        }
        let error: usize = self
            .frame
            .iter()
            .zip(earlier)
            .map(|(a, b)| usize::from(a.abs_diff(*b)))
            .sum();
        if error <= 10 * RGB_BYTES && mutual_pairs(&left, &self.points).len() >= 3 {
            return Some((2 * RGB_BYTES - error / 10, super::Similarity::View));
        }
        let matched = compare(earlier, self.frame, &left, &self.points)?;
        Some((
            matched.support,
            super::Similarity::Detail {
                earlier: matched.pair.from.percent(),
                recent: matched.pair.to.percent(),
            },
        ))
    }
}
