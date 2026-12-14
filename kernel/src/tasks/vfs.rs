//! The VFS gate (ADR 0080 onwards) and tenant namespaces (ADR 0128).
//!
//! Each task's open handles live in its task record. A task of the shell
//! or a desktop client sees the whole data volume, with the rights its
//! spawn gave it. A task of the domain supervisor's program sees, as
//! `/data`, only the namespace of its domain: a directory that a
//! supervisor bound to the domain, or to a domain above it. It may change
//! only records of its namespace's owner, and every record it creates is
//! recorded with that owner. A supervisor sets each tenant owner's disk
//! quota here too (ADR 0129).

use core::fmt::Write;

use super::{
    authority::Authority,
    children::{UserMemory, check_file_access},
    enter_bootstrap_root,
    slots::Tasks,
    switch_tracked_root, with_runtime, with_runtime_mut,
};
use crate::storage::{VolumeDisk, data_status, with_data_volume, with_writable_disk};
use nova_abi::{
    desktop_settings::{self, Theme},
    domains::{Namespace, NamespaceError},
    storage::{
        data::{self, Error as DataError, Kind},
        data_volume::{self, DataVolume},
        v2,
        vfs_packages::SYSTEM,
    },
    terminal::HISTORY_BYTES,
    terminal_history,
    user::*,
    vfs::{self, DATA, Error, Handles, MAX_NAME, MAX_PATH, MAX_READ, MAX_WRITE, Path, Row},
};

const _: () = assert!(nova_abi::domains::SYSTEM_OWNER == v2::SYSTEM_OWNER);

/// The bytes of one VFS packet in flight. They live outside the kernel's
/// single 64 KiB stack, which has no guard page
/// (docs/adr/kernel-vfs-transfer.md).
struct Transfer(core::cell::UnsafeCell<[u8; MAX_WRITE]>);

// SAFETY: Only the BSP enters control and terminal_history. Both run
// with interrupts masked and neither can reenter the other.
unsafe impl Sync for Transfer {}

static TRANSFER: Transfer = Transfer(core::cell::UnsafeCell::new([0; MAX_WRITE]));
const _: () = assert!(
    MAX_READ <= MAX_WRITE
        && MAX_NAME <= MAX_WRITE
        && 2 * MAX_PATH <= MAX_WRITE
        && HISTORY_BYTES <= MAX_WRITE
);

/// What a task's paths below `/data` name.
#[derive(Clone, Copy)]
enum View {
    /// The whole volume, as the shell and the desktop clients see it.
    /// `metadata` marks Desktop Files: it may create, write and remove
    /// outside the package store, but rename only within one directory
    /// (ADR gui-file-manager, ADR gui-text-editor).
    Whole { can_write: bool, metadata: bool },
    /// One tenant's namespace (ADR 0128).
    Tenant(Namespace),
}

/// The handle state and the calling task's row, which is out of its task
/// record for the call, with every other row in `tasks`.
struct Gate<'r> {
    handles: &'r mut Handles,
    row: &'r mut Row<'static>,
    tasks: Option<&'r Tasks>,
    /// The data mount went back to an older generation during the call:
    /// every other row's data handles must go when the call ends.
    revoke: bool,
}

impl Gate<'_> {
    fn keeps_data_node(&self, id: u64) -> bool {
        self.row.keeps_data_node(id)
            || match self.tasks {
                Some(tasks) => tasks.keeps_data_node(id),
                None => with_runtime(|r| r.tasks.keeps_data_node(id)),
            }
    }
}

/// Run `operation` with task `owner`'s row taken out of its record, and put
/// the row back, closing every row's data handles if the call found an
/// older generation.
fn with_gate<T>(
    runtime: &mut super::Runtime,
    owner: usize,
    operation: impl FnOnce(&mut Gate<'_>) -> T,
) -> T {
    let mut row = runtime.tasks.take_vfs_row(owner);
    let mut gate = Gate {
        handles: &mut runtime.vfs,
        row: &mut row,
        tasks: Some(&runtime.tasks),
        revoke: false,
    };
    let result = operation(&mut gate);
    let revoke = gate.revoke;
    runtime.tasks.put_vfs_row(owner, row, revoke);
    result
}

/// The memory of `owner`, the suspended VFS caller.
fn user_memory(runtime: &mut super::Runtime, owner: usize) -> UserMemory<'_> {
    let task = runtime
        .tasks
        .space_mut(owner)
        .expect("VFS caller must be live");
    UserMemory::new(task, &mut runtime.programs.window)
}

pub(super) fn desktop_theme(
    owner: usize,
    caller_root: u64,
    action: u64,
    value: u64,
) -> Result<u64, u64> {
    if !with_runtime(|runtime| runtime.display_owner == Some(owner)) {
        return Err(TASK_DENIED);
    }
    let theme = match (action, value) {
        (DESKTOP_THEME_LOAD, 0) => None,
        (DESKTOP_THEME_SAVE, code) => Some(Theme::from_code(code).ok_or(TASK_BAD_ARGUMENT)?),
        _ => return Err(TASK_BAD_ARGUMENT),
    };
    enter_bootstrap_root();
    let result = with_runtime_mut(|runtime| {
        with_gate(runtime, owner, |gate| {
            with_data(gate, |_, volume| match theme {
                Some(theme) => desktop_settings::save(volume, theme)
                    .map(|()| 0)
                    .map_err(data_status),
                None => desktop_settings::load(volume)
                    .map(|theme| theme as u64)
                    .map_err(data_status),
            })
        })
    });
    switch_tracked_root(caller_root);
    result
}

/// Load or replace the desktop Terminal's command history, a record in the
/// volume's system directory that no VFS path writes
/// (docs/adr/gui-terminal-history.md).
pub(super) fn terminal_history(
    owner: usize,
    caller_root: u64,
    packet: u64,
    length: u64,
    action: u64,
) -> Result<u64, u64> {
    // The Terminal itself, not the programs it runs: they inherit its VFS
    // access but may not spawn.
    let terminal = Authority::VFS_TERMINAL.union(Authority::CHILDREN);
    if !with_runtime(|runtime| runtime.authority(owner).contains(terminal)) {
        return Err(TASK_DENIED);
    }
    if length > HISTORY_BYTES as u64
        || !matches!(action, TERMINAL_HISTORY_LOAD | TERMINAL_HISTORY_SAVE)
    {
        return Err(TASK_BAD_ARGUMENT);
    }
    let length = length as usize;
    let range = UserRange::new(packet, length).ok_or(TASK_BAD_ARGUMENT)?;
    let save = action == TERMINAL_HISTORY_SAVE;
    enter_bootstrap_root();
    let result = with_runtime_mut(|runtime| {
        // SAFETY: The runtime lock is held, so this is the only reference
        // to the buffer until the closure returns (see `Transfer`).
        let buffer = &mut unsafe { &mut *TRANSFER.0.get() }[..HISTORY_BYTES];
        if save {
            user_memory(runtime, owner).read(range, &mut buffer[..length])?;
        } else {
            user_memory(runtime, owner).check(range, true)?;
        }
        let count = with_gate(runtime, owner, |gate| {
            with_data(gate, |_, volume| {
                if save {
                    terminal_history::save(volume, &buffer[..length]).map(|()| 0)
                } else {
                    match terminal_history::load(volume, buffer) {
                        Err(DataError::NotFound) => Ok(0),
                        result => result,
                    }
                }
                .map_err(data_status)
            })
        })?;
        if count > length {
            return Err(TASK_BAD_ARGUMENT);
        }
        if !save && count != 0 {
            let range = UserRange::new(packet, count).ok_or(TASK_BAD_ARGUMENT)?;
            user_memory(runtime, owner).write(range, &buffer[..count])?;
        }
        Ok(count as u64)
    });
    switch_tracked_root(caller_root);
    // SAFETY: The BSP is in a user interrupt gate with interrupts masked:
    // desktop clients, the Terminal among them, run only on the BSP.
    let mut serial = unsafe { nova_hal::Serial::use_initialized() };
    let verb = if save { "save" } else { "load" };
    match result {
        Ok(count) => {
            let count = if save { length as u64 } else { count };
            writeln!(serial, "Terminal history: {verb} {count} bytes").unwrap();
            Ok(if save { 0 } else { count })
        }
        Err(status) => {
            writeln!(serial, "Terminal history: {verb} failed status={status}").unwrap();
            Err(status)
        }
    }
}

pub(super) fn control(
    owner: usize,
    caller_root: u64,
    operation: u64,
    packet: u64,
    length: u64,
    value: u64,
) -> Result<u64, u64> {
    // This takes the runtime itself, so it comes first.
    let can_write = check_file_access(owner, true).is_ok();
    let (boot, view) = with_runtime(|runtime| {
        let authority = runtime.authority(owner);
        // The resource manager's own task keeps its configuration on the
        // whole volume and removes destroyed tenants' records; its tenants
        // see only their namespaces (ADR 0131).
        let manager = authority.contains(Authority::MANAGER.union(Authority::LEADER));
        let view = if manager {
            View::Whole {
                can_write,
                metadata: false,
            }
        } else if authority.contains(Authority::DOMAINS) {
            View::Tenant(
                runtime
                    .domains
                    .namespace(&runtime.tasks, owner)
                    .ok_or(TASK_DENIED)?,
            )
        } else {
            // The shell's tasks and the desktop's Terminal and Files see
            // the whole volume (docs/adr/kernel-task-authority.md).
            let files = authority.contains(Authority::VFS_FILES);
            if !authority.contains(Authority::VFS)
                && !files
                && !authority.contains(Authority::VFS_TERMINAL)
            {
                return Err(TASK_DENIED);
            }
            View::Whole {
                can_write,
                metadata: files,
            }
        };
        let boot = runtime
            .programs
            .ramfs
            .map(|ramfs| ramfs.mount())
            .ok_or(TASK_NOT_FOUND)?;
        Ok((boot, view))
    })?;
    match operation {
        TASK_VFS_CLOSE => {
            return with_runtime_mut(|runtime| {
                with_gate(runtime, owner, |gate| gate.row.close(value))
            })
            .map(|()| 0)
            .map_err(status);
        }
        TASK_VFS_SEEK => {
            return with_runtime_mut(|runtime| {
                with_gate(runtime, owner, |gate| seek(gate.row, value, packet))
            });
        }
        _ => {}
    }
    if let View::Whole {
        can_write,
        metadata,
    } = view
        && matches!(
            operation,
            TASK_VFS_CREATE | TASK_VFS_WRITE | TASK_VFS_RENAME | TASK_VFS_REMOVE
        )
        && !(can_write || metadata)
    {
        return Err(TASK_DENIED);
    }
    let input = matches!(
        operation,
        TASK_VFS_OPEN | TASK_VFS_CREATE | TASK_VFS_WRITE | TASK_VFS_RENAME | TASK_VFS_REMOVE
    );
    let path_input = input && operation != TASK_VFS_WRITE;
    let byte_count = if path_input {
        if !(1..=MAX_PATH as u64).contains(&length) {
            return Err(TASK_INVALID_FILE_NAME);
        }
        if operation == TASK_VFS_RENAME {
            if !(1..=MAX_PATH as u64).contains(&value) {
                return Err(TASK_INVALID_FILE_NAME);
            }
            length + value
        } else {
            length
        }
    } else {
        let limit = match operation {
            TASK_VFS_READ => MAX_READ,
            TASK_VFS_NEXT => MAX_NAME,
            TASK_VFS_WRITE => MAX_WRITE,
            _ => unreachable!("dispatched VFS packet"),
        };
        if length > limit as u64 {
            return Err(TASK_BAD_ARGUMENT);
        }
        length
    } as usize;
    let range = UserRange::new(packet, byte_count).ok_or(TASK_BAD_ARGUMENT)?;
    enter_bootstrap_root();
    let result = (|| {
        // SAFETY: This BSP gate is non-reentrant until the root is restored.
        // APs have no access to either VFS entry that uses TRANSFER.
        let buffer = &mut unsafe { &mut *TRANSFER.0.get() }[..byte_count];
        let cleanup = operation == TASK_VFS_REMOVE && value != 0;
        let (mut handles, mut row) = with_runtime_mut(|runtime| {
            if input {
                user_memory(runtime, owner).read(range, buffer)?;
            } else {
                // The call advances a cursor before it copies out, so the
                // destination must be writable before the call acts.
                user_memory(runtime, owner).check(range, true)?;
            }
            if cleanup
                && !runtime
                    .authority(owner)
                    .contains(Authority::MANAGER.union(Authority::LEADER))
            {
                return Err(TASK_DENIED);
            }
            Ok((
                core::mem::replace(&mut runtime.vfs, Handles::new()),
                runtime.tasks.take_vfs_row(owner),
            ))
        })?;
        let mut detached = Gate {
            handles: &mut handles,
            row: &mut row,
            tasks: None,
            revoke: false,
        };
        let mut service = |gate: &mut Gate<'_>| {
            if path_input {
                let (first, second) = buffer.split_at(length as usize);
                let path = packet_path(first)?;
                return match operation {
                    TASK_VFS_OPEN if path.is_root() => gate
                        .handles
                        .open_root(gate.row, data_present(), value)
                        .map_err(status),
                    TASK_VFS_OPEN => {
                        if let Some(relative) = path.relative_to(DATA) {
                            open_data(gate, view, relative, value)
                        } else {
                            gate.handles
                                .open(gate.row, boot, path, value)
                                .map_err(status)
                        }
                    }
                    TASK_VFS_RENAME => rename(gate, view, path, packet_path(second)?),
                    TASK_VFS_CREATE => create(gate, view, path, value),
                    TASK_VFS_REMOVE if cleanup => cleanup_step(gate, path, value),
                    TASK_VFS_REMOVE => remove(gate, view, path),
                    _ => unreachable!("dispatched VFS path"),
                };
            }
            transfer(gate, value, operation, buffer).map(|count| count as u64)
        };
        #[cfg(feature = "storage-progress")]
        let window = match operation {
            TASK_VFS_REMOVE => Some(nova_hal::progress::Window::new(
                &nova_hal::progress::DURING_DELETE,
            )),
            TASK_VFS_CREATE => Some(nova_hal::progress::Window::new(
                &nova_hal::progress::DURING_SERVICE,
            )),
            _ => None,
        };
        let served = service(&mut detached);
        #[cfg(feature = "storage-progress")]
        drop(window);
        let revoke = detached.revoke;
        with_runtime_mut(|runtime| {
            runtime.vfs = handles;
            runtime.tasks.put_vfs_row(owner, row, revoke);
            let count = served?;
            if !input {
                user_memory(runtime, owner)
                    .write(
                        range
                            .prefix(count as usize)
                            .expect("count within the packet"),
                        &buffer[..count as usize],
                    )
                    .expect("packet checked before advancing the cursor");
            }
            Ok(count)
        })
    })();
    switch_tracked_root(caller_root);
    result
}

/// Bind the domain in the caller's capability slot `slot` to the directory
/// at the path in the caller's stack packet, which the domain's namespace
/// in effect names: the whole volume, or the namespace it inherits. Create
/// every missing directory of the path: the last owned by `owner`, those
/// above it by the namespace in effect. The last must be owned by `owner`.
/// Only a version-2 volume records owners (ADR 0128).
pub(super) fn bind(
    index: usize,
    caller_root: u64,
    slot: u64,
    packet: u64,
    length: u64,
    owner: u64,
) -> Result<(usize, Namespace), u64> {
    if !(1..=MAX_PATH as u64).contains(&length) {
        return Err(TASK_INVALID_FILE_NAME);
    }
    let range = UserRange::new(packet, length as usize).ok_or(TASK_BAD_ARGUMENT)?;
    enter_bootstrap_root();
    let result = with_runtime_mut(|runtime| {
        let domain = runtime
            .domains
            .bindable(&runtime.tasks, index, slot, owner)?;
        let inherited = runtime.domains.namespace_of(domain);
        let mut buffer = [0; MAX_PATH];
        let buffer = &mut buffer[..length as usize];
        user_memory(runtime, index).read(range, buffer)?;
        let text = core::str::from_utf8(buffer).map_err(|_| TASK_INVALID_FILE_NAME)?;
        // The packet names a directory below the namespace in effect, as
        // `/data/...` does for the domain's tasks.
        let relative = Path::parse(text)
            .map_err(status)?
            .relative_to(DATA)
            .ok_or(TASK_DENIED)?;
        if relative.is_empty() || (inherited.is_none() && protected(relative)) {
            return Err(TASK_DENIED);
        }
        let root = with_gate(runtime, index, |gate| {
            with_data(gate, |_, volume| {
                if !volume.records_owners() {
                    return Err(TASK_INVALID_OPERATION);
                }
                let mut parent = base(volume, inherited)?;
                // Directories above the namespace belong to the namespace in
                // effect; the system's on the whole volume.
                let above = inherited.map_or(v2::SYSTEM_OWNER, |namespace| namespace.owner);
                let mut names = components(relative).peekable();
                while let Some(name) = names.next() {
                    let creator = if names.peek().is_some() { above } else { owner };
                    parent = match volume.lookup_from(parent, [name]) {
                        Ok(node) if node.kind != Kind::Directory => {
                            return Err(TASK_VFS_NOT_DIRECTORY);
                        }
                        Ok(node) => node.id,
                        Err(data::Error::NotFound) => volume
                            .create_owned(parent, name, Kind::Directory, creator)
                            .map_err(data_status)?,
                        Err(error) => return Err(data_status(error)),
                    };
                }
                if volume.owner(parent).map_err(data_status)? != owner {
                    return Err(TASK_DENIED);
                }
                Ok(parent)
            })
        })?;
        let namespace = Namespace { root, owner };
        runtime
            .domains
            .bind(domain, namespace)
            .map_err(namespace_status)?;
        Ok((domain, namespace))
    });
    switch_tracked_root(caller_root);
    result
}

/// Set the disk quota of a tenant's namespace owner (ADR 0129). `selector`
/// holds the capability slot in bits 7–0 and the resource in bits 15–8.
pub(super) fn disk(
    serial: &mut nova_hal::Serial,
    index: usize,
    caller_root: u64,
    selector: u64,
    guarantee: u64,
    limit: u64,
) -> Result<(u64, u64), u64> {
    let (capability, resource) = disk_selector(selector)?;
    if (resource == DISK_RECORDS && guarantee != 0) || (limit != 0 && guarantee > limit) {
        return Err(TASK_BAD_ARGUMENT);
    }
    enter_bootstrap_root();
    let result: Result<_, u64> = with_runtime_mut(|runtime| {
        let (domain, namespace) = runtime
            .domains
            .disk_owner(&runtime.tasks, index, capability)?;
        with_gate(runtime, index, |gate| {
            with_data(gate, |_, volume| {
                match resource {
                    DISK_BLOCKS => volume.set_quota(namespace.owner, guarantee, limit),
                    _ => volume.set_record_limit(namespace.owner, limit),
                }
                .map_err(data_status)
            })
        })?;
        Ok((domain, namespace.owner))
    });
    switch_tracked_root(caller_root);
    let (domain, owner) = result?;
    let what = if resource == DISK_BLOCKS {
        "blocks"
    } else {
        "records"
    };
    writeln!(
        serial,
        "Domain disk: id={domain} owner={owner} {what} guarantee={guarantee} limit={limit}"
    )
    .unwrap();
    Ok((0, 0))
}

/// What a domain's namespace owner uses of a disk resource, and its limit.
pub(super) fn disk_usage(index: usize, caller_root: u64, selector: u64) -> Result<(u64, u64), u64> {
    let (capability, resource) = disk_selector(selector)?;
    enter_bootstrap_root();
    let result = with_runtime_mut(|runtime| {
        let namespace = runtime.domains.readable_namespace(index, capability)?;
        let quota = with_gate(runtime, index, |gate| {
            with_data(gate, |_, volume| {
                volume.quota(namespace.owner).map_err(data_status)
            })
        })?;
        Ok(match resource {
            DISK_BLOCKS => (quota.used, quota.limit),
            _ => (quota.records, quota.record_limit),
        })
    });
    switch_tracked_root(caller_root);
    result
}

fn disk_selector(selector: u64) -> Result<(u64, u64), u64> {
    let resource = selector >> 8;
    if !matches!(resource, DISK_BLOCKS | DISK_RECORDS) {
        return Err(TASK_BAD_ARGUMENT);
    }
    Ok((selector & 0xff, resource))
}

pub(super) fn namespace_status(error: NamespaceError) -> u64 {
    match error {
        NamespaceError::Permanent | NamespaceError::Owner => TASK_DENIED,
        NamespaceError::Bound => TASK_BUSY,
    }
}

/// The directory that `/data` names in `view`: the volume's root, or a
/// tenant's namespace if it is still a directory of the tenant's owner.
fn base(
    volume: &mut DataVolume<'_, VolumeDisk<'_>>,
    namespace: Option<Namespace>,
) -> Result<u64, u64> {
    let Some(namespace) = namespace else {
        return Ok(data_volume::ROOT);
    };
    // A volume recovered to an older generation, or a supervisor's change,
    // may have removed the directory. Its identity is checked each time,
    // so a namespace never names a record of another owner.
    let node = volume.node(namespace.root).map_err(|_| TASK_NOT_FOUND)?;
    if node.kind != Kind::Directory || volume.owner(namespace.root) != Ok(namespace.owner) {
        return Err(TASK_NOT_FOUND);
    }
    Ok(namespace.root)
}

fn view_namespace(view: View) -> Option<Namespace> {
    match view {
        View::Whole { .. } => None,
        View::Tenant(namespace) => Some(namespace),
    }
}

/// Resolve `relative` below `/data` in `view`.
fn resolve(
    volume: &mut DataVolume<'_, VolumeDisk<'_>>,
    view: View,
    relative: &str,
) -> Result<data::Node, u64> {
    let base = base(volume, view_namespace(view))?;
    volume
        .lookup_from(base, components(relative))
        .map_err(data_status)
}

/// Whether `view` may change node `id`: a tenant changes only its own
/// owner's records.
fn may_change(volume: &mut DataVolume<'_, VolumeDisk<'_>>, view: View, id: u64) -> Result<(), u64> {
    match view {
        View::Whole { .. } => Ok(()),
        View::Tenant(namespace) => {
            if volume.owner(id).map_err(data_status)? == namespace.owner {
                Ok(())
            } else {
                Err(TASK_DENIED)
            }
        }
    }
}

fn open_data(gate: &mut Gate<'_>, view: View, relative: &str, rights: u64) -> Result<u64, u64> {
    if matches!(view, View::Whole { .. })
        && relative.split_once('/') == Some((SYSTEM, terminal_history::HISTORY_FILE))
    {
        return Err(TASK_DENIED);
    }
    if rights & vfs::WRITE != 0 {
        match view {
            View::Whole {
                can_write,
                metadata,
            } if !(can_write || metadata) || protected(relative) => {
                return Err(TASK_DENIED);
            }
            _ => {}
        }
    }
    let node = with_data(gate, |_, volume| {
        let node = resolve(volume, view, relative)?;
        if rights & vfs::WRITE != 0 {
            may_change(volume, view, node.id)?;
        }
        Ok(node)
    })?;
    gate.handles
        .open_data(gate.row, node, rights)
        .map_err(status)
}

fn transfer(gate: &mut Gate<'_>, id: u64, operation: u64, output: &mut [u8]) -> Result<usize, u64> {
    if gate.row.data(id).map_err(status)?.is_none() {
        return match operation {
            TASK_VFS_READ => gate.row.read(id, output).map_err(status),
            TASK_VFS_NEXT => gate.row.next(id, output).map_err(status),
            TASK_VFS_WRITE => Err(TASK_VFS_READ_ONLY),
            _ => unreachable!("dispatched VFS transfer"),
        };
    }
    with_data(gate, |gate, volume| {
        let handle = gate
            .row
            .data(id)
            .map_err(status)?
            .expect("checked data handle");
        let directory = handle.node.kind == Kind::Directory;
        match operation {
            TASK_VFS_NEXT => {
                if !directory {
                    return Err(TASK_VFS_NOT_DIRECTORY);
                }
                if let Some((id, count)) = volume
                    .next(handle.node.id, *handle.cursor, output)
                    .map_err(data_status)?
                {
                    *handle.cursor = id;
                    return Ok(count);
                }
                Ok(0)
            }
            _ if directory => Err(TASK_VFS_IS_DIRECTORY),
            TASK_VFS_READ if handle.rights & vfs::READ != 0 => {
                let count = volume
                    .read_at(handle.node.id, *handle.cursor, output)
                    .map_err(data_status)?;
                *handle.cursor += count as u64;
                Ok(count)
            }
            TASK_VFS_WRITE if handle.rights & vfs::WRITE != 0 => {
                let count = volume
                    .write_at(handle.node.id, *handle.cursor, output)
                    .map_err(data_status)?;
                *handle.cursor += count as u64;
                Ok(count)
            }
            _ => Err(TASK_DENIED),
        }
    })
}

fn seek(row: &mut Row<'static>, id: u64, offset: u64) -> Result<u64, u64> {
    let handle = row
        .data(id)
        .map_err(status)?
        .ok_or(TASK_INVALID_OPERATION)?;
    if handle.node.kind == Kind::Directory {
        return Err(TASK_VFS_IS_DIRECTORY);
    }
    // Either format's own limit applies when the handle reads or writes.
    if offset > v2::MAX_FILE_BYTES {
        return Err(TASK_INVALID_FILE_OFFSET);
    }
    *handle.cursor = offset;
    Ok(offset)
}

fn components(relative: &str) -> impl Iterator<Item = &str> {
    relative.split('/').filter(|part| !part.is_empty())
}

fn protected(relative: &str) -> bool {
    components(relative).next() == Some(SYSTEM)
}

/// A path below `/data` that `view` may change: never the namespace's
/// root, nor, on the whole volume, the package store.
fn writable_path(view: View, relative: &str) -> Result<&str, u64> {
    if relative.is_empty() || (matches!(view, View::Whole { .. }) && protected(relative)) {
        return Err(TASK_DENIED);
    }
    Ok(relative)
}

fn split_parent(view: View, relative: &str) -> Result<(&str, &str), u64> {
    let relative = writable_path(view, relative)?;
    Ok(relative.rsplit_once('/').unwrap_or(("", relative)))
}

fn packet_path(packet: &[u8]) -> Result<Path<'_>, u64> {
    let name = core::str::from_utf8(packet).map_err(|_| TASK_INVALID_FILE_NAME)?;
    Path::parse(name).map_err(status)
}

fn create(gate: &mut Gate<'_>, view: View, path: Path<'_>, kind: u64) -> Result<u64, u64> {
    let kind = match kind {
        TASK_VFS_CREATE_FILE => Kind::File,
        TASK_VFS_CREATE_DIRECTORY => Kind::Directory,
        _ => return Err(TASK_BAD_ARGUMENT),
    };
    let (parent, name) = split_parent(view, path.relative_to(DATA).ok_or(TASK_VFS_READ_ONLY)?)?;
    with_data(gate, |_, volume| {
        let parent = resolve(volume, view, parent)?;
        may_change(volume, view, parent.id)?;
        let owner = view_namespace(view).map_or(v2::SYSTEM_OWNER, |namespace| namespace.owner);
        volume
            .create_owned(parent.id, name, kind, owner)
            .map(|_| 0)
            .map_err(data_status)
    })
}

fn rename(gate: &mut Gate<'_>, view: View, source: Path<'_>, target: Path<'_>) -> Result<u64, u64> {
    let (source, target) = match (source.relative_to(DATA), target.relative_to(DATA)) {
        (Some(source), Some(target)) => (source, target),
        (None, None) => return Err(TASK_VFS_READ_ONLY),
        _ => return Err(TASK_VFS_CROSS_MOUNT),
    };
    let (source_parent, _) = split_parent(view, source)?;
    let (parent, name) = split_parent(view, target)?;
    let same_directory = matches!(
        view,
        View::Whole {
            can_write: false,
            metadata: true
        }
    );
    if same_directory && source_parent != parent {
        return Err(TASK_DENIED);
    }
    with_data(gate, |_, volume| {
        let source = resolve(volume, view, source)?;
        let parent = resolve(volume, view, parent)?;
        may_change(volume, view, source.id)?;
        may_change(volume, view, parent.id)?;
        volume
            .rename(source.id, parent.id, name)
            .map(|()| 0)
            .map_err(data_status)
    })
}

fn cleanup_step(gate: &mut Gate<'_>, path: Path<'_>, owner: u64) -> Result<u64, u64> {
    let relative = path.relative_to(DATA).ok_or(TASK_DENIED)?;
    if owner < 1000 {
        return Err(TASK_DENIED);
    }
    with_data(gate, |gate, volume| {
        let DataVolume::V2(v) = volume else {
            return Err(TASK_DENIED);
        };
        let result = if relative == "manager" {
            v.release_empty_owner(owner).map(|()| 0)
        } else {
            let name = relative
                .strip_prefix("tenants/")
                .filter(|s| !s.contains('/'))
                .ok_or(TASK_DENIED)?;
            v.reclaim_tenant(name, owner, |id| gate.keeps_data_node(id))
        };
        result.map_err(|e| data_status(data_volume::error(e)))
    })
}

fn remove(gate: &mut Gate<'_>, view: View, path: Path<'_>) -> Result<u64, u64> {
    let relative = path.relative_to(DATA).ok_or(TASK_VFS_READ_ONLY)?;
    writable_path(view, relative)?;
    with_data(gate, |gate, volume| {
        let node = resolve(volume, view, relative)?;
        may_change(volume, view, node.id)?;
        if gate.keeps_data_node(node.id) {
            return Err(TASK_BUSY);
        }
        #[cfg(feature = "benchmark")]
        if let DataVolume::V2(v) = volume {
            return v
                .remove_observed(node.id, || {
                    #[cfg(feature = "storage-progress")]
                    if nova_hal::progress::ARM.swap(false, core::sync::atomic::Ordering::SeqCst) {
                        nova_hal::progress::EXPIRE
                            .store(true, core::sync::atomic::Ordering::SeqCst);
                    }
                    nova_hal::metrics::Timer::new(nova_hal::metrics::ORPHAN)
                })
                .map(|()| 0)
                .map_err(|e| data_status(data_volume::error(e)));
        }
        volume.remove(node.id).map(|()| 0).map_err(data_status)
    })
}

fn data_present() -> bool {
    // SAFETY: The VFS gate runs on the BSP with interrupts masked.
    unsafe {
        with_writable_disk(|disk| {
            disk.is_ok_and(|mut disk| matches!(DataVolume::probe(&mut disk), Ok(Some(_))))
        })
    }
}

/// Run `operation` on the open data volume. If the volume went back to an
/// older generation, close the caller's data handles first and have the
/// others closed when the call ends.
fn with_data<T>(
    gate: &mut Gate<'_>,
    operation: impl FnOnce(&mut Gate<'_>, &mut DataVolume<'_, VolumeDisk<'_>>) -> Result<T, u64>,
) -> Result<T, u64> {
    #[cfg(feature = "benchmark")]
    let _storage = nova_hal::metrics::Timer::new(nova_hal::metrics::STORAGE);
    // SAFETY: The BSP exclusively owns this controller for the duration of
    // the task gate. The caller drops the volume before returning to user space.
    unsafe {
        with_data_volume(|volume| {
            if gate.handles.observe_data_generation(volume.generation()) {
                gate.row.revoke_data();
                gate.revoke = true;
            }
            operation(gate, volume)
        })
    }
}

fn status(error: Error) -> u64 {
    match error {
        Error::InvalidPath => TASK_INVALID_FILE_NAME,
        Error::NotFound => TASK_NOT_FOUND,
        Error::NotDirectory => TASK_VFS_NOT_DIRECTORY,
        Error::IsDirectory => TASK_VFS_IS_DIRECTORY,
        Error::Denied => TASK_DENIED,
        Error::ReadOnly => TASK_VFS_READ_ONLY,
        Error::BadHandle => TASK_VFS_BAD_HANDLE,
        Error::HandlesFull => TASK_VFS_HANDLES_FULL,
        Error::BufferTooSmall => TASK_BUFFER_TOO_SMALL,
    }
}

pub(super) fn manager_packet(
    runtime: &mut super::Runtime,
    index: usize,
    address: u64,
) -> Result<[u64; MANAGER_WORDS], u64> {
    let mut bytes = [0u8; MANAGER_WORDS * 8];
    let range = UserRange::new(address, bytes.len()).ok_or(TASK_BAD_ARGUMENT)?;
    user_memory(runtime, index).read(range, &mut bytes)?;
    Ok(core::array::from_fn(|i| {
        u64::from_le_bytes(bytes[i * 8..i * 8 + 8].try_into().unwrap())
    }))
}
