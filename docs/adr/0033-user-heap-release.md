# 0033. Return pages from the live user heap

**Status.** Accepted.

**Decision.** Add task-control operation 9 to remove a whole-page suffix from a task’s heap. Validate each leaf entry against the task’s backing frame, ignoring CPU-maintained accessed and dirty bits. Clear every selected entry under the bootstrap root before scrubbing and returning the frames. Restore the user root before the caller resumes.

**Consequences.** Allocators can return unused pages at the end of a heap. Other pages keep their addresses and contents. Invalid lengths leave the heap untouched. A removed page faults on access, and growing through the same range yields zero-filled memory.
