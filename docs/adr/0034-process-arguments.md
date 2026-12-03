# 0034. Place shell arguments on the child stack

**Status.** Accepted.

**Decision.** Add task-control operation 10 for argument launches. Restrict the bounded input range to the parent shell’s private stack. Copy and validate the argument bytes with the parent inactive, then place the catalog name, argument strings and an aligned argc/argv vector on the child’s private stack. Retain the original spawn operation for existing launchers and shell commands without arguments.

**Consequences.** The child can consume arguments without a shared buffer or a persistent launch transaction. The parent and child use separate stack frames. The shell currently splits arguments on ASCII spaces. The argument layout uses the existing startup task ID and preserves the service-specific register ABI.
