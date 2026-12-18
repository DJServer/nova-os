use nova_abi::domains::{
    Capabilities, Capability, CapabilityError, DEFAULT_CPU_WEIGHT, Domains, Error,
    IO_ACTIVE_PERIODS, IO_REQUESTS, IO_SECTORS, Id, IoAdmission, MAX_CPU_WEIGHT, MAX_DEPTH,
    MAX_DOMAINS, Namespace, NamespaceError, QuotaError, RESOURCES, ROOT, Record, Resource, SLOTS,
    SYSTEM, Store, rights,
};

/// Records in a vector, as the kernel keeps them in pages.
struct Records(Vec<Option<Record>>);

impl Store for Records {
    fn capacity(&self) -> usize {
        self.0.len()
    }
    fn get(&self, index: usize) -> Option<&Record> {
        self.0.get(index)?.as_ref()
    }

    fn get_mut(&mut self, index: usize) -> Option<&mut Record> {
        self.0.get_mut(index)?.as_mut()
    }

    fn put(&mut self, index: usize, record: Record) {
        assert!(self.0[index].replace(record).is_none());
    }

    fn take(&mut self, index: usize) -> Record {
        self.0[index].take().unwrap()
    }
}

type Tree = Domains<Records>;

/// A tree whose every resource has `capacity` units, `system` of them
/// guaranteed to the system domain.
fn tree_of(capacity: u64, system: u64) -> Tree {
    Domains::new(
        Records(vec![None; MAX_DOMAINS]),
        [capacity; RESOURCES],
        [system; RESOURCES],
    )
}

fn tree() -> Tree {
    tree_of(48, 0)
}

fn create(domains: &mut Tree, parent: usize) -> Id {
    let index = domains.free_index().unwrap();
    domains.create(domains.id(parent).unwrap(), index).unwrap()
}

/// Destroy `id` and free every record below it, as the kernel does once
/// the charges are returned.
fn remove(domains: &mut Tree, id: Id) -> usize {
    let removed = domains.destroy(id).unwrap();
    loop {
        let leaf = domains.removed_leaf(id.index());
        domains.free(leaf);
        if leaf == id.index() {
            return removed;
        }
    }
}

fn all(domains: &Tree, index: usize) -> Capability {
    Capability {
        domain: domains.id(index).unwrap(),
        rights: rights::ALL,
    }
}

#[test]
fn the_tree_starts_with_the_root_and_the_system_domain() {
    let domains = tree();
    let root = domains.id(ROOT).unwrap();
    let system = domains.id(SYSTEM).unwrap();
    assert_eq!(domains.parent(system), Ok(root));
    assert_eq!(domains.parent(root), Ok(root));
    assert!(domains.within(SYSTEM, ROOT));
    assert!(!domains.within(ROOT, SYSTEM));
    assert_eq!(domains.subtree_len(ROOT), 2);
    assert_eq!(domains.children(ROOT).collect::<Vec<_>>(), [SYSTEM]);
    assert_eq!(domains.live(), 2);
    assert!(domains.id(2).is_none());
}

#[test]
fn destroying_a_domain_removes_its_subtree_only() {
    let mut domains = tree();
    let a = create(&mut domains, ROOT);
    let b = create(&mut domains, ROOT);
    let a1 = create(&mut domains, a.index());
    let a2 = create(&mut domains, a1.index());
    assert!(domains.within(a2.index(), a.index()));
    assert!(!domains.within(b.index(), a.index()));
    assert_eq!(domains.destroy(a), Ok(3));
    for id in [a, a1, a2] {
        assert!(!domains.is_live(id));
        assert!(domains.removed(id.index()));
        assert_eq!(domains.destroy(id), Err(Error::Stale));
    }
    // Destroyed records keep their slots until they are freed.
    assert_eq!(domains.live(), 3);
    assert!(domains.free_index() != Some(a.index()));
    let mut freed = Vec::new();
    loop {
        let leaf = domains.removed_leaf(a.index());
        domains.free(leaf);
        freed.push(leaf);
        if leaf == a.index() {
            break;
        }
    }
    assert_eq!(freed, [a2.index(), a1.index(), a.index()]);
    assert!(domains.is_live(b));
    assert_eq!(domains.parent(b), Ok(domains.id(ROOT).unwrap()));
    assert_eq!(domains.subtree_len(ROOT), 3);
}

#[test]
fn reused_slots_get_new_generations() {
    let mut domains = tree();
    let first = create(&mut domains, ROOT);
    remove(&mut domains, first);
    let second = create(&mut domains, ROOT);
    assert_eq!(first.index(), second.index());
    assert_ne!(first, second);
    assert!(!domains.is_live(first) && domains.is_live(second));
    assert_eq!(domains.create(first, 9), Err(Error::Stale));
}

#[test]
fn the_root_and_the_system_domain_are_permanent() {
    let mut domains = tree();
    for index in [ROOT, SYSTEM] {
        let id = domains.id(index).unwrap();
        assert_eq!(domains.destroy(id), Err(Error::Permanent));
        assert!(domains.is_live(id));
    }
}

#[test]
fn the_tree_holds_the_design_ceiling() {
    let mut domains = tree();
    let tenants: Vec<Id> = (2..MAX_DOMAINS)
        .map(|_| create(&mut domains, ROOT))
        .collect();
    assert_eq!(domains.live(), MAX_DOMAINS);
    assert_eq!(domains.free_index(), None);
    let root = domains.id(ROOT).unwrap();
    assert_eq!(domains.create(root, 5), Err(Error::Full));
    assert_eq!(domains.children(ROOT).count(), MAX_DOMAINS - 1);
    // Destroying one in the middle of the children list keeps the others.
    remove(&mut domains, tenants[500]);
    assert_eq!(domains.children(ROOT).count(), MAX_DOMAINS - 2);
    assert_eq!(domains.subtree_len(ROOT), MAX_DOMAINS - 1);
}

#[test]
fn the_tree_is_at_most_eight_deep() {
    let mut domains = tree();
    let mut current = ROOT;
    for _ in 0..MAX_DEPTH {
        current = create(&mut domains, current).index();
    }
    let deepest = domains.id(current).unwrap();
    assert_eq!(domains.create(deepest, 100), Err(Error::Depth));
    assert!(domains.within(current, ROOT));
}

#[test]
fn capabilities_check_slots_rights_and_liveness() {
    let mut domains = tree();
    let tenant = create(&mut domains, ROOT);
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
    let child = create(&mut domains, tenant.index());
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
    remove(&mut domains, child);
    assert_eq!(
        table.check(&domains, 1, rights::READ),
        Err(CapabilityError::NotFound)
    );
    let again = create(&mut domains, tenant.index());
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
    let domains = tree();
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
fn a_capability_table_fills_one_page_and_reuses_released_slots() {
    assert_eq!(SLOTS, 256);
    assert!(size_of::<Capabilities>() <= 4096);
    let mut domains = tree();
    let mut table = Capabilities::new();
    let tenant = create(&mut domains, ROOT);
    for slot in 0..SLOTS {
        let capability = Capability {
            domain: tenant,
            rights: rights::READ,
        };
        assert_eq!(table.insert(&domains, capability), Ok(slot));
    }
    // The last slot is reachable with the eight bits of operations 57–59.
    assert!(table.check(&domains, 255, rights::READ).is_ok());
    table.remove(17);
    assert_eq!(table.check(&domains, 17, 0), Err(CapabilityError::NotFound));
    assert_eq!(table.insert(&domains, all(&domains, ROOT)), Ok(17));
    // A destroyed domain's slots are free again.
    domains.destroy(tenant).unwrap();
    assert_eq!(table.insert(&domains, all(&domains, ROOT)), Ok(0));
}

#[test]
fn charges_sum_a_subtree_and_return_to_zero() {
    let mut domains = tree();
    let frames = Resource::Frames;
    let tenant = create(&mut domains, ROOT).index();
    let child = create(&mut domains, tenant).index();
    domains.charge(frames, SYSTEM, 10);
    domains.charge(frames, tenant, 10);
    domains.charge(frames, child, 13);
    assert_eq!(domains.total(frames, tenant), 23);
    assert_eq!(domains.own(frames, tenant), 10);
    assert_eq!(domains.total(frames, ROOT), 33);
    assert_eq!(domains.used(frames), 33);
    domains.uncharge(frames, child, 3);
    domains.uncharge(frames, child, 10);
    domains.uncharge(frames, tenant, 10);
    assert_eq!(domains.total(frames, tenant), 0);
    assert_eq!(domains.own(frames, SYSTEM), 10);
    assert_eq!(domains.used(frames), 10);
}

#[test]
fn a_destroyed_domain_keeps_its_charges_out_of_the_tree_until_returned() {
    let mut domains = tree();
    let frames = Resource::Frames;
    let tenant = create(&mut domains, ROOT);
    domains.charge(frames, tenant.index(), 7);
    domains.destroy(tenant).unwrap();
    // The frames are still held, but no live domain counts them.
    assert_eq!(domains.total(frames, ROOT), 0);
    assert_eq!(domains.used(frames), 7);
    domains.uncharge(frames, tenant.index(), 7);
    assert_eq!(domains.used(frames), 0);
    domains.free(tenant.index());
}

#[test]
#[should_panic(expected = "kept a charge")]
fn freeing_a_charged_domain_is_an_error() {
    let mut domains = tree();
    let tenant = create(&mut domains, ROOT);
    domains.charge(Resource::Tasks, tenant.index(), 1);
    domains.destroy(tenant).unwrap();
    domains.free(tenant.index());
}

#[test]
#[should_panic(expected = "uncharged more units")]
fn uncharging_more_than_charged_is_an_error() {
    let mut domains = tree();
    domains.charge(Resource::Frames, SYSTEM, 1);
    domains.uncharge(Resource::Frames, SYSTEM, 2);
}

/// The unused guarantees, computed from scratch.
fn reserved_from_scratch(domains: &Tree, resource: Resource) -> u64 {
    fn spill(domains: &Tree, resource: Resource, index: usize, unused: &mut u64) -> u64 {
        let mut carved = 0;
        let mut demand = domains.own(resource, index);
        for child in domains.children(index) {
            carved += domains.guarantee(resource, child);
            demand += spill(domains, resource, child, unused);
        }
        let pool = domains.guarantee(resource, index) - carved;
        *unused += pool.saturating_sub(demand);
        demand.saturating_sub(pool)
    }
    let mut unused = 0;
    for child in domains.children(ROOT) {
        spill(domains, resource, child, &mut unused);
    }
    unused
}

mod quotas {
    use super::*;

    const FRAMES: Resource = Resource::Frames;

    /// A 48-frame tree whose system domain holds and is guaranteed 10.
    fn memory() -> Tree {
        let mut domains = tree_of(48, 10);
        domains.charge(FRAMES, SYSTEM, 10);
        domains
    }

    fn take(domains: &mut Tree, index: usize, units: u64) {
        domains.admit(FRAMES, index, units).unwrap();
        domains.charge(FRAMES, index, units);
    }

    #[test]
    fn a_new_domain_has_no_guarantee_and_its_parents_limit() {
        let mut domains = memory();
        let a = create(&mut domains, ROOT).index();
        assert_eq!(domains.guarantee(FRAMES, a), 0);
        assert_eq!(domains.limit(FRAMES, a), 48);
        assert_eq!(domains.capacity(FRAMES), 48);
        assert_eq!(domains.reserved(FRAMES), 0);
    }

    #[test]
    fn guarantees_are_carved_out_and_never_overcommitted() {
        let mut domains = memory();
        let victim = create(&mut domains, ROOT).index();
        let other = create(&mut domains, ROOT).index();
        assert_eq!(
            domains.configure(FRAMES, victim, 21, 20),
            Err(QuotaError::Invalid)
        );
        domains.configure(FRAMES, victim, 20, 20).unwrap();
        assert_eq!(
            domains.configure(FRAMES, other, 19, 48),
            Err(QuotaError::Overcommit)
        );
        assert_eq!(
            domains.configure(FRAMES, other, 0, 49),
            Err(QuotaError::Overcommit)
        );
        domains.configure(FRAMES, other, 18, 48).unwrap();
        // A child cannot hold more than its parent, nor a parent shrink
        // below its children.
        let child = create(&mut domains, victim).index();
        assert_eq!(
            domains.configure(FRAMES, child, 21, 21),
            Err(QuotaError::Overcommit)
        );
        domains.configure(FRAMES, child, 10, 20).unwrap();
        assert_eq!(
            domains.configure(FRAMES, victim, 5, 19),
            Err(QuotaError::Overcommit)
        );
        assert_eq!(
            domains.reserved(FRAMES),
            reserved_from_scratch(&domains, FRAMES)
        );
    }

    #[test]
    fn spare_frames_go_only_where_no_guarantee_reserves_them() {
        let mut domains = memory();
        let victim = create(&mut domains, ROOT).index();
        let adversary = create(&mut domains, ROOT).index();
        domains.configure(FRAMES, victim, 20, 20).unwrap();
        assert_eq!(domains.reserved(FRAMES), 20);
        // The adversary takes the 18 unreserved frames and no more.
        for _ in 0..18 {
            take(&mut domains, adversary, 1);
        }
        assert_eq!(
            domains.admit(FRAMES, adversary, 1),
            Err(QuotaError::Unavailable)
        );
        // The system domain above its guarantee is refused too.
        assert_eq!(
            domains.admit(FRAMES, SYSTEM, 1),
            Err(QuotaError::Unavailable)
        );
        // The victim gets its whole guarantee, then meets its limit.
        take(&mut domains, victim, 20);
        assert_eq!(domains.admit(FRAMES, victim, 1), Err(QuotaError::Limit));
        assert_eq!(domains.reserved(FRAMES), 0);
        // A new guarantee needs free frames now.
        let late = create(&mut domains, ROOT).index();
        assert_eq!(domains.configure(FRAMES, late, 0, 48), Ok(()));
        domains.uncharge(FRAMES, adversary, 18);
        assert_eq!(domains.configure(FRAMES, late, 18, 48), Ok(()));
    }

    #[test]
    fn a_reserve_below_a_parent_is_not_spent_by_its_sibling() {
        let mut domains = memory();
        let parent = create(&mut domains, ROOT).index();
        domains.configure(FRAMES, parent, 10, 48).unwrap();
        let reserved = create(&mut domains, parent).index();
        let busy = create(&mut domains, parent).index();
        domains.configure(FRAMES, reserved, 10, 48).unwrap();
        // The busy sibling has no guarantee, so its frames come from the 28
        // that no guarantee reserves, not from its sibling's 10.
        for _ in 0..28 {
            take(&mut domains, busy, 1);
        }
        assert_eq!(domains.admit(FRAMES, busy, 1), Err(QuotaError::Unavailable));
        assert_eq!(domains.reserved(FRAMES), 10);
        domains.admit(FRAMES, reserved, 10).unwrap();
    }

    #[test]
    fn a_limited_parent_keeps_room_for_its_childrens_guarantees() {
        let mut domains = memory();
        let pool = create(&mut domains, ROOT).index();
        domains.configure(FRAMES, pool, 4, 6).unwrap();
        let victim = create(&mut domains, pool).index();
        let adversary = create(&mut domains, pool).index();
        domains.configure(FRAMES, victim, 4, 4).unwrap();
        // The pool's limit of 6 leaves the adversary 2, beside the 4 the
        // victim is guaranteed.
        take(&mut domains, adversary, 2);
        assert_eq!(
            domains.admit(FRAMES, adversary, 1),
            Err(QuotaError::Unavailable)
        );
        take(&mut domains, victim, 4);
        assert_eq!(domains.admit(FRAMES, victim, 1), Err(QuotaError::Limit));
        assert_eq!(domains.admit(FRAMES, adversary, 1), Err(QuotaError::Limit));
    }

    #[test]
    fn destroying_a_domain_returns_its_guarantee() {
        let mut domains = memory();
        let a = create(&mut domains, ROOT);
        domains.configure(FRAMES, a.index(), 38, 38).unwrap();
        let b = create(&mut domains, ROOT).index();
        assert_eq!(
            domains.configure(FRAMES, b, 1, 1),
            Err(QuotaError::Overcommit)
        );
        remove(&mut domains, a);
        assert_eq!(domains.reserved(FRAMES), 0);
        assert_eq!(domains.configure(FRAMES, b, 38, 38), Ok(()));
    }

    #[test]
    fn the_aggregates_match_a_recomputation_after_every_change() {
        let mut domains = memory();
        let mut live: Vec<Id> = Vec::new();
        let mut seed = 0x2545_f491_u64;
        let mut next = |bound: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % bound
        };
        for _ in 0..4000 {
            let parent = if live.is_empty() || next(4) == 0 {
                ROOT
            } else {
                live[next(live.len() as u64) as usize].index()
            };
            match next(5) {
                0 if domains.free_index().is_some() => {
                    let index = domains.free_index().unwrap();
                    if let Ok(id) = domains.create(domains.id(parent).unwrap(), index) {
                        live.push(id);
                    }
                }
                1 if parent != ROOT => {
                    let guarantee = next(8);
                    let _ = domains.configure(FRAMES, parent, guarantee, guarantee + next(20));
                }
                2 if domains.admit(FRAMES, parent, 1).is_ok() => {
                    domains.charge(FRAMES, parent, 1);
                }
                3 if domains.own(FRAMES, parent) > 0 && parent != SYSTEM => {
                    domains.uncharge(FRAMES, parent, 1);
                }
                4 if parent != ROOT && domains.total(FRAMES, parent) == 0 => {
                    let id = domains.id(parent).unwrap();
                    remove(&mut domains, id);
                    live.retain(|&other| domains.is_live(other));
                }
                _ => {}
            }
            assert_eq!(
                domains.reserved(FRAMES),
                reserved_from_scratch(&domains, FRAMES)
            );
            assert!(domains.fits(FRAMES, ROOT, 0));
            let tenants: u64 = domains
                .children(ROOT)
                .map(|child| domains.total(FRAMES, child))
                .sum();
            assert_eq!(
                domains.total(FRAMES, ROOT),
                tenants + domains.own(FRAMES, ROOT)
            );
        }
    }
}

mod objects {
    use super::*;

    #[test]
    fn a_resource_and_a_slot_share_one_argument() {
        assert_eq!(Resource::ALL.len(), RESOURCES);
        for (index, resource) in Resource::ALL.into_iter().enumerate() {
            assert_eq!(resource.index(), index);
            assert_eq!(Resource::decode(resource.encode(3)), Some((resource, 3)));
        }
        // A plain slot names frames, as before ADR 0097.
        assert_eq!(Resource::decode(2), Some((Resource::Frames, 2)));
        assert_eq!(Resource::decode((RESOURCES as u64) << 8), None);
        assert_eq!(Resource::decode(u64::MAX), None);
    }

    const DOMAINS: Resource = Resource::Domains;

    fn breed(domains: &mut Tree, parent: usize) -> Id {
        domains.admit(DOMAINS, parent, 1).unwrap();
        let id = create(domains, parent);
        domains.charge(DOMAINS, parent, 1);
        id
    }

    #[test]
    fn a_guaranteed_entry_stays_free_for_its_domain() {
        let mut domains = tree_of(6, 0);
        let victim = breed(&mut domains, ROOT).index();
        let adversary = breed(&mut domains, ROOT).index();
        domains.configure(DOMAINS, victim, 2, 2).unwrap();
        // The adversary gets two entries; the last two are the victim's.
        breed(&mut domains, adversary);
        breed(&mut domains, adversary);
        assert_eq!(
            domains.admit(DOMAINS, adversary, 1),
            Err(QuotaError::Unavailable)
        );
        breed(&mut domains, victim);
        breed(&mut domains, victim);
        assert_eq!(domains.admit(DOMAINS, victim, 1), Err(QuotaError::Limit));
        assert!(domains.fits(DOMAINS, ROOT, 0));
    }

    #[test]
    fn a_full_tree_has_no_unit_left_rather_than_a_limit() {
        let mut domains = tree_of(2, 0);
        let tenant = breed(&mut domains, ROOT).index();
        breed(&mut domains, tenant);
        for index in [tenant, ROOT, SYSTEM] {
            assert_eq!(
                domains.admit(DOMAINS, index, 1),
                Err(QuotaError::Unavailable)
            );
        }
    }

    #[test]
    fn task_slots_follow_the_same_guarantees() {
        const TASKS: Resource = Resource::Tasks;
        // Three slots, one of them the system domain's first task.
        let mut domains = tree_of(3, 1);
        domains.charge(TASKS, SYSTEM, 1);
        let victim = create(&mut domains, ROOT).index();
        let adversary = create(&mut domains, ROOT).index();
        domains.configure(TASKS, victim, 1, 1).unwrap();
        assert_eq!(
            domains.configure(TASKS, adversary, 2, 3),
            Err(QuotaError::Overcommit)
        );
        domains.admit(TASKS, adversary, 1).unwrap();
        domains.charge(TASKS, adversary, 1);
        assert_eq!(
            domains.admit(TASKS, adversary, 1),
            Err(QuotaError::Unavailable)
        );
        domains.admit(TASKS, victim, 1).unwrap();
    }
}

#[test]
fn the_compute_checksum_matches_its_precomputed_value() {
    use nova_abi::user::{COMPUTE_ROUNDS, COMPUTED, checksum};
    assert_eq!(checksum(COMPUTE_ROUNDS), COMPUTED);
    // The sequence depends on every round.
    assert_ne!(checksum(COMPUTE_ROUNDS - 1), COMPUTED);
}

#[test]
fn cpu_time_adds_up_the_subtree_and_stays_with_the_parent() {
    let mut domains = tree();
    let tenant = create(&mut domains, ROOT);
    let child = create(&mut domains, tenant.index());
    let other = create(&mut domains, ROOT);
    domains.charge_time(tenant.index(), 10);
    domains.charge_time(child.index(), 100);
    domains.charge_time(other.index(), 1);
    assert_eq!(domains.own_time(tenant.index()), 10);
    assert_eq!(domains.total_time(tenant.index()), 110);
    assert_eq!(domains.total_time(ROOT), 111);
    // A destroyed domain still counts until its record is freed, and its
    // parent keeps the time afterwards.
    assert_eq!(remove(&mut domains, child), 1);
    assert_eq!(domains.own_time(tenant.index()), 110);
    assert_eq!(domains.total_time(tenant.index()), 110);
    assert_eq!(remove(&mut domains, tenant), 1);
    assert_eq!(domains.own_time(ROOT), 110);
    assert_eq!(domains.total_time(ROOT), 111);
    domains.charge_time(other.index(), u64::MAX);
    assert_eq!(domains.own_time(other.index()), u64::MAX);
}

#[test]
fn cpu_quotas_follow_the_tree() {
    let mut domains = tree();
    // Four CPUs of 100 ms periods, 10 ms of them guaranteed to the system.
    domains.set_cpu_capacity(400_000, 10_000);
    let tenant = create(&mut domains, ROOT);
    let quota = domains.cpu_quota(tenant.index());
    assert_eq!((quota.guarantee, quota.limit), (0, 400_000));
    assert_eq!(
        domains.configure_cpu(tenant.index(), 30_000, 20_000),
        Err(QuotaError::Invalid)
    );
    assert_eq!(
        domains.configure_cpu(tenant.index(), 0, 400_001),
        Err(QuotaError::Overcommit)
    );
    // Only the capacity less the system's reserve can be guaranteed.
    assert_eq!(
        domains.configure_cpu(tenant.index(), 390_001, 400_000),
        Err(QuotaError::Overcommit)
    );
    domains
        .configure_cpu(tenant.index(), 300_000, 350_000)
        .unwrap();
    let child = create(&mut domains, tenant.index());
    assert_eq!(domains.cpu_quota(child.index()).limit, 350_000);
    domains
        .configure_cpu(child.index(), 200_000, 300_000)
        .unwrap();
    // A parent keeps what its children hold.
    assert_eq!(
        domains.configure_cpu(tenant.index(), 100_000, 350_000),
        Err(QuotaError::Overcommit)
    );
    assert_eq!(
        domains.configure_cpu(tenant.index(), 300_000, 250_000),
        Err(QuotaError::Invalid)
    );
    assert_eq!(
        domains.configure_cpu(tenant.index(), 200_000, 299_999),
        Err(QuotaError::Overcommit)
    );
    let other = create(&mut domains, ROOT);
    assert_eq!(
        domains.configure_cpu(other.index(), 90_001, 100_000),
        Err(QuotaError::Overcommit)
    );
    // Destroying a tenant returns its guarantee.
    remove(&mut domains, tenant);
    domains
        .configure_cpu(other.index(), 390_000, 400_000)
        .unwrap();
}

#[test]
fn cpu_weights_are_bounded_and_kept() {
    let mut domains = tree();
    domains.set_cpu_capacity(100_000, 10_000);
    let tenant = create(&mut domains, ROOT);
    assert_eq!(domains.cpu_quota(tenant.index()).weight, DEFAULT_CPU_WEIGHT);
    assert_eq!(domains.cpu_quota(SYSTEM).weight, DEFAULT_CPU_WEIGHT);
    for weight in [0, MAX_CPU_WEIGHT + 1] {
        assert_eq!(
            domains.set_cpu_weight(tenant.index(), weight),
            Err(QuotaError::Invalid)
        );
    }
    domains.set_cpu_weight(tenant.index(), 300).unwrap();
    domains
        .set_cpu_weight(tenant.index(), MAX_CPU_WEIGHT)
        .unwrap();
    // Guarantees and limits keep the weight, and children start at the
    // default whatever their parent's weight.
    domains.configure_cpu(tenant.index(), 0, 50_000).unwrap();
    assert_eq!(domains.cpu_quota(tenant.index()).weight, MAX_CPU_WEIGHT);
    let child = create(&mut domains, tenant.index());
    assert_eq!(domains.cpu_quota(child.index()).weight, DEFAULT_CPU_WEIGHT);
}

#[test]
fn exclusive_cpu_sets_are_part_of_the_guarantee() {
    let mut domains = tree();
    domains.set_cpu_capacity(800_000, 10_000);
    let tenant = create(&mut domains, ROOT);
    // A set needs a guarantee of one period per logical CPU.
    assert_eq!(
        domains.dedicate_cpus(tenant.index(), 200_000),
        Err(QuotaError::Overcommit)
    );
    domains
        .configure_cpu(tenant.index(), 200_000, 800_000)
        .unwrap();
    domains.dedicate_cpus(tenant.index(), 200_000).unwrap();
    assert_eq!(domains.cpu_quota(tenant.index()).dedicated, 200_000);
    // A set is released before it is replaced.
    assert_eq!(
        domains.dedicate_cpus(tenant.index(), 100_000),
        Err(QuotaError::Invalid)
    );
    // The guarantee cannot fall below the set.
    assert_eq!(
        domains.configure_cpu(tenant.index(), 199_999, 800_000),
        Err(QuotaError::Overcommit)
    );
    // Only children of the root hold sets, and not the system domain.
    let child = create(&mut domains, tenant.index());
    domains
        .configure_cpu(child.index(), 100_000, 800_000)
        .unwrap();
    assert_eq!(
        domains.dedicate_cpus(child.index(), 100_000),
        Err(QuotaError::Invalid)
    );
    assert_eq!(domains.dedicate_cpus(SYSTEM, 0), Err(QuotaError::Invalid));
    // The set's guarantee is carved from the root like any other, so other
    // tenants' guarantees fit in the shared CPUs.
    let other = create(&mut domains, ROOT);
    assert_eq!(
        domains.configure_cpu(other.index(), 590_001, 800_000),
        Err(QuotaError::Overcommit)
    );
    domains.dedicate_cpus(tenant.index(), 0).unwrap();
    domains
        .configure_cpu(tenant.index(), 100_000, 800_000)
        .unwrap();
    assert_eq!(domains.cpu_quota(tenant.index()).dedicated, 0);
}

#[test]
fn namespaces_narrow_below_their_domain_and_keep_owners_apart() {
    let mut domains = tree();
    let a = create(&mut domains, ROOT);
    let b = create(&mut domains, ROOT);
    let a1 = create(&mut domains, a.index());
    let a2 = create(&mut domains, a.index());
    let bound = |root, owner| Namespace { root, owner };
    for permanent in [ROOT, SYSTEM] {
        assert_eq!(
            domains.bind(permanent, bound(5, 101)),
            Err(NamespaceError::Permanent)
        );
    }
    assert_eq!(
        domains.bind(a.index(), bound(5, 0)),
        Err(NamespaceError::Owner)
    );
    // A domain below another cannot be bound first.
    domains.bind(a2.index(), bound(9, 103)).unwrap();
    assert_eq!(
        domains.bind(a.index(), bound(5, 101)),
        Err(NamespaceError::Bound)
    );
    remove(&mut domains, a2);
    domains.bind(a.index(), bound(5, 101)).unwrap();
    assert_eq!(
        domains.bind(a.index(), bound(6, 101)),
        Err(NamespaceError::Bound)
    );
    // Below a bound domain, the owner stays the tenant's.
    assert_eq!(domains.namespace(a1.index()), Some(bound(5, 101)));
    assert_eq!(
        domains.bind(a1.index(), bound(7, 102)),
        Err(NamespaceError::Owner)
    );
    domains.bind(a1.index(), bound(7, 101)).unwrap();
    assert_eq!(domains.namespace(a1.index()), Some(bound(7, 101)));
    assert_eq!(domains.namespace(a.index()), Some(bound(5, 101)));
    // Another tenant cannot take the owner.
    assert_eq!(
        domains.bind(b.index(), bound(8, 101)),
        Err(NamespaceError::Owner)
    );
    assert_eq!(domains.namespace(b.index()), None);
    assert_eq!(domains.namespace(SYSTEM), None);
    domains.bind(b.index(), bound(8, 102)).unwrap();
    // A destroyed tenant's owner is free again.
    remove(&mut domains, a);
    assert_eq!(domains.namespace(a1.index()), None);
    let c = create(&mut domains, ROOT);
    domains.bind(c.index(), bound(5, 101)).unwrap();
}

#[test]
fn disk_io_guarantees_and_limits_follow_the_tree() {
    let mut domains = tree();
    let victim = create(&mut domains, ROOT).index();
    let adversary = create(&mut domains, ROOT).index();
    let capped = create(&mut domains, ROOT).index();
    let inner = create(&mut domains, victim).index();
    // Without a capacity no guarantee fits.
    assert_eq!(
        domains.configure_io(victim, IO_REQUESTS, 10, u64::MAX),
        Err(QuotaError::Overcommit)
    );
    domains.set_io_capacity(IO_REQUESTS, 100).unwrap();
    domains.set_io_capacity(IO_SECTORS, 1000).unwrap();
    domains
        .configure_io(victim, IO_REQUESTS, 40, u64::MAX)
        .unwrap();
    assert_eq!(
        domains.configure_io(adversary, IO_REQUESTS, 61, u64::MAX),
        Err(QuotaError::Overcommit)
    );
    assert_eq!(
        domains.configure_io(capped, IO_SECTORS, 20, 10),
        Err(QuotaError::Invalid)
    );
    domains.configure_io(capped, IO_SECTORS, 0, 100).unwrap();
    // A child's guarantee comes from its parent's, and a child's limit
    // stays within its parent's.
    assert_eq!(
        domains.configure_io(inner, IO_REQUESTS, 41, u64::MAX),
        Err(QuotaError::Overcommit)
    );
    domains
        .configure_io(inner, IO_REQUESTS, 40, u64::MAX)
        .unwrap();
    assert_eq!(
        domains.configure_io(victim, IO_REQUESTS, 39, u64::MAX),
        Err(QuotaError::Overcommit)
    );
    assert_eq!(
        domains.set_io_capacity(IO_REQUESTS, 39),
        Err(QuotaError::Overcommit)
    );

    // An idle victim holds nothing back: the adversary passes what the
    // victim's guarantee would leave it.
    for _ in 0..70 {
        assert_eq!(domains.admit_io(adversary), IoAdmission::Shared);
        domains.charge_io(adversary, 8);
    }
    domains.roll_io();
    domains.roll_io();
    // Once the victim reaches the device, the adversary takes what its
    // unused guarantee leaves.
    assert_eq!(domains.admit_io(inner), IoAdmission::Entitled);
    domains.charge_io(inner, 8);
    let mut served = 0;
    while domains.admit_io(adversary) == IoAdmission::Shared {
        domains.charge_io(adversary, 8);
        served += 1;
    }
    assert_eq!(served, 60);
    assert_eq!(domains.admit_io(adversary), IoAdmission::Reserved);
    // The victim's subdomain is entitled for the whole guarantee.
    for _ in 0..39 {
        assert_eq!(domains.admit_io(inner), IoAdmission::Entitled);
        domains.charge_io(inner, 8);
    }
    // With the guarantee spent, nothing is at stake: both share the rest.
    assert_eq!(domains.admit_io(inner), IoAdmission::Shared);
    assert_eq!(domains.admit_io(adversary), IoAdmission::Shared);
    assert_eq!(domains.io_quota(ROOT).used, [100, 800]);

    // The capped domain stops at its sector limit; one request may pass it.
    let mut sectors = 0;
    while domains.admit_io(capped) != IoAdmission::Limited {
        domains.charge_io(capped, 30);
        sectors += 30;
    }
    assert_eq!(sectors, 120);

    // A new period clears the use and keeps the busiest one.
    domains.roll_io();
    let quota = domains.io_quota(adversary);
    assert_eq!(
        (quota.used, quota.peak, quota.total),
        ([0; 2], [70, 560], [130, 1040])
    );
    assert_eq!(domains.admit_io(capped), IoAdmission::Shared);
    assert_eq!(domains.admit_io(adversary), IoAdmission::Shared);

    // The victim holds its guarantee for ten periods after its last
    // request, then lets the adversary use it.
    let served = |domains: &mut Tree| {
        let mut served = 0;
        while served < 200 && domains.admit_io(adversary) == IoAdmission::Shared {
            domains.charge_io(adversary, 1);
            served += 1;
        }
        served
    };
    for _ in 0..IO_ACTIVE_PERIODS - 1 {
        domains.roll_io();
        assert_eq!(served(&mut domains), 60);
    }
    domains.roll_io();
    assert_eq!(served(&mut domains), 200);
    domains.roll_io();

    // Destroying the victim returns its guarantee: the adversary is no
    // longer held back at 60 requests.
    let id = domains.id(victim).unwrap();
    remove(&mut domains, id);
    for _ in 0..90 {
        assert_eq!(domains.admit_io(adversary), IoAdmission::Shared);
        domains.charge_io(adversary, 1);
    }
    domains
        .configure_io(adversary, IO_REQUESTS, 100, u64::MAX)
        .unwrap();
}

#[test]
fn accounting_rejects_wrapped_sibling_guarantees() {
    let mut domains = tree_of(u64::MAX, 0);
    domains.set_cpu_capacity(u64::MAX, 0);
    let a = create(&mut domains, ROOT).index();
    let b = create(&mut domains, ROOT).index();
    for unit in [IO_REQUESTS, IO_SECTORS] {
        domains.set_io_capacity(unit, 100).unwrap();
        domains.configure_io(a, unit, 40, u64::MAX).unwrap();
        let root = domains.io_quota(ROOT);
        let child = domains.io_quota(b);
        assert_eq!(
            domains.configure_io(b, unit, u64::MAX, u64::MAX),
            Err(QuotaError::Overcommit)
        );
        assert_eq!(domains.io_quota(ROOT), root);
        assert_eq!(domains.io_quota(b), child);
    }
    domains.configure_cpu(a, 1, u64::MAX).unwrap();
    assert_eq!(
        domains.configure_cpu(b, u64::MAX, u64::MAX),
        Err(QuotaError::Overcommit)
    );
    let frames = Resource::Frames;
    domains.configure(frames, a, 1, u64::MAX).unwrap();
    assert_eq!(
        domains.configure(frames, b, u64::MAX, u64::MAX),
        Err(QuotaError::Overcommit)
    );
    domains.charge(frames, a, 1);
    assert_eq!(
        domains.admit(frames, b, u64::MAX),
        Err(QuotaError::Unavailable)
    );
}

#[test]
fn accounting_sibling_updates_match_wide_model() {
    let mut seed = 0x8c04_5a11_783b_1302_u64;
    for capacity in [100, u64::MAX] {
        let mut domains = tree_of(capacity, 0);
        domains.set_cpu_capacity(capacity, 0);
        domains.set_io_capacity(IO_SECTORS, capacity).unwrap();
        let slots: [usize; 4] = std::array::from_fn(|_| create(&mut domains, ROOT).index());
        let mut shares = [0_u64; 4];
        for step in 0..2048 {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            let child = (seed >> 32) as usize % slots.len();
            let slot = slots[child];
            let siblings =
                shares.iter().map(|&v| u128::from(v)).sum::<u128>() - u128::from(shares[child]);
            let available = capacity - siblings as u64;
            let new = match step % 6 {
                0 => 0,
                1 => available,
                2 => available.saturating_add(1),
                3 => u64::MAX,
                4 => seed % 101,
                _ => seed,
            };
            let expected = if siblings + u128::from(new) <= u128::from(capacity) {
                shares[child] = new;
                Ok(())
            } else {
                Err(QuotaError::Overcommit)
            };
            assert_eq!(
                domains.configure_io(slot, IO_SECTORS, new, u64::MAX),
                expected
            );
            assert_eq!(
                domains.configure_cpu(slot, new, capacity.max(new)),
                expected
            );
            assert_eq!(
                domains.configure(Resource::Frames, slot, new, capacity.max(new)),
                expected
            );
            for (&id, &share) in slots.iter().zip(&shares) {
                assert_eq!(domains.io_quota(id).guarantee[IO_SECTORS], share);
                assert_eq!(domains.cpu_quota(id).guarantee, share);
                assert_eq!(domains.guarantee(Resource::Frames, id), share);
            }
            assert_eq!(
                domains.reserved(Resource::Frames),
                shares.iter().sum::<u64>()
            );
        }
    }
}

#[test]
fn manager_publication_rolls_back_every_account() {
    use nova_abi::domains::Policy;
    let mut d = tree();
    d.set_cpu_capacity(100, 0);
    d.set_io_capacity(0, 40).unwrap();
    d.set_io_capacity(1, 50).unwrap();
    let id = create(&mut d, ROOT).index();
    let read = |d: &Tree| {
        (
            d.guarantee(Resource::Frames, id),
            d.limit(Resource::Frames, id),
            d.cpu_quota(id),
            d.cpu_quota(ROOT),
            d.io_quota(id),
            d.io_quota(ROOT),
        )
    };
    let before = read(&d);
    let policy = Policy {
        frames: Some((40, 45)),
        cpu: Some((50, 60)),
        weight: Some(1),
        requests: Some((10, 12)),
        sectors: Some((20, 30)),
    };
    for bad in [
        Policy {
            frames: Some((49, 49)),
            ..policy
        },
        Policy {
            cpu: Some((101, 101)),
            ..policy
        },
        Policy {
            weight: Some(0),
            ..policy
        },
        Policy {
            requests: Some((41, 0)),
            ..policy
        },
        Policy {
            sectors: Some((51, 0)),
            ..policy
        },
    ] {
        assert_eq!(
            d.publish_policy(id, bad, "denied", || panic!("unexpected publication")),
            Err("denied")
        );
        assert_eq!(read(&d), before);
    }
    assert_eq!(
        d.publish_policy(id, policy, "denied", || Err("full")),
        Err("full")
    );
    assert_eq!(read(&d), before);
    d.publish_policy(id, policy, "denied", || Ok(())).unwrap();
    let after = read(&d);
    assert_eq!(after.0, 40);
    let change = Policy {
        requests: Some((60, 0)),
        sectors: Some((19, 0)),
        ..Default::default()
    };
    assert!(
        d.publish_policy(ROOT, change, (), || panic!("capacity was refused"))
            .is_err()
    );
    assert_eq!(read(&d), after);
}

#[test]
fn sibling_guarantees_survive_parent_entitlement() {
    for unit in [IO_REQUESTS, IO_SECTORS] {
        let mut d = tree();
        let parent = create(&mut d, ROOT).index();
        d.set_io_capacity(unit, 100).unwrap();
        d.configure_io(parent, unit, 100, 100).unwrap();
        let a = create(&mut d, parent).index();
        let b = create(&mut d, parent).index();
        for child in [a, b] {
            d.configure_io(child, unit, 50, 100).unwrap();
        }
        for active in [true, false] {
            for _ in 0..=IO_ACTIVE_PERIODS {
                d.roll_io();
            }
            let serve = |d: &mut Tree, child| {
                if matches!(
                    d.admit_io(child),
                    IoAdmission::Entitled | IoAdmission::Shared
                ) {
                    d.charge_io(child, 1);
                }
            };
            if active {
                serve(&mut d, b);
            }
            for _ in 0..50 {
                serve(&mut d, a);
            }
            let admission = d.admit_io(a);
            for _ in 0..50 {
                serve(&mut d, a);
            }
            if active {
                for _ in 0..49 {
                    serve(&mut d, b);
                }
            }
            let delivery = [d.io_quota(a).used[unit], d.io_quota(b).used[unit]];
            println!("unit={unit} active={active} after50={admission:?} delivered={delivery:?}");
            assert_eq!(d.io_quota(parent).used[unit], 100);
            assert_eq!(
                admission,
                if active {
                    IoAdmission::Reserved
                } else {
                    IoAdmission::Entitled
                }
            );
            assert_eq!(delivery, if active { [50, 50] } else { [100, 0] });
        }
    }
}

/// Wall time on the host. All non-permanent domains have an active share.
#[test]
#[ignore = "run with --release --ignored --nocapture for the admission baseline"]
fn admission_cost() {
    use std::{hint::black_box, time::Instant};
    for count in [8, 64, 256, 1024] {
        let mut tree = tree();
        for unit in [IO_REQUESTS, IO_SECTORS] {
            tree.set_io_capacity(unit, 2 * count).unwrap();
        }
        let mut probe = 0;
        for _ in 2..count {
            probe = create(&mut tree, ROOT).index();
            for unit in [IO_REQUESTS, IO_SECTORS] {
                tree.configure_io(probe, unit, 2, u64::MAX).unwrap();
            }
            tree.charge_io(probe, 1);
        }
        tree.charge_io(probe, 1);
        assert_eq!(tree.admit_io(probe), IoAdmission::Shared);
        for _ in 0..1000 {
            black_box(tree.admit_io(black_box(probe)));
        }
        for trial in 0..3 {
            let mut samples = Vec::with_capacity(10000);
            let window = Instant::now();
            for _ in 0..10000 {
                let start = Instant::now();
                black_box(tree.admit_io(black_box(probe)));
                samples.push(start.elapsed().as_nanos());
            }
            let elapsed = window.elapsed().as_nanos();
            samples.sort_unstable();
            println!(
                "MODEL,{count},{trial},{elapsed},10000,{},{},{},{}",
                samples[4999], samples[9499], samples[9899], samples[9999]
            );
        }
    }
}

#[test]
fn sector_window_matches_active_siblings_at_each_depth() {
    let mut d = tree();
    d.set_io_capacity(IO_SECTORS, 160).unwrap();
    let parent = create(&mut d, ROOT).index();
    d.configure_io(parent, IO_SECTORS, 120, 150).unwrap();
    let mut children = Vec::new();
    for g in [10, 20, 30, 60] {
        let id = create(&mut d, parent);
        d.configure_io(id.index(), IO_SECTORS, g, 150).unwrap();
        children.push(id);
    }
    for period in 0..16 {
        for n in 0..50 {
            let a = children[(n + period) % children.len()].index();
            let other: u64 = children
                .iter()
                .map(|id| id.index())
                .filter(|&b| b != a)
                .map(|b| {
                    let q = d.io_quota(b);
                    if period == 0 && q.used[0] == 0 {
                        0
                    } else {
                        q.guarantee[1].saturating_sub(q.used[1])
                    }
                })
                .sum();
            let left = (if other == 0 { 150 } else { 120 - other })
                .saturating_sub(d.io_quota(parent).used[1]);
            assert_eq!(d.io_sector_budget(a), left);
            for cost in [1, 7, 31, left + 1] {
                assert_eq!(
                    matches!(
                        d.admit_io_cost(a, cost),
                        IoAdmission::Shared | IoAdmission::Entitled
                    ),
                    cost <= left
                );
            }
            if left > 0 {
                d.charge_io(a, left.min((n % 9 + 1) as u64));
            }
        }
        d.roll_io();
    }
    d.destroy(children[3]).unwrap();
    d.roll_io();
    assert_eq!(d.io_sector_budget(parent), 60);
    d.configure_io(children[2].index(), IO_SECTORS, 10, 150)
        .unwrap();
    assert_eq!(d.io_sector_budget(parent), 80);
}

#[test]
fn domain_store_capacity_bounds_creation_and_reuses_old_records() {
    let mut tree = Domains::new(Records(vec![None; 514]), [1024; RESOURCES], [0; RESOURCES]);
    let root = tree.id(ROOT).unwrap();
    assert_eq!(tree.create(root, 514), Err(Error::Full));
    let mut records = Vec::new();
    while let Some(slot) = tree.free_index() {
        records.push(tree.create(root, slot).unwrap());
    }
    assert_eq!(records.len(), 512);
    for index in [0, 510, 511] {
        let old = records[index];
        remove(&mut tree, old);
        assert_eq!(tree.free_index(), Some(old.index()));
        let fresh = create(&mut tree, ROOT);
        assert_ne!(fresh, old);
        assert!(!tree.is_live(old));
    }
}

#[test]
fn disk_priority_requires_active_unused_admissible_service() {
    let mut d = tree();
    let victim = create(&mut d, ROOT).index();
    let worker = create(&mut d, victim).index();
    let shared = create(&mut d, ROOT).index();
    d.set_io_capacity(IO_REQUESTS, 10).unwrap();
    d.configure_io(victim, IO_REQUESTS, 3, u64::MAX).unwrap();
    d.configure_io(worker, IO_REQUESTS, 0, 2).unwrap();
    assert!(!d.has_io_reservations());
    assert!(!d.io_priority(worker));
    d.charge_io(worker, 8);
    assert!(d.has_io_reservations());
    assert!(d.io_priority(worker));
    assert!(!d.io_priority(ROOT));
    assert!(!d.io_priority(shared));
    d.charge_io(worker, 8);
    assert_eq!(d.admit_io(worker), IoAdmission::Limited);
    assert!(!d.io_priority(worker));
    assert!(d.io_priority(victim));
    d.charge_io(victim, 8);
    assert!(!d.io_priority(victim));
    assert!(!d.has_io_reservations());
    d.roll_io();
    assert!(d.io_priority(worker));
    for _ in 0..IO_ACTIVE_PERIODS {
        d.roll_io();
    }
    assert!(!d.has_io_reservations());
    assert!(!d.io_priority(worker));
    d.charge_io(worker, 8);
    assert!(d.io_priority(worker));
    let id = d.id(victim).unwrap();
    remove(&mut d, id);
    assert!(!d.has_io_reservations());
}

#[test]
fn disk_reservation_survives_request_target_until_sector_target() {
    let mut d = tree();
    let victim = create(&mut d, ROOT).index();
    d.set_io_capacity(IO_REQUESTS, 18).unwrap();
    d.set_io_capacity(IO_SECTORS, 925).unwrap();
    d.configure_io(victim, IO_REQUESTS, 9, u64::MAX).unwrap();
    d.configure_io(victim, IO_SECTORS, 462, u64::MAX).unwrap();
    for _ in 0..9 {
        d.charge_io(victim, 48);
    }
    assert!(!d.io_priority(victim));
    assert!(d.has_io_reservations());
    d.charge_io(victim, 48);
    assert!(!d.has_io_reservations());
}

#[test]
fn exclusive_capacity_is_exact_and_rejected_updates_preserve_ancestors() {
    use nova_abi::time::{CPU_PERIOD_US as p, SYSTEM_CPU_US};
    let mut d = tree();
    d.set_cpu_capacity(4 * p, SYSTEM_CPU_US);
    let a = create(&mut d, ROOT).index();
    let b = create(&mut d, ROOT).index();
    let child = create(&mut d, a).index();
    d.configure_cpu(a, 2 * p + 1, 4 * p).unwrap();
    let snapshot = |d: &Domains<Records>| [ROOT, a, b, child].map(|i| d.cpu_quota(i));
    let before = snapshot(&d);
    assert_eq!(d.dedicate_cpus(a, 2 * p), Err(QuotaError::Overcommit));
    assert_eq!(snapshot(&d), before);
    d.configure_cpu(a, 2 * p, 4 * p).unwrap();
    d.dedicate_cpus(a, 2 * p).unwrap();
    let pinned = snapshot(&d);
    for g in [2 * p - 1, 2 * p + 1] {
        assert_eq!(d.configure_cpu(a, g, 4 * p), Err(QuotaError::Overcommit));
        assert_eq!(snapshot(&d), pinned);
    }
    d.configure_cpu(child, 2 * p, 2 * p).unwrap();
    d.configure_cpu(b, 2 * p - SYSTEM_CPU_US, 4 * p).unwrap();
    let full = snapshot(&d);
    assert_eq!(
        d.configure_cpu(child, 2 * p + 1, 4 * p),
        Err(QuotaError::Overcommit)
    );
    assert_eq!(
        d.configure_cpu(b, 2 * p - SYSTEM_CPU_US + 1, 4 * p),
        Err(QuotaError::Overcommit)
    );
    assert_eq!(snapshot(&d), full);
    d.dedicate_cpus(a, 0).unwrap();
    d.configure_cpu(b, p, 4 * p).unwrap();
    d.configure_cpu(a, 2 * p + 1, 4 * p).unwrap();
}

#[path = "domains/delegation.rs"]
mod delegation;

#[test]
fn observer_cannot_back_cpu_admission() {
    let mut d = tree();
    d.set_cpu_supply(200_000, 100_000, 10_000);
    let a = create(&mut d, ROOT).index();
    let b = create(&mut d, ROOT).index();
    assert_eq!(d.cpu_quota(ROOT).limit, 200_000);
    assert_eq!(d.cpu_quota(ROOT).guarantee, 100_000);
    assert_eq!(
        d.configure_cpu(a, 140_000, 200_000),
        Err(QuotaError::Overcommit)
    );
    d.configure_cpu(a, 90_000, 200_000).unwrap();
    assert_eq!(d.configure_cpu(b, 1, 1), Err(QuotaError::Overcommit));
    d.configure_cpu(a, 89_999, 200_000).unwrap();
    d.configure_cpu(b, 1, 1).unwrap();
}
