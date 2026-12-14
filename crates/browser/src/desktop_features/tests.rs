use super::*;
use crate::saved::Book;

#[test]
fn history_uses_exact_strings_and_does_not_accept_addresses_or_extra_fields() {
    for (payload, command) in [
        (
            r#"{"desktop":{"operation":"vertical","enabled":true}}"#,
            Command::Vertical { enabled: true },
        ),
        (
            r#"{"desktop":{"operation":"split","tab":23}}"#,
            Command::Split { tab: 23 },
        ),
        (
            r#"{"desktop":{"operation":"unsplit"}}"#,
            Command::Unsplit {},
        ),
        (
            r#"{"desktop":{"operation":"history"}}"#,
            Command::History {},
        ),
        (
            r#"{"desktop":{"operation":"history_close"}}"#,
            Command::HistoryClose {},
        ),
        (r#"{"desktop":{"operation":"reader"}}"#, Command::Reader {}),
        (
            r#"{"desktop":{"operation":"reader_close"}}"#,
            Command::ReaderClose {},
        ),
    ] {
        assert_eq!(Command::parse(payload).unwrap(), Some(command));
        assert!(serde_json::from_str::<rustriva_mcp::Action>(payload).is_err());
    }
    let open = r#"{"desktop":{"operation":"history_open","entry":"9007199254740993"}}"#;
    assert_eq!(
        Command::parse(open).unwrap(),
        Some(Command::HistoryOpen {
            entry: 9_007_199_254_740_993,
        })
    );
    let clear = r#"{"desktop":{"operation":"history_clear","revision":"0"}}"#;
    assert_eq!(
        Command::parse(clear).unwrap(),
        Some(Command::HistoryClear { revision: 0 })
    );
    for rejected in [
        r#"{"desktop":{"operation":"history_open","entry":7}}"#,
        r#"{"desktop":{"operation":"history_open","entry":"0"}}"#,
        r#"{"desktop":{"operation":"history_open","entry":"01"}}"#,
        r#"{"desktop":{"operation":"history_open","entry":"+1"}}"#,
        r#"{"desktop":{"operation":"history_open","entry":"18446744073709551616"}}"#,
        r#"{"desktop":{"operation":"history_open","entry":"3","url":"https://example.test/"}}"#,
        r#"{"desktop":{"operation":"history_clear"}}"#,
        r#"{"desktop":{"operation":"reader","tab":3}}"#,
        r#"{"desktop":{"operation":"unsplit"},"path":"synthetic"}"#,
    ] {
        assert!(Command::parse(rejected).is_err(), "{rejected}");
    }
    assert!(Command::parse("back").unwrap().is_none());
    assert!(serde_json::from_str::<rustriva_mcp::Action>(open).is_err());
    assert!(serde_json::from_str::<rustriva_mcp::Action>(clear).is_err());
}

#[test]
fn split_preserves_duplicate_occurrences_and_retires_across_workspace_round_trip() {
    let mut features = DesktopFeatures::default();
    let mut session = Session::from_book(Book::default());
    let first_workspace = session.space().id;
    let first = session.tab().id;
    session.add().unwrap();
    let second = session.tab().id;
    for tab in [first, second] {
        session.get_mut(tab).unwrap().address = Some("https://example.test/equal".into());
    }
    assert!(!features.split(&session, 0));
    assert!(!features.split(&session, second));
    assert!(features.split(&session, first));
    assert_eq!(features.panes(&session), Some([second, first]));
    let restored = Session::from_book(session.book());
    assert_eq!(restored.tab().id, second);
    assert_eq!(restored.space().tabs[0].id, first);
    assert_eq!(
        restored.space().tabs[0].address,
        restored.space().tabs[1].address,
    );
    assert!(DesktopFeatures::default().panes(&restored).is_none());
    session.select(first).unwrap();
    features.reconcile(&session);
    assert_eq!(features.panes(&session), Some([first, second]));
    session.create("Reading".into()).unwrap();
    features.reconcile(&session);
    session.switch(first_workspace).unwrap();
    assert_eq!(session.tab().id, first);
    assert_eq!(features.panes(&session), None);

    assert!(features.split(&session, second));
    session.close(second).unwrap();
    features.reconcile(&session);
    assert_eq!(features.panes(&session), None);
}

#[test]
fn switches_to_other_tab_and_invalid_pairs_leave_saved_layout_untouched() {
    let mut features = DesktopFeatures::default();
    let mut session = Session::from_book(Book::default());
    let first = session.tab().id;
    session.add().unwrap();
    let second = session.tab().id;
    session.add().unwrap();
    let third = session.tab().id;
    let saved = session.book();
    assert!(features.split(&session, first));
    features.unsplit();
    assert!(features.split(&session, first));
    assert!(session.book() == saved);
    session.select(second).unwrap();
    features.reconcile(&session);
    session.select(third).unwrap();
    assert_eq!(features.panes(&session), None);
}

#[test]
fn reader_accepts_once_and_rejects_late_answers_across_reentry() {
    let mut features = DesktopFeatures::default();
    let mut session = Session::from_book(Book::default());
    let first = Scope::current(&session);
    let old = features.reader.begin(first).unwrap();
    session.add().unwrap();
    features.reconcile(&session);
    session.select(first.tab).unwrap();
    features.reconcile(&session);
    assert!(!features.reader.accept(first, old, "Old", "Late answer"));

    let next = features.reader.begin(first).unwrap();
    assert_ne!(old, next);
    assert!(!features.reader.awaiting(first, old));
    assert!(features.reader.awaiting(first, next));
    assert!(!features.reader.accept(first, old, "Old", "Late answer"));
    assert!(
        features
            .reader
            .accept(first, next, "  Title\r\n  ", " <script>\nread\tme\x00 ")
    );
    let document = features.reader.document().unwrap();
    assert!(!features.reader.awaiting(first, next));
    assert_eq!(document.title, "Title");
    assert_eq!(document.text, "<script>\nread\tme");
    assert!(!features.reader.accept(first, next, "Replay", "Overwrite"));
    features.reader.close();
    assert!(features.reader.document().is_none());
}

#[test]
fn reader_limits_unicode_and_the_pending_slot_cannot_be_revived() {
    let scope = Scope {
        workspace: 3,
        tab: 4,
    };
    let mut reader = Reader::default();
    let token = reader.begin(scope).unwrap();
    assert!(!reader.accept(scope, token, "Empty", "\r\n\x00"));
    assert!(!reader.accept(scope, token, "Late", "Readable"));
    let token = reader.begin(scope).unwrap();
    let text = "à".repeat(MAX_READER_TEXT + 1);
    let title = "界".repeat(MAX_READER_TITLE + 1);
    assert!(reader.accept(scope, token, &title, &text));
    let document = reader.document().unwrap();
    assert_eq!(document.text.chars().count(), MAX_READER_TEXT);
    assert_eq!(document.title.chars().count(), MAX_READER_TITLE);
    reader.issued = u64::MAX;
    assert!(reader.begin(scope).is_none());
    assert!(reader.document().is_none());
}

#[test]
fn layout_keeps_child_bounds_nonoverlapping_at_preview_sizes() {
    assert_eq!(
        content_geometry(560, true, true),
        ContentGeometry {
            x: 192,
            primary_width: 183,
            secondary: Some((376, 184)),
        }
    );
    assert_eq!(
        content_geometry(560, false, false),
        ContentGeometry {
            x: 0,
            primary_width: 560,
            secondary: None,
        }
    );
    for width in [0, 1, 2, 191, 192, 193, 194, 195, 560, 1280, u32::MAX] {
        for vertical in [true, false] {
            let layout = content_geometry(width, vertical, true);
            assert_ne!(layout.primary_width, 0);
            let end = layout.x + layout.primary_width;
            if let Some((x, size)) = layout.secondary {
                assert_eq!(x, end + 1);
                assert_ne!(size, 0);
                assert_eq!(x + size, width.max(1));
            } else {
                assert_eq!(end, width.max(1));
            }
        }
    }
}
