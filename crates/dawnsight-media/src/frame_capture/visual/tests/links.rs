use super::super::links::find;
use super::{ffmpeg, fs, sample_clip_frames, VisualLink, RGB_BYTES, WIDTH};

type Image = [u8; RGB_BYTES];

fn rect(image: &mut Image, left: usize, top: usize, width: usize, height: usize, color: [u8; 3]) {
    for y in top..top + height {
        for x in left..left + width {
            let i = 3 * (y * WIDTH + x);
            image[i..i + 3].copy_from_slice(&color);
        }
    }
}

// Two silhouettes share their outline and jacket. The internal markings
// and their relative layout, rather than a single colour, distinguish them.
fn figure(image: &mut Image, left: usize, top: usize, other: bool, wider: usize) {
    rect(image, left + 7, top, 8, 6, [194, 153, 121]);
    rect(image, left, top + 6, 22 + wider, 20, [24, 58, 130]);
    if other {
        rect(image, left + 4, top + 10, 14, 5, [180, 35, 65]);
        rect(image, left + 7, top + 18, 5, 4, [47, 120, 27]);
    } else {
        rect(image, left + 4, top + 10, 5, 5, [240, 190, 20]);
        rect(image, left + 12 + wider, top + 10, 5, 5, [100, 230, 160]);
        rect(image, left + 6, top + 18, 9 + wider, 4, [230, 232, 246]);
    }
}

fn view(background: u8, left: usize, top: usize, other: bool, wider: usize) -> Image {
    let mut image = [background; RGB_BYTES];
    figure(&mut image, left, top, other, wider);
    image
}

fn compare(a: &Image, b: &Image) -> Option<VisualLink> {
    let links = find([a, a, b, b], [false, false, true, false]);
    assert!(links[0].is_none() && links[1].is_none() && links[3].is_none());
    links[2]
}

#[test]
fn links_distinctive_detail_across_position_and_viewpoint_changes() {
    let earlier = view(10, 3, 2, false, 0);
    for width in [0, 1, 2] {
        let later = view(197, 36, 8, false, width);
        let link = compare(&earlier, &later).unwrap();
        assert_eq!(link.earlier_index, 1);
        assert!(link.earlier_xy[0] < 40 && link.later_xy[0] > 55);
        assert!(link.later_xy[1] > link.earlier_xy[1]);
    }
}

#[test]
fn repeated_patterns_and_similar_silhouettes_are_ambiguous() {
    let earlier = view(10, 3, 2, false, 0);
    let mut later = view(197, 36, 8, true, 0);
    assert_eq!(compare(&earlier, &later), None);
    later = view(197, 36, 8, false, 0);
    figure(&mut later, 3, 8, false, 0);
    assert_eq!(compare(&earlier, &later), None);
    assert_eq!(compare(&later, &earlier), None);
}

#[test]
fn flat_flash_or_entire_background_pan_yields_no_local_link() {
    let earlier = view(10, 3, 2, false, 0);
    let mut background = earlier;
    for (i, pixel) in background.as_chunks_mut::<3>().0.iter_mut().enumerate() {
        if i % WIDTH >= 28 {
            *pixel = [(i * 79) as u8, (i * 53) as u8, (i * 31) as u8];
        }
    }
    let mut panned = background;
    for row in panned.as_chunks_mut::<{ WIDTH * 3 }>().0 {
        row.rotate_right(3 * 5);
    }
    assert_eq!(compare(&background, &panned), None);
    assert_eq!(compare(&earlier, &earlier), None);
    assert_eq!(compare(&[0; RGB_BYTES], &[255; RGB_BYTES]), None);
}

#[test]
fn occlusion_can_be_skipped_but_cannot_be_matched() {
    let a = view(10, 3, 2, false, 0);
    let b = view(197, 36, 8, false, 0);
    let blocked = [120; RGB_BYTES];
    let links = find([&a, &blocked, &blocked, &b], [false, true, false, true]);
    assert!(links[..3].iter().all(Option::is_none));
    assert_eq!(links[3].unwrap().earlier_index, 0);
    assert_eq!(find([&a, &a, &b, &b], [false; 4]), [None; 4]);
}

#[test]
#[ignore = "requires local ffmpeg with libx264"]
fn compressed_clip_links_only_the_distinctive_view() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    for other in [false, true] {
        let a = view(10, 3, 2, false, 0);
        let b = view(197, 36, 8, other, 0);
        let mut rgb = Vec::new();
        for frame in [&a, &b] {
            for _ in 0..12 {
                rgb.extend_from_slice(frame);
            }
        }
        fs::write(path.join("input.rgb"), rgb).unwrap();
        ffmpeg(
            path,
            &[
                "-y",
                "-f",
                "rawvideo",
                "-pix_fmt",
                "rgb24",
                "-s",
                "64x36",
                "-r",
                "12",
                "-i",
                "input.rgb",
                "-vf",
                "scale=640:360:flags=neighbor",
                "-pix_fmt",
                "yuv420p",
                "-c:v",
                "libx264",
                "-threads:v",
                "1",
                "clip.mp4",
            ],
        );
        let frames = sample_clip_frames(&fs::read(path.join("clip.mp4")).unwrap(), 2000).unwrap();
        let links = frames
            .iter()
            .enumerate()
            .filter_map(|(i, f)| f.comparison.map(|l| (i, l)))
            .collect::<Vec<_>>();
        eprintln!("other={other}, links={links:?}");
        assert_eq!(links.len(), usize::from(!other));
        if !other {
            let (i, link) = links[0];
            assert!(frames[link.earlier_index].offset_ms < 1000 && frames[i].offset_ms >= 1000);
            assert!(link.earlier_xy[0] < 40 && link.later_xy[0] > 55);
        }
    }
}

#[test]
fn modest_zoom_and_moving_background_keep_the_foreground_cue() {
    let mut a = view(12, 3, 2, false, 0);
    let b = view(200, 36, 7, false, 0);
    let mut zoomed = [200; RGB_BYTES];
    for y in 0..36 {
        for x in 0..WIDTH {
            let i = 3 * (y * WIDTH + x);
            // 10% closer view centred on the jacket, plus a moving backdrop.
            let u = 47 + ((x as i32 - 47) * 10).div_euclid(11);
            let v = 22 + ((y as i32 - 22) * 10).div_euclid(11);
            let j = 3 * (v as usize * WIDTH + u as usize);
            zoomed[i..i + 3].copy_from_slice(&b[j..j + 3]);
        }
    }
    for k in 0..4 {
        rect(&mut a, 29 + k * 8, 0, 4, 36, [84, 105, 135]);
        rect(&mut zoomed, 2 + k * 8, 0, 4, 36, [84, 105, 135]);
    }
    let cue = compare(&a, &zoomed).unwrap();
    assert!(cue.earlier_xy[0] < 40 && cue.later_xy[0] > 55);
}

#[test]
fn two_similar_figures_swap_sides_without_a_position_based_match() {
    let mut a = view(10, 3, 2, false, 0);
    figure(&mut a, 36, 8, true, 0);
    let mut b = view(197, 3, 2, true, 0);
    figure(&mut b, 36, 8, false, 0);
    let cue = compare(&a, &b).unwrap();
    assert_ne!(cue.earlier_xy[0] < 50, cue.later_xy[0] < 50);
}

#[test]
fn swapped_pattern_behind_an_occluder_does_not_bridge_the_gap() {
    let first = view(12, 3, 2, false, 0);
    let blocked = [128; RGB_BYTES];
    let last = view(213, 3, 2, true, 0);
    assert_eq!(
        find(
            [&first, &blocked, &blocked, &last],
            [false, true, false, true]
        ),
        [None; 4]
    );
}
