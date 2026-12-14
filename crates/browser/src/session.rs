//! Workspace and tab IDs survive explicit saves. Native handles and titles do not.
use crate::saved::{Book, Layout, SavedTab};
use serde::Serialize;

#[derive(Serialize)]
pub struct Tab {
    pub id: u32,
    pub title: String,
    pub address: Option<String>,
}

#[derive(Serialize)]
pub struct Workspace {
    pub id: u32,
    pub name: String,
    pub selected: usize,
    pub tabs: Vec<Tab>,
}

pub struct Session {
    pub language: String,
    pub spaces: Vec<Workspace>,
    pub current: usize,
    next: u32,
}

impl Session {
    /// Restore a validated book without creating a WebView or navigating.
    pub fn from_book(book: Book) -> Self {
        let spaces = book
            .layouts
            .into_iter()
            .map(|layout| Workspace {
                id: layout.id,
                name: layout.name,
                selected: layout.selected,
                tabs: layout
                    .tabs
                    .into_iter()
                    .map(|tab| Tab {
                        id: tab.id,
                        address: tab.address,
                        title: String::new(),
                    })
                    .collect(),
            })
            .collect();
        Self {
            language: book.language,
            current: book.active,
            spaces,
            next: book.issued,
        }
    }

    pub fn book(&self) -> Book {
        Book {
            issued: self.next,
            language: self.language.clone(),
            active: self.current,
            layouts: self
                .spaces
                .iter()
                .map(|space| Layout {
                    id: space.id,
                    name: space.name.clone(),
                    selected: space.selected,
                    tabs: space
                        .tabs
                        .iter()
                        .map(|tab| SavedTab {
                            id: tab.id,
                            address: tab.address.clone(),
                        })
                        .collect(),
                })
                .collect(),
        }
    }

    pub fn space(&self) -> &Workspace {
        &self.spaces[self.current]
    }

    pub fn tab(&self) -> &Tab {
        &self.space().tabs[self.space().selected]
    }

    pub fn get_mut(&mut self, id: u32) -> Option<&mut Tab> {
        self.spaces
            .iter_mut()
            .flat_map(|w| &mut w.tabs)
            .find(|tab| tab.id == id)
    }

    fn count(&self) -> usize {
        self.spaces.iter().map(|w| w.tabs.len()).sum()
    }

    fn blank(&mut self) -> Result<Tab, String> {
        self.next = self
            .next
            .checked_add(1)
            .ok_or("Session ID limit reached.")?;
        Ok(Tab {
            id: self.next,
            title: String::new(),
            address: None,
        })
    }

    pub fn create(&mut self, name: String) -> Result<(), String> {
        let name = name.trim();
        if self.spaces.len() >= 16
            || self.count() >= 48
            || name.is_empty()
            || name.chars().count() > 40
            || name.chars().any(char::is_control)
        {
            return Err("Workspace limit or invalid name.".into());
        }
        self.next
            .checked_add(2)
            .ok_or("Session ID limit reached.")?;
        let tab = self.blank()?;
        self.next = self
            .next
            .checked_add(1)
            .ok_or("Session ID limit reached.")?;
        self.current = self.spaces.len();
        self.spaces.push(Workspace {
            id: self.next,
            name: name.into(),
            selected: 0,
            tabs: vec![tab],
        });
        Ok(())
    }

    pub fn switch(&mut self, id: u32) -> Result<(), String> {
        self.current = self
            .spaces
            .iter()
            .position(|w| w.id == id)
            .ok_or("Unknown workspace.")?;
        Ok(())
    }

    fn index(&self, id: u32) -> Result<usize, String> {
        self.space()
            .tabs
            .iter()
            .position(|tab| tab.id == id)
            .ok_or_else(|| "Unknown tab in this workspace.".into())
    }

    pub fn select(&mut self, id: u32) -> Result<(), String> {
        self.spaces[self.current].selected = self.index(id)?;
        Ok(())
    }

    pub fn add(&mut self) -> Result<(), String> {
        if self.count() >= 48 {
            return Err("Tab limit reached.".into());
        }
        let tab = self.blank()?;
        let space = &mut self.spaces[self.current];
        space.selected = space.tabs.len();
        space.tabs.push(tab);
        Ok(())
    }

    pub fn close(&mut self, id: u32) -> Result<(), String> {
        let index = self.index(id)?;
        if self.space().tabs.len() == 1 {
            let blank = self.blank()?;
            self.spaces[self.current].tabs[0] = blank;
        } else {
            let space = &mut self.spaces[self.current];
            space.tabs.remove(index);
            if index < space.selected || space.selected == space.tabs.len() {
                space.selected -= 1;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closing_a_tab_does_not_recycle_its_host_or_cross_workspaces() {
        let mut session = Session::from_book(Book::default());
        let w = session.space().id;
        let t = session.tab().id;
        session.add().unwrap();
        let other = session.tab().id;
        session.close(t).unwrap();
        assert_eq!(session.tab().id, other);
        session.create("Personal".into()).unwrap();
        assert!(session.select(other).is_err());
        assert!(session.close(other).is_err());
        session.switch(w).unwrap();
        session.close(other).unwrap();
        assert!(session.get_mut(other).is_none());
        assert_ne!(session.tab().id, t);
    }

    #[test]
    fn restore_keeps_duplicate_addresses_and_selection_without_host_state() {
        let mut session = Session::from_book(Book::default());
        let addr = Some("https://example.test/".to_owned());
        let id = session.tab().id;
        session.get_mut(id).unwrap().address = addr.clone();
        session.add().unwrap();
        session.get_mut(session.tab().id).unwrap().address = addr.clone();
        session.select(id).unwrap();
        let restored = Session::from_book(session.book());
        assert_eq!(restored.space().selected, 0);
        assert_eq!(restored.space().tabs[1].address, addr);
        assert_ne!(restored.tab().id, restored.space().tabs[1].id);
    }

    #[test]
    fn restore_keeps_gaps_and_never_reissues_a_closed_tab() {
        let mut s = Session::from_book(Book::default());
        let first = s.tab().id;
        s.create("Study".into()).unwrap();
        let space = s.space().id;
        let tab = s.tab().id;
        s.add().unwrap();
        let closed = s.tab().id;
        s.close(closed).unwrap();
        let mut again = Session::from_book(s.book());
        assert_eq!((again.space().id, again.tab().id), (space, tab));
        assert_eq!(again.spaces[0].tabs[0].id, first);
        again.add().unwrap();
        assert!(again.tab().id > closed);
        again.next = u32::MAX - 1;
        assert!(again.create("Overflow".into()).is_err());
        assert_eq!(again.next, u32::MAX - 1);
    }

    #[test]
    fn limits_fail_before_mutation() {
        let mut s = Session::from_book(Book::default());
        assert!(s.create("  ".into()).is_err());
        for _ in 1..48 {
            s.add().unwrap();
        }
        let id = s.tab().id;
        assert!(s.add().is_err() && s.create("More".into()).is_err());
        assert_eq!(s.tab().id, id);
    }
}
