//! Resource domains: the tree of accounts that ADR 0093 charges every
//! resource to, and the capabilities that name them. The kernel keeps one
//! [`Domains`] table and a [`Capabilities`] table per task. See ADR 0094.

/// Domains the kernel keeps, the root and the system domain included.
pub const MAX_DOMAINS: usize = 8;
/// The domain that holds the whole machine.
pub const ROOT: usize = 0;
/// The domain of system services, a child of the root.
pub const SYSTEM: usize = 1;
/// Capability slots per task.
pub const SLOTS: usize = 4;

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

/// One generation of one domain slot. A destroyed domain's identifiers stay
/// stale even after its slot is reused.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Id {
    index: u8,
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
    /// The domain table is full.
    Full,
    /// The root and the system domain cannot be destroyed.
    Permanent,
}

#[derive(Clone, Copy, Debug)]
struct Node {
    parent: usize,
    generation: u32,
}

/// The domain tree.
#[derive(Clone, Debug)]
pub struct Domains {
    nodes: [Option<Node>; MAX_DOMAINS],
    generations: [u32; MAX_DOMAINS],
}

impl Default for Domains {
    fn default() -> Self {
        Self::new()
    }
}

impl Domains {
    /// The root and the system domain.
    pub const fn new() -> Self {
        let mut nodes = [None; MAX_DOMAINS];
        nodes[ROOT] = Some(Node {
            parent: ROOT,
            generation: 1,
        });
        nodes[SYSTEM] = Some(Node {
            parent: ROOT,
            generation: 1,
        });
        let mut generations = [0; MAX_DOMAINS];
        generations[ROOT] = 1;
        generations[SYSTEM] = 1;
        Self { nodes, generations }
    }

    /// The live identifier of slot `index`.
    pub fn id(&self, index: usize) -> Option<Id> {
        let node = self.nodes.get(index)?.as_ref()?;
        Some(Id {
            index: index as u8,
            generation: node.generation,
        })
    }

    pub fn is_live(&self, id: Id) -> bool {
        self.id(id.index()) == Some(id)
    }

    /// The parent of a live domain; the root is its own parent.
    pub fn parent(&self, id: Id) -> Result<Id, Error> {
        let node = self.node(id)?;
        Ok(self
            .id(node.parent)
            .expect("a live domain's parent is live"))
    }

    /// The parent slot of live slot `index`; the root is its own parent.
    pub fn parent_index(&self, index: usize) -> Option<usize> {
        Some(self.nodes.get(index)?.as_ref()?.parent)
    }

    /// Whether slot `index` holds a live domain.
    pub fn occupied(&self, index: usize) -> bool {
        self.nodes.get(index).is_some_and(Option::is_some)
    }

    /// Create a child of `parent`.
    pub fn create(&mut self, parent: Id) -> Result<Id, Error> {
        self.node(parent)?;
        let index = self
            .nodes
            .iter()
            .position(Option::is_none)
            .ok_or(Error::Full)?;
        let generation = self.generations[index].wrapping_add(1).max(1);
        self.generations[index] = generation;
        self.nodes[index] = Some(Node {
            parent: parent.index(),
            generation,
        });
        Ok(Id {
            index: index as u8,
            generation,
        })
    }

    /// Whether slot `index` is `ancestor` or below it.
    pub fn within(&self, index: usize, ancestor: usize) -> bool {
        let mut current = index;
        for _ in 0..MAX_DOMAINS {
            let Some(node) = self.nodes.get(current).copied().flatten() else {
                return false;
            };
            if current == ancestor {
                return true;
            }
            if current == ROOT {
                return false;
            }
            current = node.parent;
        }
        false
    }

    /// The slots of `id` and every domain below it, as a bit set.
    pub fn subtree(&self, id: Id) -> Result<u32, Error> {
        self.node(id)?;
        Ok((0..MAX_DOMAINS)
            .filter(|&index| self.within(index, id.index()))
            .fold(0, |set, index| set | 1 << index))
    }

    /// Remove `id` and every domain below it. Return the removed slots.
    pub fn destroy(&mut self, id: Id) -> Result<u32, Error> {
        if matches!(id.index(), ROOT | SYSTEM) && self.is_live(id) {
            return Err(Error::Permanent);
        }
        let removed = self.subtree(id)?;
        for (index, node) in self.nodes.iter_mut().enumerate() {
            if removed & 1 << index != 0 {
                *node = None;
            }
        }
        Ok(removed)
    }

    fn node(&self, id: Id) -> Result<Node, Error> {
        self.nodes
            .get(id.index())
            .copied()
            .flatten()
            .filter(|node| node.generation == id.generation)
            .ok_or(Error::Stale)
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

/// One task's capability slots. Tasks name a capability by its slot, so a
/// task can use only capabilities the kernel placed in its own table.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Capabilities {
    slots: [Option<Capability>; SLOTS],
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
    pub fn check(
        &self,
        domains: &Domains,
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
    pub fn insert(
        &mut self,
        domains: &Domains,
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

/// Frames charged to each domain slot, without its children (ADR 0095).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Ledger {
    frames: [u64; MAX_DOMAINS],
}

impl Ledger {
    pub const fn new() -> Self {
        Self {
            frames: [0; MAX_DOMAINS],
        }
    }

    /// Charge `frames` to domain slot `index`.
    pub fn charge(&mut self, index: usize, frames: u64) {
        self.frames[index] = self.frames[index]
            .checked_add(frames)
            .expect("domain charge overflow");
    }

    /// Return `frames` charged to domain slot `index`. Returning more than
    /// was charged is an accounting error.
    pub fn uncharge(&mut self, index: usize, frames: u64) {
        self.frames[index] = self.frames[index]
            .checked_sub(frames)
            .expect("domain uncharged more frames than it was charged");
    }

    /// Frames charged to domain slot `index` itself.
    pub fn own(&self, index: usize) -> u64 {
        self.frames[index]
    }

    /// Frames charged to the domain slots in `set`.
    pub fn total(&self, set: u32) -> u64 {
        (0..MAX_DOMAINS)
            .filter(|index| set & 1 << index != 0)
            .map(|index| self.frames[index])
            .sum()
    }
}

/// Why a memory request or setting was refused (ADR 0096).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MemoryError {
    /// A guarantee above its limit.
    Invalid,
    /// The domain or a domain above it would pass its limit.
    Limit,
    /// No free frame is left outside the unused guarantees of others.
    Unavailable,
    /// The parent cannot back the setting, or it is below what the domain
    /// or its children already hold.
    Overcommit,
}

/// Memory guarantees and limits of each domain slot, in frames (ADR 0096).
///
/// The root's guarantee and limit are the capacity: every frame the domain
/// tree may hold. A domain's children's guarantees are carved out of its
/// own and never sum above it. Frames that guarantees reserve and nobody
/// uses yet stay free for their domain, so the allocator admits a charge
/// only while the frames in use and the unused reservations fit in the
/// capacity.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Quotas {
    guarantee: [u64; MAX_DOMAINS],
    limit: [u64; MAX_DOMAINS],
}

impl Quotas {
    /// The quotas of a new tree with `capacity` frames, whose system
    /// domain is guaranteed `system` of them.
    pub const fn new(capacity: u64, system: u64) -> Self {
        assert!(system <= capacity);
        let mut guarantee = [0; MAX_DOMAINS];
        let mut limit = [0; MAX_DOMAINS];
        guarantee[ROOT] = capacity;
        limit[ROOT] = capacity;
        guarantee[SYSTEM] = system;
        limit[SYSTEM] = capacity;
        Self { guarantee, limit }
    }

    /// Every frame the tree may hold.
    pub fn capacity(&self) -> u64 {
        self.limit[ROOT]
    }

    pub fn guarantee(&self, index: usize) -> u64 {
        self.guarantee[index]
    }

    pub fn limit(&self, index: usize) -> u64 {
        self.limit[index]
    }

    /// Give the new domain in slot `index` no guarantee and its parent's
    /// limit.
    pub fn adopt(&mut self, tree: &Domains, index: usize) {
        let parent = tree.parent_index(index).expect("an adopted domain is live");
        self.guarantee[index] = 0;
        self.limit[index] = self.limit[parent];
    }

    /// The frames that guarantees reserve and their domains do not use,
    /// with `extra` frames charged to slot `at`.
    pub fn reserved(&self, tree: &Domains, ledger: &Ledger, at: usize, extra: u64) -> u64 {
        let mut unused = 0;
        for child in children(tree, ROOT) {
            self.spill(tree, ledger, child, at, extra, &mut unused);
        }
        unused
    }

    /// The frames that slot `index` and its subtree use beyond what their
    /// guarantees cover, which fall to the parent. Adds the unused part of
    /// each guarantee to `unused`.
    fn spill(
        &self,
        tree: &Domains,
        ledger: &Ledger,
        index: usize,
        at: usize,
        extra: u64,
        unused: &mut u64,
    ) -> u64 {
        let mut carved = 0;
        let mut demand = ledger.own(index) + if index == at { extra } else { 0 };
        for child in children(tree, index) {
            carved += self.guarantee[child];
            demand += self.spill(tree, ledger, child, at, extra, unused);
        }
        // The part of the guarantee not carved out for children covers the
        // domain's own frames and what its children spill.
        let pool = self.guarantee[index] - carved;
        *unused += pool.saturating_sub(demand);
        demand.saturating_sub(pool)
    }

    /// Whether the frames in use and the unused reservations fit.
    pub fn fits(&self, tree: &Domains, ledger: &Ledger, at: usize, extra: u64) -> bool {
        ledger.total(u32::MAX) + extra + self.reserved(tree, ledger, at, extra) <= self.capacity()
    }

    /// Admit `frames` more frames for slot `index`: within the limit of the
    /// domain and every domain above it, and either from its own or an
    /// ancestor's unused guarantee or from frames no guarantee reserves.
    pub fn admit(
        &self,
        tree: &Domains,
        ledger: &Ledger,
        index: usize,
        frames: u64,
    ) -> Result<(), MemoryError> {
        let mut current = index;
        for _ in 0..MAX_DOMAINS {
            let id = tree.id(current).expect("a charged domain is live");
            let set = tree.subtree(id).expect("a live domain has a subtree");
            if ledger.total(set) + frames > self.limit[current] {
                return Err(MemoryError::Limit);
            }
            if current == ROOT {
                break;
            }
            current = tree
                .parent_index(current)
                .expect("a live domain has a parent");
        }
        if self.fits(tree, ledger, index, frames) {
            Ok(())
        } else {
            Err(MemoryError::Unavailable)
        }
    }

    /// Set slot `index`'s guarantee and limit. The guarantee must come out
    /// of the parent's uncarved guarantee and be backed by frames that are
    /// free now. The limit may not pass the parent's, fall below a child's
    /// or fall below what the subtree holds.
    pub fn configure(
        &mut self,
        tree: &Domains,
        ledger: &Ledger,
        index: usize,
        guarantee: u64,
        limit: u64,
    ) -> Result<(), MemoryError> {
        assert!(index != ROOT, "the root's quotas are the capacity");
        if guarantee > limit {
            return Err(MemoryError::Invalid);
        }
        let parent = tree
            .parent_index(index)
            .expect("a configured domain is live");
        let siblings: u64 = children(tree, parent)
            .filter(|&child| child != index)
            .map(|child| self.guarantee[child])
            .sum();
        let carved: u64 = children(tree, index)
            .map(|child| self.guarantee[child])
            .sum();
        let id = tree.id(index).expect("a configured domain is live");
        let held = ledger.total(tree.subtree(id).expect("a live domain has a subtree"));
        if limit > self.limit[parent]
            || siblings + guarantee > self.guarantee[parent]
            || carved > guarantee
            || children(tree, index).any(|child| self.limit[child] > limit)
            || held > limit
        {
            return Err(MemoryError::Overcommit);
        }
        let old = *self;
        self.guarantee[index] = guarantee;
        self.limit[index] = limit;
        if !self.fits(tree, ledger, index, 0) {
            *self = old;
            return Err(MemoryError::Overcommit);
        }
        Ok(())
    }
}

/// The live children of slot `parent`.
fn children(tree: &Domains, parent: usize) -> impl Iterator<Item = usize> + '_ {
    (0..MAX_DOMAINS).filter(move |&index| {
        index != ROOT && tree.parent_index(index) == Some(parent) && tree.occupied(index)
    })
}
