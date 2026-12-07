use nova_abi::domains::{
    Capabilities, Capability, CapabilityError, Domains, Error, MAX_DOMAINS, ROOT, SLOTS, SYSTEM,
    rights,
};

fn all(domains: &Domains, index: usize) -> Capability {
    Capability {
        domain: domains.id(index).unwrap(),
        rights: rights::ALL,
    }
}

#[test]
fn the_tree_starts_with_the_root_and_the_system_domain() {
    let domains = Domains::new();
    let root = domains.id(ROOT).unwrap();
    let system = domains.id(SYSTEM).unwrap();
    assert_eq!(domains.parent(system), Ok(root));
    assert_eq!(domains.parent(root), Ok(root));
    assert!(domains.within(SYSTEM, ROOT));
    assert!(!domains.within(ROOT, SYSTEM));
    assert_eq!(domains.subtree(root), Ok(0b11));
    assert!(domains.id(2).is_none());
}

#[test]
fn destroying_a_domain_removes_its_subtree_only() {
    let mut domains = Domains::new();
    let root = domains.id(ROOT).unwrap();
    let a = domains.create(root).unwrap();
    let b = domains.create(root).unwrap();
    let a1 = domains.create(a).unwrap();
    let a2 = domains.create(a1).unwrap();
    assert!(domains.within(a2.index(), a.index()));
    assert!(!domains.within(b.index(), a.index()));
    let removed = domains.destroy(a).unwrap();
    assert_eq!(removed, 1 << a.index() | 1 << a1.index() | 1 << a2.index());
    for id in [a, a1, a2] {
        assert!(!domains.is_live(id));
        assert_eq!(domains.subtree(id), Err(Error::Stale));
        assert_eq!(domains.destroy(id), Err(Error::Stale));
    }
    assert!(domains.is_live(b));
    assert_eq!(domains.parent(b), Ok(root));
}

#[test]
fn reused_slots_get_new_generations() {
    let mut domains = Domains::new();
    let root = domains.id(ROOT).unwrap();
    let first = domains.create(root).unwrap();
    domains.destroy(first).unwrap();
    let second = domains.create(root).unwrap();
    assert_eq!(first.index(), second.index());
    assert_ne!(first, second);
    assert!(!domains.is_live(first) && domains.is_live(second));
    assert_eq!(domains.create(first), Err(Error::Stale));
}

#[test]
fn the_root_and_the_system_domain_are_permanent() {
    let mut domains = Domains::new();
    for index in [ROOT, SYSTEM] {
        let id = domains.id(index).unwrap();
        assert_eq!(domains.destroy(id), Err(Error::Permanent));
        assert!(domains.is_live(id));
    }
}

#[test]
fn the_table_is_bounded() {
    let mut domains = Domains::new();
    let root = domains.id(ROOT).unwrap();
    for _ in 2..MAX_DOMAINS {
        domains.create(root).unwrap();
    }
    assert_eq!(domains.create(root), Err(Error::Full));
}

#[test]
fn capabilities_check_slots_rights_and_liveness() {
    let mut domains = Domains::new();
    let root = domains.id(ROOT).unwrap();
    let tenant = domains.create(root).unwrap();
    let mut table = Capabilities::with(Capability {
        domain: tenant,
        rights: rights::MEMBER,
    });
    assert_eq!(
        table
            .check(&domains, 0, rights::READ | rights::SPAWN)
            .map(|c| c.domain),
        Ok(tenant)
    );
    assert_eq!(
        table.check(&domains, 0, rights::DESTROY),
        Err(CapabilityError::Denied)
    );
    for slot in [1, SLOTS as u64, u64::MAX] {
        assert_eq!(
            table.check(&domains, slot, rights::READ),
            Err(CapabilityError::NotFound)
        );
    }
    // A child created through the member capability comes with every right.
    let child = domains.create(tenant).unwrap();
    let slot = table
        .insert(
            &domains,
            Capability {
                domain: child,
                rights: rights::ALL,
            },
        )
        .unwrap();
    assert_eq!(slot, 1);
    assert!(table.check(&domains, 1, rights::DESTROY).is_ok());
    // Destroying the domain leaves the capability stale, and its slot free.
    domains.destroy(child).unwrap();
    assert_eq!(
        table.check(&domains, 1, rights::READ),
        Err(CapabilityError::NotFound)
    );
    let again = domains.create(tenant).unwrap();
    assert_eq!(again.index(), child.index());
    assert_eq!(
        table.check(&domains, 1, rights::READ),
        Err(CapabilityError::NotFound),
        "a reused domain slot does not revive an old capability"
    );
    assert_eq!(table.insert(&domains, all(&domains, again.index())), Ok(1));
    table.remove(1);
    assert_eq!(
        table.check(&domains, 1, rights::READ),
        Err(CapabilityError::NotFound)
    );
}

#[test]
fn a_full_capability_table_is_refused() {
    let domains = Domains::new();
    let mut table = Capabilities::new();
    for slot in 0..SLOTS {
        assert_eq!(table.insert(&domains, all(&domains, ROOT)), Ok(slot));
    }
    assert_eq!(
        table.insert(&domains, all(&domains, ROOT)),
        Err(CapabilityError::Full)
    );
}

#[test]
fn the_ledger_sums_a_subtree_and_returns_to_zero() {
    use nova_abi::domains::Ledger;
    let mut domains = Domains::new();
    let root = domains.id(ROOT).unwrap();
    let tenant = domains.create(root).unwrap();
    let child = domains.create(tenant).unwrap();
    let mut ledger = Ledger::new();
    ledger.charge(SYSTEM, 10);
    ledger.charge(tenant.index(), 10);
    ledger.charge(child.index(), 13);
    let set = domains.subtree(tenant).unwrap();
    assert_eq!(ledger.total(set), 23);
    assert_eq!(ledger.own(tenant.index()), 10);
    assert_eq!(ledger.total(domains.subtree(root).unwrap()), 33);
    ledger.uncharge(child.index(), 3);
    ledger.uncharge(child.index(), 10);
    ledger.uncharge(tenant.index(), 10);
    assert_eq!(ledger.total(set), 0);
    assert_eq!(ledger.own(SYSTEM), 10);
}

#[test]
#[should_panic(expected = "uncharged more frames")]
fn uncharging_more_than_charged_is_an_error() {
    let mut ledger = nova_abi::domains::Ledger::new();
    ledger.charge(SYSTEM, 1);
    ledger.uncharge(SYSTEM, 2);
}

mod quotas {
    use nova_abi::domains::{Domains, Id, Ledger, MemoryError, Quotas, ROOT, SYSTEM};

    /// A 48-frame tree whose system domain holds and is guaranteed 10.
    fn tree() -> (Domains, Ledger, Quotas) {
        let mut ledger = Ledger::new();
        ledger.charge(SYSTEM, 10);
        (Domains::new(), ledger, Quotas::new(48, 10))
    }

    fn tenant(domains: &mut Domains, quotas: &mut Quotas, parent: usize) -> Id {
        let parent = domains.id(parent).unwrap();
        let id = domains.create(parent).unwrap();
        quotas.adopt(domains, id.index());
        id
    }

    #[test]
    fn a_new_domain_has_no_guarantee_and_its_parents_limit() {
        let (mut domains, _, mut quotas) = tree();
        let a = tenant(&mut domains, &mut quotas, ROOT);
        assert_eq!(quotas.guarantee(a.index()), 0);
        assert_eq!(quotas.limit(a.index()), 48);
        assert_eq!(quotas.capacity(), 48);
    }

    #[test]
    fn guarantees_are_carved_out_and_never_overcommitted() {
        let (mut domains, ledger, mut quotas) = tree();
        let victim = tenant(&mut domains, &mut quotas, ROOT).index();
        let other = tenant(&mut domains, &mut quotas, ROOT).index();
        assert_eq!(
            quotas.configure(&domains, &ledger, victim, 21, 20),
            Err(MemoryError::Invalid)
        );
        assert_eq!(quotas.configure(&domains, &ledger, victim, 20, 20), Ok(()));
        // 10 for the system and 20 for the victim leave 18 of 48.
        assert_eq!(
            quotas.configure(&domains, &ledger, other, 19, 48),
            Err(MemoryError::Overcommit)
        );
        assert_eq!(quotas.configure(&domains, &ledger, other, 18, 48), Ok(()));
        assert_eq!(
            quotas.configure(&domains, &ledger, other, 0, 49),
            Err(MemoryError::Overcommit)
        );
        // A child's limit and guarantee stay within its parent's.
        let child = tenant(&mut domains, &mut quotas, victim).index();
        assert_eq!(quotas.limit(child), 20);
        assert_eq!(
            quotas.configure(&domains, &ledger, child, 0, 21),
            Err(MemoryError::Overcommit)
        );
        assert_eq!(quotas.configure(&domains, &ledger, child, 5, 20), Ok(()));
        assert_eq!(
            quotas.configure(&domains, &ledger, victim, 4, 20),
            Err(MemoryError::Overcommit)
        );
        assert_eq!(
            quotas.configure(&domains, &ledger, victim, 5, 19),
            Err(MemoryError::Overcommit)
        );
    }

    #[test]
    fn spare_frames_go_only_where_no_guarantee_reserves_them() {
        let (mut domains, mut ledger, mut quotas) = tree();
        let victim = tenant(&mut domains, &mut quotas, ROOT).index();
        let adversary = tenant(&mut domains, &mut quotas, ROOT).index();
        quotas.configure(&domains, &ledger, victim, 20, 20).unwrap();
        assert_eq!(quotas.reserved(&domains, &ledger, ROOT, 0), 20);
        // The adversary takes the 18 unreserved frames and no more.
        for _ in 0..18 {
            quotas.admit(&domains, &ledger, adversary, 1).unwrap();
            ledger.charge(adversary, 1);
        }
        assert_eq!(
            quotas.admit(&domains, &ledger, adversary, 1),
            Err(MemoryError::Unavailable)
        );
        // The system domain above its guarantee is refused too.
        assert_eq!(
            quotas.admit(&domains, &ledger, SYSTEM, 1),
            Err(MemoryError::Unavailable)
        );
        // The victim gets its whole guarantee, then meets its limit.
        quotas.admit(&domains, &ledger, victim, 20).unwrap();
        ledger.charge(victim, 20);
        assert_eq!(
            quotas.admit(&domains, &ledger, victim, 1),
            Err(MemoryError::Limit)
        );
        assert_eq!(quotas.reserved(&domains, &ledger, ROOT, 0), 0);
        // A new guarantee needs free frames now.
        let late = tenant(&mut domains, &mut quotas, ROOT).index();
        assert_eq!(quotas.configure(&domains, &ledger, late, 0, 48), Ok(()));
        ledger.uncharge(adversary, 18);
        assert_eq!(quotas.configure(&domains, &ledger, late, 18, 48), Ok(()));
    }

    #[test]
    fn a_reserve_below_a_parent_is_not_spent_by_its_sibling() {
        let (mut domains, mut ledger, mut quotas) = tree();
        let parent = tenant(&mut domains, &mut quotas, ROOT).index();
        quotas.configure(&domains, &ledger, parent, 10, 48).unwrap();
        let reserved = tenant(&mut domains, &mut quotas, parent).index();
        let busy = tenant(&mut domains, &mut quotas, parent).index();
        quotas
            .configure(&domains, &ledger, reserved, 10, 48)
            .unwrap();
        // The busy sibling has no guarantee, so its frames come from the 28
        // that no guarantee reserves, not from its sibling's 10.
        for _ in 0..28 {
            quotas.admit(&domains, &ledger, busy, 1).unwrap();
            ledger.charge(busy, 1);
        }
        assert_eq!(
            quotas.admit(&domains, &ledger, busy, 1),
            Err(MemoryError::Unavailable)
        );
        assert_eq!(quotas.reserved(&domains, &ledger, ROOT, 0), 10);
        quotas.admit(&domains, &ledger, reserved, 10).unwrap();
    }

    #[test]
    fn destroying_a_domain_returns_its_guarantee() {
        let (mut domains, ledger, mut quotas) = tree();
        let a = tenant(&mut domains, &mut quotas, ROOT);
        quotas
            .configure(&domains, &ledger, a.index(), 38, 38)
            .unwrap();
        let b = tenant(&mut domains, &mut quotas, ROOT).index();
        assert_eq!(
            quotas.configure(&domains, &ledger, b, 1, 1),
            Err(MemoryError::Overcommit)
        );
        domains.destroy(a).unwrap();
        assert_eq!(quotas.reserved(&domains, &ledger, ROOT, 0), 0);
        assert_eq!(quotas.configure(&domains, &ledger, b, 38, 38), Ok(()));
    }
}
