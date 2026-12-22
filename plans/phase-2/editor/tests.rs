use super::*;
use rune::{Env, Runtime};
#[test]
fn review_round_trip() {
    let mut rt = Runtime::new(Doc::new(), view, (960., 700.), Env::new(false, 2.));
    let frame = |rt: &mut Runtime<Doc>| {
        for _ in 0..10 {
            rt.frame(1. / 60.);
        }
    };
    let click = |rt: &mut Runtime<Doc>, id: &str| {
        frame(rt);
        let (x, y) = rt.find(id).unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        frame(rt);
    };
    let path = std::env::temp_dir().join(format!("rune-demo-{}.md", std::process::id()));
    rt.state.path = path.clone();
    assert_eq!(encode(&rt.state.edit).unwrap(), BODY);
    click(&mut rt, "Find passage");
    assert_eq!(rt.state.edit.selected(), QUOTE);
    click(&mut rt, "Bold");
    click(&mut rt, "Move up");
    let saved=BODY.replace("- Since the warning email, 27% more trials convert.\n- Most cancellations happen on day 13.","- **Most cancellations happen on day 13.**\n- Since the warning email, 27% more trials convert.");
    assert_eq!(encode(&rt.state.edit).unwrap(), saved);
    click(&mut rt, "Undo");
    assert_eq!(
        encode(&rt.state.edit).unwrap(),
        BODY.replace(QUOTE, &format!("**{QUOTE}**"))
    );
    click(&mut rt, "Redo");
    click(&mut rt, "Save");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), saved);
    rt.state = Doc::new();
    rt.state.path = path.clone();
    rt.invalidate();
    click(&mut rt, "Reopen");
    assert_eq!(encode(&rt.state.edit).unwrap(), saved);
    click(&mut rt, "Find passage");
    assert_eq!(rt.state.edit.selected(), QUOTE);
    let before = rt.state.edit.anchor;
    let incoming = saved.replace("Not yet.", "Review tomorrow.");
    std::fs::write(&path, &incoming).unwrap();
    rt.update(|s, _| s.check_revision());
    frame(&mut rt);
    assert!(rt.state.remote);
    assert_eq!(rt.state.edit.anchor, before);
    assert_eq!(rt.state.edit.selected(), QUOTE);
    rt.paste("Corrected.");
    frame(&mut rt);
    assert!(rt.state.edit.text.contains("Corrected."));
    assert!(locate(&rt.state.edit.text).is_none());
    assert!(locate(&format!("{QUOTE}\n{QUOTE}")).is_none());
    click(&mut rt, "Save");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), incoming);
    assert!(rt.state.edit.text.contains("Corrected."));
    click(&mut rt, "Reopen");
    assert_eq!(encode(&rt.state.edit).unwrap(), incoming);
    assert!(!rt.state.remote);
    std::fs::remove_file(path).unwrap();
}
#[test]
fn final_line() {
    let mut rt = Runtime::new(Doc::new(), view, (960., 700.), Env::new(false, 2.));
    let orig = format!("Plain text\n- **{QUOTE}**");
    rt.state.edit = decode(&orig).unwrap();
    for _ in 0..10 {
        rt.frame(1. / 60.);
    }
    let (x, y) = rt.find("editor").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.update(|s, tx| s.act("Move up", tx));
    for _ in 0..10 {
        rt.frame(1. / 60.);
    }
    assert_eq!(
        encode(&rt.state.edit).unwrap(),
        format!("- **{QUOTE}**\nPlain text")
    );
    let undo = || rune::KeyEvent {
        key: rune::Key::Command('z'),
        mods: rune::Mods {
            cmd: true,
            ..Default::default()
        },
    };
    rt.key(undo());
    rt.key_up(undo());
    rt.frame(1. / 60.);
    rt.frame(1. / 60.);
    assert_eq!(encode(&rt.state.edit).unwrap(), orig);
    let heading = format!("## Heading\n- **{QUOTE}**");
    rt.state.edit = decode(&heading).unwrap();
    rt.update(|s, tx| s.act("Move up", tx));
    assert_eq!(rt.state.note, "Moving across headings is unsupported");
    assert_eq!(encode(&rt.state.edit).unwrap(), heading);
}
