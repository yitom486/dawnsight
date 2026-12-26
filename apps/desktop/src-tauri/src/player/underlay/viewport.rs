//! Physical video bounds within a swapchain shared with window chrome.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Viewport {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl Viewport {
    #[cfg(any(windows, test))]
    pub(super) fn from_logical(
        client: (u32, u32),
        [x, y, width, height]: [f64; 4],
        scale: f64,
    ) -> Option<Self> {
        if width < 2.0 || height < 2.0 || scale <= 0.0 {
            return None;
        }
        // Round the edges, not the lengths. Adjacent logical rectangles then
        // share the same physical edge even at fractional display scales.
        let edge = |v: f64, limit: u32| {
            let px = v * scale;
            px.is_finite()
                .then(|| px.round().clamp(0.0, f64::from(limit)) as u32)
        };
        let left = edge(x, client.0)?;
        let top = edge(y, client.1)?;
        let right = edge(x + width, client.0)?;
        let bottom = edge(y + height, client.1)?;
        if right <= left || bottom <= top {
            return None;
        }
        Some(Self {
            x: left,
            y: top,
            width: right - left,
            height: bottom - top,
        })
    }

    pub(super) fn size(self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub(super) fn fits(self, (width, height): (u32, u32)) -> bool {
        self.x.checked_add(self.width).is_some_and(|x| x <= width)
            && self.y.checked_add(self.height).is_some_and(|y| y <= height)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_fullscreen_and_sidebar_changes_restore_the_exact_rectangle() {
        let window = (1200, 800);
        let rect = [48.0, 44.0, 640.0, 512.0];
        let expected = Viewport {
            x: 60,
            y: 55,
            width: 800,
            height: 640,
        };
        assert_eq!(Viewport::from_logical(window, rect, 1.25), Some(expected));
        let fullscreen =
            Viewport::from_logical((1920, 1080), [0.0, 0.0, 1280.0, 720.0], 1.5).unwrap();
        assert_eq!(fullscreen.size(), (1920, 1080));
        assert!(!fullscreen.fits(window));
        assert_eq!(Viewport::from_logical(window, rect, 1.25), Some(expected));
        let narrow = Viewport::from_logical(window, [48.0, 44.0, 320.0, 512.0], 1.25).unwrap();
        assert_eq!(
            narrow,
            Viewport {
                width: 400,
                ..expected
            }
        );
    }

    #[test]
    fn one_pixel_edges_and_out_of_bounds_coordinates_are_clipped() {
        let area = Viewport::from_logical((800, 600), [1.0, 3.0, 9.0, 7.0], 1.25).unwrap();
        assert_eq!(
            area,
            Viewport {
                x: 1,
                y: 4,
                width: 12,
                height: 9
            }
        );
        let clipped = Viewport::from_logical((800, 600), [-20.0, 21.0, 50.0, 400.0], 2.0).unwrap();
        assert_eq!(
            clipped,
            Viewport {
                x: 0,
                y: 42,
                width: 60,
                height: 558
            }
        );
        assert!(clipped.fits((800, 600)));
        assert!(!clipped.fits((800, 599)));
        assert!(Viewport::from_logical((800, 600), [800.0, 0.0, 90.0, 50.0], 1.0).is_none());
    }

    #[test]
    fn hidden_minimized_and_malformed_rectangles_are_never_submitted() {
        let valid = [0.0, 0.0, 100.0, 100.0];
        for client in [(0, 0), (0, 600), (800, 0)] {
            assert!(Viewport::from_logical(client, valid, 1.0).is_none());
        }
        for scale in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert!(Viewport::from_logical((800, 600), valid, scale).is_none());
        }
        for rect in [
            [0.0, 0.0, 0.0, 0.0],
            [0.0, 0.0, 5.0, -10.0],
            [0.0, 0.0, 1.0, 10.0],
            [0.0, f64::NAN, 5.0, 10.0],
            [0.0, 0.0, f64::INFINITY, 10.0],
            [f64::MAX, 0.0, f64::MAX, 10.0],
        ] {
            assert!(Viewport::from_logical((800, 600), rect, 1.0).is_none());
        }
    }
}
