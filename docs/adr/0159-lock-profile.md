# 0159 — Paired runtime lock measurements

Use one lock-profile image and cold boots at each topology. The BSP can
disable the observer before publishing the tenant workload for that boot.
This command only exists in the diagnostic image. The production server
does not include the task-scale authority or this command. The control
arm makes the observer's CPU available to the scheduler, so the paired
difference includes both snapshot work and available CPU capacity.

Reuse the HAL histograms and keep the same serial output and workload
checks in both arms. The BSP opens the epoch after TSC calibration and
closes it after the last task and observer shutdown. Exclude the
observer's own timers in both arms. Its tickets remain separately counted.
Ticket counters span program publication through observer shutdown.
The narrower timed epoch excludes startup and untimed lock sites.
Do not equate either timer sample count with the total ticket count.

Wait covers queued acquisitions, ap_wait covers AP polling including
abandoned attempts and hold times instrumented critical sections after
recording wait through the last operation before guard release. This
excludes histogram publication and unlock overhead. Histograms report
sample count, p50, p95, p99 bucket upper bounds capped at the maximum,
and maximum in guest ns. The probes themselves perturb timings. They
do not measure physical hardware or isolate host scheduling pauses.
