# 0147 — Block on console input for an empty manager

An empty manager uses TASK_READ_CONSOLE under its existing leader and
manager authority. The kernel checks that the caller is the only live
task. This reuses the BSP halt and period accounting in ADR 0143. No
shell storage authority is added. A populated manager continues to poll
and yield, so a waiting operator cannot stop tenant scheduling. The boot
prompt before timer setup remains separate.
