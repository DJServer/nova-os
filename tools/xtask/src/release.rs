use std::{
    fs,
    io::Write,
    path::Path,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use crate::{
    OUTPUT, Result, artifact, checked, hex, image, mtool, qemu, serial_value, verify_task_launch,
};

pub fn build() -> Result<()> {
    let disk = image(None)?;
    verify_disk_members(&disk)?;
    verify_ordinary_boot(&disk)?;
    checked(
        Command::new("python3")
            .arg("tools/pack_release.py")
            .arg(env!("CARGO_PKG_VERSION"))
            .arg(disk)
            .arg(artifact("nova-kernel", None))
            .arg(artifact("nova-user", None)),
    )
}

fn verify_disk_members(disk: &Path) -> Result<()> {
    for (name, package) in [("kernel.elf", "nova-kernel"), ("user.elf", "nova-user")] {
        let extracted = Path::new(OUTPUT).join(format!("release-{name}"));
        mtool(
            "mcopy",
            disk,
            &[
                "-o",
                &format!("::/{name}"),
                extracted.to_str().ok_or("invalid extract path")?,
            ],
        )?;
        let actual = fs::read(&extracted)?;
        fs::remove_file(extracted)?;
        if actual != fs::read(artifact(package, None))? {
            return Err(format!("disk member {name} does not match the build output").into());
        }
    }
    Ok(())
}

fn verify_ordinary_boot(disk: &Path) -> Result<()> {
    let serial_log = Path::new(OUTPUT).join("release.serial");
    let monitor_log = Path::new(OUTPUT).join("release.monitor");
    fs::File::create(&serial_log)?;
    let mut guest = qemu(disk, 128)?
        .args([
            "-serial",
            &format!("file:{}", serial_log.display()),
            "-monitor",
            "stdio",
        ])
        .stdin(Stdio::piped())
        .stdout(fs::File::create(&monitor_log)?)
        .spawn()?;
    let result = finish_boot(&mut guest, &serial_log);
    if guest.try_wait()?.is_none() {
        guest.kill()?;
        guest.wait()?;
    }
    let serial = result?;
    let monitor = fs::read_to_string(monitor_log)?;
    let kernel_root = bootstrap_root(&serial)?;
    verify_demo(&serial, kernel_root)?;
    let flags = u64::from_str_radix(monitor_register(&monitor, "RFL")?, 16)?;
    let root = u64::from_str_radix(monitor_register(&monitor, "CR3")?, 16)?;
    if monitor_register(&monitor, "CPL")? != "0"
        || monitor_register(&monitor, "HLT")? != "1"
        || flags & (1 << 9) != 0
        || root != kernel_root
    {
        return Err("ordinary guest did not halt under its bootstrap root with IF clear".into());
    }
    println!("Acceptance: four tasks retired, replies 42 and 118, CPL=0 HLT=1 IF=0");
    Ok(())
}

pub(super) fn bootstrap_root(serial: &str) -> Result<u64> {
    hex(serial_value(serial, "Paging: private CR3 ")?
        .strip_suffix(" active")
        .ok_or("inactive bootstrap root")?)
}

pub(super) fn verify_demo(serial: &str, kernel_root: u64) -> Result<()> {
    if serial.contains("FAULT:") || serial.contains("PANIC:") {
        return Err("task demo reported a fault or panic".into());
    }
    let tasks = [
        verify_task_launch(serial, 1)?,
        verify_task_launch(serial, 2)?,
        verify_task_launch(serial, 3)?,
        verify_task_launch(serial, 4)?,
    ];
    for (index, task) in tasks.iter().enumerate() {
        let id = index + 1;
        let marker = 0x4e4f5641 + index;
        if task.root == kernel_root
            || tasks[..index].iter().any(|earlier| !task.disjoint(earlier))
            || serial_value(serial, &format!("Task {id} exit: "))?
                != format!(
                    "CPL=3 CR3=0x{:x} marker=0x{marker:x} rsp0=verified",
                    task.root
                )
            || serial_value(serial, &format!("Task {id} reclaim: "))?
                != format!(
                    "retired=0x{:x} active=0x{kernel_root:x} frames=6",
                    task.root
                )
        {
            return Err(format!("unexpected exit or private frames for task {id}").into());
        }
    }
    for (client, mailbox, value) in [(1, 1, 42), (3, 3, 118)] {
        let direct = format!("IPC: task={client} op=3 status=0 value=0x{value:x}");
        let wake = format!("IPC wake: task={client} mailbox={mailbox} status=0 value=0x{value:x}");
        if !serial.lines().any(|line| line == direct || line == wake) {
            return Err(format!("missing demo reply {value} for client {client}").into());
        }
    }
    Ok(())
}

fn finish_boot(guest: &mut Child, serial: &Path) -> Result<String> {
    let started = Instant::now();
    let trace = loop {
        let trace = String::from_utf8_lossy(&fs::read(serial)?).into_owned();
        if trace.contains("FAULT:") || trace.contains("PANIC:") {
            return Err(format!(
                "ordinary guest reported a fault or panic. See {}",
                serial.display()
            )
            .into());
        }
        let retired = trace.lines().filter(|line| {
            line.starts_with("Task ")
                && line.contains(" reclaim: retired=")
                && line.ends_with(" frames=6")
        });
        if retired.count() == 4 {
            break trace;
        }
        if guest.try_wait()?.is_some() || started.elapsed() >= Duration::from_secs(60) {
            return Err(format!(
                "ordinary guest did not retire four tasks. See {}",
                serial.display()
            )
            .into());
        }
        thread::sleep(Duration::from_millis(50));
    };
    thread::sleep(Duration::from_millis(50));
    guest
        .stdin
        .take()
        .ok_or("missing QEMU monitor input")?
        .write_all(b"info registers\nquit\n")?;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(status) = guest.try_wait()? {
            return if status.success() {
                Ok(trace)
            } else {
                Err(format!("QEMU monitor exited with {status}").into())
            };
        }
        if Instant::now() >= deadline {
            return Err("QEMU monitor did not exit after quit".into());
        }
        thread::sleep(Duration::from_millis(50));
    }
}

fn monitor_register<'a>(log: &'a str, name: &str) -> Result<&'a str> {
    log.split_ascii_whitespace()
        .filter_map(|word| word.split_once('='))
        .find_map(|(register, value)| (register == name).then_some(value))
        .ok_or_else(|| format!("QEMU monitor did not report {name}").into())
}
