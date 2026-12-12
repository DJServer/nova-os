use nova_abi::authority::{Authority, Grant};

const GRANTS: [Grant; 9] = [
    Grant::Ordinary,
    Grant::FileWriter,
    Grant::Udp,
    Grant::Tcp,
    Grant::Repository,
    Grant::Display,
    Grant::DesktopTerminal,
    Grant::DesktopFiles,
    Grant::DesktopSession,
];

/// The shell's and the desktop server's own calls, which no child holds.
/// Rights a child never holds. A session's leader comes from its role
/// (docs/adr/kernel-session-roles.md), never from a spawn.
const ROLE_ONLY: [Authority; 5] = [
    Authority::SHELL,
    Authority::DESKTOP,
    Authority::MANAGER,
    Authority::LEADER,
    Authority::SESSIONS,
];

fn shell() -> Authority {
    Authority::all(&[
        Authority::CONSOLE_OUTPUT,
        Authority::CHILDREN,
        Authority::SHELL,
        Authority::CATALOG,
        Authority::VFS,
        Authority::LEADER,
    ])
}

fn desktop() -> Authority {
    Authority::all(&[
        Authority::CONSOLE_OUTPUT,
        Authority::CHILDREN,
        Authority::DESKTOP,
        Authority::CATALOG,
        Authority::DISPLAY,
        Authority::BUFFERS,
        Authority::LEADER,
    ])
}

#[test]
fn a_shell_grants_file_network_and_display_access_but_not_its_own_calls() {
    let base = Authority::all(&[
        Authority::CONSOLE_OUTPUT,
        Authority::VFS,
        Authority::FILE_READ,
    ]);
    for (grant, added) in [
        (Grant::Ordinary, Authority::NONE),
        (Grant::FileWriter, Authority::FILE_WRITE),
        (Grant::Udp, Authority::UDP),
        (Grant::Tcp, Authority::TCP),
        (
            Grant::Repository,
            Authority::TCP.union(Authority::REPOSITORY),
        ),
        (Grant::Display, Authority::DISPLAY),
    ] {
        assert_eq!(shell().child(grant), Some(base.union(added)), "{grant:?}");
    }
    assert_eq!(shell().child(Grant::DesktopTerminal), None);
    assert_eq!(shell().child(Grant::DesktopFiles), None);
}

#[test]
fn a_desktop_grants_only_its_client_modes_and_keeps_display_to_itself() {
    let base = Authority::CONSOLE_OUTPUT.union(Authority::BUFFERS);
    assert_eq!(desktop().child(Grant::Ordinary), Some(base));
    assert_eq!(
        desktop().child(Grant::DesktopTerminal),
        Some(Authority::all(&[
            base,
            Authority::VFS_TERMINAL,
            Authority::CHILDREN,
            Authority::CATALOG,
        ]))
    );
    assert_eq!(
        desktop().child(Grant::DesktopFiles),
        Some(base.union(Authority::VFS_FILES))
    );
    for grant in [
        Grant::FileWriter,
        Grant::Udp,
        Grant::Tcp,
        Grant::Repository,
        Grant::Display,
    ] {
        assert_eq!(desktop().child(grant), None, "{grant:?}");
    }
    let client = desktop().child(Grant::Ordinary).unwrap();
    assert!(!client.contains(Authority::DISPLAY));
    assert!(!client.contains(Authority::FILE_READ));
}

#[test]
fn the_terminal_runs_programs_that_read_data_but_cannot_spawn() {
    let terminal = desktop().child(Grant::DesktopTerminal).unwrap();
    let program = terminal.child(Grant::Ordinary).unwrap();
    assert_eq!(
        program,
        Authority::all(&[
            Authority::CONSOLE_OUTPUT,
            Authority::BUFFERS,
            Authority::VFS_TERMINAL,
        ])
    );
    for grant in &GRANTS[1..] {
        assert_eq!(terminal.child(*grant), None, "{grant:?}");
    }
    for grant in GRANTS {
        assert_eq!(program.child(grant), None, "{grant:?}");
    }
    let files = desktop().child(Grant::DesktopFiles).unwrap();
    assert!(!files.contains(Authority::CHILDREN));
}

#[test]
fn no_child_holds_a_role_call_and_only_the_terminal_spawns() {
    let supervisor = Authority::all(&[
        Authority::CONSOLE_OUTPUT,
        Authority::CHILDREN,
        Authority::BUFFERS,
        Authority::DOMAINS,
    ]);
    for parent in [
        shell(),
        desktop(),
        supervisor,
        manager(),
        Authority::CHILDREN,
    ] {
        for grant in GRANTS {
            let Some(child) = parent.child(grant) else {
                continue;
            };
            for own in ROLE_ONLY {
                assert!(!child.contains(own), "{parent:?} {grant:?}");
            }
            assert_eq!(
                child.contains(Authority::CHILDREN),
                grant == Grant::DesktopTerminal,
                "{parent:?} {grant:?}"
            );
            // Only the Terminal has children: they gain no grant, hold
            // nothing their parent lacks but console output, and never
            // spawn.
            for next in GRANTS {
                if let Some(grandchild) = child.child(next) {
                    assert_eq!(next, Grant::Ordinary);
                    assert!(child.contains(grandchild));
                    assert!(!grandchild.contains(Authority::CHILDREN));
                }
            }
        }
    }
    assert_eq!(
        supervisor.child(Grant::Ordinary),
        Some(Authority::all(&[
            Authority::CONSOLE_OUTPUT,
            Authority::BUFFERS,
            Authority::DOMAINS,
        ]))
    );
    assert_eq!(Authority::NONE.child(Grant::Udp), None);
}

/// The resource manager's own authority (ADR 0131).
fn manager() -> Authority {
    Authority::all(&[
        Authority::CONSOLE_OUTPUT,
        Authority::CHILDREN,
        Authority::DOMAINS,
        Authority::FILE_WRITE,
        Authority::MANAGER,
    ])
}

#[test]
fn a_tenant_workload_holds_only_its_domain_and_console_output() {
    // A workload the resource manager starts keeps neither the manager's
    // calls nor its write access to the whole volume: its files are those
    // of its domain's namespace.
    for grant in GRANTS {
        let child = manager().child(grant);
        if grant == Grant::Ordinary {
            assert_eq!(
                child,
                Some(Authority::all(&[
                    Authority::CONSOLE_OUTPUT,
                    Authority::DOMAINS,
                ]))
            );
        } else {
            assert_eq!(child, None, "{grant:?}");
        }
    }
    assert!(!Authority::INHERITED.contains(Authority::MANAGER));
    assert!(!Authority::INHERITED.contains(Authority::FILE_WRITE));
}

/// The desktop session's init (docs/adr/kernel-desktop-session-init.md).
fn session_init() -> Authority {
    Authority::all(&[
        Authority::CONSOLE_OUTPUT,
        Authority::CHILDREN,
        Authority::SESSIONS,
        Authority::LEADER,
    ])
}

#[test]
fn only_the_session_init_starts_a_desktop_server_and_nothing_else() {
    let init = session_init();
    let server = init.child(Grant::DesktopSession).unwrap();
    assert_eq!(server, desktop());
    assert_eq!(server, Authority::DESKTOP_SERVER);
    assert!(!server.contains(Authority::SESSIONS));
    // The init holds none of the server's rights.
    for own in [
        Authority::DESKTOP,
        Authority::DISPLAY,
        Authority::BUFFERS,
        Authority::VFS,
    ] {
        assert!(!init.contains(own));
    }
    // No other parent, and no child of the server, starts a server.
    for parent in [shell(), desktop(), manager(), Authority::CHILDREN] {
        assert_eq!(parent.child(Grant::DesktopSession), None);
    }
    for grant in GRANTS {
        if let Some(child) = server.child(grant) {
            assert_eq!(child.child(Grant::DesktopSession), None);
            assert!(!child.contains(Authority::LEADER));
        }
    }
}
