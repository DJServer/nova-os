//! Runnable selection, period transitions and BSP idle decisions.
use super::*;

impl Runtime {
    pub(super) fn take_runnable(&mut self, index: usize) -> Option<(u64, x86::UserContext)> {
        let context = self.tasks.take_runnable(index)?;
        Some((self.task(index).root(), context))
    }

    /// Start the next CPU period if the current one ended, queue the tasks
    /// that waited for it (ADR 0122) and move queued tasks that are entitled
    /// again to the guaranteed band (ADR 0123).
    pub(super) fn roll_cpu_period(&mut self) {
        if crate::cputime::roll_period(
            #[cfg(feature = "period-probe")]
            |from, to| self.domains.sample_period(from, to),
        ) {
            // Disk I/O shares the CPU's period (ADR 0130).
            #[cfg(feature = "serial-console")]
            self.domains.roll_io();
            self.tasks.unthrottle_all();
            self.tasks.promote_entitled();
            let _collected = self.tasks.settle_entitled_returns();
            #[cfg(feature = "period-probe")]
            self.domains.note_collected(_collected);
        } else {
            #[cfg(feature = "serial-console")]
            self.tasks.retry_shared_writes(&self.domains);
        }
    }

    /// Take the task at the head of the BSP's run queue, the guaranteed
    /// band first. The current task, if it stays runnable, is queued at the
    /// tail afterwards.
    pub(super) fn take_next(&mut self) -> Option<(usize, u64, x86::UserContext)> {
        self.take_next_for(None)
    }

    /// As [`Self::take_next`], for a tick that would stop task `current`:
    /// only another entitled task replaces an entitled one (ADR 0123), and
    /// only an ordinary task that `current` does not run before by weight
    /// replaces an ordinary one (ADR 0124).
    pub(super) fn take_next_for(
        &mut self,
        current: Option<usize>,
    ) -> Option<(usize, u64, x86::UserContext)> {
        #[cfg(feature = "benchmark")]
        let _select = metrics::Timer::new(metrics::SELECT);
        #[cfg(feature = "serial-console")]
        mailboxes::drain_reply(self);
        let entitled_only = current.is_some_and(|current| self.tasks.is_entitled(current));
        let (index, context) = self.tasks.pop_runnable(entitled_only, current)?;
        Some((index, self.task(index).root(), context))
    }

    /// Take a task for the BSP, whose current task cannot go on: the head of
    /// its run queue. Otherwise idle APs are offered the tasks placed on
    /// them, the BSP runs a task still queued on an AP, and while tasks are
    /// lent and none is queued, the BSP idles until an AP returns one or a
    /// lent task answers a waiter (ADR 0115, ADR 0118, ADR 0120). When every live
    /// task waits, no send can answer them, so the parked waiter with the
    /// lowest slot is answered with empty and runs (ADR 0114).
    pub(super) fn take_or_idle(&mut self) -> Next {
        self.roll_cpu_period();
        if let Some((slot, root, next)) = self.take_next() {
            activate_selected(self, slot, root);
            return Next::Run(next, CpuMask::EMPTY);
        }
        #[cfg(feature = "serial-console")]
        {
            // Idle APs take their own queues first; the BSP then runs what
            // is left rather than idle beside queued work (ADR 0120).
            let offered = self.tasks.lend();
            if let Some((index, context)) = self.tasks.steal_for_bsp() {
                activate_selected(self, index, self.task(index).root());
                return Next::Run(context, offered);
            }
            // Throttled tasks run again next period, which a PIT tick of
            // the idle BSP starts (ADR 0122). Until then no wait is broken.
            let lent = self.tasks.any_lent();
            // The last running task may have answered the supervisor after
            // the look above and parked without the kernel lock.
            if !lent && let Some((slot, root, next)) = self.take_next() {
                activate_selected(self, slot, root);
                return Next::Run(next, offered);
            }
            if lent || self.tasks.any_throttled() {
                if self.current(BOOTSTRAP_CPU_SLOT).is_some() {
                    load_tracked_root(self, BOOTSTRAP_CPU_SLOT, None);
                    self.release_current(BOOTSTRAP_CPU_SLOT);
                }
                // Publish while still owning the scheduling state. An AP
                // settling its last loan can park without queueing work
                // and must see the idle mark before sending its wake.
                crate::ap::loans::set_bsp_idle(true, lent);
                // Only a quota-only wait with empty queues can be reused.
                // Capture the period before another CPU can roll it.
                return Next::Idle(offered, (!lent).then(crate::cputime::period_start));
            }
            // The answered waiter is the only queued task.
            if mailboxes::break_wait(self) {
                let (slot, root, next) = self.take_next().expect("an answered waiter is queued");
                activate_selected(self, slot, root);
                return Next::Run(next, offered);
            }
        }
        Next::Done
    }
}
