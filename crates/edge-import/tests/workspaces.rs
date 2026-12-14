use rustriva_core::{
    WorkspaceLabel,
    workspaces::{Catalog, WorkspaceError},
};
use rustriva_edge_import::read_session;

fn label(name: &str) -> WorkspaceLabel {
    WorkspaceLabel {
        name: name.into(),
        color: "teal".into(),
    }
}

#[test]
fn imported_workspace_survives_switch_close_and_reopen_in_memory() {
    let mut source = read_session(include_str!("../../../fixtures/session-v1.json")).unwrap();
    let w = source.remove(0);
    let mut catalog = Catalog::default();
    let id = catalog
        .create(w.workspace.unwrap(), Some(w.layout.clone()))
        .unwrap();
    let first = catalog.save_token().unwrap();
    let blank = catalog.create(label("Study"), None).unwrap();
    assert_eq!(catalog.active(), Some(blank));
    assert_eq!(
        catalog.save_active(first, source[0].layout.clone()),
        Err(WorkspaceError::StaleSave)
    );
    assert!(catalog.open(id).unwrap().layout.as_ref() == Some(&w.layout));
    let current = catalog.save_token().unwrap();
    assert_ne!(first, current);
    assert_eq!(
        catalog.save_active(first, source[0].layout.clone()),
        Err(WorkspaceError::StaleSave)
    );
    assert!(catalog.open(id).unwrap().layout.as_ref() == Some(&w.layout));
    assert_eq!(catalog.save_token(), Some(current));
    assert_eq!(catalog.recent()[0].id, id);
    catalog
        .save_active(current, source[0].layout.clone())
        .unwrap();
    catalog.close();
    assert_eq!(catalog.active(), None);
    assert_eq!(
        catalog.save_active(current, w.layout.clone()),
        Err(WorkspaceError::NoActiveWorkspace)
    );
    assert!(catalog.open(id).unwrap().layout.as_ref() == Some(&source[0].layout));
    assert_eq!(
        catalog.save_active(current, w.layout),
        Err(WorkspaceError::StaleSave)
    );
}

#[test]
fn duplicate_names_are_independent_and_deletion_is_explicit() {
    let mut catalog = Catalog::default();
    let a = catalog.create(label("Study"), None).unwrap();
    let b = catalog.create(label("Study"), None).unwrap();
    assert_ne!(a, b);
    catalog.edit(a, label("Exams")).unwrap();
    assert_eq!(catalog.recent()[0].id, b);
    assert_eq!(catalog.recent()[1].label.name, "Exams");
    catalog.delete(a).unwrap();
    assert_eq!(catalog.active(), Some(b));
    assert_eq!(catalog.open(a).err(), Some(WorkspaceError::UnknownId));
    catalog.delete(b).unwrap();
    assert!(catalog.recent().is_empty());
    assert_eq!(catalog.active(), None);
}

#[test]
fn another_catalog_cannot_select_or_delete_by_foreign_id() {
    let mut home = Catalog::default();
    let mut work = Catalog::default();
    let id = home.create(label("Mail"), None).unwrap();
    let local = work.create(label("Mail"), None).unwrap();
    assert_eq!(work.open(id).err(), Some(WorkspaceError::UnknownId));
    assert_eq!(work.delete(id).err(), Some(WorkspaceError::UnknownId));
    assert_eq!(work.active(), Some(local));
    assert_eq!(
        work.edit(local, label("  ")),
        Err(WorkspaceError::EmptyLabel)
    );
    assert_eq!(work.recent()[0].label.name, "Mail");
}
