//! Where the drawn text and the model's text part ways. What is read of Markdown is tested with
//! the model, in `hyperidle_editor`.

use super::*;

#[test]
fn a_tab_in_code_is_eight_places_wide() {
    let blocks = parse("```\n\ta\tb\n```");
    let code = &blocks[0];
    for (offset, shown) in [(0, 0), (1, 8), (2, 9), (3, 17), (4, 18)] {
        assert_eq!(shown_offset(code, offset), shown);
        assert_eq!(block_offset(code, shown), offset);
    }
    assert_eq!(block_offset(code, 4), 0);
}

#[test]
fn a_table_column_keeps_its_alignment() {
    let blocks = parse("| a | b |\n|:-:|--:|\n| 1 | 2 |");
    let aligns: Vec<Column> = blocks
        .iter()
        .filter_map(|b| match b.path.last() {
            Some(Frame::Cell { align, .. }) => Some(*align),
            _ => None,
        })
        .collect();
    assert_eq!(
        aligns,
        [Column::Center, Column::End, Column::Center, Column::End]
    );
}

#[test]
fn link_underline_turns_ink_under_selection() {
    let ink = Color::srgb(0x111111);
    let make = |r| TextDecoration::underline(r).offset(3.);

    // Selection overlapping the middle of a link splits into default, ink, default.
    let mut lines = Vec::new();
    push_decoration(&mut lines, 4..12, Some(&(6..9)), ink, make);
    assert_eq!(lines.len(), 3);
    assert_eq!(
        (lines[0].range(), lines[0].decoration_color()),
        (4..6, None)
    );
    assert_eq!(
        (lines[1].range(), lines[1].decoration_color()),
        (6..9, Some(ink))
    );
    assert_eq!(
        (lines[2].range(), lines[2].decoration_color()),
        (9..12, None)
    );

    // Selection covering the whole link gives one ink underline.
    let mut lines = Vec::new();
    push_decoration(&mut lines, 4..12, Some(&(0..20)), ink, make);
    assert_eq!(lines.len(), 1);
    assert_eq!(
        (lines[0].range(), lines[0].decoration_color()),
        (4..12, Some(ink))
    );

    // Disjoint selection leaves the link underline untouched.
    let mut lines = Vec::new();
    push_decoration(&mut lines, 4..12, Some(&(0..4)), ink, make);
    assert_eq!(lines.len(), 1);
    assert_eq!(
        (lines[0].range(), lines[0].decoration_color()),
        (4..12, None)
    );
}
