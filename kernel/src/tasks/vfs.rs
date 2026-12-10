use super::{
    Program, TASK_COUNT,
    children::{Access, check_file_access, desktop_vfs_access},
    enter_bootstrap_root, switch_tracked_root, with_runtime, with_runtime_mut,
};
use crate::storage::{VolumeDisk, data_status, with_data_volume, with_writable_disk};
use nova_abi::{
    desktop_settings::{self, Theme},
    storage::{data::Kind, data_volume::DataVolume, v2, vfs_packages::SYSTEM},
    user::*,
    vfs::{self, DATA, Error, Handles, MAX_NAME, MAX_PATH, MAX_READ, MAX_WRITE, Path},
};

type TaskHandles = Handles<'static, TASK_COUNT>;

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
        with_data(&mut runtime.vfs, |_, volume| match theme {
            Some(theme) => desktop_settings::save(volume, theme)
                .map(|()| 0)
                .map_err(data_status),
            None => desktop_settings::load(volume)
                .map(|theme| theme as u64)
                .map_err(data_status),
        })
    });
    switch_tracked_root(caller_root);
    result
}

pub(super) fn control(
    owner: usize,
    caller_root: u64,
    operation: u64,
    packet: u64,
    length: u64,
    value: u64,
) -> Result<u64, u64> {
    // File handles exist only for fixed task slots (ADR 0103).
    if owner >= TASK_COUNT {
        return Err(TASK_DENIED);
    }
    let (boot, desktop_metadata) = with_runtime(|runtime| {
        let desktop = desktop_vfs_access(runtime, owner);
        if runtime.program != Program::Shell && desktop.is_none() {
            return Err(TASK_DENIED);
        }
        let boot = runtime
            .programs
            .ramfs
            .map(|ramfs| ramfs.mount())
            .ok_or(TASK_NOT_FOUND)?;
        Ok((boot, desktop == Some(Access::DesktopFiles)))
    })?;
    match operation {
        TASK_VFS_CLOSE => {
            return with_runtime_mut(|runtime| runtime.vfs.close(owner, value))
                .map(|()| 0)
                .map_err(status);
        }
        TASK_VFS_SEEK => {
            return with_runtime_mut(|runtime| seek(&mut runtime.vfs, owner, value, packet));
        }
        _ => {}
    }
    let can_write = check_file_access(owner, true).is_ok();
    if matches!(
        operation,
        TASK_VFS_CREATE | TASK_VFS_WRITE | TASK_VFS_RENAME | TASK_VFS_REMOVE
    ) && !(can_write
        || (desktop_metadata && matches!(operation, TASK_VFS_CREATE | TASK_VFS_RENAME)))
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
    let offset = stack_offset(packet, byte_count).ok_or(TASK_BAD_ARGUMENT)?;
    enter_bootstrap_root();
    let result = with_runtime_mut(|runtime| {
        let task = runtime
            .tasks
            .space_mut(owner)
            .expect("VFS caller must be live");
        let handles = &mut runtime.vfs;
        task.with_stack(&mut runtime.programs.window, |page| {
            let mut buffer = [0; MAX_WRITE];
            let buffer = &mut buffer[..byte_count];
            if input {
                page.read_bytes(offset, buffer)
                    .map_err(|_| TASK_BAD_ARGUMENT)?;
            }
            if path_input {
                let (first, second) = buffer.split_at(length as usize);
                let path = packet_path(first)?;
                return match operation {
                    TASK_VFS_OPEN if path.is_root() => handles
                        .open_root(owner, data_present(), value)
                        .map_err(status),
                    TASK_VFS_OPEN => {
                        if let Some(relative) = path.relative_to(DATA) {
                            if value & vfs::WRITE != 0 && (!can_write || protected(relative)) {
                                return Err(TASK_DENIED);
                            }
                            let node = with_data(handles, |_, volume| {
                                volume.lookup(components(relative)).map_err(data_status)
                            })?;
                            handles.open_data(owner, node, value).map_err(status)
                        } else {
                            handles.open(owner, boot, path, value).map_err(status)
                        }
                    }
                    TASK_VFS_RENAME => {
                        rename(handles, path, packet_path(second)?, desktop_metadata)
                    }
                    TASK_VFS_CREATE => create(handles, path, value),
                    TASK_VFS_REMOVE => remove(handles, path),
                    _ => unreachable!("dispatched VFS path"),
                };
            }
            let count = transfer(handles, owner, value, operation, buffer)?;
            if !input {
                page.write_bytes(offset, &buffer[..count])
                    .expect("stack packet validated before advancing the cursor");
            }
            Ok(count as u64)
        })
    });
    switch_tracked_root(caller_root);
    result
}

fn transfer(
    handles: &mut TaskHandles,
    owner: usize,
    id: u64,
    operation: u64,
    output: &mut [u8],
) -> Result<usize, u64> {
    if handles.data(owner, id).map_err(status)?.is_none() {
        return match operation {
            TASK_VFS_READ => handles.read(owner, id, output).map_err(status),
            TASK_VFS_NEXT => handles.next(owner, id, output).map_err(status),
            TASK_VFS_WRITE => Err(TASK_VFS_READ_ONLY),
            _ => unreachable!("dispatched VFS transfer"),
        };
    }
    with_data(handles, |handles, volume| {
        let handle = handles
            .data(owner, id)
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

fn seek(handles: &mut TaskHandles, owner: usize, id: u64, offset: u64) -> Result<u64, u64> {
    let handle = handles
        .data(owner, id)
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

fn writable_path(relative: &str) -> Result<&str, u64> {
    if relative.is_empty() || protected(relative) {
        return Err(TASK_DENIED);
    }
    Ok(relative)
}

fn split_parent(relative: &str) -> Result<(&str, &str), u64> {
    let relative = writable_path(relative)?;
    Ok(relative.rsplit_once('/').unwrap_or(("", relative)))
}

fn packet_path(packet: &[u8]) -> Result<Path<'_>, u64> {
    let name = core::str::from_utf8(packet).map_err(|_| TASK_INVALID_FILE_NAME)?;
    Path::parse(name).map_err(status)
}

fn create(handles: &mut TaskHandles, path: Path<'_>, kind: u64) -> Result<u64, u64> {
    let kind = match kind {
        TASK_VFS_CREATE_FILE => Kind::File,
        TASK_VFS_CREATE_DIRECTORY => Kind::Directory,
        _ => return Err(TASK_BAD_ARGUMENT),
    };
    let (parent, name) = split_parent(path.relative_to(DATA).ok_or(TASK_VFS_READ_ONLY)?)?;
    with_data(handles, |_, volume| {
        let parent = volume.lookup(components(parent)).map_err(data_status)?;
        volume
            .create(parent.id, name, kind)
            .map(|_| 0)
            .map_err(data_status)
    })
}

fn rename(
    handles: &mut TaskHandles,
    source: Path<'_>,
    target: Path<'_>,
    same_directory: bool,
) -> Result<u64, u64> {
    let (source, target) = match (source.relative_to(DATA), target.relative_to(DATA)) {
        (Some(source), Some(target)) => (source, target),
        (None, None) => return Err(TASK_VFS_READ_ONLY),
        _ => return Err(TASK_VFS_CROSS_MOUNT),
    };
    let (source_parent, _) = split_parent(source)?;
    let (parent, name) = split_parent(target)?;
    if same_directory && source_parent != parent {
        return Err(TASK_DENIED);
    }
    with_data(handles, |_, volume| {
        let source = volume.lookup(components(source)).map_err(data_status)?;
        let parent = volume.lookup(components(parent)).map_err(data_status)?;
        volume
            .rename(source.id, parent.id, name)
            .map(|()| 0)
            .map_err(data_status)
    })
}

fn remove(handles: &mut TaskHandles, path: Path<'_>) -> Result<u64, u64> {
    let relative = path.relative_to(DATA).ok_or(TASK_VFS_READ_ONLY)?;
    writable_path(relative)?;
    with_data(handles, |handles, volume| {
        let node = volume.lookup(components(relative)).map_err(data_status)?;
        if handles.keeps_data_node(node.id) {
            return Err(TASK_BUSY);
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

fn with_data<T>(
    handles: &mut TaskHandles,
    operation: impl FnOnce(&mut TaskHandles, &mut DataVolume<'_, VolumeDisk<'_>>) -> Result<T, u64>,
) -> Result<T, u64> {
    // SAFETY: The BSP exclusively owns this controller for the duration of
    // the task gate. The caller drops the volume before returning to user space.
    unsafe {
        with_data_volume(|volume| {
            handles.observe_data_generation(volume.generation());
            operation(handles, volume)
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
