use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Child, Stdio},
    thread,
    time::{Duration, Instant},
};

use crate::{Result, qemu, release, serial_value, verify_reclaimed};

const PROMPT: &str = "nova> ";

pub fn test(disk: &Path, faulty: &Path) -> Result<()> {
    test_run(disk)?;
    test_fault(faulty)?;
    let mut guest = Guest::start(disk, "halt")?;
    guest.prompt(1)?;
    guest.send(b"halt\r")?;
    let trace = guest.exit(59)?;
    if !trace.contains("nova> halt\r\nHalting NovaOS.\r\n") || task_demo_started(&trace) {
        return Err("halt did not stop at the boot console".into());
    }
    Ok(())
}

fn test_run(disk: &Path) -> Result<()> {
    let mut guest = Guest::start(disk, "run")?;
    let boot = guest.prompt(1)?;
    let (entries, bytes) = serial_value(&boot, "Memory map: ")?
        .split_once(" entries, ")
        .ok_or("missing boot memory count")?;
    let bytes = bytes
        .strip_suffix(" usable bytes")
        .ok_or("missing boot memory size")?;
    let memory = format!("Usable physical memory: {bytes} bytes in {entries} map entries");
    let version = format!("Version: NovaOS {} x86_64", env!("CARGO_PKG_VERSION"));
    let mut oversized = [b' '; 66];
    oversized[..3].copy_from_slice(b"run");
    oversized[65] = b'\n';
    let commands: &[(&[u8], &str)] = &[
        (b"help\r\n", "run      Start the task demo"),
        (b"versionz\x7f\r\n", &version),
        (b"memoz\x08ry\n", &memory),
        (b"no-such-command\n", "Unknown command."),
        (&oversized, "Command is too long."),
        (b"r\x1bun\n", "Invalid console input."),
        (b"\r\n", "\r\n"),
    ];
    for (index, &(input, expected)) in commands.iter().enumerate() {
        let prompts = index + 1;
        let response = guest.command(input, prompts)?;
        if !response.contains(expected) || task_demo_started(&response) {
            return Err(format!(
                "unexpected response for console command {}. See {}",
                index + 1,
                guest.log.display()
            )
            .into());
        }
    }
    let root = release::bootstrap_root(&boot)?;
    let mut prompts = commands.len() + 1;
    for reused in [0, 24] {
        let demo = guest.command(b"run\r", prompts)?;
        prompts += 1;
        verify_return(&demo, reused, "Task demo completed.")?;
        release::verify_demo(&demo, root)?;
        let response = guest.command(b"memory\n", prompts)?;
        prompts += 1;
        if !response.contains(&memory) {
            return Err("console lost the boot memory summary after run".into());
        }
    }
    guest.send(b"halt\r")?;
    let trace = guest.exit(59)?;
    if trace.matches("Paging: private CR3 ").count() != 1
        || trace.matches("NovaOS boot console.").count() != 1
        || !trace.ends_with("Halting NovaOS.\r\n")
    {
        return Err("expected two demo runs and halt in the same boot".into());
    }
    Ok(())
}

fn test_fault(disk: &Path) -> Result<()> {
    let mut guest = Guest::start(disk, "recover")?;
    let root = release::bootstrap_root(&guest.prompt(1)?)?;
    for (index, reused) in [0, 24].into_iter().enumerate() {
        let demo = guest.command(b"run\r", index + 1)?;
        verify_return(&demo, reused, "Task demo finished with errors.")?;
        if demo
            .matches("User FAULT: CPL=3 vector=14 error=0x5 ")
            .count()
            != 2
            || demo.contains("PANIC:")
        {
            return Err("expected both faulting clients to retire before console return".into());
        }
        for id in 1..=4 {
            verify_reclaimed(&demo, id, root, None)?;
        }
    }
    guest.send(b"halt\r")?;
    guest.exit(59)?;
    Ok(())
}

fn verify_return(demo: &str, reused: usize, status: &str) -> Result<()> {
    if !demo.starts_with("run\r\nStarting task demo.\r\n")
        || !demo
            .lines()
            .any(|line| line == format!("Demo frames: {reused} reused"))
        || !demo.ends_with(&format!("{status}\r\n"))
    {
        return Err(
            format!("expected console return after demo with {reused} recycled frames").into(),
        );
    }
    Ok(())
}

fn task_demo_started(trace: &str) -> bool {
    trace
        .lines()
        .any(|line| line.starts_with("Task ") || line.starts_with("Scheduler:"))
}

struct Guest {
    child: Child,
    log: PathBuf,
    deadline: Instant,
}

impl Guest {
    fn start(disk: &Path, case: &str) -> Result<Self> {
        let log = disk.with_extension(format!("{case}.serial"));
        fs::File::create(&log)?;
        let child = qemu(disk, 128)?
            .args([
                "-chardev",
                &format!("stdio,id=console,signal=off,logfile={}", log.display()),
            ])
            .args([
                "-serial",
                "chardev:console",
                "-device",
                "isa-debug-exit,iobase=0xf4,iosize=0x04",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()?;
        Ok(Self {
            child,
            log,
            deadline: Instant::now() + Duration::from_secs(60),
        })
    }

    fn trace(&self) -> Result<String> {
        Ok(String::from_utf8_lossy(&fs::read(&self.log)?).into_owned())
    }

    fn send(&mut self, bytes: &[u8]) -> Result<()> {
        self.child
            .stdin
            .as_mut()
            .ok_or("missing serial input")?
            .write_all(bytes)?;
        Ok(())
    }

    fn command(&mut self, bytes: &[u8], prompts: usize) -> Result<String> {
        self.send(bytes)?;
        let trace = self.prompt(prompts + 1)?;
        if trace.matches(PROMPT).count() != prompts + 1 {
            return Err(format!(
                "unexpected extra console prompt. See {}",
                self.log.display()
            )
            .into());
        }
        Ok(trace
            .split(PROMPT)
            .nth(prompts)
            .ok_or("missing console response")?
            .to_owned())
    }

    fn prompt(&mut self, count: usize) -> Result<String> {
        loop {
            let trace = self.trace()?;
            if trace.matches(PROMPT).count() >= count {
                return Ok(trace);
            }
            if self.child.try_wait()?.is_some() || Instant::now() >= self.deadline {
                return Err(format!(
                    "console did not reach prompt {count}. See {}",
                    self.log.display()
                )
                .into());
            }
            thread::sleep(Duration::from_millis(25));
        }
    }

    fn exit(&mut self, expected: i32) -> Result<String> {
        loop {
            if let Some(status) = self.child.try_wait()? {
                let trace = self.trace()?;
                println!("{trace}\nQEMU {status}");
                if status.code() == Some(expected) {
                    return Ok(trace);
                }
                return Err(format!(
                    "console expected QEMU exit {expected}. See {}",
                    self.log.display()
                )
                .into());
            }
            if Instant::now() >= self.deadline {
                return Err(
                    format!("console guest did not exit. See {}", self.log.display()).into(),
                );
            }
            thread::sleep(Duration::from_millis(25));
        }
    }
}

impl Drop for Guest {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}
