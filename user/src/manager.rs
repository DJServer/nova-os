//! The resource manager that the boot console's `run manager` starts (ADR
//! 0131). It holds the root domain's capability and keeps tenants from the
//! configuration at `/data/manager/tenants.conf`. At start it creates each
//! configured tenant's domain, sets its memory, CPU, disk space and disk
//! I/O quotas, binds it to `/data/tenants/NAME` with its owner and starts
//! its workload, an installed package, in it. It then reads commands from
//! the console while the tenants run:
//!
//! - `list` shows the tenants and their settings.
//! - `usage` reports what each tenant uses.
//! - `create NAME PACKAGE [SETTING ...]` adds a tenant and starts it.
//! - `set NAME SETTING ...` changes a running tenant's settings.
//! - `destroy NAME` stops a tenant and removes its records.
//! - `retry` resumes pending removal.
//! - `reconcile OWNER` releases an explicitly reviewed empty reservation.
//! - `quit` stops the manager and every tenant; the configuration stays.
//!
//! A setting is `frames=G:L`, `cpu=G:L` (microseconds per period),
//! `weight=W`, `blocks=G:L`, `records=L`, `io=G:L` (requests per period) or
//! `sectors=G:L`, with a limit of zero for none where the kernel allows it.
//! The configuration also keeps the device's I/O capacity, set with
//! `capacity REQUESTS SECTORS`. See ADR 0133 for staging,
//! publication and recovery.

#![no_std]
#![no_main]

use core::fmt::{self, Write};
use nova_abi::user::{DISK_BLOCKS, DISK_RECORDS, IO_REQUESTS, IO_SECTORS, TASK_DENIED};
use nova_user::{
    console::Console,
    domain,
    process::Args,
    vfs::{self, Handle},
};

nova_user::entry!(main);
// The configuration's text, the tenant table and fixed path buffers live on the stack.
nova_user::stack_size!(256 * 1024);

/// The manager's capability slot for the root domain.
const ROOT: u64 = 0;
const DIRECTORY: &str = "/data/manager";
const CONFIGURATION: &str = "/data/manager/tenants.conf";
const PENDING: &str = "/data/manager/pending";
const STAGE: &str = "/data/manager/tenants.tmp";
const REPLACEMENT: &str = "/data/manager/tenants.new";
const TENANTS: &str = "/data/tenants";
const HEADER: &str = "nova-tenants 1";
/// Tenants the manager keeps.
const MAX_TENANTS: usize = 64;
/// The longest tenant name, so that `/data/tenants/NAME` stays short.
const MAX_TENANT_NAME: usize = 16;
const MAX_PACKAGE_NAME: usize = nova_abi::package::MAX_NAME;
/// The configuration's largest size: a header, a capacity line, an owner
/// line and one line per tenant.
const TEXT_BYTES: usize = (MAX_TENANTS + 1) * LINE_BYTES;
const LINE_BYTES: usize = 512;
/// The first owner the manager assigns; lower owners belong to the system
/// and to the supervisor's scenarios.
const FIRST_OWNER: u64 = 1000;

fn main(_: Args<'_>) -> u64 {
    match run() {
        Ok(()) => 0,
        Err(reason) => {
            say(format_args!("Manager: FAILED: {reason}"));
            1
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct Pair {
    guarantee: u64,
    limit: u64,
}

/// A short ASCII name held in place.
#[derive(Clone, Copy)]
struct Name<const N: usize> {
    bytes: [u8; N],
    length: u8,
}

impl<const N: usize> Name<N> {
    fn new(text: &str) -> Option<Self> {
        if text.len() > N || !nova_abi::ramfs::valid_name(text) {
            return None;
        }
        let mut bytes = [0; N];
        bytes[..text.len()].copy_from_slice(text.as_bytes());
        Some(Self {
            bytes,
            length: text.len() as u8,
        })
    }

    fn text(&self) -> &str {
        core::str::from_utf8(&self.bytes[..usize::from(self.length)]).unwrap_or("?")
    }
}

/// A tenant's configuration.
#[derive(Clone, Copy)]
struct Spec {
    name: Name<MAX_TENANT_NAME>,
    package: Name<MAX_PACKAGE_NAME>,
    subdomain: bool,
    owner: u64,
    frames: Option<Pair>,
    cpu: Option<Pair>,
    weight: Option<u64>,
    blocks: Option<Pair>,
    records: Option<u64>,
    io: Option<Pair>,
    sectors: Option<Pair>,
}

/// A running tenant: its domain's capability slot and its workload.
#[derive(Clone, Copy)]
struct Live {
    slot: u64,
    task: u64,
}

#[derive(Clone, Copy)]
struct Tenant {
    spec: Spec,
    live: Option<Live>,
}

#[derive(Clone, Copy)]
struct Manager {
    review_required: bool,
    cleanup: Option<(Name<MAX_TENANT_NAME>, u64)>,
    tenants: [Option<Tenant>; MAX_TENANTS],
    /// The device's I/O capacity per period, in requests and sectors.
    capacity: Option<Pair>,
    /// The next owner to assign; owners are never reused.
    next_owner: u64,
}

// Bound the live table and each copy made before publication. Two
// tables and one configuration together use at most 81 KiB of the
// manager's 256 KiB stack, excluding frames and compiler temporaries.
const _: () = assert!(core::mem::size_of::<Manager>() <= 24 * 1024);
const _: () = assert!(TEXT_BYTES <= 33 * 1024);

/// A fixed buffer that formatted text goes into.
struct Text<const N: usize> {
    bytes: [u8; N],
    length: usize,
}

impl<const N: usize> Text<N> {
    const fn new() -> Self {
        Self {
            bytes: [0; N],
            length: 0,
        }
    }

    fn as_bytes(&self) -> &[u8] {
        &self.bytes[..self.length]
    }
}

impl<const N: usize> Write for Text<N> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        let end = self.length + text.len();
        self.bytes
            .get_mut(self.length..end)
            .ok_or(fmt::Error)?
            .copy_from_slice(text.as_bytes());
        self.length = end;
        Ok(())
    }
}

#[inline(never)]
fn run() -> Result<(), &'static str> {
    let mut manager = Manager {
        tenants: [None; MAX_TENANTS],
        capacity: None,
        next_owner: FIRST_OWNER,
        review_required: false,
        cleanup: None,
    };
    for path in [DIRECTORY, TENANTS] {
        match vfs::create_directory(path) {
            Ok(()) | Err(vfs::Error::Exists) => {}
            Err(_) => return Err("the manager's directories are unavailable"),
        }
    }
    confined()?;
    // Pending workloads have never run. Only an empty directory may be
    // left here by a crash before publication.
    match vfs::remove(PENDING) {
        Ok(()) | Err(vfs::Error::NotFound) => {}
        Err(_) => return Err("cannot reclaim the pending namespace"),
    }
    let loaded = manager.load()?;
    if let Some(capacity) = manager.capacity {
        apply_capacity(capacity).map_err(|_| "the configured I/O capacity was refused")?;
    }
    let mut started = 0;
    for tenant in manager.tenants.iter_mut().flatten() {
        match start(&tenant.spec, false) {
            Ok(live) => {
                tenant.live = Some(live);
                started += 1;
                report_start(&tenant.spec, live);
            }
            Err(refusal) => {
                say(format_args!(
                    "Tenant {} refused: status {}.",
                    tenant.spec.name.text(),
                    refusal.status
                ));
            }
        }
    }
    say(format_args!(
        "Manager: {started} of {loaded} tenants started from {CONFIGURATION}."
    ));
    if manager.cleanup.is_some()
        && let Err(reason) = manager.resume_cleanup(0)
    {
        say(format_args!("Manager: {reason}."));
    }
    manager.serve()
}

impl Manager {
    /// Read the configuration, or its replacement if a save stopped before
    /// the rename. Return the tenants it holds.
    #[inline(never)]
    fn load(&mut self) -> Result<usize, &'static str> {
        let mut text = Text::<TEXT_BYTES>::new();
        let read = read_file(CONFIGURATION, &mut text);
        let read = match read {
            Err(vfs::Error::NotFound) => {
                text.length = 0;
                match read_file(REPLACEMENT, &mut text) {
                    Err(vfs::Error::NotFound) => return Ok(0),
                    Ok(()) => vfs::rename(REPLACEMENT, CONFIGURATION),
                    other => other,
                }
            }
            other => other,
        };
        read.map_err(|_| "the configuration cannot be read")?;
        let text =
            core::str::from_utf8(text.as_bytes()).map_err(|_| "the configuration is not text")?;
        let mut lines = text.lines();
        if lines.next() != Some(HEADER) {
            return Err("the configuration has an unknown header");
        }
        let mut count = 0;
        for (number, line) in lines.enumerate() {
            let mut words = line.split(' ').filter(|word| !word.is_empty());
            let parsed = match words.next() {
                None => Ok(()),
                Some("cleanup") => {
                    let name = words
                        .next()
                        .and_then(Name::new)
                        .ok_or("invalid cleanup name")?;
                    let owner = words
                        .next()
                        .and_then(|w| w.parse().ok())
                        .ok_or("invalid cleanup owner")?;
                    if words.next().is_some() || self.cleanup.replace((name, owner)).is_some() {
                        return Err("ambiguous cleanup");
                    }
                    Ok(())
                }
                Some("owners") => words
                    .next()
                    .and_then(|word| word.parse().ok())
                    .map(|next| self.next_owner = self.next_owner.max(next))
                    .ok_or(()),
                Some("capacity") => {
                    parse_capacity(&mut words).map(|pair| self.capacity = Some(pair))
                }
                Some("tenant") => parse_tenant(words).and_then(|spec| {
                    self.next_owner = self.next_owner.max(spec.owner.checked_add(1).ok_or(())?);
                    self.insert(spec).map(|_| count += 1).map_err(|_| ())
                }),
                Some(_) => Err(()),
            };
            if parsed.is_err() {
                self.review_required = true;
                say(format_args!(
                    "Manager: configuration line {} ignored.",
                    number + 2
                ));
            }
        }
        if let Some((name, owner)) = self.cleanup
            && (self.review_required
                || !(FIRST_OWNER..self.next_owner).contains(&owner)
                || self.find(name.text()).is_some()
                || self.tenants.iter().flatten().any(|t| t.spec.owner == owner))
        {
            return Err("conflicting cleanup identity");
        }
        Ok(count)
    }

    /// Only the manager writes these paths. Neither loader reads STAGE.
    #[inline(never)]
    fn stage(&self) -> Result<(), &'static str> {
        let mut text = Text::<TEXT_BYTES>::new();
        self.format(&mut text)
            .map_err(|_| "the configuration is too long")?;
        // load promotes a sole replacement before accepting commands.
        match vfs::remove(REPLACEMENT) {
            Ok(()) | Err(vfs::Error::NotFound) => {}
            Err(_) => return Err("cannot retire the previous generation"),
        }
        match vfs::remove(STAGE) {
            Ok(()) | Err(vfs::Error::NotFound) => {}
            Err(_) => return Err("the old staging file cannot be removed"),
        }
        vfs::create_file(STAGE).map_err(|_| "the staging file cannot be created")?;
        {
            let mut file =
                Handle::open(STAGE, vfs::WRITE).map_err(|_| "the staging file cannot be opened")?;
            nova_abi::vfs::write_all(
                text.as_bytes(),
                |bytes| {
                    file.write(bytes)
                        .map_err(|_| "the staging file cannot be written")
                },
                "invalid staging write length",
            )?;
        }
        Ok(())
    }

    fn format(&self, text: &mut impl Write) -> fmt::Result {
        writeln!(text, "{HEADER}")?;
        writeln!(text, "owners {}", self.next_owner)?;
        if let Some((name, owner)) = self.cleanup {
            writeln!(text, "cleanup {} {owner}", name.text())?;
        }
        if let Some(capacity) = self.capacity {
            writeln!(text, "capacity {} {}", capacity.guarantee, capacity.limit)?;
        }
        for tenant in self.tenants.iter().flatten() {
            write!(text, "tenant ")?;
            write_spec(text, &tenant.spec)?;
            writeln!(text)?;
        }
        Ok(())
    }

    fn insert(&mut self, spec: Spec) -> Result<usize, &'static str> {
        if self
            .tenants
            .iter()
            .flatten()
            .any(|t| t.spec.owner == spec.owner)
        {
            return Err("duplicate owner");
        }
        if self.find(spec.name.text()).is_some() {
            return Err("the tenant exists");
        }
        let index = self
            .tenants
            .iter()
            .position(Option::is_none)
            .ok_or("the manager holds its most tenants")?;
        self.tenants[index] = Some(Tenant { spec, live: None });
        Ok(index)
    }

    fn find(&self, name: &str) -> Option<usize> {
        self.tenants
            .iter()
            .position(|tenant| tenant.is_some_and(|tenant| tenant.spec.name.text() == name))
    }

    /// Read and run commands until `quit`. Tenants run while the manager
    /// waits for input.
    #[inline(never)]
    fn serve(&mut self) -> Result<(), &'static str> {
        let mut line = [0_u8; LINE_BYTES];
        let mut length = 0;
        let mut overlong = false;
        prompt();
        loop {
            let input = if self.tenants.iter().all(Option::is_none) {
                domain::wait_console().map(Some)
            } else {
                domain::poll_console()
            };
            let byte = match input {
                Ok(Some(byte)) => byte,
                Ok(None) => {
                    domain::yield_now();
                    continue;
                }
                Err(_) => return Err("the console cannot be read"),
            };
            match byte {
                b'\r' | b'\n' => {
                    say(format_args!(""));
                    let command = core::str::from_utf8(&line[..length]).unwrap_or("");
                    if overlong {
                        say(format_args!("The command is too long."));
                    } else if command.trim() == "quit" {
                        say(format_args!("Manager: stopping every tenant."));
                        return Ok(());
                    } else {
                        self.command(command.trim());
                    }
                    length = 0;
                    overlong = false;
                    prompt();
                }
                0x08 | 0x7f => length = length.saturating_sub(1),
                0x20..=0x7e => {
                    if length == line.len() {
                        overlong = true;
                    } else {
                        line[length] = byte;
                        length += 1;
                        let mut echo = [0; 4];
                        let _ = Console.write_str((byte as char).encode_utf8(&mut echo));
                    }
                }
                _ => {}
            }
        }
    }

    #[inline(never)]
    fn command(&mut self, command: &str) {
        let mut words = command.split(' ').filter(|word| !word.is_empty());
        let result = match words.next() {
            None => Ok(()),
            Some("help") => {
                say(format_args!(
                    "Commands: list, usage, create NAME PACKAGE [SETTING ...], set NAME SETTING ..., \
                     destroy NAME, retry, reconcile OWNER, capacity REQUESTS SECTORS, quit."
                ));
                Ok(())
            }
            Some("list") => {
                self.list();
                Ok(())
            }
            Some("usage") => {
                self.usage();
                Ok(())
            }
            Some("retry") => self.resume_cleanup(0),
            Some(_) if self.cleanup.is_some() => Err("cleanup pending, use retry"),
            Some("destroy" | "reconcile") if self.review_required => {
                Err("review invalid configuration before removal")
            }
            Some("reconcile") => self.reconcile(words),
            Some("create") => self.create(words),
            Some("set") => self.set(words),
            Some("destroy") => self.destroy(words),
            Some("capacity") => self.set_capacity(words),
            Some(_) => Err("unknown command; enter help"),
        };
        if let Err(reason) = result {
            say(format_args!("Refused: {reason}."));
        }
    }

    fn list(&self) {
        if let Some((name, owner)) = self.cleanup {
            say(format_args!(
                "Cleanup pending: {} owner {owner}.",
                name.text()
            ));
        }
        let mut any = false;
        for tenant in self.tenants.iter().flatten() {
            any = true;
            let mut line = Text::<LINE_BYTES>::new();
            if write_spec(&mut line, &tenant.spec).is_err() {
                say(format_args!("Manager: FAILED: record too long."));
                continue;
            }
            if tenant.spec.subdomain
                && let Some(live) = tenant.live
                && let Ok(q) = domain::query(live.slot)
            {
                say(format_args!(
                    "Subtree {} domains={}",
                    tenant.spec.name.text(),
                    q.domains
                ));
            }
            let line = core::str::from_utf8(line.as_bytes()).unwrap_or("?");
            if let Some(live) = tenant.live
                && let (Ok(q), Ok(weight)) =
                    (domain::quotas(live.slot), domain::cpu_weight(live.slot, 0))
            {
                say(format_args!(
                    "Live {} frames={}:{} weight={weight}",
                    tenant.spec.name.text(),
                    q.guarantee,
                    q.limit
                ));
            }
            match tenant.live {
                // A workload that ended, or faulted, leaves its domain
                // without tasks until the tenant is destroyed.
                Some(live) if domain::query(live.slot).is_ok_and(|usage| usage.tasks > 0) => {
                    say(format_args!("Tenant {line} running task {}", live.task));
                }
                Some(live) => {
                    say(format_args!("Tenant {line} ended task {}", live.task));
                }
                None => {
                    say(format_args!("Tenant {line} stopped"));
                }
            }
        }
        if !any {
            say(format_args!("No tenants."));
        }
    }

    #[inline(never)]
    fn usage(&self) {
        for tenant in self.tenants.iter().flatten() {
            let Some(live) = tenant.live else {
                continue;
            };
            let slot = live.slot;
            let pair = |result: Result<(u64, u64), u64>| result.map_or(0, |(used, _)| used);
            say(format_args!(
                "Usage {}: tasks {}, frames {}, cpu {} us, blocks {}, records {}, io {} requests {} sectors.",
                tenant.spec.name.text(),
                domain::query(slot).map_or(0, |usage| usage.tasks),
                domain::memory(slot).map_or(0, |memory| memory.total),
                domain::time(slot).map_or(0, |time| time.total / 1000),
                pair(domain::disk_usage(slot, DISK_BLOCKS)),
                pair(domain::disk_usage(slot, DISK_RECORDS)),
                pair(domain::io_usage(slot, IO_REQUESTS)),
                pair(domain::io_usage(slot, IO_SECTORS)),
            ));
        }
    }

    #[inline(never)]
    fn create<'a>(&mut self, mut words: impl Iterator<Item = &'a str>) -> Result<(), &'static str> {
        let name = words.next().ok_or("create needs a name and a package")?;
        let package = words.next().ok_or("create needs a name and a package")?;
        let mut spec = Spec {
            name: Name::new(name).ok_or("the tenant name is invalid")?,
            package: Name::new(package).ok_or("the package name is invalid")?,
            subdomain: false,
            owner: self.next_owner,
            frames: None,
            cpu: None,
            weight: None,
            blocks: None,
            records: None,
            io: None,
            sectors: None,
        };
        for word in words {
            apply_word(&mut spec, word).map_err(|_| "a setting is invalid")?;
        }
        if self.find(name).is_some() {
            return Err("the tenant exists");
        }
        if self.tenants.iter().all(Option::is_some) {
            return Err("the manager holds its most tenants");
        }
        let mut candidate = *self;
        candidate.next_owner = self
            .next_owner
            .checked_add(1)
            .ok_or("owner space exhausted")?;
        let index = candidate.insert(spec)?;
        candidate.stage()?;
        let live = match start(&spec, true) {
            Ok(live) => live,
            Err(refusal) => {
                if refusal.bound {
                    vfs::remove(PENDING).unwrap_or_else(|_| abort_manager());
                }
                say(format_args!("Tenant {name}: status {}.", refusal.status));
                return Err("the kernel refused the tenant");
            }
        };
        candidate.tenants[index] = Some(Tenant {
            spec,
            live: Some(live),
        });
        if domain::manager_commit(live.slot, live.task, &packet(&spec, true)).is_err() {
            domain::destroy(live.slot).unwrap_or_else(|_| abort_manager());
            let _ = domain::wait(live.task);
            vfs::remove(PENDING).unwrap_or_else(|_| abort_manager());
            return Err("the kernel refused the tenant");
        }
        *self = candidate;
        say(format_args!("Tenant {name} created and saved."));
        report_start(&spec, live);
        Ok(())
    }

    #[inline(never)]
    fn set<'a>(&mut self, mut words: impl Iterator<Item = &'a str>) -> Result<(), &'static str> {
        let name = words.next().ok_or("set needs a name and settings")?;
        let index = self.find(name).ok_or("no such tenant")?;
        let tenant = self.tenants[index].ok_or("no such tenant")?;
        let mut spec = tenant.spec;
        let mut changed = Spec {
            frames: None,
            cpu: None,
            weight: None,
            blocks: None,
            records: None,
            io: None,
            sectors: None,
            ..spec
        };
        let mut any = false;
        for word in words {
            if word.starts_with("subdomain=") {
                return Err("subdomain is a creation setting");
            }
            apply_word(&mut changed, word).map_err(|_| "a setting is invalid")?;
            any = true;
        }
        if !any {
            return Err("set needs a name and settings");
        }
        let live = tenant.live.ok_or("the tenant is stopped")?;
        merge(&mut spec, &changed);
        let mut candidate = *self;
        candidate.tenants[index] = Some(Tenant { spec, ..tenant });
        candidate.stage()?;
        domain::manager_commit(live.slot, 0, &packet(&spec, false))
            .map_err(|_| "the kernel refused the setting")?;
        *self = candidate;
        say(format_args!("Tenant {name} changed and saved."));
        Ok(())
    }

    #[inline(never)]
    fn destroy<'a>(
        &mut self,
        mut words: impl Iterator<Item = &'a str>,
    ) -> Result<(), &'static str> {
        let name = words.next().ok_or("destroy needs a name")?;
        let index = self.find(name).ok_or("no such tenant")?;
        let tenant = self.tenants[index].ok_or("no such tenant")?;
        if words.next().is_some() {
            return Err("destroy needs one name");
        }
        let mut candidate = *self;
        candidate.tenants[index] = None;
        candidate.cleanup = Some((tenant.spec.name, tenant.spec.owner));
        candidate.save_table()?;
        *self = candidate;
        let mut cancelled = 0;
        if let Some(live) = tenant.live {
            cancelled = domain::destroy(live.slot)
                .unwrap_or_else(|_| abort_manager())
                .0;
            // Destroy may already have collected a cancelled child.
            match domain::wait(live.task) {
                Ok(_) | Err(nova_abi::user::TASK_NOT_FOUND) => {}
                Err(_) => abort_manager(),
            }
        }
        say(format_args!(
            "Cleanup pending: {name} owner {}.",
            tenant.spec.owner
        ));
        self.resume_cleanup(cancelled)
    }

    fn save_table(&self) -> Result<(), &'static str> {
        self.stage()?;
        domain::manager_commit(ROOT, 0, &[0; nova_abi::user::MANAGER_WORDS])
            .map_err(|_| "cannot publish cleanup state")
    }

    #[inline(never)]
    fn resume_cleanup(&mut self, cancelled: u64) -> Result<(), &'static str> {
        let (name, owner) = self.cleanup.ok_or("no pending cleanup")?;
        let name = name.text();
        let mut path = Text::<{ vfs::MAX_PATH }>::new();
        write!(path, "{TENANTS}/{name}").map_err(|_| "invalid cleanup path")?;
        let path = core::str::from_utf8(path.as_bytes()).map_err(|_| "invalid cleanup path")?;
        let mut removed = 0u64;
        loop {
            match vfs::cleanup_step(path, owner) {
                Ok(0) => {
                    removed += 1;
                    break;
                }
                Ok(1) => removed += 1,
                Ok(2) => {}
                Ok(3) => break,
                _ => return Err("cleanup pending, check owner and volume before retry"),
            }
            domain::yield_now();
        }
        let mut candidate = *self;
        candidate.cleanup = None;
        candidate.save_table()?;
        *self = candidate;
        say(format_args!(
            "Tenant {name} destroyed: {cancelled} tasks cancelled, {removed} records removed."
        ));
        Ok(())
    }

    fn reconcile<'a>(&self, mut words: impl Iterator<Item = &'a str>) -> Result<(), &'static str> {
        let owner = words
            .next()
            .and_then(|word| word.parse::<u64>().ok())
            .ok_or("reconcile needs an owner")?;
        if words.next().is_some()
            || !(FIRST_OWNER..self.next_owner).contains(&owner)
            || self.tenants.iter().flatten().any(|t| t.spec.owner == owner)
            || self.cleanup.is_some()
        {
            return Err("owner is active, pending or outside the allocation history");
        }
        vfs::cleanup_step(DIRECTORY, owner)
            .map_err(|_| "review owner records before reconciliation")?;
        say(format_args!(
            "Owner {owner}: no records or reservation remain."
        ));
        Ok(())
    }

    fn set_capacity<'a>(
        &mut self,
        mut words: impl Iterator<Item = &'a str>,
    ) -> Result<(), &'static str> {
        let capacity = parse_capacity(&mut words).map_err(|_| "capacity needs two numbers")?;
        let mut candidate = *self;
        candidate.capacity = Some(capacity);
        candidate.stage()?;
        let mut words = [0; nova_abi::user::MANAGER_WORDS];
        words[0] = 8 | 16;
        words[6] = capacity.guarantee;
        words[8] = capacity.limit;
        domain::manager_commit(ROOT, 0, &words).map_err(|_| "the kernel refused the capacity")?;
        *self = candidate;
        say(format_args!("I/O capacity set and saved."));
        Ok(())
    }
}

/// Short records fit one call. Longer records use bounded console writes.
fn say(arguments: fmt::Arguments<'_>) {
    let mut line = Text::<{ LINE_BYTES + 96 }>::new();
    if line.write_fmt(arguments).is_err() {
        line.length = 0;
        let _ = line.write_str("Manager: a line was too long.");
    }
    if line.write_str("\n").is_err() {
        abort_manager();
    }
    // The console library splits the complete record into bounded writes.
    if nova_user::console::write(core::str::from_utf8(line.as_bytes()).expect("formatted UTF-8"))
        .is_err()
    {
        nova_user::process::exit(1);
    }
}

fn prompt() {
    let _ = Console.write_str("manager> ");
}

fn report_start(spec: &Spec, live: Live) {
    say(format_args!(
        "Tenant {} started: owner {}, package {}, task {}.",
        spec.name.text(),
        spec.owner,
        spec.package.text(),
        live.task
    ));
}

fn abort_manager() -> ! {
    say(format_args!(
        "Manager: FAILED: cannot restore consistent state."
    ));
    nova_user::process::exit(1)
}

fn packet(spec: &Spec, creating: bool) -> [u64; nova_abi::user::MANAGER_WORDS] {
    let mut words = [0; nova_abi::user::MANAGER_WORDS];
    for (bit, offset, pair) in [
        (1, 1, spec.frames),
        (2, 3, spec.cpu),
        (8, 6, spec.io),
        (16, 8, spec.sectors),
    ] {
        if let Some(pair) = pair {
            words[0] |= bit;
            words[offset] = pair.guarantee;
            words[offset + 1] = pair.limit;
        }
    }
    if let Some(weight) = spec.weight {
        words[0] |= 4;
        words[5] = weight;
    }
    let blocks = spec.blocks.unwrap_or_default();
    words[10] = blocks.guarantee;
    words[11] = blocks.limit;
    words[12] = spec.records.unwrap_or_default();
    if creating {
        let name = spec.name.text().as_bytes();
        words[13] = name.len() as u64;
        for (i, &byte) in name.iter().enumerate() {
            words[14 + i / 8] |= u64::from(byte) << ((i % 8) * 8);
        }
    }
    words
}

fn apply_capacity(capacity: Pair) -> Result<(), u64> {
    domain::io(ROOT, IO_REQUESTS, capacity.guarantee, 0)?;
    domain::io(ROOT, IO_SECTORS, capacity.limit, 0)
}

/// Check, before any tenant runs, that the kernel lets the manager start a
/// package only in a tenant: never in the root domain beside it, nor as an
/// ordinary child (ADR 0131).
fn confined() -> Result<(), &'static str> {
    let name = nova_abi::desktop_apps::PackageName::new("manager-probe")
        .ok_or("the probe's name is invalid")?;
    if domain::spawn_package(ROOT, "manager-probe", "") != Err(TASK_DENIED)
        || nova_user::display::spawn_package(name) != Err(TASK_DENIED)
    {
        return Err("the kernel let the manager start a package outside a tenant");
    }
    Ok(())
}

/// Create the tenant's domain, set its quotas, bind its namespace and start
/// its workload. A refusal destroys the domain again.
#[inline(never)]
fn start(spec: &Spec, creating: bool) -> Result<Live, Refusal> {
    let (slot, _) = domain::create(ROOT).map_err(|status| Refusal {
        status,
        bound: false,
    })?;
    let mut bound = false;
    let mut started = || {
        let mut path = Text::<{ vfs::MAX_PATH }>::new();
        write!(path, "{TENANTS}/{}", spec.name.text())
            .map_err(|_| nova_abi::user::TASK_BAD_ARGUMENT)?;
        let path =
            core::str::from_utf8(path.as_bytes()).map_err(|_| nova_abi::user::TASK_BAD_ARGUMENT)?;
        // The namespace names the owner whose disk quotas follow, and every
        // quota is in place before the workload's image is charged.
        domain::namespace(slot, if creating { PENDING } else { path }, spec.owner)?;
        bound = true;
        if !creating {
            configure(slot, spec)?;
        } else if spec.subdomain {
            // Establish inheritable limits before creating the child. The
            // pending parent is destroyed on any failed publication.
            configure(
                slot,
                &Spec {
                    blocks: None,
                    records: None,
                    ..*spec
                },
            )?;
        }
        let target = if spec.subdomain {
            domain::create(slot)?.0
        } else {
            slot
        };
        if creating {
            return domain::spawn_pending(target, spec.package.text(), spec.name.text());
        }
        domain::spawn_package(target, spec.package.text(), spec.name.text())
    };
    match started() {
        Ok(task) => Ok(Live { slot, task }),
        Err(status) => {
            domain::destroy(slot).unwrap_or_else(|_| abort_manager());
            Err(Refusal { status, bound })
        }
    }
}

/// Why a tenant did not start, and whether its namespace was bound, which
/// may have created its directory.
#[derive(Clone, Copy, Debug)]
struct Refusal {
    status: u64,
    bound: bool,
}

/// Apply the settings `spec` holds to the domain in `slot`.
fn configure(slot: u64, spec: &Spec) -> Result<(), u64> {
    if let Some(frames) = spec.frames {
        domain::configure(slot, frames.guarantee, frames.limit)?;
    }
    if let Some(cpu) = spec.cpu {
        domain::configure_cpu(slot, cpu.guarantee, cpu.limit)?;
    }
    if let Some(weight) = spec.weight {
        domain::cpu_weight(slot, weight)?;
    }
    if let Some(blocks) = spec.blocks {
        domain::disk(slot, DISK_BLOCKS, blocks.guarantee, blocks.limit)?;
    }
    if let Some(records) = spec.records {
        domain::disk(slot, DISK_RECORDS, 0, records)?;
    }
    if let Some(io) = spec.io {
        domain::io(slot, IO_REQUESTS, io.guarantee, io.limit)?;
    }
    if let Some(sectors) = spec.sectors {
        domain::io(slot, IO_SECTORS, sectors.guarantee, sectors.limit)?;
    }
    Ok(())
}

fn merge(spec: &mut Spec, changed: &Spec) {
    spec.frames = changed.frames.or(spec.frames);
    spec.cpu = changed.cpu.or(spec.cpu);
    spec.weight = changed.weight.or(spec.weight);
    spec.blocks = changed.blocks.or(spec.blocks);
    spec.records = changed.records.or(spec.records);
    spec.io = changed.io.or(spec.io);
    spec.sectors = changed.sectors.or(spec.sectors);
}

fn write_spec(text: &mut impl Write, spec: &Spec) -> fmt::Result {
    write!(
        text,
        "{} package={} owner={}",
        spec.name.text(),
        spec.package.text(),
        spec.owner
    )?;
    if spec.subdomain {
        write!(text, " subdomain=1")?;
    }
    let pairs = [
        ("frames", spec.frames),
        ("cpu", spec.cpu),
        ("blocks", spec.blocks),
        ("io", spec.io),
        ("sectors", spec.sectors),
    ];
    for (key, pair) in pairs {
        if let Some(pair) = pair {
            write!(text, " {key}={}:{}", pair.guarantee, pair.limit)?;
        }
    }
    if let Some(weight) = spec.weight {
        write!(text, " weight={weight}")?;
    }
    if let Some(records) = spec.records {
        write!(text, " records={records}")?;
    }
    Ok(())
}

fn parse_tenant<'a>(mut words: impl Iterator<Item = &'a str>) -> Result<Spec, ()> {
    let name = Name::new(words.next().ok_or(())?).ok_or(())?;
    let mut package = None;
    let mut owner = None;
    let mut spec = Spec {
        name,
        package: Name::new("none").ok_or(())?,
        subdomain: false,
        owner: 0,
        frames: None,
        cpu: None,
        weight: None,
        blocks: None,
        records: None,
        io: None,
        sectors: None,
    };
    for word in words {
        match word.split_once('=') {
            Some(("package", value)) => package = Some(Name::new(value).ok_or(())?),
            Some(("owner", value)) => owner = Some(value.parse::<u64>().map_err(|_| ())?),
            _ => apply_word(&mut spec, word)?,
        }
    }
    spec.package = package.ok_or(())?;
    spec.owner = owner.filter(|&owner| owner >= FIRST_OWNER).ok_or(())?;
    Ok(spec)
}

/// Apply one `KEY=VALUE` setting to `spec`.
fn apply_word(spec: &mut Spec, word: &str) -> Result<(), ()> {
    let (key, value) = word.split_once('=').ok_or(())?;
    let number = |text: &str| text.parse::<u64>().map_err(|_| ());
    let pair = |text: &str| -> Result<Pair, ()> {
        let (guarantee, limit) = text.split_once(':').ok_or(())?;
        Ok(Pair {
            guarantee: number(guarantee)?,
            limit: number(limit)?,
        })
    };
    match key {
        "subdomain" if value == "1" => spec.subdomain = true,
        "frames" => spec.frames = Some(pair(value)?),
        "cpu" => spec.cpu = Some(pair(value)?),
        "weight" => {
            let max = nova_abi::domains::MAX_CPU_WEIGHT;
            let Ok(weight) = number(value) else {
                return Err(());
            };
            if !(1..=max).contains(&weight) {
                say(format_args!("CPU weight must be in 1..={max}."));
                return Err(());
            }
            spec.weight = Some(weight);
        }
        "blocks" => spec.blocks = Some(pair(value)?),
        "records" => spec.records = Some(number(value)?),
        "io" => spec.io = Some(pair(value)?),
        "sectors" => spec.sectors = Some(pair(value)?),
        _ => return Err(()),
    }
    Ok(())
}

fn parse_capacity<'a>(words: &mut impl Iterator<Item = &'a str>) -> Result<Pair, ()> {
    let mut number = || {
        words
            .next()
            .and_then(|word| word.parse::<u64>().ok())
            .ok_or(())
    };
    Ok(Pair {
        guarantee: number()?,
        limit: number()?,
    })
}

fn read_file<const N: usize>(path: &str, text: &mut Text<N>) -> Result<(), vfs::Error> {
    let mut file = Handle::open(path, vfs::READ)?;
    loop {
        let rest = &mut text.bytes[text.length..];
        if rest.is_empty() {
            return Err(vfs::Error::TooLong);
        }
        let read = file.read(rest)?;
        if read == 0 {
            return Ok(());
        }
        text.length += read;
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    nova_user::process::exit(101)
}
