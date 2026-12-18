//! Resource domains: the tree of accounts that ADR 0093 charges every
//! resource to, and the capabilities that name them. See ADR 0094.
//!
//! Each domain is one [`Record`] with an account per resource (ADR 0095 to
//! ADR 0097). The records live in a [`Store`]: in the kernel, one page of
//! kernel object memory per created domain (ADR 0099). Children are linked
//! lists, and each account keeps the aggregates that admission needs, so a
//! charge costs a walk up the tree, at most [`MAX_DEPTH`] steps.

pub use crate::objects::MAX_DOMAINS;
/// The depth of the deepest domain. The root is at depth 0 and the system
/// domain and tenants at depth 1.
pub const MAX_DEPTH: u8 = 8;
/// The domain that holds the whole machine.
pub const ROOT: usize = 0;
/// The domain of system services, a child of the root.
pub const SYSTEM: usize = 1;
/// Capability slots per task: one page of kernel object memory (ADR 0100),
/// and every slot fits the eight bits that operations 57–59 give it.
pub const SLOTS: usize = 256;

/// Capability rights.
pub mod rights {
    /// Query the domain's usage.
    pub const READ: u8 = 1;
    /// Create child domains.
    pub const CREATE: u8 = 2;
    /// Start tasks in the domain.
    pub const SPAWN: u8 = 4;
    /// Destroy the domain with everything in it.
    pub const DESTROY: u8 = 8;
    /// Set the domain's guarantees and limits (ADR 0096).
    pub const CONFIGURE: u8 = 16;
    pub const ALL: u8 = READ | CREATE | SPAWN | DESTROY | CONFIGURE;
    /// The rights a task receives for its own domain: it may use and divide
    /// it, but not destroy it.
    pub const MEMBER: u8 = READ | CREATE | SPAWN;
}

/// Resources the kernel charges each domain for (ADR 0097). Frames are
/// memory (ADR 0095); the others are entries of kernel tables.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Resource {
    /// Physical frames.
    Frames = 0,
    /// Task slots, charged to the task's domain.
    Tasks = 1,
    /// Domains, charged to the new domain's parent.
    Domains = 2,
    /// Shared buffers, charged to the creator's domain.
    Buffers = 3,
    /// Buffer and mailbox grants, charged to the grantee's domain.
    Grants = 4,
    /// Mailboxes, charged to the domain they were created in (ADR 0104).
    Mailboxes = 5,
}

/// The number of resources.
pub const RESOURCES: usize = 6;

impl Resource {
    pub const ALL: [Self; RESOURCES] = [
        Self::Frames,
        Self::Tasks,
        Self::Domains,
        Self::Buffers,
        Self::Grants,
        Self::Mailboxes,
    ];

    /// The resource a domain operation names in bits 15–8 of its slot
    /// argument, and the slot in bits 7–0.
    pub fn decode(argument: u64) -> Option<(Self, u64)> {
        let resource = *Self::ALL.get(usize::try_from(argument >> 8).ok()?)?;
        Some((resource, argument & 0xff))
    }

    /// The slot argument that names `slot` and this resource.
    pub const fn encode(self, slot: u64) -> u64 {
        slot & 0xff | (self as u64) << 8
    }

    pub const fn index(self) -> usize {
        self as usize
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Frames => "frames",
            Self::Tasks => "tasks",
            Self::Domains => "domains",
            Self::Buffers => "buffers",
            Self::Grants => "grants",
            Self::Mailboxes => "mailboxes",
        }
    }
}

/// One generation of one domain slot. A destroyed domain's identifiers stay
/// stale even after its slot is reused, because every new domain takes the
/// next value of one 32-bit generation counter.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Id {
    index: u16,
    generation: u32,
}

impl Id {
    pub fn index(self) -> usize {
        usize::from(self.index)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    /// The domain no longer exists.
    Stale,
    /// Every domain slot is in use.
    Full,
    /// The root and the system domain cannot be destroyed.
    Permanent,
    /// The new domain would be deeper than [`MAX_DEPTH`].
    Depth,
}

/// Why a request for a resource, or a setting, was refused (ADR 0096).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum QuotaError {
    /// A guarantee above its limit.
    Invalid,
    /// The domain or a domain above it would pass its limit.
    Limit,
    /// No free unit is left outside the unused guarantees of others.
    Unavailable,
    /// The parent cannot back the setting, or it is below what the domain
    /// or its children already hold.
    Overcommit,
}

/// The directory that a domain's tasks see as `/data`, and the owner of
/// the records they create there (ADR 0128).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Namespace {
    /// The directory's identity on the data volume.
    pub root: u64,
    /// The volume owner recorded in every record the domain creates.
    pub owner: u64,
}

/// The volume owner of the system, which no namespace may use.
pub const SYSTEM_OWNER: u64 = 0;

/// Why a namespace binding was refused (ADR 0128).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NamespaceError {
    /// The root and the system domain see the whole volume.
    Permanent,
    /// The domain, or a domain below it, already has a namespace.
    Bound,
    /// The owner is the system's, differs from the namespace the domain
    /// inherits, or belongs to another tenant's namespace.
    Owner,
}

const NONE: u16 = u16::MAX;

/// One domain's account of one resource.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Account {
    /// Units charged to the domain itself.
    own: u64,
    /// Units charged to the domain and every live domain below it.
    total: u64,
    guarantee: u64,
    limit: u64,
    /// The guarantees of the live children.
    carved: u64,
    /// What the live children use beyond their guarantees.
    spilled: u64,
    /// What this domain and its subtree use beyond its guarantee, which
    /// falls to the parent.
    spill: u64,
    /// The part of its guarantee that nothing uses.
    unused: u64,
    /// The unused guarantees of every live domain strictly below it.
    reserved_below: u64,
}

impl Account {
    /// The spill and unused part for a demand of `own + spilled` against
    /// the part of the guarantee not carved out for children.
    fn split(&self, own: u64, spilled: u64) -> (u64, u64) {
        let demand = own + spilled;
        let pool = self.guarantee - self.carved;
        (demand.saturating_sub(pool), pool.saturating_sub(demand))
    }
}

/// One domain.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Record {
    parent: u16,
    first_child: u16,
    next: u16,
    previous: u16,
    generation: u32,
    depth: u8,
    /// False from destroy until the record is freed.
    live: bool,
    accounts: [Account; RESOURCES],
    /// CPU time, in TSC cycles, of the domain's retired tasks and of its
    /// freed descendants (ADR 0121).
    time: u64,
    /// CPU time quotas per period (ADR 0122).
    cpu: CpuQuota,
    /// The domain's own namespace, if it was given one (ADR 0128).
    namespace: Option<Namespace>,
    /// Disk I/O quotas and this period's use (ADR 0130).
    io: IoQuota,
}

/// A domain holds its unused disk I/O guarantee while it reached the device
/// in this period or one of the previous ones up to this many (ADR 0130).
pub const IO_ACTIVE_PERIODS: u32 = 10;

/// Disk I/O units, each counted per period (ADR 0130).
pub const IO_UNITS: usize = 2;
/// Requests: calls that reached the data volume's device.
pub const IO_REQUESTS: usize = 0;
/// Sectors of 512 bytes read from or written to the device.
pub const IO_SECTORS: usize = 1;

/// A domain's disk I/O guarantees and limits per period in each unit, the
/// guarantees carved from them for its children, and what its subtree used
/// this period, in all and at most in one period (ADR 0130). The root's
/// guarantee is the device's capacity, zero until it is set; a limit of
/// `u64::MAX` is none.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IoQuota {
    pub guarantee: [u64; IO_UNITS],
    pub limit: [u64; IO_UNITS],
    carved: [u64; IO_UNITS],
    reserved: [u64; IO_UNITS],
    pub used: [u64; IO_UNITS],
    /// Periods since the subtree last reached the device, up to
    /// [`IO_ACTIVE_PERIODS`].
    idle: u32,
    pub total: [u64; IO_UNITS],
    pub peak: [u64; IO_UNITS],
}

impl Default for IoQuota {
    fn default() -> Self {
        Self {
            guarantee: [0; IO_UNITS],
            limit: [u64::MAX; IO_UNITS],
            carved: [0; IO_UNITS],
            reserved: [0; IO_UNITS],
            used: [0; IO_UNITS],
            idle: IO_ACTIVE_PERIODS,
            total: [0; IO_UNITS],
            peak: [0; IO_UNITS],
        }
    }
}

impl IoQuota {
    /// Whether the domain is within a guarantee: it has one, and its
    /// subtree used less than it this period in every guaranteed unit.
    fn within_guarantee(&self) -> bool {
        self.guarantee.iter().any(|&guarantee| guarantee != 0)
            && (0..IO_UNITS)
                .all(|unit| self.guarantee[unit] == 0 || self.used[unit] < self.guarantee[unit])
    }

    /// What the subtree may still claim of its guarantee this period: none
    /// unless it reached the device in this period or one of the previous
    /// [`IO_ACTIVE_PERIODS`], so that an idle tenant's guarantee does not
    /// hold capacity back. The window outlasts a period in which a tenant
    /// got no CPU time to make a request.
    fn unused(&self, unit: usize) -> u64 {
        let active = self.idle < IO_ACTIVE_PERIODS || self.used.iter().any(|&used| used != 0);
        if active {
            self.guarantee[unit].saturating_sub(self.used[unit])
        } else {
            0
        }
    }
}

/// Whether a domain's next disk request may start this period (ADR 0130).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IoAdmission {
    /// The domain or one above it, below the root, is within its guarantee.
    Entitled,
    /// No unused guarantee of another tenant is at stake, or the capacity
    /// has room beside them.
    Shared,
    /// The domain or one above it reached its limit.
    Limited,
    /// Serving it would leave less than other tenants' unused guarantees.
    Reserved,
}

/// The CPU weight of a domain that was never given one (ADR 0124).
pub const DEFAULT_CPU_WEIGHT: u64 = 100;
/// The largest CPU weight.
pub const MAX_CPU_WEIGHT: u64 = 10_000;

/// A domain's CPU guarantee and limit, in microseconds of CPU time per
/// period across the machine, and the guarantees carved from it for its
/// children (ADR 0122). Its weight sets its share of the time that
/// siblings use beyond their guarantees (ADR 0124). The CPU time of its
/// exclusive CPU set, one period per logical CPU, is part of its guarantee
/// (ADR 0125).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CpuQuota {
    pub guarantee: u64,
    pub limit: u64,
    pub weight: u64,
    pub dedicated: u64,
    carved: u64,
}

impl Default for CpuQuota {
    fn default() -> Self {
        Self {
            guarantee: 0,
            limit: 0,
            weight: DEFAULT_CPU_WEIGHT,
            dedicated: 0,
            carved: 0,
        }
    }
}

/// Where the records live: slots `0..MAX_DOMAINS`, each empty or holding
/// one record.
pub trait Store {
    /// Addressable records, including the permanent pair.
    fn capacity(&self) -> usize {
        MAX_DOMAINS
    }
    fn get(&self, index: usize) -> Option<&Record>;
    fn get_mut(&mut self, index: usize) -> Option<&mut Record>;
    /// Fill the empty slot `index`.
    fn put(&mut self, index: usize, record: Record);
    /// Empty slot `index` and return its record.
    fn take(&mut self, index: usize) -> Record;
}

/// The domain tree with its accounts.
pub struct Domains<S> {
    store: S,
    next_generation: u32,
    live: usize,
    /// Units charged to every record, live or destroyed, per resource.
    used: [u64; RESOURCES],
}

/// Add a signed change to a counter that must stay in range.
fn adjust(value: &mut u64, delta: i128) {
    *value = u64::try_from(i128::from(*value) + delta).expect("domain aggregate out of range");
}

fn difference(new: u64, old: u64) -> i128 {
    i128::from(new) - i128::from(old)
}

/// Replace a child's share without ever forming an unrepresentable total.
fn replace_share(carved: u64, old: u64, new: u64, budget: u64) -> Result<u64, QuotaError> {
    carved
        .checked_sub(old)
        .and_then(|siblings| siblings.checked_add(new))
        .filter(|&total| total <= budget)
        .ok_or(QuotaError::Overcommit)
}

impl<S: Store> Domains<S> {
    /// The root and the system domain in `store`. Each resource's capacity
    /// is the root's guarantee and limit. The system domain is guaranteed
    /// `system` of each, and its limit is the capacity.
    pub fn new(mut store: S, capacity: [u64; RESOURCES], system: [u64; RESOURCES]) -> Self {
        let mut root = Record::new(ROOT, 0, 1);
        let mut services = Record::new(ROOT, 1, 1);
        for index in 0..RESOURCES {
            assert!(system[index] <= capacity[index]);
            root.accounts[index].guarantee = capacity[index];
            root.accounts[index].limit = capacity[index];
            root.accounts[index].carved = system[index];
            root.accounts[index].reserved_below = system[index];
            services.accounts[index].guarantee = system[index];
            services.accounts[index].limit = capacity[index];
            services.accounts[index].unused = system[index];
        }
        root.first_child = SYSTEM as u16;
        store.put(ROOT, root);
        store.put(SYSTEM, services);
        Self {
            store,
            next_generation: 2,
            live: 2,
            used: [0; RESOURCES],
        }
    }

    fn record(&self, index: usize) -> &Record {
        self.store.get(index).expect("a domain record exists")
    }

    fn record_mut(&mut self, index: usize) -> &mut Record {
        self.store.get_mut(index).expect("a domain record exists")
    }

    fn account(&self, resource: Resource, index: usize) -> &Account {
        &self.record(index).accounts[resource.index()]
    }

    fn account_mut(&mut self, resource: Resource, index: usize) -> &mut Account {
        &mut self.record_mut(index).accounts[resource.index()]
    }

    /// The live identifier of slot `index`.
    pub fn id(&self, index: usize) -> Option<Id> {
        let record = self.store.get(index).filter(|record| record.live)?;
        Some(Id {
            index: index as u16,
            generation: record.generation,
        })
    }

    pub fn is_live(&self, id: Id) -> bool {
        self.id(id.index()) == Some(id)
    }

    /// Whether slot `index` holds a live domain.
    pub fn occupied(&self, index: usize) -> bool {
        self.id(index).is_some()
    }

    /// Whether slot `index` holds a destroyed domain that is not yet freed.
    pub fn removed(&self, index: usize) -> bool {
        self.store.get(index).is_some_and(|record| !record.live)
    }

    /// Live domains, the root and the system domain included.
    pub fn live(&self) -> usize {
        self.live
    }

    /// The parent of a live domain; the root is its own parent.
    pub fn parent(&self, id: Id) -> Result<Id, Error> {
        let record = self.node(id)?;
        Ok(self
            .id(usize::from(record.parent))
            .expect("a live domain's parent is live"))
    }

    /// The parent slot of the record in slot `index`; the root is its own
    /// parent.
    pub fn parent_index(&self, index: usize) -> Option<usize> {
        Some(usize::from(self.store.get(index)?.parent))
    }

    /// The first empty slot, which a new domain can take.
    pub fn free_index(&self) -> Option<usize> {
        (SYSTEM + 1..self.store.capacity()).find(|&index| self.store.get(index).is_none())
    }

    /// Create a child of `parent` in the empty slot `index`, with no
    /// guarantee and its parent's limits.
    pub fn create(&mut self, parent: Id, index: usize) -> Result<Id, Error> {
        let depth = self.node(parent)?.depth + 1;
        if depth > MAX_DEPTH {
            return Err(Error::Depth);
        }
        if index >= self.store.capacity() || self.store.get(index).is_some() {
            return Err(Error::Full);
        }
        let generation = self.next_generation;
        self.next_generation = generation.wrapping_add(1).max(2);
        let parent_index = parent.index();
        let mut record = Record::new(parent_index, depth, generation);
        let above = self.record(parent_index);
        for (account, parent) in record.accounts.iter_mut().zip(&above.accounts) {
            account.limit = parent.limit;
        }
        record.cpu.limit = above.cpu.limit;
        record.io.limit = above.io.limit;
        let first = above.first_child;
        record.next = first;
        if first != NONE {
            self.record_mut(usize::from(first)).previous = index as u16;
        }
        self.record_mut(parent_index).first_child = index as u16;
        self.store.put(index, record);
        self.live += 1;
        Ok(Id {
            index: index as u16,
            generation,
        })
    }

    /// Whether live slot `index` is `ancestor` or below it.
    pub fn within(&self, index: usize, ancestor: usize) -> bool {
        let mut current = index;
        for _ in 0..=MAX_DEPTH {
            let Some(record) = self.store.get(current).filter(|record| record.live) else {
                return false;
            };
            if current == ancestor {
                return true;
            }
            if current == ROOT {
                return false;
            }
            current = usize::from(record.parent);
        }
        false
    }

    /// The namespace in effect for live slot `index`: its own, or the
    /// nearest one above it. The root and the system domain have none.
    pub fn namespace(&self, index: usize) -> Option<Namespace> {
        let mut current = index;
        for _ in 0..=MAX_DEPTH {
            let record = self.store.get(current).filter(|record| record.live)?;
            if let Some(namespace) = record.namespace {
                return Some(namespace);
            }
            if current == ROOT {
                return None;
            }
            current = usize::from(record.parent);
        }
        None
    }

    /// The namespace of live slot `index` if it holds its own and no domain
    /// above it holds one: the domain whose quota is its owner's (ADR 0129).
    pub fn top_namespace(&self, index: usize) -> Option<Namespace> {
        let record = self.store.get(index).filter(|record| record.live)?;
        let own = record.namespace?;
        let parent = usize::from(record.parent);
        (index != ROOT && self.namespace(parent).is_none()).then_some(own)
    }

    /// Check that live slot `index` may be bound to a namespace of `owner`,
    /// before the caller resolves or creates its directory. A domain is
    /// bound at most once and before any domain below it. Below a bound
    /// domain, a namespace narrows the one above it and keeps its owner.
    /// Elsewhere, the owner must be no other namespace's.
    pub fn check_bind(&self, index: usize, owner: u64) -> Result<(), NamespaceError> {
        if matches!(index, ROOT | SYSTEM) {
            return Err(NamespaceError::Permanent);
        }
        if owner == SYSTEM_OWNER {
            return Err(NamespaceError::Owner);
        }
        let mut inherited = None;
        for other in 0..self.store.capacity() {
            let Some(namespace) = self
                .store
                .get(other)
                .filter(|record| record.live)
                .and_then(|record| record.namespace)
            else {
                continue;
            };
            if self.within(other, index) {
                return Err(NamespaceError::Bound);
            }
            if self.within(index, other) {
                inherited = Some(namespace.owner);
            } else if namespace.owner == owner {
                return Err(NamespaceError::Owner);
            }
        }
        if inherited.is_some_and(|inherited| inherited != owner) {
            return Err(NamespaceError::Owner);
        }
        Ok(())
    }

    /// Bind live slot `index` to `namespace`, under the rules of
    /// [`Self::check_bind`].
    pub fn bind(&mut self, index: usize, namespace: Namespace) -> Result<(), NamespaceError> {
        self.check_bind(index, namespace.owner)?;
        self.record_mut(index).namespace = Some(namespace);
        Ok(())
    }

    /// The live children of slot `parent`.
    pub fn children(&self, parent: usize) -> Children<'_, S> {
        Children {
            domains: self,
            next: self
                .store
                .get(parent)
                .map_or(NONE, |record| record.first_child),
        }
    }

    /// Call `visit` for slot `top` and every domain below it, live or
    /// destroyed with it.
    pub fn walk(&self, top: usize, mut visit: impl FnMut(usize)) {
        let mut current = Some(top);
        while let Some(index) = current {
            visit(index);
            current = self.after(top, index);
        }
    }

    /// The slot after `current` in a preorder walk of slot `top`'s subtree.
    fn after(&self, top: usize, current: usize) -> Option<usize> {
        let first = self.record(current).first_child;
        if first != NONE {
            return Some(usize::from(first));
        }
        let mut current = current;
        loop {
            if current == top {
                return None;
            }
            let record = self.record(current);
            if record.next != NONE {
                return Some(usize::from(record.next));
            }
            current = usize::from(record.parent);
        }
    }

    /// Charge `cycles` of CPU time to slot `index` itself (ADR 0121).
    pub fn charge_time(&mut self, index: usize, cycles: u64) {
        let time = &mut self.record_mut(index).time;
        *time = time.saturating_add(cycles);
    }

    /// Give the root `capacity` microseconds of CPU time per period as its
    /// guarantee and limit, and guarantee the system domain `system` of
    /// them (ADR 0122). Call before any domain is created.
    pub fn set_cpu_capacity(&mut self, capacity: u64, system: u64) {
        self.set_cpu_supply(capacity, capacity, system);
    }

    /// Keep the hardware ceiling visible for topology-dependent clients.
    /// Only task-serving CPUs may back admission, including SYSTEM.
    pub fn set_cpu_supply(&mut self, capacity: u64, available: u64, system: u64) {
        assert!(system <= available && available <= capacity && self.live == 2);
        self.record_mut(ROOT).cpu = CpuQuota {
            guarantee: available,
            limit: capacity,
            carved: system,
            ..CpuQuota::default()
        };
        self.record_mut(SYSTEM).cpu = CpuQuota {
            guarantee: system,
            limit: capacity,
            carved: 0,
            ..CpuQuota::default()
        };
    }

    /// The CPU quotas of slot `index`.
    pub fn cpu_quota(&self, index: usize) -> CpuQuota {
        self.record(index).cpu
    }

    /// Set the CPU guarantee and limit of slot `index`, in microseconds per
    /// period, under the rules of the other resources: a guarantee within
    /// the limit, a limit within the parent's, the guarantees of siblings
    /// within the parent's guarantee, and no less than the domain's
    /// children hold (ADR 0122). An exclusive set fixes the guarantee (ADR 0167).
    pub fn configure_cpu(
        &mut self,
        index: usize,
        guarantee: u64,
        limit: u64,
    ) -> Result<(), QuotaError> {
        assert!(index != ROOT, "the root's quotas are the capacity");
        if guarantee > limit {
            return Err(QuotaError::Invalid);
        }
        let parent = usize::from(self.record(index).parent);
        let above = self.record(parent).cpu;
        let own = self.record(index).cpu;
        let carved = replace_share(above.carved, own.guarantee, guarantee, above.guarantee)?;
        if limit > above.limit
            || own.carved > guarantee
            || (own.dedicated != 0 && own.dedicated != guarantee)
            || self
                .children(index)
                .any(|child| self.record(child).cpu.limit > limit)
        {
            return Err(QuotaError::Overcommit);
        }
        self.record_mut(parent).cpu.carved = carved;
        let cpu = &mut self.record_mut(index).cpu;
        cpu.guarantee = guarantee;
        cpu.limit = limit;
        Ok(())
    }

    /// Set the CPU weight of slot `index`: from 1 to [`MAX_CPU_WEIGHT`]
    /// (ADR 0124). Weights only compare siblings, so no admission applies.
    pub fn set_cpu_weight(&mut self, index: usize, weight: u64) -> Result<(), QuotaError> {
        assert!(index != ROOT, "the root has no siblings");
        if weight == 0 || weight > MAX_CPU_WEIGHT {
            return Err(QuotaError::Invalid);
        }
        self.record_mut(index).cpu.weight = weight;
        Ok(())
    }

    /// Record that slot `index` holds an exclusive CPU set giving
    /// `dedicated` microseconds per period, or with zero none (ADR 0125).
    /// Only children of the root hold sets, a set is released before it is
    /// replaced, and the domain's guarantee must equal its capacity.
    pub fn dedicate_cpus(&mut self, index: usize, dedicated: u64) -> Result<(), QuotaError> {
        let record = self.record(index);
        if usize::from(record.parent) != ROOT
            || index == SYSTEM
            || (dedicated != 0 && record.cpu.dedicated != 0)
        {
            return Err(QuotaError::Invalid);
        }
        if dedicated != 0 && dedicated != record.cpu.guarantee {
            return Err(QuotaError::Overcommit);
        }
        self.record_mut(index).cpu.dedicated = dedicated;
        Ok(())
    }

    /// The disk I/O quotas and use of slot `index` (ADR 0130).
    pub fn io_quota(&self, index: usize) -> IoQuota {
        self.record(index).io
    }

    /// Set the device's capacity in `unit` per period: the root's
    /// guarantee. It may not fall below the guarantees carved from it.
    pub fn set_io_capacity(&mut self, unit: usize, capacity: u64) -> Result<(), QuotaError> {
        let io = &mut self.record_mut(ROOT).io;
        if capacity < io.carved[unit] {
            return Err(QuotaError::Overcommit);
        }
        io.guarantee[unit] = capacity;
        Ok(())
    }

    /// Set the disk I/O guarantee and limit of slot `index` in `unit` per
    /// period, `u64::MAX` for no limit, under the rules of the CPU: a
    /// guarantee within the limit, a limit within the parent's, the
    /// guarantees of siblings within the parent's guarantee, and no less
    /// than the domain's children hold (ADR 0130).
    pub fn configure_io(
        &mut self,
        index: usize,
        unit: usize,
        guarantee: u64,
        limit: u64,
    ) -> Result<(), QuotaError> {
        assert!(index != ROOT, "the root's guarantee is the capacity");
        if guarantee > limit {
            return Err(QuotaError::Invalid);
        }
        let parent = usize::from(self.record(index).parent);
        let above = self.record(parent).io;
        let own = self.record(index).io;
        let carved = replace_share(
            above.carved[unit],
            own.guarantee[unit],
            guarantee,
            above.guarantee[unit],
        )?;
        if limit > above.limit[unit]
            || own.carved[unit] > guarantee
            || self
                .children(index)
                .any(|child| self.record(child).io.limit[unit] > limit)
        {
            return Err(QuotaError::Overcommit);
        }
        self.record_mut(parent).io.carved[unit] = carved;
        let io = &mut self.record_mut(index).io;
        io.guarantee[unit] = guarantee;
        io.limit[unit] = limit;
        let new = io.unused(unit);
        self.record_mut(parent).io.reserved[unit] = above.reserved[unit] - own.unused(unit) + new;
        Ok(())
    }

    /// The live domains from `index` up to the root, `index` first.
    fn path_up(&self, index: usize) -> impl Iterator<Item = usize> + '_ {
        let mut next = Some(index);
        core::iter::from_fn(move || {
            let current = next?;
            next = (current != ROOT).then(|| usize::from(self.record(current).parent));
            Some(current)
        })
    }

    /// A recently active reservation can justify giving a runnable
    /// writer the first opportunity to issue. Never promote a capped
    /// or blocked branch. Root capacity is not a tenant reservation.
    pub fn io_priority(&self, index: usize) -> bool {
        self.path_up(index).take_while(|&i| i != ROOT).any(|i| {
            let quota = self.record(i).io;
            quota.within_guarantee() && (0..IO_UNITS).any(|unit| quota.unused(unit) != 0)
        }) && self.admit_io(index) == IoAdmission::Entitled
    }

    /// Fast negative check before examining competing tasks.
    pub fn has_io_reservations(&self) -> bool {
        self.record(ROOT).io.reserved != [0; IO_UNITS]
    }

    /// Admit a call that needs at least one device sector.
    pub fn admit_io(&self, index: usize) -> IoAdmission {
        self.admit_io_cost(index, 1)
    }

    /// Check the full cost before issuing a known-size request (ADR 0137).
    pub fn admit_io_cost(&self, index: usize, sectors: u64) -> IoAdmission {
        let mut entitled = false;
        let mut child = [0; IO_UNITS];
        let mut reserved = false;
        for current in self.path_up(index) {
            let io = self.record(current).io;
            for (unit, cost) in [1, sectors].into_iter().enumerate() {
                if current != ROOT && cost > io.limit[unit].saturating_sub(io.used[unit]) {
                    return IoAdmission::Limited;
                }
                let other = io.reserved[unit] - child[unit];
                if other != 0
                    && cost
                        > io.guarantee[unit]
                            .saturating_sub(other)
                            .saturating_sub(io.used[unit])
                {
                    reserved = true;
                }
                child[unit] = io.unused(unit);
            }
            entitled |= current != ROOT && io.within_guarantee();
        }
        if reserved {
            IoAdmission::Reserved
        } else if entitled {
            IoAdmission::Entitled
        } else {
            IoAdmission::Shared
        }
    }

    /// Exclusive sector allowance for the sole device issuer. Reserve only
    /// after request admission, then settle actual transfers before reuse.
    pub fn io_sector_budget(&self, index: usize) -> u64 {
        let mut left = u64::MAX;
        let mut own = 0;
        for current in self.path_up(index) {
            let io = self.record(current).io;
            let used = io.used[IO_SECTORS];
            left = left.min(io.limit[IO_SECTORS].saturating_sub(used));
            let other = io.reserved[IO_SECTORS] - own;
            if other != 0 {
                left = left.min(
                    io.guarantee[IO_SECTORS]
                        .saturating_sub(other)
                        .saturating_sub(used),
                );
            }
            own = io.unused(IO_SECTORS);
        }
        left
    }

    /// Charge one request of `sectors` to slot `index` and every domain
    /// above it.
    pub fn charge_io(&mut self, index: usize, sectors: u64) {
        let charge = [1, sectors];
        let mut current = index;
        loop {
            let old = self.record(current).io;
            let io = &mut self.record_mut(current).io;
            for unit in 0..IO_UNITS {
                io.used[unit] = io.used[unit].saturating_add(charge[unit]);
                io.total[unit] = io.total[unit].saturating_add(charge[unit]);
            }
            if current == ROOT {
                break;
            }
            let new = *io;
            current = usize::from(self.record(current).parent);
            let above = &mut self.record_mut(current).io;
            for (unit, reserved) in above.reserved.iter_mut().enumerate() {
                *reserved = *reserved - old.unused(unit) + new.unused(unit);
            }
        }
    }

    /// End the I/O period: keep each live domain's busiest period and clear
    /// its use.
    pub fn roll_io(&mut self) {
        for index in 0..self.store.capacity() {
            if let Some(record) = self.store.get_mut(index) {
                let io = &mut record.io;
                io.idle = if io.used.iter().any(|&used| used != 0) {
                    0
                } else {
                    io.idle.saturating_add(1).min(IO_ACTIVE_PERIODS)
                };
                for unit in 0..IO_UNITS {
                    io.peak[unit] = io.peak[unit].max(io.used[unit]);
                    io.used[unit] = 0;
                    io.reserved[unit] = 0;
                }
            }
        }
        for index in 1..self.store.capacity() {
            if let Some(record) = self.store.get(index).filter(|r| r.live) {
                let io = record.io;
                let parent = usize::from(record.parent);
                let above = &mut self.record_mut(parent).io;
                for (unit, reserved) in above.reserved.iter_mut().enumerate() {
                    *reserved += io.unused(unit);
                }
            }
        }
    }

    /// The CPU time charged to slot `index` itself, freed descendants
    /// included.
    pub fn own_time(&self, index: usize) -> u64 {
        self.record(index).time
    }

    /// The CPU time charged to slot `top` and every domain below it.
    pub fn total_time(&self, top: usize) -> u64 {
        let mut total = 0_u64;
        self.walk(top, |index| {
            total = total.saturating_add(self.record(index).time)
        });
        total
    }

    /// The domains in slot `top`'s subtree, `top` included.
    pub fn subtree_len(&self, top: usize) -> usize {
        let mut count = 0;
        self.walk(top, |_| count += 1);
        count
    }

    /// Destroy `id` and every domain below it. They stop being live at once
    /// and leave their parent's aggregates; their records stay until
    /// [`Self::free`] once their charges are returned. Return how many
    /// domains were removed.
    pub fn destroy(&mut self, id: Id) -> Result<usize, Error> {
        if matches!(id.index(), ROOT | SYSTEM) && self.is_live(id) {
            return Err(Error::Permanent);
        }
        let record = *self.node(id)?;
        let top = id.index();
        let mut removed = 0;
        let mut current = Some(top);
        while let Some(index) = current {
            self.record_mut(index).live = false;
            removed += 1;
            current = self.after(top, index);
        }
        self.live -= removed;
        // Unlink the subtree from its parent's children.
        let parent = usize::from(record.parent);
        if record.previous == NONE {
            self.record_mut(parent).first_child = record.next;
        } else {
            self.record_mut(usize::from(record.previous)).next = record.next;
        }
        if record.next != NONE {
            self.record_mut(usize::from(record.next)).previous = record.previous;
        }
        let detached = self.record_mut(top);
        detached.next = NONE;
        detached.previous = NONE;
        // The destroyed subtree's CPU guarantee returns to the parent.
        self.record_mut(parent).cpu.carved -= record.cpu.guarantee;
        // So does its disk I/O guarantee (ADR 0130).
        let above = &mut self.record_mut(parent).io;
        for (unit, reserved) in above.reserved.iter_mut().enumerate() {
            *reserved -= record.io.unused(unit);
        }
        for (carved, guarantee) in above.carved.iter_mut().zip(record.io.guarantee) {
            *carved -= guarantee;
        }
        for resource in Resource::ALL {
            let account = record.accounts[resource.index()];
            let unused = account.unused + account.reserved_below;
            let above = self.account_mut(resource, parent);
            above.carved -= account.guarantee;
            above.spilled -= account.spill;
            let mut current = parent;
            loop {
                let above = self.account_mut(resource, current);
                above.total -= account.total;
                above.reserved_below -= unused;
                if current == ROOT {
                    break;
                }
                current = usize::from(self.record(current).parent);
            }
            self.refresh(resource, parent);
        }
        Ok(removed)
    }

    /// A destroyed domain in slot `top`'s subtree with no children left.
    pub fn removed_leaf(&self, top: usize) -> usize {
        let mut current = top;
        loop {
            let record = self.record(current);
            assert!(!record.live, "only destroyed domains are freed");
            if record.first_child == NONE {
                return current;
            }
            current = usize::from(record.first_child);
        }
    }

    /// Free the destroyed, childless domain in slot `index`, whose charges
    /// must all be returned, and return its record so that its slot can be
    /// released.
    pub fn free(&mut self, index: usize) -> Record {
        let record = *self.record(index);
        assert!(
            !record.live && record.first_child == NONE,
            "only a destroyed leaf is freed"
        );
        assert!(
            record.accounts.iter().all(|account| account.own == 0),
            "a destroyed domain kept a charge"
        );
        let parent = usize::from(record.parent);
        // The parent keeps the CPU time its subtree used (ADR 0121).
        let time = &mut self.record_mut(parent).time;
        *time = time.saturating_add(record.time);
        if record.previous != NONE {
            self.record_mut(usize::from(record.previous)).next = record.next;
        } else if self.record(parent).first_child == index as u16 {
            self.record_mut(parent).first_child = record.next;
        }
        if record.next != NONE {
            self.record_mut(usize::from(record.next)).previous = record.previous;
        }
        self.store.take(index)
    }

    /// Recompute what slot `start` and every domain above it spill and
    /// leave unused, after a change to `start`'s own units, guarantee or
    /// carved guarantees.
    fn refresh(&mut self, resource: Resource, start: usize) {
        let mut current = start;
        let mut unused_below = 0_i128;
        let mut spill_below = 0_i128;
        loop {
            let account = self.account_mut(resource, current);
            adjust(&mut account.reserved_below, unused_below);
            adjust(&mut account.spilled, spill_below);
            if current == ROOT {
                return;
            }
            let (spill, unused) = account.split(account.own, account.spilled);
            spill_below = difference(spill, account.spill);
            unused_below += difference(unused, account.unused);
            account.spill = spill;
            account.unused = unused;
            current = usize::from(self.record(current).parent);
        }
    }

    /// Charge `units` of `resource` to slot `index`, live or destroyed.
    /// The charge must have been admitted, or return units just returned.
    pub fn charge(&mut self, resource: Resource, index: usize, units: u64) {
        let account = self.account_mut(resource, index);
        account.own = account
            .own
            .checked_add(units)
            .expect("domain charge overflow");
        self.used[resource.index()] += units;
        self.propagate(resource, index, i128::from(units));
    }

    /// Return `units` of `resource` charged to slot `index`. Returning more
    /// than was charged is an accounting error.
    pub fn uncharge(&mut self, resource: Resource, index: usize, units: u64) {
        let account = self.account_mut(resource, index);
        account.own = account
            .own
            .checked_sub(units)
            .expect("domain uncharged more units than it was charged");
        self.used[resource.index()] -= units;
        self.propagate(resource, index, -i128::from(units));
    }

    fn propagate(&mut self, resource: Resource, index: usize, delta: i128) {
        if !self.record(index).live {
            return;
        }
        let mut current = index;
        loop {
            adjust(&mut self.account_mut(resource, current).total, delta);
            if current == ROOT {
                break;
            }
            current = usize::from(self.record(current).parent);
        }
        self.refresh(resource, index);
    }

    /// Units of `resource` charged to slot `index` itself.
    pub fn own(&self, resource: Resource, index: usize) -> u64 {
        self.account(resource, index).own
    }

    /// Units of `resource` charged to live slot `index` and below it.
    pub fn total(&self, resource: Resource, index: usize) -> u64 {
        self.account(resource, index).total
    }

    /// Units of `resource` charged to every domain, destroyed ones not yet
    /// freed included.
    pub fn used(&self, resource: Resource) -> u64 {
        self.used[resource.index()]
    }

    /// Units of `resource` that guarantees reserve and nobody uses.
    pub fn reserved(&self, resource: Resource) -> u64 {
        self.account(resource, ROOT).reserved_below
    }

    /// Every unit of `resource` the tree may hold.
    pub fn capacity(&self, resource: Resource) -> u64 {
        self.account(resource, ROOT).limit
    }

    pub fn guarantee(&self, resource: Resource, index: usize) -> u64 {
        self.account(resource, index).guarantee
    }

    pub fn limit(&self, resource: Resource, index: usize) -> u64 {
        self.account(resource, index).limit
    }

    /// Whether the units in use and the unused guarantees fit, with `extra`
    /// more units charged to live slot `at`: below the capacity, and below
    /// the limit of `at` and every domain above it whose limit is under the
    /// capacity.
    pub fn fits(&self, resource: Resource, at: usize, extra: u64) -> bool {
        let capacity = self.capacity(resource);
        // This bounds every subtree's own demand plus spill by capacity.
        if extra > capacity - self.used(resource) {
            return false;
        }
        let mut current = at;
        let mut unused_below = 0_i128;
        let mut spill_below = 0_i128;
        loop {
            let account = self.account(resource, current);
            let mut reserved = account.reserved_below;
            adjust(&mut reserved, unused_below);
            if current == ROOT {
                return reserved <= capacity - self.used(resource) - extra;
            }
            let own = account.own + if current == at { extra } else { 0 };
            let mut spilled = account.spilled;
            adjust(&mut spilled, spill_below);
            let (spill, unused) = account.split(own, spilled);
            if account.limit < capacity
                && u128::from(account.total + extra) + u128::from(reserved) + u128::from(unused)
                    > u128::from(account.limit)
            {
                return false;
            }
            spill_below = difference(spill, account.spill);
            unused_below += difference(unused, account.unused);
            current = usize::from(self.record(current).parent);
        }
    }

    /// Admit `units` more units of `resource` for live slot `index`: within
    /// the limit of the domain and every domain above it, and either from
    /// its own or an ancestor's unused guarantee or from units no guarantee
    /// reserves.
    pub fn admit(&self, resource: Resource, index: usize, units: u64) -> Result<(), QuotaError> {
        // A limit at the capacity, such as the root's, bounds nothing that
        // `fits` does not: a full tree has no unit left, rather than a
        // domain at its limit.
        let capacity = self.capacity(resource);
        let mut current = index;
        while current != ROOT {
            let account = self.account(resource, current);
            if account.limit < capacity && units > account.limit - account.total {
                return Err(QuotaError::Limit);
            }
            current = usize::from(self.record(current).parent);
        }
        if self.fits(resource, index, units) {
            Ok(())
        } else {
            Err(QuotaError::Unavailable)
        }
    }

    /// Set live slot `index`'s guarantee and limit of `resource`. The
    /// guarantee must come out of the parent's uncarved guarantee and be
    /// backed by units that are free now. The limit may not pass the
    /// parent's, fall below a child's or fall below what the subtree holds.
    pub fn configure(
        &mut self,
        resource: Resource,
        index: usize,
        guarantee: u64,
        limit: u64,
    ) -> Result<(), QuotaError> {
        assert!(index != ROOT, "the root's quotas are the capacity");
        if guarantee > limit {
            return Err(QuotaError::Invalid);
        }
        let parent = usize::from(self.record(index).parent);
        let above = *self.account(resource, parent);
        let account = *self.account(resource, index);
        let carved = replace_share(above.carved, account.guarantee, guarantee, above.guarantee)?;
        if limit > above.limit
            || account.carved > guarantee
            || self
                .children(index)
                .any(|child| self.limit(resource, child) > limit)
            || account.total > limit
        {
            return Err(QuotaError::Overcommit);
        }
        self.set(resource, index, guarantee, limit, carved);
        if !self.fits(resource, index, 0) {
            self.set(
                resource,
                index,
                account.guarantee,
                account.limit,
                above.carved,
            );
            return Err(QuotaError::Overcommit);
        }
        Ok(())
    }

    fn set(&mut self, resource: Resource, index: usize, guarantee: u64, limit: u64, carved: u64) {
        let parent = usize::from(self.record(index).parent);
        let account = self.account_mut(resource, index);
        account.guarantee = guarantee;
        account.limit = limit;
        let above = self.account_mut(resource, parent);
        above.carved = carved;
        self.refresh(resource, index);
        self.refresh(resource, parent);
    }

    fn node(&self, id: Id) -> Result<&Record, Error> {
        self.store
            .get(id.index())
            .filter(|record| record.live && record.generation == id.generation)
            .ok_or(Error::Stale)
    }
}

impl Record {
    fn new(parent: usize, depth: u8, generation: u32) -> Self {
        Self {
            parent: parent as u16,
            first_child: NONE,
            next: NONE,
            previous: NONE,
            generation,
            depth,
            live: true,
            accounts: [Account::default(); RESOURCES],
            time: 0,
            cpu: CpuQuota::default(),
            namespace: None,
            io: IoQuota::default(),
        }
    }
}

/// The live children of one domain.
pub struct Children<'a, S> {
    domains: &'a Domains<S>,
    next: u16,
}

impl<S: Store> Iterator for Children<'_, S> {
    type Item = usize;

    fn next(&mut self) -> Option<usize> {
        if self.next == NONE {
            return None;
        }
        let index = usize::from(self.next);
        self.next = self.domains.record(index).next;
        Some(index)
    }
}

/// A right to act on one domain.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Capability {
    pub domain: Id,
    pub rights: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CapabilityError {
    /// The slot is empty, out of range or names a destroyed domain.
    NotFound,
    /// The capability lacks the right.
    Denied,
    /// Every slot is in use.
    Full,
}

/// One task's capability slots, which fill one page. Tasks name a
/// capability by its slot, so a task can use only capabilities the kernel
/// placed in its own table.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Capabilities {
    slots: [Option<Capability>; SLOTS],
}

impl Default for Capabilities {
    fn default() -> Self {
        Self::new()
    }
}

impl Capabilities {
    pub const fn new() -> Self {
        Self {
            slots: [None; SLOTS],
        }
    }

    /// A table with one capability in slot 0.
    pub const fn with(capability: Capability) -> Self {
        let mut slots = [None; SLOTS];
        slots[0] = Some(capability);
        Self { slots }
    }

    /// The live domain in `slot` if its capability has every right in
    /// `needed`.
    pub fn check<S: Store>(
        &self,
        domains: &Domains<S>,
        slot: u64,
        needed: u8,
    ) -> Result<Capability, CapabilityError> {
        let capability = usize::try_from(slot)
            .ok()
            .and_then(|slot| self.slots.get(slot).copied().flatten())
            .filter(|capability| domains.is_live(capability.domain))
            .ok_or(CapabilityError::NotFound)?;
        if capability.rights & needed == needed {
            Ok(capability)
        } else {
            Err(CapabilityError::Denied)
        }
    }

    /// Store a capability in the first free or stale slot.
    pub fn insert<S: Store>(
        &mut self,
        domains: &Domains<S>,
        capability: Capability,
    ) -> Result<usize, CapabilityError> {
        let slot = self
            .slots
            .iter()
            .position(|slot| slot.is_none_or(|held| !domains.is_live(held.domain)))
            .ok_or(CapabilityError::Full)?;
        self.slots[slot] = Some(capability);
        Ok(slot)
    }

    /// Empty a slot.
    pub fn remove(&mut self, slot: u64) {
        if let Some(entry) = usize::try_from(slot)
            .ok()
            .and_then(|slot| self.slots.get_mut(slot))
        {
            *entry = None;
        }
    }
}

/// Fields of a manager policy, with absent settings left unchanged.
#[derive(Default, Clone, Copy)]
pub struct Policy {
    pub frames: Option<(u64, u64)>,
    pub cpu: Option<(u64, u64)>,
    pub weight: Option<u64>,
    pub requests: Option<(u64, u64)>,
    pub sectors: Option<(u64, u64)>,
}

impl<S: Store> Domains<S> {
    /// A manager owns direct children only. Admission changes at most
    /// those two records. Keep them private until publication succeeds.
    pub fn publish_policy<E>(
        &mut self,
        index: usize,
        policy: Policy,
        refused: E,
        publish: impl FnOnce() -> Result<(), E>,
    ) -> Result<(), E> {
        if index != ROOT && (index == SYSTEM || self.parent_index(index) != Some(ROOT)) {
            return Err(refused);
        }
        let root = *self.record(ROOT);
        let old = *self.record(index);
        let mut admit = || -> Result<(), QuotaError> {
            if index == ROOT
                && (policy.frames.is_some() || policy.cpu.is_some() || policy.weight.is_some())
            {
                return Err(QuotaError::Invalid);
            }
            if let Some((g, l)) = policy.frames {
                self.configure(Resource::Frames, index, g, l)?;
            }
            if let Some((g, l)) = policy.cpu {
                self.configure_cpu(index, g, l)?;
            }
            if let Some(w) = policy.weight {
                self.set_cpu_weight(index, w)?;
            }
            for (unit, pair) in [policy.requests, policy.sectors].into_iter().enumerate() {
                if let Some((g, l)) = pair {
                    if index == ROOT {
                        if l != 0 {
                            return Err(QuotaError::Invalid);
                        }
                        self.set_io_capacity(unit, g)?;
                    } else {
                        self.configure_io(index, unit, g, if l == 0 { u64::MAX } else { l })?;
                    }
                }
            }
            Ok(())
        };
        let result = admit().map_err(|_| refused).and_then(|()| publish());
        if result.is_err() {
            *self.record_mut(ROOT) = root;
            *self.record_mut(index) = old;
        }
        result
    }
}
