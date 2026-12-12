//! Task authority: what a task may ask of the kernel, and what a parent
//! may grant its children (docs/adr/kernel-task-authority.md).
//!
//! The kernel fixes a task's authority when it starts. The tasks that start
//! with a program take the authority of their role. A child takes what every
//! child inherits from its parent and what its spawn grant adds, and a
//! parent can grant only what its own authority lets it delegate.

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Authority(u32);

impl Authority {
    pub const NONE: Self = Self(0);
    /// Write to the console.
    pub const CONSOLE_OUTPUT: Self = Self(1 << 0);
    /// Make the task-control calls of a parent: spawn, wait and cancel.
    pub const CHILDREN: Self = Self(1 << 1);
    /// The shell's own calls: console input, legacy storage, package
    /// management and detailed waits. A shell may grant its children file,
    /// network and display access.
    pub const SHELL: Self = Self(1 << 2);
    /// The desktop server's own calls: close and poll its clients and list
    /// packages. A desktop server may grant its clients Terminal and Files
    /// access.
    pub const DESKTOP: Self = Self(1 << 3);
    /// Name the executables of the RAM filesystem catalog.
    pub const CATALOG: Self = Self(1 << 4);
    /// Attach the display.
    pub const DISPLAY: Self = Self(1 << 5);
    /// Read saved files through the legacy file calls.
    pub const FILE_READ: Self = Self(1 << 6);
    /// Write saved files through the legacy file calls and `/data`.
    pub const FILE_WRITE: Self = Self(1 << 7);
    pub const UDP: Self = Self(1 << 8);
    pub const TCP: Self = Self(1 << 9);
    /// Stage packages from a repository.
    pub const REPOSITORY: Self = Self(1 << 10);
    /// Open the whole VFS, as the shell and its children do.
    pub const VFS: Self = Self(1 << 11);
    /// The desktop Terminal's read and traversal access to `/data`, which
    /// the programs it runs inherit.
    pub const VFS_TERMINAL: Self = Self(1 << 12);
    /// Desktop Files' metadata and write access to `/data`.
    pub const VFS_FILES: Self = Self(1 << 13);
    /// Create, grant and query shared buffers.
    pub const BUFFERS: Self = Self(1 << 14);
    /// Domain, mailbox and tenant namespace calls, and governed disk I/O.
    pub const DOMAINS: Self = Self(1 << 15);
    /// IPC through the parent's child channels, for init and the buffer
    /// supervisor.
    pub const CHILD_IPC: Self = Self(1 << 16);
    /// The resource manager's own calls: poll console input, start
    /// installed packages in domains and use the whole data volume beside
    /// the tenants' namespaces (ADR 0131). Never inherited.
    pub const MANAGER: Self = Self(1 << 17);
    /// A session's first task: beyond a nested parent's calls, it makes
    /// every task-control call its role allows, such as shared buffers,
    /// packages, storage and console input. Never inherited
    /// (docs/adr/kernel-session-roles.md).
    pub const LEADER: Self = Self(1 << 18);
    /// Start a desktop server as a session of its own: the desktop
    /// session's init holds it (docs/adr/kernel-desktop-session-init.md).
    /// Never inherited.
    pub const SESSIONS: Self = Self(1 << 19);

    /// The desktop server's authority, wherever it starts.
    pub const DESKTOP_SERVER: Self = Self::all(&[
        Self::CONSOLE_OUTPUT,
        Self::CHILDREN,
        Self::DESKTOP,
        Self::CATALOG,
        Self::DISPLAY,
        Self::BUFFERS,
        Self::LEADER,
    ]);

    /// What every child inherits from its parent's authority.
    pub const INHERITED: Self = Self::all(&[
        Self::VFS,
        Self::VFS_TERMINAL,
        Self::BUFFERS,
        Self::DOMAINS,
        Self::CHILD_IPC,
    ]);

    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub const fn intersection(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }

    pub const fn all(parts: &[Self]) -> Self {
        let mut bits = 0;
        let mut index = 0;
        while index < parts.len() {
            bits |= parts[index].0;
            index += 1;
        }
        Self(bits)
    }

    /// The authority of a child that a parent of authority `self` spawns
    /// with `grant`, or None if the parent cannot grant it. A child never
    /// holds the shell's or the desktop server's own calls, except the
    /// desktop server that a session's init starts. Only that server and
    /// the desktop's Terminal may spawn, and what the Terminal runs may not
    /// (docs/adr/kernel-session-parents.md,
    /// docs/adr/kernel-desktop-session-init.md).
    pub const fn child(self, grant: Grant) -> Option<Self> {
        if !self.contains(Self::CHILDREN) {
            return None;
        }
        if let Grant::DesktopSession = grant {
            return if self.contains(Self::SESSIONS) {
                Some(Self::DESKTOP_SERVER)
            } else {
                None
            };
        }
        let shell = self.contains(Self::SHELL);
        let desktop = self.contains(Self::DESKTOP);
        let granted = match grant {
            Grant::Ordinary => Self::NONE,
            Grant::FileWriter if shell => Self::FILE_WRITE,
            Grant::Udp if shell => Self::UDP,
            Grant::Tcp if shell => Self::TCP,
            Grant::Repository if shell => Self::TCP.union(Self::REPOSITORY),
            Grant::Display if shell => Self::DISPLAY,
            Grant::DesktopTerminal if desktop => {
                Self::all(&[Self::VFS_TERMINAL, Self::CHILDREN, Self::CATALOG])
            }
            Grant::DesktopFiles if desktop => Self::VFS_FILES,
            _ => return None,
        };
        // A shell's children read saved files, whatever else they may do.
        let files = if shell { Self::FILE_READ } else { Self::NONE };
        Some(
            self.intersection(Self::INHERITED)
                .union(Self::CONSOLE_OUTPUT)
                .union(granted)
                .union(files),
        )
    }
}

/// The grant a parent's spawn asks for its child.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Grant {
    Ordinary,
    FileWriter,
    Udp,
    Tcp,
    Repository,
    Display,
    DesktopTerminal,
    DesktopFiles,
    /// The desktop server, started by a session's init.
    DesktopSession,
}
