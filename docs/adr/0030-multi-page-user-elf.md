# 0030. Add a fixed multi-page ELF layout

**Status.** Accepted.

**Decision.** Preserve the legacy executable layout and introduce a second fixed layout with space for four 4 KiB pages per segment. Keep the same stack and guard page. Map only the pages covered by each segment’s in-memory size. Retain validated text pages in the shared template, and stage private data pages as part of the atomic task frame allocation.

**Consequences.** Existing executables still own six private frames. Extended executables own six to nine, depending on the data extent. The loader clears the whole extent before populating file bytes. Retirement and service restart track the exact frame set. Executables still use static linking, fixed addresses and two load segments.
