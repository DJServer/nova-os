use core::{fmt::Write, mem};

use nova_abi::user::{
    EXECUTABLE_HELLO, STACK_TOP, TASK_BUSY, TASK_EXITED, TASK_FAULTED, TASK_INVALID_OPERATION,
    TASK_NO_MEMORY, TASK_NOT_FOUND, TASK_OK, TASK_SPAWN, TASK_WAIT,
};
use nova_hal::{Serial, x86};

use super::{
    TASK_OWNED_FRAMES, enter_bootstrap_root, report_task, switch_user_frame, with_runtime,
    with_runtime_mut,
};

const PARENT_SLOT: usize = 0;
pub(super) const CHILD_SLOT: usize = 1;

pub(super) struct Child {
    next_id: u64,
    state: State,
}

enum State {
    Empty,
    Running {
        id: u64,
        waiter: Option<x86::UserContext>,
    },
    Finished {
        id: u64,
        outcome: u64,
    },
}

impl Child {
    pub(super) const fn new() -> Self {
        Self {
            next_id: 2,
            state: State::Empty,
        }
    }
}

pub(super) fn control(context: &mut x86::UserContext, caller_root: u64) {
    // SAFETY: The sole CPU is in a user interrupt gate with interrupts masked.
    let mut serial = unsafe { Serial::use_initialized() };
    let argument = context.first_argument();
    let reply = match context.operation() {
        TASK_SPAWN => spawn(&mut serial, caller_root, argument),
        TASK_WAIT => match wait(&mut serial, context, argument) {
            Ok(Wait::Ready(outcome)) => Ok(outcome),
            Ok(Wait::Switch(root, next)) => {
                switch_user_frame(context, root, next);
                return;
            }
            Err(status) => Err(status),
        },
        _ => Err(TASK_INVALID_OPERATION),
    };
    match reply {
        Ok(value) => set_reply(context, TASK_OK, value),
        Err(status) => set_reply(context, status, 0),
    }
}

fn set_reply(context: &mut x86::UserContext, status: u64, value: u64) {
    context.set_status(status);
    context.set_value(value);
}

fn spawn(serial: &mut Serial, caller_root: u64, executable: u64) -> Result<u64, u64> {
    let id = with_runtime(|runtime| {
        if executable != EXECUTABLE_HELLO || runtime.programs.hello.is_none() {
            return Err(TASK_NOT_FOUND);
        }
        if !matches!(runtime.child.state, State::Empty) || runtime.child.next_id == u64::MAX {
            return Err(TASK_BUSY);
        }
        Ok(runtime.child.next_id)
    })?;
    enter_bootstrap_root();
    let result = with_runtime_mut(|runtime| -> Result<usize, u64> {
        let programs = &mut runtime.programs;
        let recycled = programs.allocator.recycled_frames();
        let frames = programs.allocator.allocate_batch().ok_or(TASK_NO_MEMORY)?;
        let reused = recycled - programs.allocator.recycled_frames();
        let task = programs
            .hello
            .as_ref()
            .expect("validated child ELF")
            .rebuild(&mut programs.window, frames)
            .expect("cannot map owned child frames");
        assert!(runtime.tasks[CHILD_SLOT].is_none() && runtime.runnable[CHILD_SLOT].is_none());
        runtime.runnable[CHILD_SLOT] =
            Some(x86::UserContext::initial(task.entry, STACK_TOP, id, 0));
        runtime.tasks[CHILD_SLOT] = Some(task);
        runtime.child.state = State::Running { id, waiter: None };
        runtime.child.next_id += 1;
        runtime.expected_returned_frames += TASK_OWNED_FRAMES - reused;
        Ok(reused)
    });
    // SAFETY: The caller remains live. Both roots map its supervisor trap stack.
    unsafe { x86::switch_root(caller_root) };
    let reused = result?;
    writeln!(
        serial,
        "Task spawn: id={id} executable={executable} reused={reused}"
    )
    .unwrap();
    report_task(serial, CHILD_SLOT);
    Ok(id)
}

enum Wait {
    Ready(u64),
    Switch(u64, x86::UserContext),
}

fn wait(serial: &mut Serial, context: &x86::UserContext, child: u64) -> Result<Wait, u64> {
    let result = with_runtime_mut(|runtime| match &mut runtime.child.state {
        State::Finished { id, outcome } if *id == child => {
            let outcome = *outcome;
            runtime.child.state = State::Empty;
            Ok(Wait::Ready(outcome))
        }
        State::Running { id, waiter } if *id == child => {
            assert!(waiter.is_none() && runtime.runnable[PARENT_SLOT].is_none());
            *waiter = Some(*context);
            let (root, next) = runtime
                .take_runnable(CHILD_SLOT)
                .expect("child must be runnable while the parent is executing");
            Ok(Wait::Switch(root, next))
        }
        _ => Err(TASK_NOT_FOUND),
    })?;
    if matches!(result, Wait::Switch(..)) {
        writeln!(serial, "Task wait: id={child} blocked").unwrap();
    } else {
        writeln!(serial, "Task wait: id={child} collected").unwrap();
    }
    Ok(result)
}

pub(super) fn complete(serial: &mut Serial, clean: bool) {
    let outcome = if clean { TASK_EXITED } else { TASK_FAULTED };
    let id = with_runtime_mut(|runtime| {
        let State::Running { id, waiter } = mem::replace(&mut runtime.child.state, State::Empty)
        else {
            panic!("missing active child");
        };
        if let Some(mut waiter) = waiter {
            assert!(runtime.runnable[PARENT_SLOT].is_none());
            set_reply(&mut waiter, TASK_OK, outcome);
            runtime.runnable[PARENT_SLOT] = Some(waiter);
        } else {
            runtime.child.state = State::Finished { id, outcome };
        }
        id
    });
    let state = if clean { "exited" } else { "faulted" };
    writeln!(serial, "Task child: id={id} {state}").unwrap();
}
