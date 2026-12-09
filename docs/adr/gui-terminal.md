# Desktop decision — Terminal with read-only VFS access

The Apps menu starts Terminal as a separate client of the desktop. Its input, output, current directory and transcript belong to that window. It uses the existing keyboard routing, resize notifications, taskbar controls and child cleanup. The original boot-console shell keeps its command set and console I/O.

Terminal provides `help`, `clear`, `echo`, `pwd`, `cd`, `ls` and `cat`. File commands use the existing VFS handles. Relative paths resolve from the current directory. The editor supports insertion, Backspace, Delete, Left, Right, Home and End. Up and Down browse a bounded 4 KiB output transcript. The client rewraps saved output and editable input at the viewport width. One file command displays up to 4 KiB, and directory output is limited to 64 entries per command.

The desktop parent uses operation 68 to spawn its own image in the kernel-supplied Terminal mode. The child receives read-only VFS access, which lets it open files for reading and directories for traversal on the boot and data mounts. The access is recorded in the running child's task record. Other desktop clients keep their surface-only file access policy. The existing shell-writer check still guards file mutations and write opens.

Surface protocol version 6 extends the bounded drawing list from [version 5](gui-responsive-surfaces.md) with a command for up to four fixed-size glyphs. The rendering payload still occupies four shared pages. An opcode byte shares the color word with its 24-bit RGB value. Text commands reuse the desktop font, and the compositor clips them to both the submitted viewport and the region being repainted. Notes also uses the new text command.
