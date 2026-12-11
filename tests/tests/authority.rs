use nova_abi::authority::{Authority, Grant};

const GRANTS: [Grant; 8] = [
    Grant::Ordinary,
    Grant::FileWriter,
    Grant::Udp,
    Grant::Tcp,
    Grant::Repository,
    Grant::Display,
    Grant::DesktopTerminal,
    Grant::DesktopFiles,
];

/// The parent's own calls, which no child holds.
const PARENT_ONLY: [Authority; 4] = [
    Authority::CHILDREN,
    Authority::SHELL,
    Authority::DESKTOP,
    Authority::CATALOG,
];

fn shell() -> Authority {
    Authority::all(&[
        Authority::CONSOLE_OUTPUT,
        Authority::CHILDREN,
        Authority::SHELL,
        Authority::CATALOG,
        Authority::VFS,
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
        Some(base.union(Authority::VFS_TERMINAL))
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
fn no_child_holds_a_parent_call_and_a_child_grants_less_than_its_parent() {
    let supervisor = Authority::all(&[
        Authority::CONSOLE_OUTPUT,
        Authority::CHILDREN,
        Authority::BUFFERS,
        Authority::DOMAINS,
    ]);
    for parent in [shell(), desktop(), supervisor, Authority::CHILDREN] {
        for grant in GRANTS {
            let Some(child) = parent.child(grant) else {
                continue;
            };
            for own in PARENT_ONLY {
                assert!(!child.contains(own), "{parent:?} {grant:?}");
            }
            // A child's own children, if it could spawn, gain no grant.
            for next in GRANTS {
                if let Some(grandchild) = child.child(next) {
                    assert_eq!(next, Grant::Ordinary);
                    assert!(child.contains(grandchild));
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
