//! Every frame an incremental update leaves on screen must equal a clean
//! render of that frame: no cell of an earlier frame may survive.

use super::scene::Scene;
use super::view::{Color, Frame, Palette, visible};
use super::vt::Terminal;
use super::{Layout, paint, preview};

/// Play each preview composition on a virtual terminal at about 30 frames a
/// second, with a resize part way, and compare every frame with a clean
/// render of it, optionally on a terminal that draws ambiguous characters
/// wide. Returns how many updates cleared the whole screen.
fn replay(sizes: &[(u16, u16)], ambiguous_wide: bool, wide_layout: bool) -> usize {
    super::view::use_style(false, wide_layout);
    let mut clears = 0;
    let color = Palette {
        subcells: true,
        accent: Some(Color::Theme(36)),
        motion: Some(Color::Rgb(36, 96, 214)),
        held: Some(Color::Rgb(122, 134, 168)),
        warning: Some(Color::Theme(33)),
        attributes: true,
        hints: true,
        headings: None,
    };
    for palette in [Palette::plain(), color] {
        for (title, exhibit) in preview::examples() {
            let scene = Scene::observed(exhibit);
            for &first in sizes {
                // Resize to the next size at the midpoint, as a pane would.
                let second =
                    sizes[(sizes.iter().position(|s| *s == first).unwrap() + 1) % sizes.len()];
                let mut size = first;
                let enter = |vt: &mut Terminal| {
                    vt.ambiguous_wide = ambiguous_wide;
                    // What the screen sends on entry, before any frame.
                    vt.feed(super::ENTER);
                };
                let mut vt = Terminal::new(size.0, size.1);
                enter(&mut vt);
                let mut previous: Option<Frame> = None;
                let stop = scene.stop() + 0.5;
                let steps = (stop * 30.0) as usize;
                for step in 0..=steps {
                    if step == steps / 2 {
                        size = second;
                        vt = Terminal::new(size.0, size.1);
                        enter(&mut vt);
                        previous = None;
                    }
                    let time = step as f64 / 30.0;
                    let frame = scene.frame(size, Some(time), title, Layout::Auto, palette);
                    for line in frame
                        .lines
                        .iter()
                        .filter(|_| !ambiguous_wide || wide_layout)
                    {
                        assert!(
                            usize::from(frame.left) + visible(line) <= usize::from(size.0),
                            "{title} {size:?} at {time:.2}s overflows: {line:?}"
                        );
                    }
                    assert!(usize::from(frame.top) + frame.lines.len() <= usize::from(size.1));
                    let bytes = paint(previous.as_ref(), &frame);
                    if previous.is_some() && bytes.windows(4).any(|w| w == b"\x1b[2J") {
                        clears += 1;
                    }
                    vt.feed(&bytes);
                    let mut clean = Terminal::new(size.0, size.1);
                    enter(&mut clean);
                    clean.feed(&paint(None, &frame));
                    assert_eq!(
                        vt.text(),
                        clean.text(),
                        "{title} {size:?} at {time:.2}s left stale cells"
                    );
                    previous = Some(frame);
                }
            }
        }
    }
    clears
}

const SIZES: [(u16, u16); 5] = [(100, 24), (80, 24), (44, 12), (30, 10), (120, 40)];

#[test]
fn incremental_frames_equal_clean_frames_for_every_composition() {
    assert_eq!(replay(&SIZES, false, false), 0);
}

/// A console in a CJK locale draws East Asian ambiguous characters, which
/// most of the instruments' glyphs are, two cells wide, so lines come out
/// wider than measured. They must be cut off at the edge rather than wrap
/// into the next row and stay there, and no update may clear the screen.
#[test]
fn lines_drawn_wider_than_measured_leave_nothing_behind() {
    assert_eq!(replay(&SIZES[..4], true, false), 0);
}

#[test]
fn wide_layout_fits_and_preserves_label_and_aperture_cells() {
    use super::{Exhibit, Strip};

    assert_eq!(replay(&SIZES, true, true), 0);
    let scene = Scene::observed(Exhibit {
        strips: vec![Strip {
            key: 1,
            title: "MODEL",
            labels: vec!["다른".into(), "漢·e\u{301}·語".into()],
            selected: 1,
            held: false,
            follows: None,
        }],
        ..Exhibit::default()
    });
    let (width, height) = (24, 10);
    let frame = scene.frame(
        (width, height),
        Some(scene.stop()),
        "",
        Layout::Auto,
        Palette::plain(),
    );
    let mut terminal = Terminal::new(width, height);
    terminal.ambiguous_wide = true;
    terminal.feed(super::ENTER);
    terminal.feed(&paint(None, &frame));
    let text = terminal.text();
    let aperture = text.iter().find(|line| line.contains('[')).unwrap();
    assert!(aperture.contains("漢·e\u{301}·語"));
    assert_eq!(aperture.find('['), Some(usize::from(frame.left)));
    assert!(aperture.trim_end().ends_with(']'));
    assert!(
        text.iter()
            .any(|line| line.trim() == "----------------------")
    );
}

#[test]
fn rows_a_smaller_or_moved_frame_leaves_are_erased() {
    let frames = [
        Frame {
            left: 2,
            top: 1,
            lines: vec!["a long first line".into(), "second".into(), "third".into()],
        },
        // Shorter text, fewer rows, further right.
        Frame {
            left: 6,
            top: 2,
            lines: vec!["short".into()],
        },
        // Back left, higher, and with a wide glyph.
        Frame {
            left: 0,
            top: 0,
            lines: vec!["가나 wide".into(), String::new()],
        },
    ];
    let mut vt = Terminal::new(24, 5);
    let mut previous: Option<&Frame> = None;
    for frame in &frames {
        vt.feed(&paint(previous, frame));
        let mut clean = Terminal::new(24, 5);
        clean.feed(&paint(None, frame));
        assert_eq!(vt.text(), clean.text());
        previous = Some(frame);
    }
}
