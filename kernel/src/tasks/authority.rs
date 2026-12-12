//! The authority each program's starting tasks take for their role
//! (docs/adr/kernel-task-authority.md). The authority type and the rule for
//! children are in `nova_abi::authority`, where host tests check them.

pub(super) use nova_abi::authority::Authority;

use super::Program;

/// The authority of task `slot`, which starts with `program`. A first task
/// that may have children leads its session.
pub(super) fn initial(program: Program, slot: usize) -> Authority {
    let first = slot == 0;
    let role = role(program, first);
    if first && role.contains(Authority::CHILDREN) {
        role.union(Authority::LEADER)
    } else {
        role
    }
}

fn role(program: Program, first: bool) -> Authority {
    match program {
        Program::Demo => Authority::NONE,
        Program::Hello if first => Authority::CONSOLE_OUTPUT,
        Program::Hello => Authority::NONE,
        #[cfg(feature = "serial-console")]
        Program::Increment(_) if first => Authority::CONSOLE_OUTPUT,
        #[cfg(feature = "serial-console")]
        Program::Increment(_) => Authority::NONE,
        // The launcher's own task only starts its child.
        #[cfg(feature = "serial-console")]
        Program::Launcher => Authority::CHILDREN,
        #[cfg(feature = "serial-console")]
        Program::Init => Authority::all(&[
            Authority::CONSOLE_OUTPUT,
            Authority::CHILDREN,
            Authority::CHILD_IPC,
        ]),
        #[cfg(feature = "serial-console")]
        Program::Buffers => Authority::all(&[
            Authority::CONSOLE_OUTPUT,
            Authority::CHILDREN,
            Authority::CHILD_IPC,
            Authority::BUFFERS,
        ]),
        #[cfg(feature = "serial-console")]
        Program::Shell => Authority::all(&[
            Authority::CONSOLE_OUTPUT,
            Authority::CHILDREN,
            Authority::SHELL,
            Authority::CATALOG,
            Authority::VFS,
        ]),
        // The desktop session's init only starts and restarts the desktop
        // server, which takes the server's authority as its child
        // (docs/adr/kernel-desktop-session-init.md).
        #[cfg(feature = "serial-console")]
        Program::Desktop if first => Authority::all(&[
            Authority::CONSOLE_OUTPUT,
            Authority::CHILDREN,
            Authority::SESSIONS,
        ]),
        #[cfg(feature = "serial-console")]
        Program::Desktop => Authority::NONE,
        #[cfg(feature = "serial-console")]
        Program::Domains
        | Program::Tenants
        | Program::Cpu
        | Program::Namespaces
        | Program::Disk
        | Program::Io => Authority::all(&[
            Authority::CONSOLE_OUTPUT,
            Authority::CHILDREN,
            Authority::BUFFERS,
            Authority::DOMAINS,
        ]),
        // The manager writes its configuration and starts packages; it
        // shares no buffers with tenants (ADR 0131).
        #[cfg(feature = "serial-console")]
        Program::Manager if first => Authority::all(&[
            Authority::CONSOLE_OUTPUT,
            Authority::CHILDREN,
            Authority::DOMAINS,
            Authority::FILE_WRITE,
            Authority::MANAGER,
        ]),
        #[cfg(feature = "serial-console")]
        Program::Manager => Authority::NONE,
    }
}
