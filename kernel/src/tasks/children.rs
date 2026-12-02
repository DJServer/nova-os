use core::{fmt::Write, mem};

use nova_abi::user::{
    EXECUTABLE_HEALTH, EXECUTABLE_HELLO, EXECUTABLE_WORKER, HEALTH_SERVICE_MODE, STACK_TOP,
    TASK_BUSY, TASK_EXITED, TASK_FAULTED, TASK_INVALID_OPERATION, TASK_NO_MEMORY, TASK_NOT_FOUND,
    TASK_OK, TASK_SPAWN, TASK_WAIT, WORKER_SERVICE_MODE,
};
use nova_hal::{Serial, x86};

use super::{
    Program, TASK_OWNED_FRAMES, enter_bootstrap_root, reclaim, report_task, switch_user_frame,
    with_runtime, with_runtime_mut,
};

pub(super) const PARENT_SLOT: usize = 0;
const CHILD_CAPACITY: usize = 2;
const FIRST_CHILD_SLOT: usize = 1;
const _: () = assert!(FIRST_CHILD_SLOT + CHILD_CAPACITY <= super::TASK_COUNT);

pub(super) struct Children {
    next_id: u64,
    states: [State; CHILD_CAPACITY],
    waiter: Option<Waiter>,
}

enum State {
    Empty,
    Running { id: u64 },
    Finished { id: u64, outcome: u64 },
}

impl State {
    fn id(&self) -> Option<u64> {
        match self {
            Self::Empty => None,
            Self::Running { id } | Self::Finished { id, .. } => Some(*id),
        }
    }
}

struct Waiter {
    child: usize,
    context: x86::UserContext,
}

impl Children {
    pub(super) const fn new() -> Self {
        Self {
            next_id: 2,
            states: [const { State::Empty }; CHILD_CAPACITY],
            waiter: None,
        }
    }
}

pub(super) fn control(context: &mut x86::UserContext, caller_root: u64) {
    // SAFETY: The sole CPU is in a user interrupt gate with interrupts masked.
    let mut serial = unsafe { Serial::use_initialized() };
    let (selection, argument) = context.arguments();
    let reply = match context.operation() {
        TASK_SPAWN => spawn(&mut serial, caller_root, selection, argument),
        TASK_WAIT => match wait(&mut serial, context, selection) {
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

fn spawn(
    serial: &mut Serial,
    caller_root: u64,
    executable: u64,
    argument: u64,
) -> Result<u64, u64> {
    let (id, child, mode) = with_runtime(|runtime| {
        let (limit, mode) = match (runtime.program, executable) {
            (Program::Launcher, EXECUTABLE_HELLO) if runtime.programs.hello.is_some() => (1, None),
            (Program::Init, EXECUTABLE_HEALTH) => (CHILD_CAPACITY, Some(HEALTH_SERVICE_MODE)),
            (Program::Init, EXECUTABLE_WORKER) => (CHILD_CAPACITY, Some(WORKER_SERVICE_MODE)),
            _ => return Err(TASK_NOT_FOUND),
        };
        let id = runtime.children.next_id;
        if id == u64::MAX {
            return Err(TASK_BUSY);
        }
        let child = runtime.children.states[..limit]
            .iter()
            .position(|state| matches!(state, State::Empty))
            .ok_or(TASK_BUSY)?;
        Ok((id, child, mode))
    })?;
    let slot = FIRST_CHILD_SLOT + child;
    enter_bootstrap_root();
    let result = with_runtime_mut(|runtime| -> Result<usize, u64> {
        let programs = &mut runtime.programs;
        let recycled = programs.allocator.recycled_frames();
        let frames = programs.allocator.allocate_batch().ok_or(TASK_NO_MEMORY)?;
        let reused = recycled - programs.allocator.recycled_frames();
        let template = if mode.is_some() {
            &programs.template
        } else {
            programs.hello.as_ref().expect("validated child ELF")
        };
        let task = template
            .rebuild(&mut programs.window, frames)
            .expect("cannot map owned child frames");
        assert!(runtime.tasks[slot].is_none() && runtime.runnable[slot].is_none());
        let context = x86::UserContext::initial(task.entry, STACK_TOP, id, 0);
        runtime.runnable[slot] = Some(match mode {
            Some(mode) => context.with_startup_argument(mode, argument),
            None => context,
        });
        runtime.tasks[slot] = Some(task);
        runtime.children.states[child] = State::Running { id };
        runtime.children.next_id += 1;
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
    report_task(serial, slot);
    Ok(id)
}

enum Wait {
    Ready(u64),
    Switch(u64, x86::UserContext),
}

fn wait(serial: &mut Serial, context: &x86::UserContext, id: u64) -> Result<Wait, u64> {
    let result = with_runtime_mut(|runtime| -> Result<Wait, u64> {
        let child = runtime
            .children
            .states
            .iter()
            .position(|state| state.id() == Some(id))
            .ok_or(TASK_NOT_FOUND)?;
        match runtime.children.states[child] {
            State::Finished { outcome, .. } => {
                runtime.children.states[child] = State::Empty;
                Ok(Wait::Ready(outcome))
            }
            State::Running { .. } => {
                assert!(
                    runtime.children.waiter.is_none() && runtime.runnable[PARENT_SLOT].is_none()
                );
                runtime.children.waiter = Some(Waiter {
                    child,
                    context: *context,
                });
                let (root, next) = runtime
                    .take_runnable(FIRST_CHILD_SLOT + child)
                    .expect("child must be runnable while the parent is executing");
                Ok(Wait::Switch(root, next))
            }
            State::Empty => unreachable!(),
        }
    })?;
    if matches!(result, Wait::Switch(..)) {
        writeln!(serial, "Task wait: id={id} blocked").unwrap();
    } else {
        writeln!(serial, "Task wait: id={id} collected").unwrap();
    }
    Ok(result)
}

pub(super) fn complete(serial: &mut Serial, slot: usize, clean: bool) {
    let outcome = if clean { TASK_EXITED } else { TASK_FAULTED };
    let child = slot - FIRST_CHILD_SLOT;
    let id = with_runtime_mut(|runtime| {
        let state = &mut runtime.children.states[child];
        let State::Running { id } = mem::replace(state, State::Empty) else {
            panic!("missing active child");
        };
        if let Some(Waiter { mut context, .. }) = runtime
            .children
            .waiter
            .take_if(|waiter| waiter.child == child)
        {
            assert!(runtime.runnable[PARENT_SLOT].is_none());
            set_reply(&mut context, TASK_OK, outcome);
            runtime.runnable[PARENT_SLOT] = Some(context);
        } else {
            *state = State::Finished { id, outcome };
        }
        id
    });
    let state = if clean { "exited" } else { "faulted" };
    writeln!(serial, "Task child: id={id} {state}").unwrap();
}

pub(super) fn cancel_all(serial: &mut Serial) {
    for child in 0..CHILD_CAPACITY {
        let state = with_runtime_mut(|runtime| {
            assert!(runtime.children.waiter.is_none());
            mem::replace(&mut runtime.children.states[child], State::Empty)
        });
        if let State::Running { id } = state {
            reclaim(serial, FIRST_CHILD_SLOT + child);
            writeln!(serial, "Task cancel: id={id}").unwrap();
        }
    }
}

pub(super) fn yield_task(context: &mut x86::UserContext, current: usize) {
    set_reply(context, TASK_OK, 0);
    let next = with_runtime_mut(|runtime| {
        let (slot, root, next) = runtime.take_next(current)?;
        let task_id = if slot == PARENT_SLOT {
            1
        } else {
            runtime.children.states[slot - FIRST_CHILD_SLOT]
                .id()
                .expect("runnable child has an identity")
        };
        context.set_value(task_id);
        assert!(runtime.runnable[current].is_none());
        runtime.runnable[current] = Some(*context);
        Some((task_id, root, next))
    });
    if let Some((task_id, root, next)) = next {
        if current == PARENT_SLOT {
            // SAFETY: The sole CPU owns the initialized UART with interrupts masked.
            let mut serial = unsafe { Serial::use_initialized() };
            writeln!(serial, "Task yield: init scheduled id={task_id}").unwrap();
        }
        switch_user_frame(context, root, next);
    }
}
