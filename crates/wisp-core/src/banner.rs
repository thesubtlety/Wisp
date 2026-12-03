//! Where a floating banner goes: the top centre of the screen in use.
//!
//! Pure geometry, so it is tested without a display. Coordinates are screen points with the
//! origin at the bottom left of the primary screen and y growing upward (the macOS convention).
//! The app shell reads the real screens and the pointer, calls [`place`], and moves the window.

/// A rectangle in screen points. `x` and `y` are its bottom-left corner.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Rect {
    fn top(&self) -> f64 {
        self.y + self.height
    }

    /// Edges count as inside: the pointer reports the top edge of a screen as `y == top`.
    fn contains(&self, (x, y): (f64, f64)) -> bool {
        x >= self.x && x <= self.x + self.width && y >= self.y && y <= self.top()
    }
}

/// One display.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Screen {
    /// The whole display.
    pub frame: Rect,
    /// Height taken at the top by the menu bar or a camera notch. The banner goes below it.
    pub top_inset: f64,
}

/// The frame for a banner of `width` × `height` points: centred on the screen that holds
/// `pointer`, with its top edge directly below that screen's top inset. When the pointer is on no
/// screen the first screen is used. `None` when there is no screen at all.
pub fn place(screens: &[Screen], pointer: (f64, f64), width: f64, height: f64) -> Option<Rect> {
    let screen = screens
        .iter()
        .find(|screen| screen.frame.contains(pointer))
        .or_else(|| screens.first())?;
    let frame = screen.frame;
    Some(Rect {
        // A banner wider than the screen starts at the screen's left edge, not off it.
        x: frame.x + ((frame.width - width) / 2.0).max(0.0),
        y: frame.top() - screen.top_inset - height,
        width,
        height,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A laptop screen with a notch, and an external display to its left that sits lower.
    fn screens() -> Vec<Screen> {
        vec![
            Screen {
                frame: Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 1800.0,
                    height: 1169.0,
                },
                top_inset: 39.0,
            },
            Screen {
                frame: Rect {
                    x: -2560.0,
                    y: -271.0,
                    width: 2560.0,
                    height: 1440.0,
                },
                top_inset: 30.0,
            },
        ]
    }

    #[test]
    fn centres_the_banner_below_the_top_inset_of_the_pointer_screen() {
        let frame = place(&screens(), (900.0, 500.0), 500.0, 88.0).expect("a screen");
        assert_eq!(
            frame,
            Rect {
                x: 650.0,                // (1800 - 500) / 2
                y: 1169.0 - 39.0 - 88.0, // top of screen, minus the notch, minus the banner
                width: 500.0,
                height: 88.0,
            }
        );
    }

    #[test]
    fn follows_the_pointer_to_another_screen() {
        let frame = place(&screens(), (-1000.0, 100.0), 500.0, 88.0).expect("a screen");
        assert_eq!(frame.x, -2560.0 + 1030.0); // (2560 - 500) / 2 from that screen's left edge
        assert_eq!(frame.y, (-271.0 + 1440.0) - 30.0 - 88.0);
    }

    #[test]
    fn the_top_edge_of_a_screen_belongs_to_it() {
        // The pointer at the very top of the external display reports y == top of that screen.
        let frame = place(&screens(), (-1000.0, 1169.0), 500.0, 88.0).expect("a screen");
        assert_eq!(frame.x, -2560.0 + 1030.0);
    }

    #[test]
    fn uses_the_first_screen_when_the_pointer_is_on_none() {
        let frame = place(&screens(), (5000.0, 5000.0), 500.0, 88.0).expect("a screen");
        assert_eq!(frame.x, 650.0);
    }

    #[test]
    fn a_banner_wider_than_the_screen_starts_at_its_left_edge() {
        let frame = place(&screens(), (900.0, 500.0), 2000.0, 88.0).expect("a screen");
        assert_eq!(frame.x, 0.0);
    }

    #[test]
    fn no_screens_no_frame() {
        assert_eq!(place(&[], (0.0, 0.0), 500.0, 88.0), None);
    }
}
