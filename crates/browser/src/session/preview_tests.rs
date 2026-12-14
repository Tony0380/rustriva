use super::*;
use crate::saved::Profile;
use tempfile::tempdir;

fn add(session: &mut Session) -> u32 {
    session.add().unwrap();
    session.tab().id
}

fn order(session: &Session) -> Vec<u32> {
    session.space().tabs.iter().map(|t| t.id).collect()
}

fn study_and_work(book: Book, language: &str) -> Session {
    let mut s = Session::from_book(book);
    s.language = language.into();
    s.compact = true;
    let study = s.space().id;
    s.rename_workspace(study, " Study ".into()).unwrap();
    let first = s.tab().id;
    let second = add(&mut s);
    for id in [first, second] {
        let tab = s.get_mut(id).unwrap();
        tab.address = Some("https://example.test/duplicate".into());
        tab.title = "Transient title".into();
    }
    let pin = add(&mut s);
    s.set_pinned(pin, true).unwrap();
    let paper = add(&mut s);
    let notes = add(&mut s);
    s.group_tab(paper, "References".into(), "blue".into())
        .unwrap();
    let group = s.space().groups[0].id;
    s.assign_group(notes, Some(group)).unwrap();
    s.edit_group(group, "Research".into(), "green".into())
        .unwrap();
    s.select(second).unwrap();
    s.collapse_group(group, true).unwrap();
    s.create("Work".into()).unwrap();
    s.switch(study).unwrap();
    assert_eq!(order(&s), [pin, first, second, paper, notes]);
    assert_eq!(s.tab().id, second);
    s
}

#[test]
fn study_and_work_replay_and_reopen_from_the_last_explicit_save() {
    for lang in ["en", "it"] {
        let dir = tempdir().unwrap();
        let (mut profile, book) = Profile::open(dir.path()).unwrap();
        let mut s = study_and_work(book, lang);
        let expected = s.book();
        assert!(expected == study_and_work(Book::default(), lang).book());
        profile.save(&expected).unwrap();
        s.compact = false;
        s.delete_workspace(s.space().id).unwrap();
        drop(profile);

        let (_, book) = Profile::open(dir.path()).unwrap();
        assert!(book == expected);
        let restored = Session::from_book(book);
        let study = restored.space();
        assert_eq!(study.name, "Study");
        assert_eq!(restored.spaces[1].name, "Work");
        assert_eq!(study.selected, 2);
        assert!(study.tabs[0].pinned);
        assert_eq!(study.tabs[1].address, study.tabs[2].address);
        assert_ne!(study.tabs[1].id, study.tabs[2].id);
        assert!(study.tabs.iter().all(|t| t.title.is_empty()));
        assert_eq!(study.groups[0].name, "Research");
        assert_eq!(study.groups[0].color, "green");
        assert!(study.groups[0].collapsed && restored.compact);
    }
}

#[test]
fn pin_reorder_group_and_detach_preserve_selection_and_contiguity() {
    let mut s = Session::from_book(Book::default());
    let a = s.tab().id;
    let b = add(&mut s);
    let c = add(&mut s);
    let d = add(&mut s);
    let e = add(&mut s);
    s.select(b).unwrap();
    s.set_pinned(e, true).unwrap();
    s.set_pinned(a, true).unwrap();
    s.set_pinned(e, false).unwrap();
    assert_eq!(order(&s), [a, e, b, c, d]);
    s.set_pinned(a, false).unwrap();
    s.set_pinned(e, true).unwrap();
    s.group_tab(b, "Notes".into(), "purple".into()).unwrap();
    let group = s.tab().group.unwrap();
    s.assign_group(c, Some(group)).unwrap();
    s.assign_group(a, Some(group)).unwrap();
    assert_eq!(order(&s), [e, b, c, a, d]);
    s.assign_group(c, None).unwrap();
    assert_eq!(order(&s), [e, b, a, c, d]);
    assert_eq!(s.tab().id, b);
    let before = s.book();
    assert!(s.move_tab(d, 2).is_err());
    assert!(s.move_tab(b, usize::MAX).is_err());
    assert!(s.move_tab(e, 1).is_err());
    assert!(s.set_pinned(b, true).is_err());
    assert!(s.assign_group(e, Some(group)).is_err());
    assert!(s.group_tab(e, "Notes".into(), "red".into()).is_err());
    assert!(s.book() == before);

    s.move_tab(b, 2).unwrap();
    assert_eq!(order(&s), [e, a, b, c, d]);
    assert_eq!(s.tab().id, b);
    s.collapse_group(group, true).unwrap();
    assert_eq!(s.tab().id, c);
    s.select(a).unwrap();
    assert!(!s.space().groups[0].collapsed);
    s.close(a).unwrap();
    assert_eq!(s.tab().id, b);
    s.close(b).unwrap();
    assert_eq!(s.tab().id, c);
    assert!(s.space().groups.is_empty());
    assert!(s.assign_group(d, Some(group)).is_err());
}

#[test]
fn closing_the_last_visible_tab_reveals_a_neighbor_and_prunes_empty_groups() {
    let mut s = Session::from_book(Book::default());
    let a = s.tab().id;
    s.group_tab(a, "Only".into(), "orange".into()).unwrap();
    let group = s.tab().group.unwrap();
    assert!(s.collapse_group(group, true).is_err());
    assert!(!s.space().groups[0].collapsed);
    let b = add(&mut s);
    s.collapse_group(group, true).unwrap();
    s.assign_group(b, Some(group)).unwrap();
    assert!(!s.space().groups[0].collapsed);
    s.assign_group(b, None).unwrap();
    s.collapse_group(group, true).unwrap();
    s.close(b).unwrap();
    assert_eq!(s.tab().id, a);
    assert!(!s.space().groups[0].collapsed);
    s.close(a).unwrap();
    assert!(s.space().groups.is_empty());
    assert!(s.tab().id > b);
    assert!(s.close(a).is_err());
}

#[test]
fn collapse_skips_hidden_neighbors_and_reassignment_retires_only_empty_groups() {
    let mut s = Session::from_book(Book::default());
    let a = s.tab().id;
    let b = add(&mut s);
    s.group_tab(b, "Notes".into(), "orange".into()).unwrap();
    let notes = s.tab().group.unwrap();
    let c = add(&mut s);
    s.group_tab(c, "Papers".into(), "yellow".into()).unwrap();
    let papers = s.tab().group.unwrap();
    let d = add(&mut s);
    s.assign_group(d, Some(papers)).unwrap();
    s.select(b).unwrap();
    s.collapse_group(papers, true).unwrap();
    s.collapse_group(notes, true).unwrap();
    assert_eq!(s.tab().id, a);
    s.close(a).unwrap();
    assert_eq!(s.tab().id, b);
    assert!(!s.space().groups[0].collapsed && s.space().groups[1].collapsed);

    s.assign_group(c, Some(notes)).unwrap();
    s.assign_group(d, Some(notes)).unwrap();
    assert_eq!(s.space().groups.len(), 1);
    assert!(s.collapse_group(papers, false).is_err());
    s.select(c).unwrap();
    s.group_tab(c, "Reading".into(), "green".into()).unwrap();
    assert_eq!(order(&s), [b, d, c]);
    assert_eq!(s.tab().id, c);
    assert!(s.tab().group.unwrap() > papers);
}

#[test]
fn deletion_retires_only_the_requested_workspace_and_rejects_stale_commands() {
    let mut s = Session::from_book(Book::default());
    let first = s.space().id;
    let a = s.tab().id;
    let b = add(&mut s);
    s.group_tab(a, "Notes".into(), "grey".into()).unwrap();
    let group = s.space().groups[0].id;
    s.create("Personal".into()).unwrap();
    let current = s.space().id;
    let active = s.tab().id;
    let before = s.book();
    assert!(s.assign_group(active, Some(group)).is_err());
    assert!(s.collapse_group(group, true).is_err());
    assert!(s.move_tab(a, 0).is_err());
    assert!(s.set_pinned(b, true).is_err());
    assert!(s.book() == before);
    assert_eq!(s.delete_workspace(first).unwrap(), [a, b]);
    assert_eq!((s.space().id, s.tab().id), (current, active));
    assert!(s.delete_workspace(current).is_err());
    assert!(s.get_mut(a).is_none());
    let mut s = Session::from_book(s.book());
    s.create("Personal".into()).unwrap();
    let replacement = s.space().id;
    assert!(s.tab().id > active && replacement > current);
    assert!(s.delete_workspace(first).is_err());
    assert!(s.rename_workspace(first, "Again".into()).is_err());
    assert!(s.close(b).is_err());
    s.delete_workspace(replacement).unwrap();
    assert_eq!((s.space().id, s.tab().id), (current, active));
}

#[test]
fn invalid_metadata_and_id_exhaustion_are_atomic() {
    let mut s = Session::from_book(Book::default());
    let tab = s.tab().id;
    let workspace = s.space().id;
    s.group_tab(tab, "é".repeat(40), "red".into()).unwrap();
    let group = s.tab().group.unwrap();
    let before = s.book();
    for bad in [" ", "X\nY", &"é".repeat(41)] {
        assert!(s.rename_workspace(workspace, bad.into()).is_err());
        assert!(s.edit_group(group, bad.into(), "yellow".into()).is_err());
        assert!(s.group_tab(tab, bad.into(), "red".into()).is_err());
    }
    assert!(s.edit_group(group, "OK".into(), "gray".into()).is_err());
    assert!(s.group_tab(tab, "OK".into(), "url()".into()).is_err());
    assert!(s.book() == before);
    s.next = u32::MAX;
    let before = s.book();
    assert!(s.group_tab(tab, "New".into(), "yellow".into()).is_err());
    assert!(s.close(tab).is_err() && s.add().is_err());
    assert!(s.book() == before);
}
