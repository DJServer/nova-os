# 0176. Collect returned entitled tasks at period rollover

M176 follow-up. The ordinary timer path publishes a returned context
before joining the runtime FIFO. Until settlement this task is neither
running nor queued. A delayed AP can therefore leave work invisible to
the guaranteed-band promotion scan even after execution has stopped.

At rollover the runtime owner rechecks the loans of at most MAX_CPUS
slots after promotion. For each entitled task it attempts ordinary
settlement with no new offer. Only the existing acquire exchange from
RETURNED to FREE can take ownership. Running and offered loans remain
untouched. The publishing AP has already left the address space and
released execution. The runtime serializes recall, accounting, task
lifecycle and this scan. The original AP later finds no return to take,
or a new offer which is left alone. No second refund is possible.

The normal settlement path preserves saved replies, blocked receivers,
BSP-only restarts, limits and CPU set restrictions. An eligible peer
can steal a newly visible task. This adds a bounded scan under the lock
once per rollover. It cannot help when no CPU enters rollover, or when
a running AP has yet to publish its return.

The period probe times AP dispatch lock acquisition on each AP with
its own TSC. Assign the whole wait to the period in which acquisition
is observed before rollover. This includes delays spanning periods and
host descheduling. Report the maximum over complete periods and the
maximum in the first period attaining the minimum CPU service. These
are system-wide observations, with no attribution to the sampled tenant.
The collected count covers successful settlements during the lifetime
of the observation including partial edges. Duplicate observers can
see the same event. Do not add their counts. Output follows sampling.

Retain the normal FIFO admission rule. An experimental threshold of
four with early reentry when depth fell below four still missed service
on 24 and 32 CPUs and exceeded the period ceiling on eight.
