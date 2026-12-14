//! Read-only subtree task counts and charged CPU time.
use super::*;

pub(super) fn query(index: usize, slot: u64) -> Result<(u64, u64), u64> {
    with_runtime(|runtime| query_in(runtime, index, slot))
}

pub(super) fn query_in(runtime: &Runtime, index: usize, slot: u64) -> Result<(u64, u64), u64> {
    {
        let state = &runtime.domains;
        let capability = state
            .capabilities(index)
            .check(&state.tree, slot, rights::READ)
            .map_err(status)?;
        let top = capability.domain.index();
        Ok((
            state.tasks_within(&runtime.tasks, top),
            u64::from(capability.rights) | (state.tree.subtree_len(top) as u64) << 8,
        ))
    }
}

/// The CPU time of the domain in the caller's slot `slot` and below it, and
/// of the domain itself, in nanoseconds (ADR 0121): what retired tasks and
/// freed descendants left, and what live tasks were charged so far.
pub(super) fn time_in(runtime: &Runtime, index: usize, slot: u64) -> Result<(u64, u64), u64> {
    let state = &runtime.domains;
    let capability = state
        .capabilities(index)
        .check(&state.tree, slot, rights::READ)
        .map_err(status)?;
    let top = capability.domain.index();
    let (mut total, mut own) = (state.tree.total_time(top), state.tree.own_time(top));
    for task in runtime.tasks.slots() {
        let Some(domain) = runtime.tasks.task(task).charge.domain else {
            continue;
        };
        if !state.tree.within(domain, top) {
            continue;
        }
        let cycles = runtime
            .tasks
            .space(task)
            .map_or(0, crate::paging::TaskAddressSpace::cycles);
        total = total.saturating_add(cycles);
        if domain == top {
            own = own.saturating_add(cycles);
        }
    }
    Ok((
        crate::cputime::as_nanoseconds(total),
        crate::cputime::as_nanoseconds(own),
    ))
}
