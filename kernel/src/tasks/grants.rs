//! Sparse grant leaves owned by a single live object. Mutation requires the runtime lock
//! and, for mailboxes, the table lock. Mailbox lookups need only the table lock.
use super::{Programs, domains::State, objects};
use crate::paging;
use core::ptr;
use nova_abi::{PhysicalFrame, domains::Resource, objects::LEAVES};

pub(super) trait Grantee: Copy {
    fn slot(&self) -> usize;
}
type Leaf<T> = [Option<T>; 64];

pub(super) struct Grants<T> {
    inline: [Option<T>; 16],
    base: usize,
    owner: usize,
    frames: [Option<PhysicalFrame>; LEAVES],
}

impl<T: Grantee> Grants<T> {
    /// # Safety
    /// Caller exclusively owns this record and its unmapped grant range
    /// until all grants have been removed. Access follows the module lock rules.
    pub(super) unsafe fn new(record: usize, owner: usize) -> Self {
        const {
            assert!(size_of::<Leaf<T>>() <= 4096 && align_of::<Leaf<T>>() <= 4096);
        }
        Self {
            inline: [None; 16],
            base: paging::object_layout().grant_base(record),
            owner,
            frames: [const { None }; LEAVES],
        }
    }

    fn address(&self, i: usize) -> *mut Leaf<T> {
        ptr::with_exposed_provenance_mut(paging::object_address(self.base + i) as usize)
    }

    fn leaf(&self, i: usize) -> Option<&Leaf<T>> {
        self.frames[i].as_ref()?;
        // SAFETY: A retained frame denotes a mapped, initialized leaf.
        // Its owner cannot remove it during this borrow.
        Some(unsafe { &*self.address(i) })
    }

    pub(super) fn pages(&self) -> u64 {
        self.frames.iter().flatten().count() as u64
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = &T> {
        self.inline
            .iter()
            .flatten()
            .chain((0..LEAVES).filter_map(|i| self.leaf(i)).flatten().flatten())
    }

    pub(super) fn get(&self, slot: usize) -> Option<&T> {
        self.inline
            .iter()
            .flatten()
            .find(|g| g.slot() == slot)
            .or_else(|| self.leaf(slot / 64)?[slot % 64].as_ref())
    }

    pub(super) fn insert(
        &mut self,
        grant: T,
        programs: &mut Programs,
        state: &mut State,
        expected: &mut usize,
    ) -> Result<(), u64> {
        let slot = grant.slot();
        assert!(self.get(slot).is_none());
        if let Some(cell) = self.inline.iter_mut().find(|g| g.is_none()) {
            *cell = Some(grant);
            return Ok(());
        }
        let i = slot / 64;
        assert!(i < paging::object_layout().leaves());
        let leaf = self.address(i);
        if self.frames[i].is_none() {
            state.admit(Resource::Frames, self.owner, 1)?;
            let (frame, reused) = objects::map(programs, self.base + i)?;
            // SAFETY: This newly mapped exclusive page fits a leaf. Initialize
            // Option explicitly since a zero byte pattern need not mean None.
            unsafe { leaf.write([None; 64]) };
            self.frames[i] = Some(frame);
            state.charge(Resource::Frames, self.owner, 1);
            *expected += 1 - reused;
        }
        // SAFETY: The initialized leaf is exclusively borrowed through self.
        unsafe { (*leaf)[slot % 64] = Some(grant) };
        Ok(())
    }

    pub(super) fn remove(
        &mut self,
        slot: usize,
        programs: &mut Programs,
        state: &mut State,
    ) -> Option<T> {
        if let Some(cell) = self
            .inline
            .iter_mut()
            .find(|g| g.is_some_and(|v| v.slot() == slot))
        {
            return cell.take();
        }
        let i = slot / 64;
        assert!(i < paging::object_layout().leaves());
        self.frames[i].as_ref()?;
        // SAFETY: The frame is retained and self grants exclusive access.
        let leaf = unsafe { &mut *self.address(i) };
        let grant = leaf[slot % 64].take()?;
        if leaf.iter().all(Option::is_none) {
            let frame = self.frames[i].take().expect("mapped grant leaf");
            // SAFETY: No borrow survives the last read. Only this table owned the frame.
            unsafe { objects::unmap(programs, self.base + i, frame) };
            state.uncharge(Resource::Frames, self.owner, 1);
        }
        Some(grant)
    }

    pub(super) fn pop(&mut self, programs: &mut Programs, state: &mut State) -> Option<T> {
        let slot = self.iter().next()?.slot();
        self.remove(slot, programs, state)
    }
}
