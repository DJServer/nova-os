# Desktop decision — Resize a window from its lower-right grip

Each window exposes a visible resize grip. Hit testing follows the window stack from front to back. A grip press raises and focuses its window, then holds the pointer for the compositor until the primary button is released. The upper-left corner stays anchored and the pointer keeps its initial distance from the right and bottom edges. A minimum size keeps the title and part of the body available. The screen bounds limit growth. A window previously moved partly below the screen can keep its minimum height there until the title bar is moved again.

The renderer repaints the union of the old and new frames and the affected cursor areas. The grip is drawn over the body. The compositor clips each client image to the current frame using its existing origin and pixel scale. Clients keep their existing surface and presentation protocol. A resize grip press belongs to the compositor while a surface press still begins a client drag.

The window client retries a pending grant lookup when the kernel reports `TASK_NOT_FOUND`. Any permanent lookup error returns the existing buffer error, including the denial when a plain shell starts a window application without a desktop server. Kernel capability and grant rules stay in the system's resource-isolation track.
