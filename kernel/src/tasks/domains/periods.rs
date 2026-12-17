//! Probe-only snapshots under the runtime lock, before either ledger resets.
//! Two readers suffice for the sibling workload. Bind to a domain generation.
use super::*;

#[derive(Clone, Copy)]
pub(super) struct Sample {
    id: Id,
    start: u64,
    end: u64,
    bytes: u64,
    count: u64,
    minimum: [u64; 4],
    longest: u64,
    first: u64,
    last: u64,
    covered: u64,
    service: u64,
    collected: usize,
    pending_wait: u64,
    peak_wait: u64,
    weakest_wait: u64,
    weakest_duration: u64,
}

impl State {
    pub(in crate::tasks) fn note_collected(&mut self, count: usize) {
        for sample in self.samples.iter_mut().flatten() {
            sample.collected += count;
        }
    }

    // Global AP dispatch delay for context, not a charge to either observer.
    pub(in crate::tasks) fn note_dispatch(&mut self, cycles: u64) {
        for sample in self.samples.iter_mut().flatten() {
            sample.pending_wait = sample.pending_wait.max(cycles);
        }
    }

    pub(in crate::tasks) fn write_completed(&mut self, index: usize, bytes: u64) {
        for sample in self.samples.iter_mut().flatten() {
            if self.tree.id(index) == Some(sample.id) {
                sample.bytes += bytes;
            }
        }
    }

    pub(in crate::tasks) fn sample_period(&mut self, from: u64, to: u64) {
        for sample in self.samples.iter_mut().flatten() {
            let wait = core::mem::take(&mut sample.pending_wait);
            let bytes = core::mem::take(&mut sample.bytes);
            let index = sample.id.index();
            if from < sample.start || to > sample.end || self.tree.id(index) != Some(sample.id) {
                continue;
            }
            let [requests, sectors] = self.tree.io_quota(index).used;
            let cpu = crate::cputime::period_us(index);
            if sample.count == 0 {
                sample.first = from;
            } else {
                assert_eq!(sample.last, from, "non-contiguous sample");
            }
            sample.peak_wait = sample.peak_wait.max(wait);
            if cpu < sample.minimum[0] {
                sample.weakest_wait = wait;
                sample.weakest_duration = to - from;
            }
            sample.last = to;
            sample.covered += to - from;
            sample.service += cpu;
            sample.count += 1;
            sample.longest = sample.longest.max(to - from);
            for (min, value) in sample
                .minimum
                .iter_mut()
                .zip([cpu, requests, sectors, bytes])
            {
                *min = (*min).min(value);
            }
        }
    }
}

pub(in crate::tasks) fn observe(index: usize, slot: u64, start: u64, end: u64) -> Result<u64, u64> {
    with_runtime_mut(|runtime| {
        if index != children::PARENT_SLOT || !matches!(runtime.program, Program::Cpu | Program::Io)
        {
            return Err(TASK_DENIED);
        }
        let state = &mut runtime.domains;
        let domain = state.checked(index, slot, rights::READ)?;
        let id = state.tree.id(domain).ok_or(TASK_NOT_FOUND)?;
        if start < end {
            let entry = state
                .samples
                .iter_mut()
                .find(|s| s.is_none())
                .ok_or(TASK_BUSY)?;
            *entry = Some(Sample {
                id,
                start,
                end,
                bytes: 0,
                count: 0,
                minimum: [u64::MAX; 4],
                longest: 0,
                first: 0,
                last: 0,
                covered: 0,
                service: 0,
                collected: 0,
                pending_wait: 0,
                peak_wait: 0,
                weakest_wait: 0,
                weakest_duration: 0,
            });
            return Ok(0);
        }
        let entry = state
            .samples
            .iter_mut()
            .find(|s| s.is_some_and(|s| s.id == id))
            .ok_or(TASK_NOT_FOUND)?;
        let sample = entry.take().ok_or(TASK_NOT_FOUND)?;
        if sample.count == 0
            || crate::cputime::clock_nanoseconds().is_none_or(|now| now < sample.end)
        {
            return Err(TASK_BUSY);
        }
        let [cpu, requests, sectors, bytes] = sample.minimum;
        // SAFETY: The BSP entered a privileged task gate after serial initialization.
        // The transmitter serializes formatted output across CPUs.
        let _ = writeln!(
            unsafe { Serial::use_initialized() },
            "Periods: {} {} {cpu} {requests} {sectors} {bytes} {} {} {} {} {}",
            sample.count,
            sample.longest / 1000,
            sample.first - sample.start,
            sample.covered,
            sample.end - sample.last,
            sample.end - sample.start,
            sample.service
        );
        // SAFETY: The same privileged gate still owns the initialized console.
        // Emit once after sampling to avoid serial I/O in the timed path.
        let _ = writeln!(
            unsafe { Serial::use_initialized() },
            "Dispatch: peak wait {} us, first minimum CPU period {} us, wait {} us, collected {}",
            crate::cputime::as_nanoseconds(sample.peak_wait) / 1000,
            sample.weakest_duration / 1000,
            crate::cputime::as_nanoseconds(sample.weakest_wait) / 1000,
            sample.collected,
        );
        Ok(sample.count)
    })
}
