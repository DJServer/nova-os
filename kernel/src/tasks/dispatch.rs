//! BSP task-control gate and result delivery.
use super::*;

#[unsafe(no_mangle)]
extern "C" fn nova_task_control_handler(context: &mut x86::UserContext) {
    assert!(context.is_user());
    let (index, root) = current_task((context as *mut x86::UserContext).addr() as u64);
    let operation = context.operation();
    // A call that may reach the data volume's device is admitted for the
    // period first, and charged after it is served (ADR 0130).
    #[cfg(feature = "serial-console")]
    let io = if diskio::gated(operation) {
        match diskio::admit(context, index) {
            Ok(domain) => Some((domain, crate::storage::device_sectors())),
            Err(()) => return,
        }
    } else {
        None
    };
    let result = match operation {
        nova_abi::user::TASK_HEAP_GROW | nova_abi::user::TASK_HEAP_SHRINK => Some(
            change_user_heap(index, root, operation, context.first_argument()),
        ),
        #[cfg(feature = "benchmark")]
        92 => Some(profile(index, context.first_argument())),
        #[cfg(feature = "period-probe")]
        93 => Some(domains::periods::observe(
            index,
            context.first_argument(),
            context.arguments().1,
            context.value(),
        )),
        nova_abi::user::TASK_SECURE_RANDOM => {
            Some(x86::secure_random().ok_or(nova_abi::user::TASK_PLATFORM_UNAVAILABLE))
        }
        nova_abi::user::TASK_CLOCK => Some(
            crate::cputime::clock_nanoseconds().ok_or(nova_abi::user::TASK_PLATFORM_UNAVAILABLE),
        ),
        nova_abi::user::TASK_UNIX_TIME => {
            // SAFETY: The BSP owns the RTC selector within this interrupt gate.
            Some(
                unsafe { nova_hal::rtc::unix_seconds() }
                    .ok_or(nova_abi::user::TASK_PLATFORM_UNAVAILABLE),
            )
        }
        #[cfg(feature = "serial-console")]
        nova_abi::user::TASK_READ_FILE
        | nova_abi::user::TASK_READ_FILE_AT
        | nova_abi::user::TASK_WRITE_FILE
        | nova_abi::user::TASK_WRITE_FILE_AT
        | nova_abi::user::TASK_REMOVE_FILE
        | nova_abi::user::TASK_RENAME_FILE => {
            let (packet, name_length) = context.arguments();
            Some(children::transfer_file(
                index,
                root,
                operation,
                packet,
                name_length,
                context.value(),
                context.fourth_argument(),
            ))
        }
        #[cfg(feature = "serial-console")]
        nova_abi::user::TASK_UDP_EXCHANGE | nova_abi::user::TASK_TCP_EXCHANGE => {
            let (packet, length) = context.arguments();
            Some(children::network_exchange(
                operation,
                index,
                root,
                packet,
                length,
                context.value(),
            ))
        }
        #[cfg(feature = "serial-console")]
        nova_abi::user::TASK_TCP_OPEN
        | nova_abi::user::TASK_TCP_CLOSE
        | nova_abi::user::TASK_TCP_FINISH
        | nova_abi::user::TASK_TCP_READ
        | nova_abi::user::TASK_TCP_WRITE => {
            let (packet, length) = context.arguments();
            Some(children::tcp_stream(
                operation,
                index,
                root,
                packet,
                length,
                context.value(),
            ))
        }
        #[cfg(feature = "serial-console")]
        nova_abi::user::TASK_STAGE_PACKAGE => {
            let (packet, length) = context.arguments();
            Some(children::stage_package(
                index,
                root,
                packet,
                length,
                context.value(),
            ))
        }
        #[cfg(feature = "serial-console")]
        nova_abi::user::TASK_CONSOLE_WRITE => {
            let (address, length) = context.arguments();
            match console_write(index, root, address, length) {
                Err(children::RETRY) => {
                    retry_later(context, index);
                    return;
                }
                result => Some(result),
            }
        }
        #[cfg(feature = "serial-console")]
        nova_abi::user::TASK_CONSOLE_POLL => Some(poll_console(index)),
        #[cfg(feature = "serial-console")]
        nova_abi::user::TASK_READ_INPUT => {
            let (address, capacity) = context.arguments();
            match children::read_input(index, root, address, capacity) {
                Err(children::RETRY) => {
                    retry_later(context, index);
                    return;
                }
                result => Some(result),
            }
        }
        #[cfg(feature = "serial-console")]
        nova_abi::user::TASK_LIST_FILES => Some(children::list_files(
            index,
            root,
            context.first_argument(),
            context.value(),
        )),
        #[cfg(feature = "serial-console")]
        nova_abi::user::TASK_TERMINAL_HISTORY => {
            let (packet, length) = context.arguments();
            Some(vfs::terminal_history(
                index,
                root,
                packet,
                length,
                context.value(),
            ))
        }
        #[cfg(feature = "serial-console")]
        nova_abi::user::TASK_DESKTOP_THEME => {
            let (action, value) = context.arguments();
            Some(vfs::desktop_theme(index, root, action, value))
        }
        #[cfg(feature = "serial-console")]
        nova_abi::user::TASK_VFS_OPEN
        | nova_abi::user::TASK_VFS_READ
        | nova_abi::user::TASK_VFS_NEXT
        | nova_abi::user::TASK_VFS_CLOSE
        | nova_abi::user::TASK_VFS_CREATE
        | nova_abi::user::TASK_VFS_WRITE
        | nova_abi::user::TASK_VFS_SEEK
        | nova_abi::user::TASK_VFS_RENAME
        | nova_abi::user::TASK_VFS_REMOVE => {
            let (packet, length) = context.arguments();
            Some(vfs::control(
                index,
                root,
                operation,
                packet,
                length,
                context.value(),
            ))
        }
        _ => None,
    };
    #[cfg(feature = "serial-console")]
    if let Some((domain, before)) = io {
        diskio::charge(
            domain,
            before,
            #[cfg(feature = "period-probe")]
            if operation == nova_abi::user::TASK_VFS_WRITE {
                result.and_then(Result::ok).unwrap_or(0)
            } else {
                0
            },
        );
        if crate::storage::take_exhausted() && result.is_some_and(|r| r.is_err()) {
            context.set_status(nova_abi::user::TASK_BUSY);
            context.set_value(0);
            return;
        }
    }
    if let Some(result) = result {
        match result {
            Ok(value) => {
                context.set_status(nova_abi::user::TASK_OK);
                context.set_value(value);
            }
            Err(status) => {
                context.set_status(status);
                context.set_value(0);
            }
        }
        return;
    }
    #[cfg(feature = "serial-console")]
    {
        let program = with_runtime(|runtime| runtime.program);
        let operation = context.operation();
        if domains::control(context, index, root) || mailboxes::control(context, index, root) {
            return;
        }
        if matches!(
            program,
            Program::Init
                | Program::Buffers
                | Program::Desktop
                | Program::Domains
                | Program::Tenants
                | Program::Cpu
                | Program::Namespaces
                | Program::Disk
                | Program::Io
                | Program::Manager
        ) && operation == nova_abi::user::TASK_YIELD
        {
            children::yield_task(context, index);
            return;
        }
        if operation == nova_abi::user::TASK_DISPLAY_ATTACH {
            // SAFETY: The BSP is in a user interrupt gate with interrupts masked.
            let mut serial = unsafe { Serial::use_initialized() };
            let (status, value, detail) = match display::attach(&mut serial, index, root) {
                Ok((address, description)) => (nova_abi::user::TASK_OK, address, description),
                Err(status) => (status, 0, 0),
            };
            context.set_status(status);
            context.set_value(value);
            context.set_auxiliary_value(detail);
            return;
        }
        if operation == nova_abi::user::TASK_INPUT_READ {
            let (status, value) = match display::read_input(index) {
                Ok(event) => (nova_abi::user::TASK_OK, event),
                Err(status) => (status, 0),
            };
            context.set_status(status);
            context.set_value(value);
            return;
        }
        if operation == nova_abi::user::TASK_BUFFER_QUERY {
            let reply = buffers::query(index, context.first_argument());
            let (status, value, detail) = match reply {
                Ok((address, detail)) => (nova_abi::user::TASK_OK, address, detail),
                Err(status) => (status, 0, 0),
            };
            context.set_status(status);
            context.set_value(value);
            context.set_auxiliary_value(detail);
            return;
        }
        // ADR 0157: exercise the global table without granting child management.
        // The real buffer path still checks BUFFERS and bills this caller.
        #[cfg(feature = "task-scale")]
        if program == Program::Tenants
            && index != 0
            && operation == nova_abi::user::TASK_BUFFER_CREATE
        {
            // SAFETY: The BSP handles this trap with interrupts masked and owns serial output.
            let mut serial = unsafe { Serial::use_initialized() };
            let (status, value) =
                match buffers::control(&mut serial, index, root, operation, context) {
                    Ok(address) => (nova_abi::user::TASK_OK, address),
                    Err(status) => (status, 0),
                };
            context.set_status(status);
            context.set_value(value);
            return;
        }
        // A program's first task and the desktop's Terminal hold this
        // authority (docs/adr/kernel-session-parents.md).
        if with_runtime(|runtime| {
            runtime
                .authority(index)
                .contains(authority::Authority::CHILDREN)
        }) {
            children::control(context, root, index);
            return;
        }
    }
    context.set_status(nova_abi::user::TASK_DENIED);
    context.set_value(0);
}
