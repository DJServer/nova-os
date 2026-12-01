use std::{
    env,
    error::Error,
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const TARGET: &str = "x86_64-unknown-none";
const OUTPUT: &str = "target/genesis";
const EFI: &str = "boot/vendor/limine/BOOTX64.EFI";
const MIB: u64 = 1024 * 1024;
const FRAME_SIZE: u64 = 4096;

fn checked(command: &mut Command) -> Result<()> {
    let status = command.status()?;
    if !status.success() {
        return Err(format!("{command:?} exited with {status}").into());
    }
    Ok(())
}

fn cargo() -> Command {
    let mut cmd = Command::new(env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
    cmd.env("CARGO_TARGET_DIR", "target");
    cmd
}

fn build_dir(feature: Option<&str>) -> PathBuf {
    match feature {
        Some(f) => Path::new(OUTPUT).join("build").join(f),
        None => PathBuf::from("target"),
    }
}

fn kernel(action: &str, feature: Option<&str>) -> Result<()> {
    let mut cmd = cargo();
    cmd.env("CARGO_TARGET_DIR", build_dir(feature));
    cmd.args([
        action,
        "--locked",
        "--release",
        "--target",
        TARGET,
        "-p",
        "nova-kernel",
    ]);
    if let Some(f) = feature {
        cmd.args(["--features", f]);
    }
    if action == "clippy" {
        cmd.args(["--", "-D", "warnings"]);
    }
    checked(&mut cmd)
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
    kernel("build", feature)?;
    let name = feature.unwrap_or("novaos");
    let img = Path::new(OUTPUT).join("staging.img");
    fs::File::create(&img)?.set_len(16 * 1024 * 1024)?;
    mtool("mformat", &img, &["-N", "0x4e4f5641", "-v", "NOVAOS", "::"])?;
    mtool("mmd", &img, &["::/EFI", "::/EFI/BOOT"])?;
    for (src, dst) in [
        (EFI, "::/EFI/BOOT/BOOTX64.EFI"),
        ("boot/vendor/limine/LICENSE", "::/LIMINE.LIC"),
        ("LICENSE", "::/NOVAOS.LIC"),
        ("boot/limine.conf", "::/limine.conf"),
    ] {
        mtool("mcopy", &img, &[src, dst])?;
    }
    let elf = build_dir(feature).join(TARGET).join("release/nova-kernel");
    mtool(
        "mcopy",
        &img,
        &[elf.to_str().ok_or("invalid ELF path")?, "::/kernel.elf"],
    )?;
    let dest = Path::new(OUTPUT).join(format!("{name}.img"));
    fs::rename(img, &dest)?;
    println!("Image {}", dest.display());
    Ok(dest)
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
        "1",
        "-display",
        "none",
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

fn probe(img: &Path, ram: u32, panic: bool) -> Result<u64> {
    let log = img.with_extension(format!("{ram}.serial"));
    fs::File::create(&log)?;
    let mut vm = qemu(img, ram)?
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
    if status.code() != Some(if panic { 35 } else { 33 }) {
        return Err("unexpected QEMU exit".into());
    }
    let banner = format!("NovaOS {} x86_64", env!("CARGO_PKG_VERSION"));
    let (_, kernel_log) = serial.split_once(&banner).ok_or("missing kernel banner")?;
    let line = kernel_log
        .lines()
        .find_map(|line| line.strip_prefix("Memory map: "))
        .ok_or("missing memory report")?;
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
    let probe_report = format!("Frame probe: {frames} frames, exhausted");
    if !panic && !kernel_log.lines().any(|line| line == probe_report) {
        return Err("missing or inconsistent frame probe report".into());
    }
    if kernel_log.contains("PANIC:") != panic
        || (panic && !kernel_log.contains("Genesis panic probe"))
    {
        return Err("unexpected panic diagnostics".into());
    }
    Ok(usable)
}

fn main() -> Result<()> {
    env::set_current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))?;
    fs::create_dir_all(OUTPUT)?;
    let lock = fs::File::create(Path::new(OUTPUT).join("xtask.lock"))?;
    lock.lock()?;
    match env::args().skip(1).collect::<Vec<_>>().as_slice() {
        [task] => match task.as_str() {
            "build" => kernel("build", None),
            "image" => image(None).map(|_| ()),
            "run" => checked(qemu(&image(None)?, 128)?.args(["-serial", "mon:stdio"])),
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
                for feature in [None, Some("smoke"), Some("panic-probe")] {
                    kernel("clippy", feature)?;
                }
                Ok(())
            }
            "test" => {
                checked(cargo().args(["test", "--locked"]))?;
                let smoke = image(Some("smoke"))?;
                let small = probe(&smoke, 128, false)?;
                let large = probe(&smoke, 256, false)?;
                if large.abs_diff(small + 128 * MIB) > MIB {
                    return Err(
                        "usable memory growth differs from 128 MiB by more than 1 MiB".into(),
                    );
                }
                probe(&image(Some("panic-probe"))?, 128, true)?;
                Ok(())
            }
            _ => Err("expected build, image, run, check or test".into()),
        },
        _ => Err("usage: cargo xtask <build|image|run|check|test>".into()),
    }
}
