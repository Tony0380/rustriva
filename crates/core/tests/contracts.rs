//! Deterministic CORE-01 scripts. Every delivery is explicit and synchronous.
use rustriva_core::{
    bindings::{BindingError, Bindings, Load, Observation},
    identity::{
        GroupId, HostSessionId, IntentId, LayoutId, LayoutRef, Membership, MembershipError,
        PrivateSessionId, ProfileId, Scope, SlotId, TabId, WorkspaceId,
    },
    intents::{
        Admission, GroupAction, IntentError, IntentKey, MoveRequest, ProfileEndpoint, Receipt,
    },
};

fn tab(n: u128) -> TabId {
    TabId::new(n).unwrap()
}

fn layout(scope: Scope, n: u128) -> LayoutRef {
    LayoutRef {
        scope,
        workspace: WorkspaceId::new(n),
        layout: LayoutId::new(n).unwrap(),
    }
}

// Use exactly the same numbers in every profile and across different ID kinds.
fn snapshot(scope: Scope) -> Membership {
    Membership::new(
        scope,
        [
            (layout(scope, 1), vec![tab(1), tab(2)]),
            (layout(scope, 2), vec![tab(3)]),
        ],
    )
    .unwrap()
}

#[test]
fn identity_checks_128_bits_ownership_and_duplicate_membership() {
    assert!(ProfileId::new(0).is_none());
    assert_eq!(tab(u128::MAX).get(), u128::MAX);
    assert_ne!(tab(1), tab((1 << 64) + 1));
    assert_eq!(format!("{:?}", tab(123456)), "TabId(..)");
    let scope = Scope::Profile(ProfileId::new(1).unwrap());
    let a = layout(scope, 1);
    let b = layout(scope, 2);
    assert_eq!(
        Membership::new(scope, [(a, vec![]), (a, vec![])]),
        Err(MembershipError::DuplicateLayout)
    );
    assert_eq!(
        Membership::new(scope, [(a, vec![tab(1)]), (b, vec![tab(1)])]),
        Err(MembershipError::DuplicateTab)
    );
    let index = snapshot(scope);
    assert_eq!(
        index.check(LayoutRef {
            workspace: b.workspace,
            ..a
        }),
        Err(MembershipError::WrongLayout)
    );
    assert_eq!(index.position(b, tab(1)), Err(MembershipError::WrongTab));
}

enum Delivery {
    Observe(Observation, u64),
    Complete(Load),
}

#[derive(Debug, PartialEq, Eq)]
struct ScriptState {
    selected: TabId,
    revision: u64,
    loads: usize,
}

impl ScriptState {
    fn deliver(&mut self, host: &mut Bindings<'_>, message: Delivery) -> Result<(), BindingError> {
        match message {
            Delivery::Complete(load) => {
                host.complete_load(load)?;
                self.loads += 1;
            }
            Delivery::Observe(event, sequence) => {
                host.observe(event, sequence)?;
                match event {
                    Observation::Selection(target) => self.selected = target.tab(),
                    Observation::WindowClosed(binding) => host.retire(binding)?,
                    Observation::TabClosed(target) => host.detach(target)?,
                }
                self.revision += 1;
            }
        }
        Ok(())
    }
}

#[test]
fn v01_stale_a_at_11_cannot_change_a_at_13_or_consume_its_first_event_or_load() {
    let scope = Scope::Profile(ProfileId::new(1).unwrap());
    let index = snapshot(scope);
    let mut host = Bindings::new(HostSessionId::new(1).unwrap(), &index);
    let h = SlotId::new(1).unwrap();
    let a = layout(scope, 1);
    let b = layout(scope, 2);
    for _ in 0..5 {
        host.show(h, a).unwrap();
        host.show(h, b).unwrap();
    }
    let first = host.show(h, a).unwrap();
    let old = host.attach(first, tab(2)).unwrap();
    let old_load = host.start_load(old).unwrap();
    let second = host.show(h, b).unwrap();
    let current = host.show(h, a).unwrap();
    assert_eq!(
        [first, second, current].map(|binding| binding.generation()),
        [11, 12, 13]
    );
    let active = host.attach(current, tab(2)).unwrap();
    let fresh_load = host.start_load(active).unwrap();
    let mut state = ScriptState {
        selected: tab(1),
        revision: 7,
        loads: 0,
    };
    for late in [
        Delivery::Observe(Observation::Selection(old), 1),
        Delivery::Complete(old_load),
        Delivery::Observe(Observation::TabClosed(old), 2),
        Delivery::Observe(Observation::WindowClosed(first), 3),
    ] {
        assert_eq!(
            state.deliver(&mut host, late),
            Err(BindingError::StaleBinding)
        );
        assert_eq!(
            state,
            ScriptState {
                selected: tab(1),
                revision: 7,
                loads: 0
            }
        );
        assert_eq!(host.show(h, a).unwrap(), current);
        assert_eq!(index, snapshot(scope));
    }
    state
        .deliver(
            &mut host,
            Delivery::Observe(Observation::Selection(active), 1),
        )
        .unwrap();
    state
        .deliver(&mut host, Delivery::Complete(fresh_load))
        .unwrap();
    assert_eq!(
        state,
        ScriptState {
            selected: tab(2),
            revision: 8,
            loads: 1
        }
    );
    assert_eq!(
        host.complete_load(fresh_load),
        Err(BindingError::StaleOperation)
    );
    assert_eq!(
        host.observe(Observation::Selection(active), 1),
        Err(BindingError::Duplicate)
    );
}

#[test]
fn owner_focus_and_invalid_targets_preserve_both_slots() {
    let scope = Scope::Profile(ProfileId::new(1).unwrap());
    let a = layout(scope, 1);
    let b = LayoutRef {
        workspace: a.workspace,
        ..layout(scope, 2)
    };
    let index = Membership::new(scope, [(a, vec![tab(1)]), (b, vec![tab(2)])]).unwrap();
    let mut host = Bindings::new(HostSessionId::new(1).unwrap(), &index);
    let first = host.show(SlotId::new(1).unwrap(), a).unwrap();
    let second = host.show(SlotId::new(2).unwrap(), b).unwrap();
    let live = host.attach(second, tab(2)).unwrap();
    assert_eq!(host.show(second.slot(), a), Ok(first));
    let foreign = layout(Scope::Profile(ProfileId::new(2).unwrap()), 1);
    assert_eq!(
        host.show(second.slot(), foreign),
        Err(BindingError::Membership(MembershipError::WrongScope))
    );
    assert_eq!(
        host.attach(second, tab(1)),
        Err(BindingError::Membership(MembershipError::WrongTab))
    );
    host.retire(first).unwrap();
    let replacement = host.show(first.slot(), a).unwrap();
    assert_eq!(
        host.observe(Observation::WindowClosed(first), 1),
        Err(BindingError::StaleBinding)
    );
    assert_eq!(host.show(first.slot(), a), Ok(replacement));
    host.observe(Observation::Selection(live), 1).unwrap();
}

#[test]
fn callbacks_expire_on_replacement_reuse_and_reconnect() {
    let scope = Scope::Private(PrivateSessionId::new(1).unwrap());
    let index = snapshot(scope);
    assert!(matches!(
        ProfileEndpoint::new(&index, 0),
        Err(IntentError::WrongScope)
    ));
    let mut host = Bindings::new(HostSessionId::new(1).unwrap(), &index);
    let h = SlotId::new(1).unwrap();
    let a = layout(scope, 1);
    let binding = host.show(h, a).unwrap();
    let old = host.attach(binding, tab(1)).unwrap();
    let current = host.attach(binding, tab(1)).unwrap();
    assert_eq!(host.detach(old), Err(BindingError::StaleAttachment));
    assert_eq!(
        host.observe(Observation::Selection(old), 9),
        Err(BindingError::StaleAttachment)
    );
    let first = host.start_load(current).unwrap();
    let next = host.start_load(current).unwrap();
    assert_eq!(host.complete_load(first), Err(BindingError::StaleOperation));
    host.complete_load(next).unwrap();
    host.observe(Observation::Selection(current), 1).unwrap();
    for seq in [3, 2] {
        assert_eq!(
            host.observe(Observation::Selection(current), seq),
            Err(BindingError::OutOfSync)
        );
    }
    host.retire(binding).unwrap();
    let replacement = host.show(h, a).unwrap();
    assert_ne!(replacement, binding);
    assert_eq!(host.retire(binding), Err(BindingError::StaleBinding));
    let mut reconnect = Bindings::new(HostSessionId::new(2).unwrap(), &index);
    let fresh = reconnect.show(h, a).unwrap();
    assert_eq!(binding.generation(), fresh.generation());
    assert_eq!(reconnect.retire(binding), Err(BindingError::StaleBinding));
    reconnect.retire(fresh).unwrap();
}

fn request(profile: ProfileId) -> MoveRequest {
    let scope = Scope::Profile(profile);
    MoveRequest {
        key: IntentKey {
            profile,
            id: IntentId::new(1).unwrap(),
        },
        expected_revision: 4,
        source: layout(scope, 1),
        destination: layout(scope, 2),
        tabs: vec![tab(1), tab(2)],
        before: Some(tab(3)),
        group_action: GroupAction::Preserve,
        activate: false,
    }
}

fn scripted_commit(index: &Membership, input: MoveRequest) -> Receipt {
    let endpoint = ProfileEndpoint::new(index, 4).unwrap();
    let Admission::Fresh(fingerprint) = endpoint.admit(input, |_| Ok(None)).unwrap() else {
        panic!("expected first admission")
    };
    fingerprint.committed()
}

#[test]
fn fresh_moves_require_membership_source_order_a_surviving_anchor_and_revision_headroom() {
    let p = ProfileId::new(1).unwrap();
    let index = snapshot(Scope::Profile(p));
    let endpoint = ProfileEndpoint::new(&index, 4).unwrap();
    let check = |input| endpoint.admit(input, |_| Ok(None));
    for tabs in [vec![], vec![tab(2), tab(1)], vec![tab(1), tab(1)]] {
        assert_eq!(
            check(MoveRequest { tabs, ..request(p) }),
            Err(IntentError::InvalidOrder)
        );
    }
    let wrong = MoveRequest {
        tabs: vec![tab(3)],
        ..request(p)
    };
    assert_eq!(
        check(wrong),
        Err(IntentError::Membership(MembershipError::WrongTab))
    );
    let removed = MoveRequest {
        destination: request(p).source,
        before: Some(tab(1)),
        ..request(p)
    };
    assert_eq!(check(removed), Err(IntentError::InvalidAnchor));
    let last = ProfileEndpoint::new(&index, u64::MAX).unwrap();
    let input = MoveRequest {
        expected_revision: u64::MAX,
        ..request(p)
    };
    assert_eq!(last.admit(input, |_| Ok(None)), Err(IntentError::Exhausted));
}

#[test]
fn v02_wrong_profile_fails_before_lookup_even_with_matching_numeric_ids() {
    let p = ProfileId::new(1).unwrap();
    let q = ProfileId::new(2).unwrap();
    let p_index = snapshot(Scope::Profile(p));
    let q_index = snapshot(Scope::Profile(q));
    let input = request(p);
    let receipt = scripted_commit(&p_index, input.clone());
    let endpoint = ProfileEndpoint::new(&q_index, 4).unwrap();
    let forbidden = |_| panic!("cross-profile ledger access");
    assert_eq!(
        endpoint.admit(input.clone(), forbidden),
        Err(IntentError::WrongScope)
    );
    assert_eq!(
        endpoint.lookup(input.key, forbidden),
        Err(IntentError::WrongScope)
    );
    for mixed in [
        MoveRequest {
            source: input.source,
            ..request(q)
        },
        MoveRequest {
            destination: input.destination,
            ..request(q)
        },
        MoveRequest {
            key: input.key,
            ..request(q)
        },
    ] {
        assert_eq!(
            endpoint.admit(mixed, forbidden),
            Err(IntentError::WrongScope)
        );
    }
    assert_eq!(
        endpoint.lookup(request(q).key, |_| Ok(Some(receipt))),
        Err(IntentError::WrongReceipt)
    );
    assert_eq!(p_index, snapshot(Scope::Profile(p)));
    assert_eq!(q_index, snapshot(Scope::Profile(q)));
}

#[test]
fn replay_compares_the_entire_input_before_current_revision_or_membership() {
    let p = ProfileId::new(1).unwrap();
    let scope = Scope::Profile(p);
    let input = request(p);
    let receipt = scripted_commit(&snapshot(scope), input.clone());
    assert_eq!(receipt.revision(), 5);
    let empty = Membership::new(scope, []).unwrap();
    let endpoint = ProfileEndpoint::new(&empty, 6).unwrap();
    let read = |key| {
        assert_eq!(key, input.key);
        Ok(Some(receipt.clone()))
    };
    assert_eq!(
        endpoint.admit(input.clone(), read),
        Ok(Admission::Replay(receipt.clone()))
    );
    for changed in [
        MoveRequest {
            expected_revision: 6,
            ..input.clone()
        },
        MoveRequest {
            source: input.destination,
            ..input.clone()
        },
        MoveRequest {
            destination: input.source,
            ..input.clone()
        },
        MoveRequest {
            tabs: vec![tab(2), tab(1)],
            ..input.clone()
        },
        MoveRequest {
            before: None,
            ..input.clone()
        },
        MoveRequest {
            group_action: GroupAction::Join(GroupId::new(1).unwrap()),
            ..input.clone()
        },
        MoveRequest {
            activate: true,
            ..input.clone()
        },
    ] {
        assert_eq!(
            endpoint.admit(changed, read),
            Err(IntentError::ChangedInput)
        );
    }
    assert_eq!(
        endpoint.admit(input.clone(), |_| Ok(None)),
        Err(IntentError::Conflict(6))
    );
    assert_eq!(
        endpoint.admit(input, |_| Err(IntentError::Unavailable)),
        Err(IntentError::Unavailable)
    );
}
