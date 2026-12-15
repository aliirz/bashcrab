use super::*;
fn editor(text: &str) -> Editor {
    let mut e = Editor::state(text.into(), "model · confirm\nproject".into());
    e.caps = DisplayCaps::plain();
    e.width = 80;
    e.height = 24;
    e.history.clear();
    e
}
fn press(e: &mut Editor, code: KeyCode) -> Option<Input> {
    e.handle(Event::Key(KeyEvent::new(code, KeyModifiers::NONE)), false)
}
fn ctrl(c: char) -> Event {
    Event::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL))
}

#[test]
fn pending_activity_and_overlay_share_one_clipped_region() {
    let mut e = editor("猫".repeat(40).as_str());
    e.activity = "Running\n\x1b[2Jtest".into();
    e.pending = vec!["first\nsecond".into(); 6];
    e.yolo = true;
    let (rows, _) = e.layout();
    let rendered = rows.join("\n");
    assert!(rendered.contains("Running test"));
    assert!(rendered.contains("YOLO"));
    assert!(rendered.ends_with("model · confirm\nproject"));
    for h in 3..24 {
        e.width = 12;
        e.height = h;
        let (rows, (row, col)) = e.layout();
        assert!(rows.len() < h);
        assert!(row < rows.len());
        assert!(col < e.width);
        for s in rows {
            assert!(!s.contains(['\n', '\x1b']));
            assert!(unicode_width::UnicodeWidthStr::width(s.as_str()) < e.width);
        }
    }
    e.overlay = vec!["Inspect".into(), "\x1b[2Jhello\nworld".into()];
    assert_eq!(e.layout().0, ["Inspect", "hello world"]);
}

#[test]
fn approval_selection_never_applies_to_destructive_commands() {
    let mut e = editor("");
    e.approval = true;
    e.approval_shortcuts = true;
    assert!(e.layout().0.join(" ").contains("Run once"));
    press(&mut e, KeyCode::Down);
    assert_eq!(
        press(&mut e, KeyCode::Enter),
        Some(Input::Submit("e".into()))
    );
    e.allow_edit = false;
    press(&mut e, KeyCode::Down);
    assert_eq!(press(&mut e, KeyCode::Enter), Some(Input::Cancel));
    e.approval_shortcuts = false;
    assert!(!e.layout().0.join(" ").contains("Run once"));
    press(&mut e, KeyCode::Down);
    assert_eq!(
        press(&mut e, KeyCode::Enter),
        Some(Input::Submit(String::new()))
    );
}

#[test]
fn mentions_insert_a_relative_path_without_reading_its_contents() {
    let mut e = editor("review @smrs");
    e.paths
        .set(vec!["src/main.rs".into(), "tests/other.rs".into()])
        .unwrap();
    assert!(e.layout().0.join(" ").contains("src/main.rs"));
    press(&mut e, KeyCode::Tab);
    assert_eq!(e.text, "review @src/main.rs ");
    e.replace("mail@example.org".into());
    assert!(e.choices().is_empty());
}

#[test]
fn palette_and_search_support_selection_before_submit() {
    let mut e = editor("/");
    assert!(e.layout().0.join(" ").contains("Choose a model"));
    press(&mut e, KeyCode::Down);
    assert_eq!(press(&mut e, KeyCode::Tab), None);
    assert_eq!(e.text, "/confirm");
    e.history = vec![
        "first test".into(),
        "second test".into(),
        "unrelated".into(),
    ];
    e.handle(ctrl('r'), false);
    press(&mut e, KeyCode::Char('T'));
    press(&mut e, KeyCode::Char('E'));
    press(&mut e, KeyCode::Char('S'));
    assert_eq!(e.text, "second test");
    press(&mut e, KeyCode::Down);
    assert_eq!(e.text, "first test");
    press(&mut e, KeyCode::Esc);
    assert_eq!(e.text, "/confirm");
}

#[test]
fn large_paste_folds_only_in_normal_drafts_and_follow_up_is_explicit() {
    let mut e = editor("review ");
    let paste = "猫\n".repeat(80);
    e.handle(Event::Paste(paste.clone()), true);
    assert!(e.layout().0.join("").contains("[Pasted 80 lines]"));
    press(&mut e, KeyCode::Char('?'));
    assert_eq!(
        e.handle(ctrl('f'), true),
        Some(Input::Submit(format!("review {paste}?")))
    );
    assert!(e.follow_up);
    e.replace("!!".into());
    e.handle(Event::Paste(paste), false);
    assert!(!e.layout().0.join("").contains("[Pasted"));
    assert!(press(&mut e, KeyCode::Enter).is_some());
    assert!(!e.follow_up);
}

#[test]
fn png_payload_is_restored_on_submit_and_never_injected_into_shell_commands() {
    let message="look <MSWEA_MULTIMODAL_CONTENT><CONTENT_TYPE>image_url</CONTENT_TYPE>data:image/png;base64,QUJD</MSWEA_MULTIMODAL_CONTENT>";
    let mut e = editor(message);
    assert!(e.text.starts_with("look [PNG "));
    assert_eq!(e.draft(), message);
    assert_eq!(
        press(&mut e, KeyCode::Enter),
        Some(Input::Submit(message.into()))
    );
    e.replace(message.into());
    press(&mut e, KeyCode::Home);
    press(&mut e, KeyCode::Char('!'));
    assert_eq!(press(&mut e, KeyCode::Enter), None);
    assert!(e.notice.is_some());
}

fn key(code: KeyCode, mods: KeyModifiers) -> Event {
    Event::Key(KeyEvent::new(code, mods))
}
#[test]
fn approval_shortcuts_only_apply_to_empty_drafts() {
    let mut e = Editor::state(String::new(), String::new());
    e.approval_shortcuts = true;
    for c in ['a', 'e'] {
        assert_eq!(
            e.handle(key(KeyCode::Char(c), KeyModifiers::NONE), false),
            Some(Input::Submit(c.to_string()))
        );
    }
    e.handle(Event::Paste("add a test".into()), false);
    e.handle(key(KeyCode::Char('e'), KeyModifiers::NONE), false);
    assert_eq!(
        e.handle(key(KeyCode::Enter, KeyModifiers::NONE), false),
        Some(Input::Submit("add a teste".into()))
    );
    e.approval_shortcuts = false;
    assert_eq!(
        e.handle(key(KeyCode::Char('y'), KeyModifiers::NONE), false),
        None
    );
    assert_eq!(
        e.handle(key(KeyCode::Enter, KeyModifiers::NONE), false),
        Some(Input::Submit("y".into()))
    );
}

#[test]
fn width_and_editing_preserve_utf8_and_terminal_controls_are_removed() {
    assert_eq!(fit_width("猫ab", 3), "猫a");
    let mut e = Editor::state("café猫".into(), String::new());
    e.handle(key(KeyCode::Backspace, KeyModifiers::NONE), false);
    assert_eq!(e.text, "café");
    e.handle(key(KeyCode::Char('a'), KeyModifiers::CONTROL), false);
    e.handle(Event::Paste("first\n".into()), false);
    assert_eq!(e.text, "first\ncafé");
    e.approval = true;
    assert_eq!(
        e.handle(key(KeyCode::Esc, KeyModifiers::NONE), false),
        Some(Input::Cancel)
    );
    e.history = vec!["old question".into()];
    e.replace(String::new());
    e.handle(key(KeyCode::Up, KeyModifiers::NONE), false);
    assert_eq!(e.text, "old question");
    e.replace("/conf".into());
    e.handle(key(KeyCode::Tab, KeyModifiers::NONE), false);
    assert_eq!(e.text, "/confirm");
    e.replace("draft".into());
    e.handle(key(KeyCode::Char('r'), KeyModifiers::CONTROL), false);
    e.handle(key(KeyCode::Char('o'), KeyModifiers::NONE), false);
    assert_eq!(e.text, "old question");
    e.handle(key(KeyCode::Esc, KeyModifiers::NONE), false);
    assert_eq!(e.text, "draft");
}

#[test]
fn submit_newlines_paste_clear_and_exit() {
    let mut e = Editor::state(String::new(), String::new());
    e.handle(Event::Paste("first\nsecond\nthird".into()), false);
    assert_eq!(e.text, "first\nsecond\nthird");
    assert_eq!(
        e.handle(key(KeyCode::Enter, KeyModifiers::NONE), false),
        Some(Input::Submit("first\nsecond\nthird".into()))
    );
    for (code, mods) in [
        (KeyCode::Enter, KeyModifiers::SHIFT),
        (KeyCode::Enter, KeyModifiers::ALT),
        (KeyCode::Char('j'), KeyModifiers::CONTROL),
    ] {
        assert_eq!(e.handle(key(code, mods), false), None);
    }
    assert_eq!(e.text, "\n\n\n");
    e.replace("line\\".into());
    e.handle(key(KeyCode::Enter, KeyModifiers::NONE), false);
    assert_eq!(e.text, "line\n");
    e.handle(key(KeyCode::Char('c'), KeyModifiers::CONTROL), false);
    assert!(e.text.is_empty());
    assert_eq!(
        e.handle(key(KeyCode::Char('d'), KeyModifiers::CONTROL), false),
        Some(Input::Exit)
    );
    assert_eq!(
        e.handle(key(KeyCode::Esc, KeyModifiers::NONE), true),
        Some(Input::Interrupt)
    );
}

#[test]
fn raw_command_edits_keep_long_pastes_visible() {
    let mut e = editor("");
    e.editing_command = true;
    e.handle(Event::Paste("printf test\n".repeat(9)), false);
    assert!(!e.layout().0.join("").contains("[Pasted"));
    e.replace("/".into());
    assert!(e.choices().is_empty());
    e.replace("@test".into());
    assert!(e.choices().is_empty());
}

#[test]
fn slash_prefix_enter_completes_before_submitting() {
    let mut e = editor("/he");
    assert_eq!(press(&mut e, KeyCode::Enter), None);
    assert_eq!(e.text, "/help");
    assert_eq!(
        press(&mut e, KeyCode::Enter),
        Some(Input::Submit("/help".into()))
    );
    e.replace("/y".into());
    assert_eq!(
        press(&mut e, KeyCode::Enter),
        Some(Input::Submit("/y".into()))
    );
}
