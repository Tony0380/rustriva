//! Callback admission for a single authenticated host session and immutable
//! membership snapshot. Capture issued tokens at registration time. Dropping
//! the registry retires the session. A reconnect requires a new host nonce.
use crate::identity::{HostSessionId, LayoutRef, Membership, MembershipError, SlotId, TabId};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Binding {
    session: HostSessionId,
    slot: SlotId,
    generation: u64,
    target: LayoutRef,
}

impl Binding {
    pub fn slot(self) -> SlotId {
        self.slot
    }
    pub fn generation(self) -> u64 {
        self.generation
    }
    pub fn target(self) -> LayoutRef {
        self.target
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Attachment {
    binding: Binding,
    tab: TabId,
    serial: u64,
}

impl Attachment {
    pub fn binding(self) -> Binding {
        self.binding
    }
    pub fn tab(self) -> TabId {
        self.tab
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Load {
    target: Attachment,
    operation: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Observation {
    Selection(Attachment),
    TabClosed(Attachment),
    WindowClosed(Binding),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BindingError {
    Membership(MembershipError),
    StaleBinding,
    StaleAttachment,
    StaleOperation,
    Duplicate,
    OutOfSync,
    Exhausted,
}

struct LiveTab {
    serial: u64,
    pending: Option<u64>,
}

struct Live {
    binding: Binding,
    tabs: HashMap<TabId, LiveTab>,
    sequence: u64,
    suspended: bool,
}

impl Live {
    fn tab(&mut self, target: Attachment) -> Result<&mut LiveTab, BindingError> {
        self.tabs
            .get_mut(&target.tab)
            .filter(|tab| tab.serial == target.serial)
            .ok_or(BindingError::StaleAttachment)
    }
}

pub struct Bindings<'a> {
    session: HostSessionId,
    membership: &'a Membership,
    slots: HashMap<SlotId, Live>,
    // Keep the generation even while closed. A native handle can be recycled.
    generations: HashMap<SlotId, u64>,
    serial: u64,
}

impl<'a> Bindings<'a> {
    pub fn new(session: HostSessionId, membership: &'a Membership) -> Self {
        Self {
            session,
            membership,
            slots: HashMap::new(),
            generations: HashMap::new(),
            serial: 0,
        }
    }

    /// Project an already approved, safe switch. If the requested layout is
    /// already attached, focus the returned owner and leave both slots untouched.
    pub fn show(&mut self, slot: SlotId, target: LayoutRef) -> Result<Binding, BindingError> {
        self.membership
            .check(target)
            .map_err(BindingError::Membership)?;
        if let Some(owner) = self
            .slots
            .values()
            .find(|live| live.binding.target == target)
        {
            return Ok(owner.binding);
        }
        let generation = self.generations.entry(slot).or_default();
        *generation = generation.checked_add(1).ok_or(BindingError::Exhausted)?;
        let binding = Binding {
            session: self.session,
            slot,
            generation: *generation,
            target,
        };
        self.slots.insert(
            slot,
            Live {
                binding,
                tabs: HashMap::new(),
                sequence: 0,
                suspended: false,
            },
        );
        Ok(binding)
    }

    fn live(&mut self, binding: Binding) -> Result<&mut Live, BindingError> {
        if binding.session != self.session || binding.target.scope != self.membership.scope() {
            return Err(BindingError::StaleBinding);
        }
        self.slots
            .get_mut(&binding.slot)
            .filter(|live| live.binding == binding)
            .ok_or(BindingError::StaleBinding)
    }

    pub fn retire(&mut self, binding: Binding) -> Result<(), BindingError> {
        self.live(binding)?;
        self.slots.remove(&binding.slot);
        Ok(())
    }

    /// Replacement invalidates the previous attachment and any outstanding load.
    pub fn attach(&mut self, binding: Binding, tab: TabId) -> Result<Attachment, BindingError> {
        let serial = self.serial.checked_add(1).ok_or(BindingError::Exhausted)?;
        let membership = self.membership;
        let live = self.live(binding)?;
        membership
            .position(binding.target, tab)
            .map_err(BindingError::Membership)?;
        if live.suspended {
            return Err(BindingError::OutOfSync);
        }
        live.tabs.insert(
            tab,
            LiveTab {
                serial,
                pending: None,
            },
        );
        self.serial = serial;
        Ok(Attachment {
            binding,
            tab,
            serial,
        })
    }

    pub fn detach(&mut self, target: Attachment) -> Result<(), BindingError> {
        let live = self.live(target.binding)?;
        live.tab(target)?;
        live.tabs.remove(&target.tab);
        Ok(())
    }

    /// Register before dispatch. A newer load supersedes the older attempt.
    pub fn start_load(&mut self, target: Attachment) -> Result<Load, BindingError> {
        let operation = self.serial.checked_add(1).ok_or(BindingError::Exhausted)?;
        let live = self.live(target.binding)?;
        if live.suspended {
            return Err(BindingError::OutOfSync);
        }
        live.tab(target)?.pending = Some(operation);
        self.serial = operation;
        Ok(Load { target, operation })
    }

    /// Acknowledges the request only. Acknowledgement cannot commit a location.
    pub fn complete_load(&mut self, load: Load) -> Result<(), BindingError> {
        let tab = self.live(load.target.binding)?.tab(load.target)?;
        if tab.pending != Some(load.operation) {
            return Err(BindingError::StaleOperation);
        }
        tab.pending = None;
        Ok(())
    }

    /// Check the callback before advancing the stream. Admission alone grants
    /// no edit authority. The controller must establish cause and validate intent.
    pub fn observe(&mut self, event: Observation, sequence: u64) -> Result<(), BindingError> {
        let live = match event {
            Observation::Selection(target) | Observation::TabClosed(target) => {
                let live = self.live(target.binding)?;
                live.tab(target)?;
                live
            }
            Observation::WindowClosed(binding) => self.live(binding)?,
        };
        if sequence <= live.sequence {
            return Err(BindingError::Duplicate);
        }
        if live.suspended || live.sequence.checked_add(1) != Some(sequence) {
            live.suspended = true;
            return Err(BindingError::OutOfSync);
        }
        live.sequence = sequence;
        Ok(())
    }
}
