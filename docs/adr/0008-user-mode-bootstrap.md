# 0008. Run a built-in payload at CPL 3

**Status.** Accepted.

**Decision.** Add one user code page and one NX user stack page to a user-permitted branch in the private root. Start the linked payload with IRETQ and a cleared integer register set. Reserve vector 0x80 as a terminal test gate. Other exception gates keep kernel privilege. The CPU uses TSS RSP0 on entry from user mode, and the abandoned bootstrap stack becomes the kernel entry stack.

**Consequences.** This demonstrates page-permission isolation between one built-in payload and the kernel. There is one active root and one processor. Loading programs, switching between task address spaces and returning from a general syscall require a separate design.
