use nova_abi::{FRAME_SIZE, user};
use std::{
    env,
    error::Error,
    fs,
    io::{BufRead, BufReader, Read},
    ops::Range,
    path::{Path, PathBuf},
    process::{ChildStdout, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

mod console;
mod https;
mod package;
mod ramfs;
mod release;
mod repository;
mod storage;
mod vfs_disk;
mod window_sdk;

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const TARGET: &str = "x86_64-unknown-none";
const OUTPUT: &str = "target/genesis";
const EFI: &str = "boot/vendor/limine/BOOTX64.EFI";
/// Image name for the console image that boots straight into the desktop.
const DESKTOP_BOOT: &str = "serial-console-desktop-boot";
const MIB: u64 = 1024 * 1024;
/// Image name for the fixed-work measurement on physical machines.
const HARDWARE: &str = "fixed-work-hardware";
/// Where its boot partition starts and how long it is, in sectors.
const BOOT_PARTITION: (u32, u32) = (2048, 131_072);

fn read_regular(path: &Path, limit: usize) -> Result<Vec<u8>> {
    if !fs::metadata(path)?.is_file() {
        return Err(format!("expected a regular file at {}", path.display()).into());
    }
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take((limit + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(format!("{} exceeds the limit of {limit} bytes", path.display()).into());
    }
    Ok(bytes)
}

fn checked(command: &mut Command) -> Result<()> {
    let status = command.status()?;
    if !status.success() {
        return Err(format!("{command:?} exited with {status}").into());
    }
    Ok(())
}

/// Variables that make Cargo ignore `[target.x86_64-unknown-none].rustflags`.
/// Those flags select the kernel code model and the software crypto backends
/// that user tasks need while they run without SIMD state (ADR 0064).
const RUSTFLAGS_OVERRIDES: [&str; 3] = [
    "RUSTFLAGS",
    "CARGO_ENCODED_RUSTFLAGS",
    "CARGO_TARGET_X86_64_UNKNOWN_NONE_RUSTFLAGS",
];

fn cargo() -> Command {
    static WARN: std::sync::Once = std::sync::Once::new();
    let mut cmd = Command::new(env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
    cmd.env("CARGO_TARGET_DIR", "target");
    for var in RUSTFLAGS_OVERRIDES {
        if env::var_os(var).is_some() {
            WARN.call_once(|| {
                eprintln!(
                    "Ignoring RUSTFLAGS overrides; .cargo/config.toml selects the target flags"
                )
            });
            cmd.env_remove(var);
        }
    }
    cmd
}

fn build_dir(feature: Option<&str>) -> PathBuf {
    match feature {
        Some(f) => Path::new(OUTPUT).join("build").join(f),
        None => PathBuf::from("target"),
    }
}

fn freestanding(action: &str, package: &str, feature: Option<&str>) -> Result<()> {
    let mut cmd = cargo();
    cmd.env("CARGO_TARGET_DIR", build_dir(feature));
    cmd.args([
        action,
        "--locked",
        "--release",
        "--target",
        TARGET,
        "-p",
        package,
    ]);
    if let Some(f) = feature {
        cmd.args(["--features", f]);
    }
    if action == "clippy" {
        cmd.args(["--", "-D", "warnings"]);
    }
    checked(&mut cmd)
}

fn artifact(package: &str, feature: Option<&str>) -> PathBuf {
    build_dir(feature)
        .join(TARGET)
        .join("release")
        .join(package)
}

fn mtool(name: &str, img: &Path, args: &[&str]) -> Result<()> {
    checked(
        Command::new(name)
            .env("SOURCE_DATE_EPOCH", "946684800")
            .env("TZ", "UTC")
            .arg("-i")
            .arg(img)
            .args(args),
    )
}

fn image(feature: Option<&str>) -> Result<PathBuf> {
    image_with_apps(feature, &[])
}

fn image_with_apps(feature: Option<&str>, applications: &[PathBuf]) -> Result<PathBuf> {
    let (kernel_feature, user_feature) = match feature {
        Some(
            "user-kernel-read-probe"
            | "user-text-write-probe"
            | "user-data-execute-probe"
            | "user-fpu-probe",
        ) => (Some("user-probe"), feature),
        Some(
            "service-fault-probe"
            | "service-restart-probe"
            | "scheduler-probe"
            | "multi-service-probe",
        ) => (feature, feature),
        Some("ipc-wait-probe" | "ipc-wait-fault-probe" | "ipc-wait-cancel-probe") => {
            (Some("ipc-wait-probe"), feature)
        }
        Some("user-probe") => (feature, Some("sync-ipc-probe")),
        Some("serial-console-fault-probe") => {
            (Some("serial-console-probe"), Some("user-kernel-read-probe"))
        }
        Some(
            "serial-console-invalid-hello-probe"
            | "serial-console-storage-probe"
            | "serial-console-vfs-probe"
            | "serial-console-udp-probe"
            | "serial-console-tcp-probe"
            | "serial-console-tcp-stream-probe"
            | "serial-console-https-probe"
            | "serial-console-repository-probe"
            | "serial-console-domains-probe",
        ) => (Some("serial-console-probe"), None),
        Some("serial-console-desktop-probe") => {
            (Some("serial-console-probe"), Some("desktop-fault-probe"))
        }
        Some("serial-console-launch-fault-probe") => {
            (Some("serial-console-probe"), Some("launch-fault-probe"))
        }
        Some("invalid-user-elf-probe") => (Some("smoke"), None),
        // The regular console image whose loader entry asks for the desktop.
        Some("server") => (Some("serial-console"), None),
        Some(DESKTOP_BOOT) => (Some("serial-console"), None),
        Some(HARDWARE) => (Some("hardware"), Some("fixed-work")),
        Some("cpu-demand") => (Some("period-probe"), feature),
        Some("wait-control" | "wait-queue") => (Some("task-scale"), feature),
        Some("home-wake") => (Some("lock-profile"), feature),
        Some("lock-profile") => (feature, Some("mixed-dispatch")),
        Some("cold-io") => (Some("serial-console-probe"), feature),
        Some("task-scale" | "fixed-work" | "benchmark" | "storage-progress" | "period-probe") => {
            (feature, feature)
        }
        _ => (feature, None),
    };
    freestanding("build", "nova-kernel", kernel_feature)?;
    let user_elf = if feature == Some("invalid-user-elf-probe") {
        let path = Path::new(OUTPUT).join("invalid-user.elf");
        fs::write(&path, b"invalid user ELF")?;
        path
    } else {
        freestanding("build", "nova-user", user_feature)?;
        artifact("nova-user", user_feature)
    };
    let name = feature.unwrap_or("novaos");
    let console = matches!(
        kernel_feature,
        Some(
            "serial-console"
                | "hardware"
                | "benchmark"
                | "storage-progress"
                | "period-probe"
                | "task-scale"
                | "fixed-work"
                | "lock-profile"
                | DESKTOP_BOOT
                | "serial-console-probe"
                | "serial-console-no-rsdp-probe"
                | "serial-console-tlb-timeout-probe"
        )
    );
    let boot_config = if feature == Some(DESKTOP_BOOT) {
        "boot/limine-desktop.conf"
    } else if feature == Some(HARDWARE) {
        "boot/limine-hardware.conf"
    } else if console {
        "boot/limine-console.conf"
    } else {
        "boot/limine.conf"
    };
    let staging = Path::new(OUTPUT).join("staging.img");
    let img = if feature == Some(HARDWARE) {
        partitioned(&staging)?
    } else {
        fs::File::create(&staging)?.set_len(16 * 1024 * 1024)?;
        mtool(
            "mformat",
            &staging,
            &["-N", "0x4e4f5641", "-v", "NOVAOS", "::"],
        )?;
        staging.clone()
    };
    mtool("mmd", &img, &["::/EFI", "::/EFI/BOOT"])?;
    for (src, dst) in [
        (EFI, "::/EFI/BOOT/BOOTX64.EFI"),
        ("boot/vendor/limine/LICENSE", "::/LIMINE.LIC"),
        ("LICENSE", "::/NOVAOS.LIC"),
        (boot_config, "::/limine.conf"),
    ] {
        mtool("mcopy", &img, &[src, dst])?;
    }
    for (src, dst) in [
        (artifact("nova-kernel", kernel_feature), "::/kernel.elf"),
        (user_elf, "::/user.elf"),
    ] {
        mtool(
            "mcopy",
            &img,
            &[src.to_str().ok_or("invalid ELF path")?, dst],
        )?;
    }
    if console {
        let hello = if feature == Some("serial-console-invalid-hello-probe") {
            let path = Path::new(OUTPUT).join("invalid-hello.elf");
            fs::write(&path, b"not an ELF")?;
            path
        } else {
            artifact("nova-hello", user_feature)
        };
        mtool(
            "mcopy",
            &img,
            &[
                hello.to_str().ok_or("invalid hello ELF path")?,
                "::/hello.elf",
            ],
        )?;
        let ramfs = ramfs::image(
            user_feature,
            applications,
            feature == Some("serial-console-probe"),
            feature == Some("server"),
            matches!(
                feature,
                Some(
                    "serial-console-domains-probe"
                        | "period-probe"
                        | "cpu-demand"
                        | "cold-io"
                        | "home-wake"
                        | "wait-control"
                        | "wait-queue"
                        | "task-scale"
                        | "fixed-work"
                        | HARDWARE
                        | "lock-profile"
                        | "benchmark"
                        | "storage-progress"
                )
            ),
        )?;
        mtool(
            "mcopy",
            &img,
            &[
                ramfs.to_str().ok_or("invalid RAM filesystem path")?,
                "::/ramfs.bin",
            ],
        )?;
    }
    let dest = Path::new(OUTPUT).join(format!("{name}.img"));
    fs::rename(staging, &dest)?;
    if matches!(
        name,
        "server"
            | HARDWARE
            | "period-probe"
            | "cpu-demand"
            | "cold-io"
            | "task-scale"
            | "lock-profile"
            | "storage-progress"
            | "serial-console-domains-probe"
            | "serial-console-probe"
            | "novaos"
    ) {
        let hash = repository::sha256(&fs::read(&dest)?)?;
        let hex = hash.iter().map(|b| format!("{b:02x}")).collect::<String>();
        fs::write(
            dest.with_extension("manifest"),
            format!(
                "image={name}.img\nkernel={}\nuser={}\nloader={boot_config}\nsha256={hex}\n",
                kernel_feature.unwrap_or("default"),
                user_feature.unwrap_or("default")
            ),
        )?;
    }
    println!("Image {}", dest.display());
    Ok(dest)
}

/// Create a disk with one FAT32 EFI system partition in an MBR, which UEFI
/// firmware boots from removable media. Return the partition as an mtools
/// image argument.
fn partitioned(disk: &Path) -> Result<PathBuf> {
    let (start, sectors) = BOOT_PARTITION;
    let mut mbr = [0; 512];
    mbr[440..444].copy_from_slice(b"NOVA");
    // One entry. The CHS fields say that only the LBA fields are valid.
    mbr[446..454].copy_from_slice(&[0, 0xfe, 0xff, 0xff, 0xef, 0xfe, 0xff, 0xff]);
    mbr[454..458].copy_from_slice(&start.to_le_bytes());
    mbr[458..462].copy_from_slice(&sectors.to_le_bytes());
    mbr[510..].copy_from_slice(&[0x55, 0xaa]);
    fs::write(disk, mbr)?;
    fs::OpenOptions::new()
        .write(true)
        .open(disk)?
        .set_len(u64::from(start + sectors) * 512)?;
    let mut volume = disk.as_os_str().to_owned();
    volume.push(format!("@@{}", u64::from(start) * 512));
    let volume = PathBuf::from(volume);
    let (start, sectors) = (start.to_string(), sectors.to_string());
    mtool(
        "mformat",
        &volume,
        &[
            "-F",
            "-c",
            "1",
            "-T",
            &sectors,
            "-h",
            "255",
            "-s",
            "63",
            "-H",
            &start,
            "-N",
            "0x4e4f5641",
            "-v",
            "NOVAOS",
            "::",
        ],
    )?;
    Ok(volume)
}

fn firmware() -> Result<(PathBuf, PathBuf)> {
    match (env::var_os("OVMF_CODE"), env::var_os("OVMF_VARS")) {
        (Some(a), Some(b)) => return Ok((a.into(), b.into())),
        (None, None) => (),
        _ => return Err("Set both OVMF_CODE and OVMF_VARS to a matching firmware pair".into()),
    }
    for (directory, code, vars) in [
        (
            "/opt/homebrew/share/qemu",
            "edk2-x86_64-code.fd",
            "edk2-i386-vars.fd",
        ),
        ("/usr/share/OVMF", "OVMF_CODE_4M.fd", "OVMF_VARS_4M.fd"),
        ("/usr/share/OVMF", "OVMF_CODE.fd", "OVMF_VARS.fd"),
    ] {
        let pair = (
            Path::new(directory).join(code),
            Path::new(directory).join(vars),
        );
        if pair.0.is_file() && pair.1.is_file() {
            return Ok(pair);
        }
    }
    Err("Missing x86_64 EDK II firmware. Set OVMF_CODE and OVMF_VARS".into())
}

fn qemu(img: &Path, ram: u32) -> Result<Command> {
    qemu_with_display(img, ram, "none")
}

fn qemu_with_display(img: &Path, ram: u32, display: &str) -> Result<Command> {
    qemu_with_cpus(img, ram, display, 1)
}

fn qemu_with_cpus(img: &Path, ram: u32, display: &str, cpus: u32) -> Result<Command> {
    qemu_with_smp(img, ram, display, &cpus.to_string())
}

/// A guest with `cpus` CPUs in cores of `threads` hardware threads each.
fn qemu_with_threads(
    img: &Path,
    ram: u32,
    display: &str,
    cpus: u32,
    threads: u32,
) -> Result<Command> {
    let smp = format!(
        "{cpus},sockets=1,cores={},threads={threads}",
        cpus / threads
    );
    let mut command = qemu_with_smp(img, ram, display, &smp)?;
    // Use an SMT-capable Intel model. TCG lacks AMD topology extensions.
    if threads > 1 {
        command.args(["-cpu", "Nehalem"]);
    }
    Ok(command)
}

/// Explicit small-host matrix. Keep release and CI defaults unchanged.
fn local_smp() -> bool {
    env::var_os("NOVA_LOCAL_SMP").is_some()
}

fn matrix_high() -> u32 {
    if local_smp() { 8 } else { 16 }
}

fn check_local_smp(smp: &str) -> Result<()> {
    let cpus = smp.split(',').next().unwrap_or_default().parse::<u32>()?;
    if !(1..=8).contains(&cpus) {
        return Err(format!("local profile refuses {cpus} vCPUs (maximum 8)").into());
    }
    Ok(())
}

#[test]
fn local_smp_bounds_plain_and_threaded_guests() {
    for spec in ["1", "8,sockets=1,cores=4,threads=2"] {
        check_local_smp(spec).unwrap();
    }
    for spec in ["0", "9", "16,cores=8,threads=2", "256", "invalid"] {
        assert!(check_local_smp(spec).is_err());
    }
}

fn qemu_with_smp(img: &Path, ram: u32, display: &str, smp: &str) -> Result<Command> {
    if local_smp() {
        check_local_smp(smp)?;
    }
    let (code, template) = firmware()?;
    let vars = Path::new(OUTPUT).join("vars.fd");
    fs::copy(template, &vars)?;
    let mut cmd = Command::new("qemu-system-x86_64");
    cmd.args([
        "-machine",
        "q35,accel=tcg",
        "-m",
        &ram.to_string(),
        "-smp",
        smp,
        "-display",
        display,
        "-monitor",
        "none",
        "-nic",
        "none",
        "-no-reboot",
        "-drive",
    ])
    .arg(format!(
        "if=pflash,format=raw,unit=0,readonly=on,file={}",
        code.display()
    ))
    .arg("-drive")
    .arg(format!(
        "if=pflash,format=raw,unit=1,file={}",
        vars.display()
    ))
    .arg("-drive")
    .arg(format!(
        "if=ide,format=raw,snapshot=on,file={}",
        img.display()
    ));
    Ok(cmd)
}

const DEFAULT_NETWORK: &str = "user,id=nova-net,restrict=on";
const HOST_NETWORK: &str = "user,id=nova-net,restrict=off";

fn attach_network(command: &mut Command, backend: &str) {
    command.args([
        "-cpu",
        "qemu64,+rdrand",
        "-netdev",
        backend,
        "-device",
        "virtio-net-pci,netdev=nova-net,disable-modern=on,disable-legacy=off,vectors=0,mac=52:54:00:12:34:57",
    ]);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Probe {
    Frames,
    Panic,
    WriteProtection,
    RemovedLoaderAlias,
    ExecuteProtection,
    RetiredWindow,
    WindowExecuteProtection,
    DoubleFault,
    UserExit,
    UserKernelRead,
    UserTextWrite,
    UserDataExecute,
    UserFpu,
    InvalidUserElf,
    ServiceFault,
    ServiceRestart,
    Scheduler,
    IpcWait,
    IpcWaitFault,
    IpcWaitCancel,
    MultiService,
}

fn serial_value<'a>(log: &'a str, prefix: &str) -> Result<&'a str> {
    log.lines()
        .find_map(|line| line.strip_prefix(prefix))
        .ok_or_else(|| format!("missing serial line beginning with {prefix:?}").into())
}

fn hex(value: &str) -> Result<u64> {
    Ok(u64::from_str_radix(
        value
            .strip_prefix("0x")
            .ok_or("missing hexadecimal prefix")?,
        16,
    )?)
}

fn verify_fault(log: &str, operation: &str, expected_error: u64) -> Result<u64> {
    let probe = format!("Fault probe: {operation} ");
    let target = hex(serial_value(log, &probe)?)?;
    let fault = serial_value(log, "FAULT: vector=14 error=")?;
    let (error, location) = fault.split_once(" rip=").ok_or("missing fault RIP")?;
    let (rip, cr2) = location.split_once(" cr2=").ok_or("missing fault CR2")?;
    let rip = hex(rip)?;
    if hex(error)? != expected_error
        || hex(cr2)? != target
        || rip >> 47 != 0x1ffff
        || (operation == "execute" && rip != target)
    {
        return Err("page fault does not match the probe".into());
    }
    Ok(target)
}

fn verify_frame_window(log: &str) -> Result<u64> {
    let report = serial_value(log, "Frame window: ")?;
    let (address, frames) = report
        .split_once(", frames ")
        .ok_or("missing scratch frame addresses")?;
    let frames = frames
        .strip_suffix(", verified")
        .ok_or("scratch test failed")?;
    let (first, second) = frames
        .split_once('/')
        .ok_or("expected two scratch frames")?;
    let (address, first, second) = (hex(address)?, hex(first)?, hex(second)?);
    if address >> 47 != 0x1ffff
        || first == second
        || ![address, first, second]
            .into_iter()
            .all(|a| a.is_multiple_of(FRAME_SIZE))
    {
        return Err("invalid scratch frame window report".into());
    }
    Ok(address)
}

fn verify_emergency_stack(log: &str) -> Result<Range<u64>> {
    let line = serial_value(log, "Exceptions: TR=")?;
    let (selector, stack) = line.split_once(", IST1=").ok_or("missing IST1 bounds")?;
    let (bottom, top) = stack.split_once("..").ok_or("invalid IST1 bounds")?;
    let (bottom, top) = (hex(bottom)?, hex(top)?);
    if hex(selector)? != 0x18
        || bottom >> 47 != 0x1ffff
        || !bottom.is_multiple_of(FRAME_SIZE)
        || top.checked_sub(bottom) != Some(16 * 1024)
    {
        return Err("invalid task register or emergency stack".into());
    }
    Ok(bottom..top)
}

fn verify_double_fault(log: &str, stack: Range<u64>) -> Result<()> {
    let probe_rsp = hex(serial_value(log, "Double fault probe: rsp=")?)?;
    let fault = serial_value(log, "FAULT: vector=8 error=")?;
    let (error, frame_rsp) = fault
        .split_once(" frame_rsp=")
        .ok_or("missing double-fault stack pointer")?;
    let frame_rsp = hex(frame_rsp)?;
    if probe_rsp != stack.start
        || hex(error)? != 0
        || !frame_rsp.is_multiple_of(8)
        || !stack.contains(&frame_rsp)
    {
        return Err("double fault did not use the emergency stack".into());
    }
    Ok(())
}

const DEMO_ENTRY: u64 = user::TEXT_BASE + 16;

#[derive(PartialEq, Eq)]
struct TaskLaunch {
    root: u64,
    stack: u64,
    data: u64,
}

impl TaskLaunch {
    fn disjoint(&self, other: &Self) -> bool {
        let frames = [self.root, self.stack, self.data];
        [other.root, other.stack, other.data]
            .iter()
            .all(|frame| !frames.contains(frame))
    }
}

fn verify_task_launch(log: &str, id: u8) -> Result<TaskLaunch> {
    verify_task_launch_at(log, id, DEMO_ENTRY)
}

fn verify_task_launch_at(log: &str, id: u8, expected_entry: u64) -> Result<TaskLaunch> {
    let setup = serial_value(log, &format!("Task {id}: CR3="))?;
    let (root, rest) = setup
        .split_once(" frame=")
        .ok_or("missing physical stack frame")?;
    let (frame, rest) = rest.split_once(" data=").ok_or("missing user data frame")?;
    let (data, rest) = rest.split_once(" entry=").ok_or("missing user entry")?;
    let (entry, stack) = rest.split_once(" stack=").ok_or("missing user stack")?;
    let (root, frame, data) = (hex(root)?, hex(frame)?, hex(data)?);
    let (entry, stack) = (hex(entry)?, hex(stack)?);
    if entry != expected_entry
        || stack != user::STACK_TOP
        || root == frame
        || frame == data
        || data == root
        || [root, frame, data]
            .iter()
            .any(|addr| !addr.is_multiple_of(FRAME_SIZE))
    {
        return Err("unexpected user mappings".into());
    }
    Ok(TaskLaunch {
        root,
        stack: frame,
        data,
    })
}

fn verify_reclaimed(log: &str, id: u8, kernel_root: u64, retired_root: Option<u64>) -> Result<u64> {
    verify_reclaimed_frames(log, id, kernel_root, retired_root, 6)
}

fn verify_reclaimed_frames(
    log: &str,
    id: u8,
    kernel_root: u64,
    retired_root: Option<u64>,
    frames: usize,
) -> Result<u64> {
    let prefix = format!("\nTask {id} reclaim: retired=");
    let (_, trace) = log.split_once(&prefix).ok_or("missing task reclamation")?;
    let (line, after) = trace
        .split_once('\n')
        .ok_or("incomplete task reclamation")?;
    let (retired, active) = line
        .split_once(" active=")
        .ok_or("missing active reclaim root")?;
    let (active, count) = active
        .split_once(" frames=")
        .ok_or("missing reclaimed frame count")?;
    let retired = hex(retired)?;
    if hex(active)? != kernel_root
        || retired == kernel_root
        || !retired.is_multiple_of(FRAME_SIZE)
        || retired_root.is_some_and(|expected| retired != expected)
        || count.trim_end().parse::<usize>().ok() != Some(frames)
        || serial_value(after, &format!("Task {id} reuse: "))? != format!("{frames} zeroed frames")
    {
        return Err("task frames were not scrubbed and recycled under the bootstrap root".into());
    }
    Ok(retired)
}

fn verify_user(log: &str, kernel_root: u64, mode: Probe) -> Result<()> {
    let client = verify_task_launch(log, 1)?;
    let first_root = client.root;
    if first_root == kernel_root || serial_value(log, "Scheduler: ")? != "PIT IRQ0 at 100 Hz" {
        return Err("invalid user task startup or timer configuration".into());
    }
    if mode == Probe::Scheduler {
        return verify_timer_schedule(log, kernel_root, first_root);
    }
    if mode == Probe::MultiService {
        return verify_service_isolation(log, kernel_root, client);
    }
    if matches!(
        mode,
        Probe::IpcWait | Probe::IpcWaitFault | Probe::IpcWaitCancel
    ) {
        return verify_ipc_wait(log, kernel_root, first_root, mode);
    }
    if mode == Probe::ServiceRestart {
        return verify_service_restart(log, kernel_root, client);
    }
    if matches!(
        mode,
        Probe::UserKernelRead | Probe::UserTextWrite | Probe::UserDataExecute
    ) {
        let (expected_error, target) = match mode {
            Probe::UserKernelRead => (0x5, 0xffff_ffff_8000_0000),
            Probe::UserTextWrite => (0x7, DEMO_ENTRY),
            _ => (0x15, user::DATA_BASE + 4),
        };
        let fault = serial_value(log, "User FAULT: CPL=3 vector=14 error=")?;
        let (error, location) = fault.split_once(" rip=").ok_or("missing user RIP")?;
        let (rip, address) = location.split_once(" cr2=").ok_or("missing user CR2")?;
        let address = address
            .strip_suffix(" rsp0=verified")
            .ok_or("unverified ring-zero stack")?;
        let rip = hex(rip)?;
        let expected_rip = if mode == Probe::UserDataExecute {
            target..target + 1
        } else {
            user::TEXT_BASE..user::TEXT_BASE + FRAME_SIZE
        };
        if hex(error)? != expected_error
            || hex(address)? != target
            || !expected_rip.contains(&rip)
            || log.lines().any(|line| line.starts_with("Task 2:"))
            || log.lines().any(|line| line.starts_with("IPC: "))
        {
            return Err("user page fault did not match the permission probe".into());
        }
        verify_reclaimed(log, 1, kernel_root, Some(first_root))?;
        if verify_reclaimed(log, 2, kernel_root, None)? == first_root {
            return Err("unstarted service reused the retired client root".into());
        }
    } else {
        let service = verify_task_launch(log, 2)?;
        let second_root = service.root;
        if second_root == kernel_root || !service.disjoint(&client) {
            return Err("tasks did not have distinct roots, stacks and data".into());
        }
        let (first, rest) = log.split_once("\nTask 2: ").ok_or("missing task switch")?;
        let (second, resumed) = rest
            .split_once("\nTask 1 resume: ")
            .ok_or("client did not resume after the service stopped")?;
        let (resume, last) = resumed
            .split_once('\n')
            .ok_or("missing resumed client log")?;
        let faulted = mode == Probe::ServiceFault;
        let outcome = if faulted { "faulted" } else { "exited" };
        if serial_value(first, "Task 1 suspend: ")? != format!("CR3=0x{first_root:x}")
            || resume.trim_end() != format!("CR3=0x{first_root:x} service={outcome}")
            || serial_value(second, "Service dispatch: ")? != "denied task=2"
        {
            return Err("unexpected service dispatch or client continuation".into());
        }
        let first_exit = format!("CPL=3 CR3=0x{first_root:x} marker=0x4e4f5641 rsp0=verified");
        if serial_value(last, "Task 1 exit: ")? != first_exit
            || serial_value(last, "Service dispatch: ")? != "denied task=1"
        {
            return Err("client did not finish under its original root".into());
        }
        verify_reclaimed(second, 2, kernel_root, Some(second_root))?;
        verify_reclaimed(last, 1, kernel_root, Some(first_root))?;
        if faulted {
            let rip = hex(serial_value(second, "User FAULT: task=2 vector=6 rip=")?)?;
            if !(user::TEXT_BASE..user::TEXT_BASE + FRAME_SIZE).contains(&rip)
                || second.lines().any(|line| line.starts_with("Task 2 exit:"))
            {
                return Err("service did not fault in its user payload".into());
            }
        } else {
            let second_exit =
                format!("CPL=3 CR3=0x{second_root:x} marker=0x4e4f5642 rsp0=verified");
            if serial_value(second, "Task 2 exit: ")? != second_exit {
                return Err("service did not finish under its own root".into());
            }
        }
        verify_ipc(
            first,
            &[
                "task=1 op=1 status=1 value=0x0",
                "task=1 op=1 status=0 value=0x0",
                "task=1 op=2 status=1 value=0x0",
                "task=1 op=1 status=2 value=0x0",
                "task=1 op=1 status=1 value=0x0",
                "task=1 op=2 status=3 value=0x0",
            ],
        )?;
        let service_calls = [
            "task=2 op=2 status=1 value=0x0",
            "task=2 op=1 status=1 value=0x0",
            "task=2 op=2 status=0 value=0x29",
            "task=2 op=1 status=0 value=0x0",
        ];
        let client_calls = [
            "task=1 op=2 status=0 value=0x2a",
            "task=1 op=2 status=4 value=0x0",
        ];
        if faulted {
            verify_ipc(second, &service_calls[..3])?;
            verify_ipc(last, &client_calls[1..])?;
        } else {
            verify_ipc(second, &service_calls)?;
            verify_ipc(last, &client_calls)?;
        }
    }
    Ok(())
}

fn verify_service_isolation(log: &str, kernel_root: u64, client: TaskLaunch) -> Result<()> {
    let tasks = [
        client,
        verify_task_launch(log, 2)?,
        verify_task_launch(log, 3)?,
        verify_task_launch(log, 4)?,
    ];
    for (index, task) in tasks.iter().enumerate() {
        if task.root == kernel_root || tasks[..index].iter().any(|peer| !task.disjoint(peer)) {
            return Err("the two service pairs do not own disjoint task frames".into());
        }
    }
    let rip = hex(serial_value(log, "User FAULT: task=2 vector=6 rip=")?)?;
    let (before_fault, after_fault) = log
        .split_once("\nUser FAULT: task=2 vector=6 rip=")
        .ok_or("missing isolated service fault")?;
    if !(user::TEXT_BASE..user::TEXT_BASE + FRAME_SIZE).contains(&rip)
        || after_fault.contains("FAULT:")
    {
        return Err("unexpected fault outside the first service".into());
    }
    expect_ordered_lines(
        before_fault,
        &[
            "IPC: task=1 op=3 status=1 value=0x0",
            "IPC: task=3 op=1 status=1 value=0x0",
            "IPC wait: task=3 mailbox=3",
            "IPC: task=4 op=3 status=1 value=0x0",
            "IPC: task=4 op=3 status=0 value=0x3b",
        ],
    )?;
    let (retired, restarted) = after_fault
        .split_once("\nService restart: ")
        .ok_or("first service did not restart")?;
    verify_reclaimed(retired, 2, kernel_root, Some(tasks[1].root))?;
    if !restarted.starts_with(&format!(
        "generation=2 root=0x{:x} stack_frame=0x{:x} reused=6",
        tasks[1].root, tasks[1].stack,
    )) {
        return Err("first service did not reuse its own frames".into());
    }
    expect_ordered_lines(
        after_fault,
        &[
            "IPC revoke: task=2 generation=1",
            "IPC wake: task=1 mailbox=1 status=4 value=0x0",
            "IPC: task=1 op=3 status=1 value=0x0",
            "IPC wake: task=1 mailbox=1 status=0 value=0x64",
            "IPC revoke: task=2 generation=2",
            "IPC revoke: task=1 generation=2",
            "IPC: task=4 op=1 status=0 value=0x0",
            "IPC wake: task=3 mailbox=3 status=0 value=0x76",
            "IPC revoke: task=4 generation=1",
            "IPC revoke: task=3 generation=1",
        ],
    )?;
    for (index, task) in tasks.iter().enumerate() {
        let id = index as u8 + 1;
        let marker = 0x4e4f5641 + index;
        if serial_value(restarted, &format!("Task {id} exit: "))?
            != format!(
                "CPL=3 CR3=0x{:x} marker=0x{marker:x} rsp0=verified",
                task.root
            )
        {
            return Err("a task did not exit under its own paging root".into());
        }
        verify_reclaimed(restarted, id, kernel_root, Some(task.root))?;
    }
    Ok(())
}

fn expect_ordered_lines(log: &str, expected: &[&str]) -> Result<()> {
    let mut lines = log.lines();
    for &line in expected {
        if !lines.any(|actual| actual == line) {
            return Err(format!("missing ordered serial line {line:?}").into());
        }
    }
    Ok(())
}

fn verify_ipc_wait(log: &str, kernel_root: u64, client_root: u64, mode: Probe) -> Result<()> {
    let expected: &[&str] = match mode {
        Probe::IpcWait => &[
            "IPC: task=1 op=3 status=1 value=0x0",
            "IPC: task=1 op=3 status=6 value=0x0",
            "Service async: queued task=2",
            "IPC wait: task=2 mailbox=0",
            "IPC: task=1 op=3 status=6 value=0x0",
            "IPC: task=1 op=1 status=0 value=0x0",
            "IPC wake: task=2 mailbox=0 status=0 value=0x29",
            "IPC wait: task=1 mailbox=1",
            "IPC: task=2 op=1 status=0 value=0x0",
            "IPC wake: task=1 mailbox=1 status=0 value=0x2a",
            "IPC revoke: task=2 generation=1",
            "IPC: task=1 op=3 status=4 value=0x0",
            "IPC revoke: task=1 generation=1",
        ],
        Probe::IpcWaitFault => &[
            "IPC: task=1 op=3 status=1 value=0x0",
            "IPC: task=1 op=3 status=6 value=0x0",
            "IPC: task=1 op=1 status=0 value=0x0",
            "Service async: queued task=2",
            "IPC wait: task=1 mailbox=1",
            "IPC: task=2 op=3 status=0 value=0x29",
            "IPC revoke: task=2 generation=1",
            "IPC wake: task=1 mailbox=1 status=4 value=0x0",
            "IPC: task=1 op=3 status=4 value=0x0",
            "IPC: task=1 op=1 status=4 value=0x0",
            "IPC: task=1 op=3 status=1 value=0x0",
            "IPC: task=1 op=1 status=1 value=0x0",
            "IPC: task=1 op=3 status=6 value=0x0",
            "IPC: task=1 op=1 status=0 value=0x0",
            "Service async: queued task=2",
            "IPC wait: task=1 mailbox=1",
            "IPC: task=2 op=3 status=1 value=0x0",
            "IPC: task=2 op=3 status=0 value=0x63",
            "IPC: task=2 op=1 status=0 value=0x0",
            "IPC wake: task=1 mailbox=1 status=0 value=0x64",
            "IPC revoke: task=2 generation=2",
            "IPC: task=1 op=3 status=4 value=0x0",
            "IPC revoke: task=1 generation=2",
        ],
        Probe::IpcWaitCancel => &[
            "IPC: task=1 op=3 status=1 value=0x0",
            "IPC: task=1 op=3 status=6 value=0x0",
            "Service async: queued task=2",
            "IPC wait: task=2 mailbox=0",
            "IPC: task=1 op=3 status=6 value=0x0",
            "IPC revoke: task=2 generation=1",
            "IPC revoke: task=1 generation=1",
            "IPC cancel: task=2 mailbox=0",
        ],
        _ => unreachable!("not an IPC wait probe"),
    };
    let actual = log
        .lines()
        .filter(|line| line.starts_with("IPC") || line.starts_with("Service async:"));
    if !actual.eq(expected.iter().copied()) {
        return Err("unexpected IPC wait, wake or revocation transcript".into());
    }
    verify_reclaimed(log, 1, kernel_root, Some(client_root))?;
    let service_root = verify_reclaimed(log, 2, kernel_root, None)?;
    if service_root == client_root
        || serial_value(log, "Task 1 exit: ")?
            != format!("CPL=3 CR3=0x{client_root:x} marker=0x4e4f5641 rsp0=verified")
    {
        return Err("IPC completion did not preserve the client root".into());
    }
    if mode == Probe::IpcWaitCancel {
        if log.contains("Task 2 exit:") || log.contains("Task 1 resume:") {
            return Err("canceled IPC task ran after its wait was removed".into());
        }
        return Ok(());
    }
    let successful = if mode == Probe::IpcWaitFault {
        let (before, replacement) = log
            .split_once("\nService restart: ")
            .ok_or("faulted IPC service was not restarted")?;
        let rip = hex(serial_value(before, "User FAULT: task=2 vector=6 rip=")?)?;
        if !(user::TEXT_BASE..user::TEXT_BASE + FRAME_SIZE).contains(&rip)
            || serial_value(before, "Task 1 resume: ")?
                != format!("CR3=0x{client_root:x} service=faulted")
            || !replacement.starts_with(&format!("generation=2 root=0x{service_root:x} "))
        {
            return Err("fault did not resume the waiting client before restart".into());
        }
        verify_reclaimed(replacement, 2, kernel_root, Some(service_root))?;
        replacement
    } else {
        log
    };
    if serial_value(successful, "Task 2 exit: ")?
        != format!("CPL=3 CR3=0x{service_root:x} marker=0x4e4f5642 rsp0=verified")
        || serial_value(successful, "Task 1 resume: ")?
            != format!("CR3=0x{client_root:x} service=exited")
    {
        return Err("IPC service exit did not restore the client".into());
    }
    Ok(())
}

fn verify_timer_schedule(log: &str, kernel_root: u64, client_root: u64) -> Result<()> {
    let (before_queue, scheduling) = log
        .split_once("\nService async: queued task=2\n")
        .ok_or("missing asynchronous service launch")?;
    let (rounds, terminal) = scheduling
        .split_once("\nTask 2 exit: ")
        .ok_or("service never finished under the scheduler")?;
    let (service_exit, tail) = terminal
        .split_once('\n')
        .ok_or("missing terminal scheduler transcript")?;
    let first = serial_value(rounds, "Timer switch: from=1 to=2 ")?;
    let (_, next) = first.split_once(" next=").ok_or("missing service root")?;
    let (next, _) = next.split_once(" rip=").ok_or("missing timer RIP")?;
    let service_root = hex(next)?;
    if service_root == kernel_root
        || service_root == client_root
        || !service_root.is_multiple_of(FRAME_SIZE)
    {
        return Err("timer selected an invalid task root".into());
    }

    let expected = [
        format!("from=1 to=2 root=0x{client_root:x} next=0x{service_root:x}"),
        format!("from=2 to=1 root=0x{service_root:x} next=0x{client_root:x}"),
    ];
    let mut switches = 0;
    for line in rounds
        .lines()
        .filter_map(|line| line.strip_prefix("Timer switch: "))
    {
        let (route, rip) = line.split_once(" rip=").ok_or("missing preemption RIP")?;
        if route != expected[switches % 2]
            || !(user::TEXT_BASE..user::TEXT_BASE + FRAME_SIZE).contains(&hex(rip)?)
        {
            return Err("timer did not alternate the two user contexts".into());
        }
        switches += 1;
    }
    if switches < 5
        || switches % 2 != 1
        || before_queue.contains("Timer switch: ")
        || tail.contains("Timer switch: ")
        || log.contains("Task 1 suspend:")
        || service_exit.trim_end()
            != format!("CPL=3 CR3=0x{service_root:x} marker=0x4e4f5642 rsp0=verified")
        || serial_value(tail, "Task 1 resume: ")? != format!("CR3=0x{client_root:x} service=exited")
        || serial_value(tail, "Task 1 exit: ")?
            != format!("CPL=3 CR3=0x{client_root:x} marker=0x4e4f5641 rsp0=verified")
    {
        return Err("unexpected timer scheduling or exit order".into());
    }
    verify_reclaimed(terminal, 2, kernel_root, Some(service_root))?;
    verify_reclaimed(terminal, 1, kernel_root, Some(client_root))?;
    verify_ipc(before_queue, &["task=1 op=1 status=0 value=0x0"])?;
    verify_ipc(
        rounds,
        &[
            "task=2 op=2 status=0 value=0x29",
            "task=2 op=1 status=0 value=0x0",
        ],
    )?;
    verify_ipc(
        tail,
        &[
            "task=1 op=2 status=0 value=0x2a",
            "task=1 op=2 status=4 value=0x0",
        ],
    )?;
    Ok(())
}

fn verify_service_restart(log: &str, kernel_root: u64, client: TaskLaunch) -> Result<()> {
    let client_root = client.root;
    let (first, restart) = log
        .split_once("\nService restart: ")
        .ok_or("missing service restart")?;
    let (report, second) = restart
        .split_once('\n')
        .ok_or("incomplete restart report")?;
    let service_layout = verify_task_launch(first, 2)?;
    let service_root = service_layout.root;
    let service_stack = service_layout.stack;
    if service_root == kernel_root || !service_layout.disjoint(&client) {
        return Err("first service lacked an independent address space".into());
    }
    let (fault_service, first_resume) = first
        .split_once("\nTask 1 resume: ")
        .ok_or("missing first client resume")?;
    let rip = hex(serial_value(
        fault_service,
        "User FAULT: task=2 vector=6 rip=",
    )?)?;
    if !(user::TEXT_BASE..user::TEXT_BASE + FRAME_SIZE).contains(&rip)
        || !first_resume.starts_with(&format!("CR3=0x{client_root:x} service=faulted"))
    {
        return Err("first service fault did not return to the live client".into());
    }
    verify_reclaimed(fault_service, 2, kernel_root, Some(service_root))?;
    verify_ipc(first_resume, &["task=1 op=2 status=4 value=0x0"])?;
    let replacement = verify_task_launch(second, 2)?;
    let expected =
        format!("generation=2 root=0x{service_root:x} stack_frame=0x{service_stack:x} reused=6");
    if report.trim_end() != expected || replacement != service_layout {
        return Err("restarted service did not reuse its retired frames".into());
    }

    let (renewed_client, service) = second
        .split_once("\nTask 2: ")
        .ok_or("missing second service launch")?;
    let (service, last) = service
        .split_once("\nTask 1 resume: ")
        .ok_or("client did not resume after restart")?;
    if !last.starts_with(&format!("CR3=0x{client_root:x} service=exited"))
        || second.contains("FAULT:")
        || serial_value(last, "Task 1 exit: ")?
            != format!("CPL=3 CR3=0x{client_root:x} marker=0x4e4f5641 rsp0=verified")
    {
        return Err("restarted service did not return cleanly to the client".into());
    }
    verify_reclaimed(service, 2, kernel_root, Some(service_root))?;
    verify_reclaimed(last, 1, kernel_root, Some(client_root))?;
    verify_ipc(
        renewed_client,
        &[
            "task=1 op=1 status=1 value=0x0",
            "task=1 op=2 status=1 value=0x0",
            "task=1 op=2 status=3 value=0x0",
            "task=1 op=1 status=0 value=0x0",
        ],
    )?;
    verify_ipc(
        service,
        &[
            "task=2 op=2 status=1 value=0x0",
            "task=2 op=2 status=0 value=0x63",
            "task=2 op=1 status=0 value=0x0",
        ],
    )?;
    verify_ipc(
        last,
        &[
            "task=1 op=2 status=0 value=0x64",
            "task=1 op=2 status=4 value=0x0",
        ],
    )?;
    if last
        .lines()
        .filter(|line| line.starts_with("Service dispatch: denied task=1"))
        .count()
        != 2
    {
        return Err("one-shot restart limit was not enforced".into());
    }
    Ok(())
}

fn verify_ipc(log: &str, expected: &[&str]) -> Result<()> {
    let actual = log.lines().filter_map(|line| line.strip_prefix("IPC: "));
    if !actual.eq(expected.iter().copied()) {
        return Err("unexpected IPC authorization or mailbox transcript".into());
    }
    Ok(())
}

fn probe(img: &Path, ram: u32, mode: Probe) -> Result<u64> {
    probe_guest(img, ram, mode, 1)
}

fn probe_guest(img: &Path, ram: u32, mode: Probe, cpus: u32) -> Result<u64> {
    let (log, mut command) = if cpus == 1 {
        (img.with_extension(format!("{ram}.serial")), qemu(img, ram)?)
    } else {
        (
            img.with_extension(format!("{ram}.{cpus}.serial")),
            qemu_with_cpus(img, ram, "none", cpus)?,
        )
    };
    fs::File::create(&log)?;
    if matches!(
        mode,
        Probe::Scheduler
            | Probe::IpcWait
            | Probe::IpcWaitFault
            | Probe::IpcWaitCancel
            | Probe::MultiService
    ) {
        command.args(["-icount", "shift=5,align=off,sleep=off"]);
    }
    let mut vm = command
        .args([
            "-device",
            "isa-debug-exit,iobase=0xf4,iosize=0x04",
            "-serial",
        ])
        .arg(format!("file:{}", log.display()))
        .stdin(Stdio::null())
        .spawn()?;
    let start = Instant::now();
    let status = loop {
        if let Some(status) = vm.try_wait()? {
            break status;
        }
        if start.elapsed() >= Duration::from_secs(60) {
            vm.kill()?;
            vm.wait()?;
            return Err(format!("QEMU timed out after 60 s. Serial log {}", log.display()).into());
        }
        thread::sleep(Duration::from_millis(50));
    };
    let bytes = fs::read(&log)?;
    let serial = String::from_utf8_lossy(&bytes);
    println!("{serial}\nQEMU {status}");
    let expected_exit = match mode {
        Probe::Frames => 33,
        Probe::Panic => 35,
        Probe::DoubleFault => 39,
        Probe::UserExit | Probe::UserFpu => 41,
        Probe::UserKernelRead | Probe::UserTextWrite | Probe::UserDataExecute => 43,
        Probe::ServiceFault => 45,
        Probe::ServiceRestart => 47,
        Probe::InvalidUserElf => 49,
        Probe::Scheduler => 51,
        Probe::IpcWait | Probe::IpcWaitFault | Probe::IpcWaitCancel => 53,
        Probe::MultiService => 55,
        _ => 37,
    };
    if status.code() != Some(expected_exit) {
        return Err("unexpected QEMU exit".into());
    }
    let banner = format!("NovaOS {} x86_64", env!("CARGO_PKG_VERSION"));
    let (_, kernel_log) = serial.split_once(&banner).ok_or("missing kernel banner")?;
    if mode == Probe::Scheduler
        && serial_value(kernel_log, "AP startup: ")? != format!("{0}/{0} parked.", cpus - 1)
    {
        return Err("scheduler probe did not start the requested CPUs".into());
    }
    let line = serial_value(kernel_log, "Memory map: ")?;
    let (entries, bytes) = line
        .split_once(" entries, ")
        .ok_or("invalid memory report")?;
    let usable: u64 = bytes
        .strip_suffix(" usable bytes")
        .ok_or("missing memory units")?
        .parse()?;
    if entries.parse::<usize>()? == 0
        || usable == 0
        || usable > u64::from(ram) * MIB
        || !usable.is_multiple_of(FRAME_SIZE)
    {
        return Err("implausible physical memory map".into());
    }
    let frames = usable / FRAME_SIZE;
    let allocator_report = format!("Frame allocator: {frames} frames available");
    if !kernel_log.lines().any(|line| line == allocator_report) {
        return Err("missing or inconsistent frame allocator report".into());
    }
    let (before_switch, active) = kernel_log
        .split_once("Paging: private CR3 ")
        .ok_or("missing address-space switch report")?;
    let (private_line, after_switch) = active.split_once('\n').ok_or("incomplete CR3 report")?;
    let private_root = hex(private_line
        .trim_end()
        .strip_suffix(" active")
        .ok_or("inactive CR3")?)?;
    let loader = serial_value(before_switch, "Paging: loader CR3 ")?;
    let (loader_root, count) = loader.split_once(", ").ok_or("invalid loader CR3 report")?;
    let loader_root = hex(loader_root)?;
    let table_frames = count
        .strip_suffix(" table frames")
        .ok_or("missing table frame count")?
        .parse::<u64>()?;
    if loader_root == private_root
        || !loader_root.is_multiple_of(FRAME_SIZE)
        || !private_root.is_multiple_of(FRAME_SIZE)
        || !(7..=frames.saturating_sub(2)).contains(&table_frames)
    {
        return Err("invalid private address-space transition".into());
    }
    // Reconstruct the two 6-byte links and one 48-byte domain account
    // independently of the kernel's reported allocation (ADR 0154).
    let layout = nova_abi::objects::Layout::for_frames(frames);
    let scheduler_pages =
        ((36 * layout.tasks() + 48 * layout.domains()) as u64).div_ceil(FRAME_SIZE);
    if serial_value(after_switch, "Scheduler storage: ")? != format!("{scheduler_pages} frames") {
        return Err("inconsistent scheduler storage report".into());
    }
    // The recycled pool holds every usable frame (ADR 0102).
    let pages = nova_abi::recycled_storage_pages(frames);
    let pool = format!(
        "Frame pool: {} returned frames, {pages} storage pages",
        nova_abi::RECYCLED_FRAME_CAPACITY as u64 + pages * nova_abi::RECYCLED_PER_PAGE
    );
    if !after_switch.lines().any(|line| line == pool) {
        return Err(format!("missing or inconsistent recycled pool report {pool:?}").into());
    }
    let emergency = verify_emergency_stack(after_switch)?;
    let window = verify_frame_window(after_switch)?;
    if mode != Probe::InvalidUserElf {
        let report = serial_value(after_switch, "User ELF: ")?;
        let (entry, segments) = report.split_once(" text=").ok_or("missing ELF text size")?;
        let (size, data) = segments
            .split_once(" data=")
            .ok_or("missing ELF data size")?;
        if entry != format!("entry=0x{DEMO_ENTRY:x}")
            || !(17..=FRAME_SIZE).contains(&size.parse()?)
            || data != "5 bss=1"
        {
            return Err("unexpected user ELF layout".into());
        }
    }
    if kernel_log.contains("PANIC:") != (mode == Probe::Panic)
        || kernel_log.contains("FAULT:")
            != (matches!(expected_exit, 37 | 39 | 43 | 45 | 47 | 55) || mode == Probe::IpcWaitFault)
    {
        return Err("unexpected terminal diagnostic".into());
    }
    match mode {
        Probe::Frames => {
            // Only frames after all permanent storage and both scratch frames recycle.
            let returned = frames
                .checked_sub(table_frames + pages + scheduler_pages + 2)
                .ok_or("bootstrap storage exceeds usable memory")?;
            let report = format!("{frames} frames, exhausted, {returned} returned and reissued");
            if serial_value(after_switch, "Frame probe: ")? != report {
                return Err("inconsistent frame probe report".into());
            }
        }
        Probe::Panic => {
            serial_value(after_switch, "PANIC: ")?;
            if !after_switch
                .lines()
                .any(|line| line == "Genesis panic probe")
            {
                return Err("unexpected panic diagnostics".into());
            }
        }
        Probe::WriteProtection => {
            verify_fault(after_switch, "write", 0x3)?;
        }
        Probe::RemovedLoaderAlias => {
            if verify_fault(after_switch, "read", 0)? == window {
                return Err("loader alias probe used the scratch window".into());
            }
        }
        Probe::ExecuteProtection => {
            if verify_fault(after_switch, "execute", 0x11)? == window {
                return Err("kernel data probe used the scratch window".into());
            }
        }
        Probe::RetiredWindow => {
            if verify_fault(after_switch, "read", 0)? != window {
                return Err("unmapped-page probe missed the scratch window".into());
            }
        }
        Probe::WindowExecuteProtection => {
            if verify_fault(after_switch, "execute", 0x11)? != window {
                return Err("instruction-fetch probe missed the scratch window".into());
            }
        }
        Probe::DoubleFault => verify_double_fault(after_switch, emergency)?,
        Probe::UserExit
        | Probe::UserKernelRead
        | Probe::UserTextWrite
        | Probe::UserDataExecute
        | Probe::UserFpu
        | Probe::ServiceFault
        | Probe::ServiceRestart
        | Probe::IpcWait
        | Probe::IpcWaitFault
        | Probe::IpcWaitCancel
        | Probe::MultiService
        | Probe::Scheduler => verify_user(after_switch, private_root, mode)?,
        Probe::InvalidUserElf => {
            if serial_value(after_switch, "User ELF rejected: ")? != "unsupported ELF header"
                || after_switch
                    .lines()
                    .any(|line| line.starts_with("Task ") || line.starts_with("User ELF: "))
            {
                return Err("invalid user ELF was not rejected before starting a task".into());
            }
        }
    }
    Ok(usable)
}

fn vfs_probe_image() -> Result<(PathBuf, u64)> {
    freestanding("build", "nova-user", None)?;
    let app = Path::new(OUTPUT).join("fs.elf");
    fs::copy(artifact("nova-fs", None), &app)?;
    let image = image_with_apps(Some("serial-console-vfs-probe"), std::slice::from_ref(&app))?;
    Ok((image, fs::metadata(app)?.len()))
}

fn test_fpu_context() -> Result<()> {
    for (feature, mode) in [
        ("user-fpu-probe", Probe::UserFpu),
        ("scheduler-probe", Probe::Scheduler),
        ("ipc-wait-probe", Probe::IpcWait),
        ("ipc-wait-fault-probe", Probe::IpcWaitFault),
        ("ipc-wait-cancel-probe", Probe::IpcWaitCancel),
    ] {
        let disk = image(Some(feature))?;
        probe(&disk, 128, mode)?;
        if mode == Probe::Scheduler {
            probe_guest(&disk, 128, mode, 4)?;
        }
    }
    Ok(())
}

fn test_vfs() -> Result<()> {
    let (image, app_bytes) = vfs_probe_image()?;
    console::test_vfs(&image, app_bytes)
}

fn test_vfs_data() -> Result<()> {
    let (image, app_bytes) = vfs_probe_image()?;
    console::test_vfs_data(&image, app_bytes)?;
    console::test_virtio_blk_errors(&image)
}

fn test_volume_v2() -> Result<()> {
    let (image, _) = vfs_probe_image()?;
    console::test_volume_v2(&image)
}

fn test_gpt() -> Result<()> {
    let (image, app_bytes) = vfs_probe_image()?;
    console::test_gpt(&image, app_bytes, &artifact("nova-echo", None))
}

fn test_block_cache() -> Result<()> {
    let (image, _) = vfs_probe_image()?;
    console::test_block_cache(&image)
}

fn test_package_reclamation() -> Result<()> {
    let (image, _) = vfs_probe_image()?;
    console::test_package_reclamation(&image, &artifact("nova-echo", None))
}

fn test_desktop_sdk(package: Option<&Path>) -> Result<()> {
    let bytes = match package {
        Some(path) => window_sdk::read_example(path)?,
        None => window_sdk::example_package()?,
    };
    console::test_desktop_sdk(&image(Some("serial-console"))?, &bytes, package.is_none())
}

fn test_desktop() -> Result<()> {
    console::test_desktop(&image(Some("serial-console-desktop-probe"))?)?;
    console::test_desktop_boot(&image(Some(DESKTOP_BOOT))?)?;
    test_desktop_sdk(None)
}

fn main() -> Result<()> {
    if local_smp() {
        eprintln!("Local SMP profile: maximum 8 vCPUs; release scale checks excluded");
    }
    let invoked_from = env::current_dir()?;
    env::set_current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))?;
    fs::create_dir_all(OUTPUT)?;
    let lock = fs::File::create(Path::new(OUTPUT).join("xtask.lock"))?;
    lock.lock()?;
    match env::args().skip(1).collect::<Vec<_>>().as_slice() {
        [task] => match task.as_str() {
            "build" => {
                freestanding("build", "nova-kernel", None)?;
                freestanding("build", "nova-user", None)
            }
            "image" => image(None).map(|_| ()),
            "run" => run_image("none"),
            "console" => run_console(&[], None, None, "none", None),
            "desktop" => run_desktop(&[], None, None, None),
            "test-desktop-boot" => console::test_desktop_boot(&image(Some(DESKTOP_BOOT))?),
            "console-image" => image(Some("serial-console")).map(|_| ()),
            "test-vfs" => test_vfs(),
            "test-fpu-context" => test_fpu_context(),
            "test-desktop" => test_desktop(),
            "test-desktop-apps" => console::test_desktop_apps(&image(Some("serial-console-desktop-probe"))?),
            "test-desktop-recovery" => console::test_desktop_recovery(&image(Some("serial-console-desktop-probe"))?),
            "test-desktop-sdk" => test_desktop_sdk(None),
            "test-files" => console::test_files(&image(Some("serial-console-desktop-probe"))?),
            "test-settings" => console::test_settings(&image(Some("serial-console-desktop-probe"))?),
            "test-idle-shell" => console::test_idle_shell(&image(Some("serial-console-probe"))?),
            "test-shell" => console::test_shell(&image(Some("serial-console-probe"))?),
            "test-keyboard" => console::test_keyboard(&image(Some("serial-console-probe"))?),
            "test-wakes" => console::test_wakes(&image(Some("serial-console-domains-probe"))?),
            "test-domains" => console::test_domains(&image(Some("serial-console-domains-probe"))?),
            "test-disk-wall" => console::test_disk_wall(&image(Some("period-probe"))?),
            "test-disk-reopen" => console::test_disk_reopen(&image(Some("cold-io"))?),
            "test-cpu-topologies" => console::test_cpu_topologies(&image(Some("cpu-demand"))?),
            "test-cpu-demand" => console::test_cpu_demand(&image(Some("cpu-demand"))?),
            "test-delivery" => console::test_delivery(&image(Some("period-probe"))?),
            "test-periods" => console::test_periods(&image(Some("period-probe"))?),
            "profile-lock" => console::profile_lock(&image(Some("lock-profile"))?),
            "test-home-wake" => console::test_home_wake(&image(Some("home-wake"))?),
            "test-wait-queue" => console::test_wait_queue(&image(Some("wait-control"))?, &image(Some("wait-queue"))?),
            "fixed-work-image" => image(Some(HARDWARE)).map(|_| ()),
            "test-fixed-work-image" => console::test_fixed_work_image(&image(Some(HARDWARE))?),
            "test-fixed-work" => console::test_fixed_work(&image(Some("fixed-work"))?),
            "test-task-scale" => console::test_task_scale(&image(Some("task-scale"))?),
            "test-tenants" => console::test_tenants(&image(Some("serial-console-domains-probe"))?),
            "test-cpu-isolation" => console::test_cpu_isolation(&image(Some("serial-console-domains-probe"))?),
            "test-namespaces" => console::test_namespaces(&image(Some("serial-console-domains-probe"))?),
            "test-disk-quotas" => console::test_disk_quotas(&image(Some("serial-console-domains-probe"))?),
            "test-disk-io" => console::test_disk_io(&image(Some("serial-console-domains-probe"))?),
            "test-storage-progress" => console::progress(&image(Some("storage-progress"))?),
            "benchmark" => console::benchmark(&image(Some("benchmark"))?),
            "test-manager" => console::test_manager(&image(Some("serial-console-domains-probe"))?),
            "server-image" => image(Some("server")).map(|_|()),
            "test-server" => console::test_server(&image(Some("server"))?),
            "test-manager-scale" => console::test_manager_scale(&image(Some("serial-console-domains-probe"))?),
            "test-cpu-topology" => console::test_cpu_topology(
                &image(Some("serial-console-probe"))?,
                &image(Some("serial-console-no-rsdp-probe"))?,
                &image(Some("serial-console-tlb-timeout-probe"))?,
            ),
            "test-vfs-data" => test_vfs_data(),
            "test-gpt" => test_gpt(),
            "test-volume-v2" => test_volume_v2(),
            "test-block-cache" => test_block_cache(),
            "test-package-reclamation" => test_package_reclamation(),
            "test-cpu-inventory" => console::test_cpu_inventory(&image(Some("serial-console-probe"))?),
            "test-cpu-scale" => console::test_cpu_scale(&image(Some("serial-console-probe"))?),
            "test-zero-filled" => {
                let image = image(Some("serial-console-probe"))?;
                freestanding("build", "nova-user", None)?;
                console::test_zero_filled_data(&image, &artifact("nova-bss", None))
            }
            "test-vfs-packages" => {
                freestanding("build", "nova-user", None)?;
                console::test_repository_dependencies(&artifact("nova-echo", None), true)
            }
            "release" => release::build(),
            "check" => {
                checked(cargo().args(["fmt", "--all", "--", "--check"]))?;
                checked(cargo().args([
                    "clippy",
                    "--locked",
                    "--all-targets",
                    "--",
                    "-D",
                    "warnings",
                ]))?;
                for feature in [
                    None,
                    Some("benchmark"),
                    Some("period-probe"),
                    Some("storage-progress"),
                    Some("smoke"),
                    Some("panic-probe"),
                    Some("fault-write-probe"),
                    Some("fault-unmapped-probe"),
                    Some("fault-execute-probe"),
                    Some("fault-window-unmapped-probe"),
                    Some("fault-window-execute-probe"),
                    Some("fault-double-probe"),
                    Some("user-probe"),
                    Some("service-fault-probe"),
                    Some("service-restart-probe"),
                    Some("scheduler-probe"),
                    Some("ipc-wait-probe"),
                    Some("multi-service-probe"),
                    Some("serial-console"),
                    Some("hardware"),
                    Some("task-scale"),
                    Some("fixed-work"),
                    Some("lock-profile"),
                    Some("serial-console-probe"),
                    Some("serial-console-no-rsdp-probe"),
                    Some("serial-console-tlb-timeout-probe"),
                ] {
                    freestanding("clippy", "nova-kernel", feature)?;
                }
                for feature in [
                    None,
                    Some("benchmark"),
                    Some("task-scale"),
                    Some("fixed-work"),
                    Some("home-wake"),
                    Some("wait-control"),
                    Some("wait-queue"),
                    Some("mixed-dispatch"),
                    Some("cold-io"),
                    Some("cpu-demand"),
                    Some("period-probe"),
                    Some("storage-progress"),
                    Some("user-kernel-read-probe"),
                    Some("user-text-write-probe"),
                    Some("user-data-execute-probe"),
                    Some("user-fpu-probe"),
                    Some("service-fault-probe"),
                    Some("service-restart-probe"),
                    Some("scheduler-probe"),
                    Some("sync-ipc-probe"),
                    Some("ipc-wait-probe"),
                    Some("ipc-wait-fault-probe"),
                    Some("ipc-wait-cancel-probe"),
                    Some("multi-service-probe"),
                    Some("launch-fault-probe"),
                    Some("shell-app-fault-probe"),
                ] {
                    freestanding("clippy", "nova-user", feature)?;
                }
                freestanding("clippy", "nova-user", Some("https"))?;
                freestanding("clippy", "nova-user", Some("repository"))?;
                Ok(())
            }
            "test" => {
                checked(cargo().args(["test", "--locked"]))?;
                let smoke = image(Some("smoke"))?;
                let small = probe(&smoke, 128, Probe::Frames)?;
                let large = probe(&smoke, 256, Probe::Frames)?;
                if large.abs_diff(small + 128 * MIB) > MIB {
                    return Err(
                        "usable memory growth differs from 128 MiB by more than 1 MiB".into(),
                    );
                }
                for (feature, mode) in [
                    ("panic-probe", Probe::Panic),
                    ("fault-write-probe", Probe::WriteProtection),
                    ("fault-unmapped-probe", Probe::RemovedLoaderAlias),
                    ("fault-execute-probe", Probe::ExecuteProtection),
                    ("fault-window-unmapped-probe", Probe::RetiredWindow),
                    ("fault-window-execute-probe", Probe::WindowExecuteProtection),
                    ("fault-double-probe", Probe::DoubleFault),
                    ("user-probe", Probe::UserExit),
                    ("user-kernel-read-probe", Probe::UserKernelRead),
                    ("service-fault-probe", Probe::ServiceFault),
                    ("service-restart-probe", Probe::ServiceRestart),
                    ("user-text-write-probe", Probe::UserTextWrite),
                    ("user-data-execute-probe", Probe::UserDataExecute),
                    ("invalid-user-elf-probe", Probe::InvalidUserElf),
                    ("multi-service-probe", Probe::MultiService),
                ] {
                    probe(&image(Some(feature))?, 128, mode)?;
                }
                test_fpu_context()?;
                let console_image = image(Some("serial-console-probe"))?;
                console::test(
                    &console_image,
                    &image(Some("serial-console-fault-probe"))?,
                    &image(Some("serial-console-invalid-hello-probe"))?,
                    &image(Some("serial-console-launch-fault-probe"))?,
                )?;
                console::test_keyboard(&console_image)?;
                test_desktop()?;
                console::test_domains(&image(Some("serial-console-domains-probe"))?)?;
                console::test_tenants(&image(Some("serial-console-domains-probe"))?)?;
                console::test_cpu_isolation(&image(Some("serial-console-domains-probe"))?)?;
                console::test_cpu_topology(
                    &console_image,
                    &image(Some("serial-console-no-rsdp-probe"))?,
                    &image(Some("serial-console-tlb-timeout-probe"))?,
                )?;
                if local_smp() {
                    console::test_cpu_inventory(&console_image)?;
                } else {
                    console::test_cpu_scale(&console_image)?;
                }
                test_vfs()?;
                test_vfs_data()?;
                test_volume_v2()?;
                console::test_namespaces(&image(Some("serial-console-domains-probe"))?)?;
                console::test_disk_quotas(&image(Some("serial-console-domains-probe"))?)?;
                console::test_disk_io(&image(Some("serial-console-domains-probe"))?)?;
                console::test_manager(&image(Some("serial-console-domains-probe"))?)?;
                test_gpt()?;
                test_block_cache()?;
                test_package_reclamation()?;
                console::test_network(&console_image)?;
                console::test_ipv4(&console_image)?;
                console::test_binary_storage(&console_image)?;
                let writer_feature = Some("shell-app-fault-probe");
                let writer = Path::new(OUTPUT).join("storage-writer.elf");
                let reader = Path::new(OUTPUT).join("storage-reader.npkg");
                fs::copy(artifact("nova-app", writer_feature), &writer)?;
                freestanding("build", "nova-user", None)?;
                fs::write(
                    &reader,
                    package::encode(&artifact("nova-cat", None), "storage-cat", "1.0.0".parse()?)?,
                )?;
                console::test_disk_launch(
                    &console_image,
                    &artifact("nova-echo", None),
                    &artifact("nova-app", writer_feature),
                )?;
                console::test_zero_filled_data(&console_image, &artifact("nova-bss", None))?;
                console::test_package_install(&console_image, &artifact("nova-echo", None))?;
                console::test_package_update(&console_image, &artifact("nova-echo", None), &artifact("nova-ls", None))?;
                console::test_package_dependencies(&console_image, &artifact("nova-echo", None))?;
                let udp = Path::new(OUTPUT).join("udp.elf");
                fs::copy(artifact("nova-udp", None), &udp)?;
                let udp_image = image_with_apps(Some("serial-console-udp-probe"), &[udp])?;
                console::test_udp(&udp_image)?;
                console::test_routed_udp(&udp_image)?;
                let tcp = Path::new(OUTPUT).join("tcp.elf");
                fs::copy(artifact("nova-tcp", None), &tcp)?;
                let tcp_image = image_with_apps(Some("serial-console-tcp-probe"), &[tcp])?;
                console::test_tcp(&tcp_image)?;
                let stream = Path::new(OUTPUT).join("stream.elf");
                fs::copy(artifact("nova-tcp-stream", None), &stream)?;
                let stream_image = image_with_apps(Some("serial-console-tcp-stream-probe"), &[stream])?;
                console::test_tcp_stream(&stream_image)?;
                console::test_https()?;
                console::test_repository(&artifact("nova-echo", None))?;
                console::test_repository_dependencies(&artifact("nova-echo", None), false)?;
                console::test_repository_dependencies(&artifact("nova-echo", None), true)?;
                let storage_image = image_with_apps(Some("serial-console-storage-probe"), &[writer, reader])?;
                console::test_storage_acceptance(&storage_image)?;
                release::verify_ordinary_boot(&image(None)?, false)
            }
            _ => Err("expected build, image, benchmark, test-storage-progress, run, console, console-image, desktop, check, test, test-block-cache, test-cpu-topology, test-cpu-inventory, test-cpu-scale, test-desktop, test-desktop-apps, test-desktop-boot, test-desktop-recovery, test-desktop-sdk, test-domains, test-keyboard, test-wakes, test-tenants, profile-lock, test-home-wake, test-wait-queue, test-fixed-work, fixed-work-image, test-fixed-work-image, test-task-scale, test-delivery, test-cpu-demand, test-cpu-topologies, test-periods, test-disk-wall, test-disk-reopen, test-cpu-isolation, test-namespaces, test-disk-quotas, test-disk-io, test-manager, server-image, server --volume PATH, test-server, test-manager-scale, test-files, test-settings, test-fpu-context, test-gpt, test-package-reclamation, test-shell, test-idle-shell, test-vfs, test-vfs-data, test-vfs-packages, test-volume-v2, release, package or package-info".into()),
        },
        [task, cpus, mode] if task == "profile-lock" => {
            let cpus = match cpus.as_str() {
                "4" => 4,
                "8" => 8,
                _ => return Err("profile-lock expects 4 or 8 CPUs".into()),
            };
            let observed = match mode.as_str() {
                "observed" => true,
                "unobserved" => false,
                _ => return Err("profile-lock expects observed or unobserved".into()),
            };
            console::profile_case(&image(Some("lock-profile"))?, cpus, observed)
        }
        [task, path] if task == "sdk-init" => {
            let destination = invoked_from.join(path);
            window_sdk::initialize(&destination)?;
            println!("Created NovaOS window example at {}", destination.display());
            Ok(())
        }
        [task, path] if task == "test-desktop-sdk" => test_desktop_sdk(Some(&invoked_from.join(path))),
        [task, root, output] if task == "https-client" => {
            https::build(&invoked_from.join(root), &invoked_from.join(output))
        }
        [task, root, key, output] if task == "repo-client" => https::build_repository(
            &invoked_from.join(root), &invoked_from.join(key), &invoked_from.join(output),
        ),
        [task, directory, key, inputs @ ..] if task == "repo-build" => {
            let (validity, inputs) = match inputs {
                [flag, from, until, packages @ ..] if flag == "--validity" => {
                    (Some(repository::Validity::parse(from, until)?), packages)
                }
                [flag, ..] if flag == "--validity" => return Err("expected --validity FROM UNTIL".into()),
                packages => (None, packages),
            };
            let inputs: Vec<_> = inputs.iter().map(|path| invoked_from.join(path)).collect();
            repository::build(&invoked_from.join(directory), &invoked_from.join(key), &inputs, validity)
        }
        [task, directory, key, disk, name, version, destination] if task == "repo-stage" => repository::stage(
            &invoked_from.join(directory),
            &invoked_from.join(key),
            &invoked_from.join(disk),
            name,
            version.parse()?,
            destination,
        ),
        [task, url, key, disk, name, version, destination] if task == "repo-fetch" => repository::HttpsRepository::new(url)?.fetch(
            &invoked_from.join(key),
            &invoked_from.join(disk),
            name,
            version.parse()?,
            destination,
        ),
        [task, disk, name, input] if task == "binary-put" => storage::put_binary(
            &invoked_from.join(disk),
            name,
            &invoked_from.join(input),
        ),
        [task, path, options @ ..] if task == "vfs-create" => {
            let (format, version) = volume_options(options)?;
            vfs_disk::create_version(&invoked_from.join(path), format, version)
        }
        [task, source, target, options @ ..] if task == "vfs-migrate" => {
            // The target is always version 2, 64 MiB unless --size says.
            let (format, version) = volume_options(options)?;
            let bytes = match version {
                vfs_disk::Version::V2(bytes) => bytes,
                vfs_disk::Version::V1 => vfs_disk::V2_BYTES,
            };
            vfs_disk::migrate(&invoked_from.join(source), &invoked_from.join(target), format, bytes)
        }
        [task, path, name] if task == "binary-remove" => vfs_disk::remove_binary(&invoked_from.join(path), name),
        [task, source, target] if task == "vfs-import" => {
            vfs_disk::import_legacy(&invoked_from.join(source), &invoked_from.join(target), vfs_disk::Format::Raw)
        }
        [task, source, target, option] if task == "vfs-import" && option == "--gpt" => {
            vfs_disk::import_legacy(&invoked_from.join(source), &invoked_from.join(target), vfs_disk::Format::Gpt)
        }
        [task, name, version, input, output, options @ ..] if task == "package" => package::build(
            &invoked_from.join(input),
            &invoked_from.join(output),
            name,
            version.parse()?,
            options,
        ),
        [task, path] if task == "package-info" => package::inspect(&invoked_from.join(path)),
        [task, flag, path] if task == "server" && flag == "--volume" => {
            let path = invoked_from.join(path);
            boot_console("server", &[], None, Some((&path, false)), "none", None)
        }
        [task, flag] if task == "run" && flag == "--display" => run_image("default"),
        [task, apps @ ..] if matches!(task.as_str(), "console" | "console-image" | "desktop") => {
            let launch = task != "console-image";
            let (display, apps) = if task == "desktop" {
                ("default", apps)
            } else if task == "console" && apps.first().is_some_and(|arg| arg == "--display") {
                ("default", &apps[1..])
            } else {
                ("none", apps)
            };
            let network = if launch {
                match apps.first().map(String::as_str) {
                    Some("--net") => Some(DEFAULT_NETWORK),
                    Some("--net-host") => Some(HOST_NETWORK),
                    _ => None,
                }
            } else {
                None
            };
            let apps = if network.is_some() { &apps[1..] } else { apps };
            let (mut data_disk, mut volume, mut ata_volume, mut apps) = (None, None, false, apps);
            if launch {
                loop {
                    let destination = match apps.first().map(String::as_str) {
                        Some("--disk") => &mut data_disk,
                        Some("--volume" | "--volume-ata") => {
                            ata_volume = apps[0] == "--volume-ata";
                            &mut volume
                        }
                        _ => break,
                    };
                    let (path, rest) = apps[1..].split_first().ok_or("expected a disk image path")?;
                    if destination.replace(invoked_from.join(path)).is_some() {
                        return Err("each disk option must be supplied at most once".into());
                    }
                    apps = rest;
                }
            }
            let apps: Vec<_> = apps.iter().map(|path| invoked_from.join(path)).collect();
            let volume = volume.as_deref().map(|path| (path, ata_volume));
            if task == "desktop" {
                run_desktop(&apps, data_disk.as_deref(), volume, network)
            } else if task == "console" {
                run_console(&apps, data_disk.as_deref(), volume, display, network)
            } else {
                image_with_apps(Some("serial-console"), &apps).map(|_| ())
            }
        }
        _ => Err("usage: cargo xtask <build|image|run [--display]|console [--display] [--net|--net-host] [--disk PATH] [--volume PATH|--volume-ata PATH] [APP ...]|console-image [APP ...]|desktop [--net|--net-host] [--disk PATH] [--volume PATH|--volume-ata PATH] [APP ...]|sdk-init DIR|test-desktop-sdk [PACKAGE]|package NAME VERSION ELF OUTPUT.npkg [--requires NAME=VERSION]...|package-info PATH|https-client ROOT.der OUTPUT.elf|repo-client ROOT.der PUBLIC.pem OUTPUT.elf|repo-build DIR PRIVATE_KEY [--validity FROM UNTIL] NPKG...|repo-stage DIR PUBLIC_KEY DISK NAME VERSION DEST.npkg|repo-fetch HTTPS_URL PUBLIC_KEY DISK NAME VERSION DEST.npkg|binary-put DISK NAME INPUT|binary-remove VOLUME NAME|vfs-create PATH [--gpt] [--v2] [--size BYTES]|vfs-migrate V1.img V2.img [--gpt] [--size BYTES]|vfs-import SOURCE TARGET [--gpt]|check|test|release>".into()),
    }
}

fn run_image(display: &str) -> Result<()> {
    checked(qemu_with_display(&image(None)?, 128, display)?.args(["-serial", "mon:stdio"]))
}

/// Boot the console image in a QEMU window with its loader entry asking
/// the kernel to start the desktop. Leaving the desktop returns to `nova>`.
fn run_desktop(
    apps: &[PathBuf],
    data_disk: Option<&Path>,
    volume: Option<(&Path, bool)>,
    network: Option<&str>,
) -> Result<()> {
    boot_console(DESKTOP_BOOT, apps, data_disk, volume, "default", network)
}

fn run_console(
    apps: &[PathBuf],
    data_disk: Option<&Path>,
    volume: Option<(&Path, bool)>,
    display: &str,
    network: Option<&str>,
) -> Result<()> {
    boot_console("serial-console", apps, data_disk, volume, display, network)
}

fn boot_console(
    image: &str,
    apps: &[PathBuf],
    data_disk: Option<&Path>,
    volume: Option<(&Path, bool)>,
    display: &str,
    network: Option<&str>,
) -> Result<()> {
    let backing = data_disk.map(storage::prepare).transpose()?;
    let _disk_lock = backing.as_deref().map(storage::lock_disk).transpose()?;
    let (volume, ata_volume) = volume.map_or((None, false), |(path, ata)| (Some(path), ata));
    let volume = volume.map(storage::disk_path).transpose()?;
    let _volume_lock = volume.as_deref().map(storage::lock_disk).transpose()?;
    if let Some(volume) = &volume {
        let opened = vfs_disk::open(volume)?;
        if image == "server" && !matches!(opened, nova_abi::storage::data_volume::DataVolume::V2(_))
        {
            return Err("server needs a V2 data volume".into());
        }
    }
    let mut command = qemu_with_display(&image_with_apps(Some(image), apps)?, 128, display)?;
    if let Some(backing) = backing {
        storage::attach(&mut command, &backing)?;
    }
    if let Some(volume) = volume {
        if ata_volume {
            storage::attach_vfs_ata(&mut command, &volume)?;
        } else {
            storage::attach_vfs(&mut command, &volume)?;
        }
    }
    if let Some(backend) = network {
        attach_network(&mut command, backend);
    }
    checked(command.args(["-serial", "mon:stdio"]))
}

/// Read the first line a test fixture prints, such as its listening port.
/// A fixture that never reports fails the test instead of blocking it; the
/// caller's guard then kills the fixture, which ends the reader thread.
pub(crate) fn fixture_line(stdout: ChildStdout) -> Result<String> {
    const LIMIT: Duration = Duration::from_secs(30);
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let mut line = String::new();
        let result = BufReader::new(stdout).read_line(&mut line).map(|_| line);
        let _ = sender.send(result);
    });
    match receiver.recv_timeout(LIMIT) {
        Ok(Ok(line)) if !line.is_empty() => Ok(line),
        Ok(Ok(_)) => Err("test fixture exited before reporting".into()),
        Ok(Err(error)) => Err(error.into()),
        Err(_) => Err(format!("test fixture did not report within {} s", LIMIT.as_secs()).into()),
    }
}

/// The options of `vfs-create` and `vfs-migrate`: `--gpt`, `--v2` and
/// `--size BYTES`, which implies version 2.
fn volume_options(options: &[String]) -> Result<(vfs_disk::Format, vfs_disk::Version)> {
    let mut format = vfs_disk::Format::Raw;
    let mut v2 = false;
    let mut bytes = vfs_disk::V2_BYTES;
    let mut options = options.iter();
    while let Some(option) = options.next() {
        match option.as_str() {
            "--gpt" => format = vfs_disk::Format::Gpt,
            "--v2" => v2 = true,
            "--size" => {
                bytes = options.next().ok_or("--size needs a byte count")?.parse()?;
                v2 = true;
            }
            other => return Err(format!("unknown volume option {other}").into()),
        }
    }
    let version = if v2 {
        vfs_disk::Version::V2(bytes)
    } else {
        vfs_disk::Version::V1
    };
    Ok((format, version))
}
