use core::fmt::{self, Write as _};

use ed25519_dalek::{Signature, VerifyingKey};
use nova_abi::{
    package::{self, Dependencies, Version},
    ramfs,
    repository::{Entry, Index, MAX_INDEX_BYTES, SIGNATURE_BYTES, Validity, parse_index},
    storage::binary::MAX_BINARY_FILES,
    user::{
        MAX_STAGE_CHUNK, STAGE_APPLY, STAGE_BEGIN, STAGE_COMMIT, STAGE_QUERY, STAGE_QUEUE,
        STAGE_REQUIREMENTS_BYTES, STAGE_WRITE, TASK_DIRECTORY_FULL, TASK_FILE_EXISTS,
        TASK_PACKAGE_DEPENDENCY_CYCLE, TASK_PACKAGE_DEPENDENCY_UNSATISFIED,
        TASK_PACKAGE_NOT_INSTALLED, TASK_PACKAGE_VERSION_NOT_NEWER, TASK_STAGE_PACKAGE,
    },
};

use super::{
    Console, FetchError, Request, TASK_CONTROL_VECTOR, TASK_OK, TASK_UNIX_TIME, asm, fetch,
    platform_word,
};

const KEY: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/repo-key"));
const MAX_SIGNED_INDEX_BYTES: usize = SIGNATURE_BYTES + MAX_INDEX_BYTES;

#[derive(Clone, Copy)]
pub(super) struct Selection<'a> {
    name: &'a str,
    version: Version,
    destination: Option<&'a str>,
}

impl<'a> Selection<'a> {
    pub(super) fn new(name: &'a str, version: &str, destination: Option<&'a str>) -> Option<Self> {
        (package::valid_name(name)
            && destination.is_none_or(|name| ramfs::valid_name(name) && name.ends_with(".npkg")))
        .then_some(Self {
            name,
            version: version.parse().ok()?,
            destination,
        })
    }
}

enum Outcome {
    Staged,
    Installed,
    AlreadyInstalled,
}

pub(super) fn run(request: &mut Request<'_>) -> u64 {
    let Selection {
        name,
        version,
        destination,
    } = request.selection;
    match download(request) {
        Ok(Outcome::Staged) => {
            let _ = writeln!(
                Console,
                "Repository: staged {name} {version} as {}.",
                destination.expect("staging has a destination"),
            );
            0
        }
        Ok(Outcome::Installed) => {
            let _ = writeln!(Console, "Repository: installed {name} {version}.");
            0
        }
        Ok(Outcome::AlreadyInstalled) => {
            let _ = writeln!(Console, "Repository: {name} {version} already installed.");
            0
        }
        Err(error) => {
            let _ = writeln!(Console, "Repository: {error}.");
            1
        }
    }
}

fn download(request: &mut Request<'_>) -> Result<Outcome, &'static str> {
    let Selection {
        name,
        version,
        destination,
    } = request.selection;
    let key = VerifyingKey::from_bytes(KEY.try_into().map_err(|_| "missing trusted signing key")?)
        .map_err(|_| "invalid trusted signing key")?;
    let mut signed_bytes = [0; MAX_SIGNED_INDEX_BYTES];
    let mut signed = Buffer::new(&mut signed_bytes);
    fetch(
        request.host,
        "/index.nri",
        &mut request.packet,
        MAX_SIGNED_INDEX_BYTES,
        None,
        &mut |bytes| signed.append(bytes).map_err(|_| FetchError::Http),
    )
    .map_err(|error| error.message())?;
    let (signature, index) = signed
        .bytes()
        .split_at_checked(SIGNATURE_BYTES)
        .ok_or("truncated signed index")?;
    let signature = Signature::from_slice(signature).map_err(|_| "invalid index signature")?;
    key.verify_strict(index, &signature)
        .map_err(|_| "invalid index signature")?;
    let index = parse_index(index)?;
    let window = index
        .validity
        .ok_or("network repository requires a signed validity window")?;
    window.check(utc()?)?;
    let root = index
        .entries()
        .find(|entry| entry.name == name && entry.version == version)
        .ok_or("package and version absent from the signed repository")?;

    if let Some(destination) = destination {
        fetch_package(request, root, window, destination)?;
        stage_call(STAGE_COMMIT, &mut request.stage[..0]).map_err(stage_message)?;
        return Ok(Outcome::Staged);
    }
    install(request, &index, root, window)
}

fn install(
    request: &mut Request<'_>,
    index: &Index<'_>,
    root: Entry<'_>,
    window: Validity,
) -> Result<Outcome, &'static str> {
    if let Some(installed) = installed_version(request, root.name)? {
        if installed == root.version {
            return Ok(Outcome::AlreadyInstalled);
        }
        if installed > root.version {
            return Err("requested version is older than the installed package");
        }
    }

    let mut queue = [None; MAX_BINARY_FILES];
    let mut length = 1;
    queue[0] = Some((root, queue_package(request, root, window)?));
    let mut next = 0;
    while next < length {
        let (_, requirements) = queue[next].expect("queued package");
        next += 1;
        for requirement in requirements.iter() {
            let name = requirement.name();
            let minimum = requirement.minimum;
            if let Some((entry, _)) = queue[..length]
                .iter()
                .flatten()
                .find(|(entry, _)| entry.name == name)
            {
                if entry.version < minimum {
                    return Err("requested version conflicts with a dependency");
                }
                continue;
            }
            if installed_version(request, name)?.is_some_and(|version| version >= minimum) {
                continue;
            }
            let entry = index
                .entries()
                .filter(|entry| entry.name == name && entry.version >= minimum)
                .last()
                .ok_or("required package or minimum version absent from the signed repository")?;
            let slot = queue
                .get_mut(length)
                .ok_or("dependency set exceeds the data disk package limit")?;
            *slot = Some((entry, queue_package(request, entry, window)?));
            length += 1;
        }
    }

    window.check(utc()?)?;
    stage_call(STAGE_APPLY, &mut request.stage[..0]).map_err(stage_message)?;
    Ok(Outcome::Installed)
}

fn installed_version(
    request: &mut Request<'_>,
    name: &str,
) -> Result<Option<Version>, &'static str> {
    let packet = &mut request.stage[..name.len()];
    packet.copy_from_slice(name.as_bytes());
    match stage_call(STAGE_QUERY, packet) {
        Ok(word) => Ok(Some(Version::from_word(word))),
        Err(TASK_PACKAGE_NOT_INSTALLED) => Ok(None),
        Err(status) => Err(stage_message(status)),
    }
}

fn queue_package(
    request: &mut Request<'_>,
    entry: Entry<'_>,
    window: Validity,
) -> Result<Dependencies, &'static str> {
    let mut filename = [0; ramfs::MAX_NAME];
    let mut output = Buffer::new(&mut filename);
    output
        .write_str("r")
        .map_err(|_| "invalid repository filename")?;
    for byte in &entry.digest[..9] {
        write!(output, "{byte:02x}").map_err(|_| "invalid repository filename")?;
    }
    output
        .write_str(".npkg")
        .map_err(|_| "invalid repository filename")?;
    let destination =
        core::str::from_utf8(output.bytes()).map_err(|_| "invalid repository filename")?;
    fetch_package(request, entry, window, destination)?;
    let response = &mut request.stage[..STAGE_REQUIREMENTS_BYTES];
    stage_call(STAGE_QUEUE, response).map_err(stage_message)?;
    Dependencies::decode(entry.name, usize::from(response[0]), &response[1..])
}

fn fetch_package(
    request: &mut Request<'_>,
    entry: Entry<'_>,
    window: Validity,
    destination: &str,
) -> Result<(), &'static str> {
    let Entry {
        name,
        version,
        size,
        digest,
    } = entry;
    window.check(utc()?)?;
    let mut path_bytes = [0; 64];
    let mut path = Buffer::new(&mut path_bytes);
    write!(path, "/{name}-{version}.npkg").map_err(|_| "package path is too long")?;
    let path = core::str::from_utf8(path.bytes()).map_err(|_| "invalid package path")?;

    let stage = &mut request.stage;
    let mut metadata = Buffer::new(stage);
    write!(metadata, "{destination} {name} {version} {size}")
        .map_err(|_| "package metadata is too long")?;
    let length = metadata.length;
    stage_call(STAGE_BEGIN, &mut stage[..length]).map_err(stage_message)?;

    let (_, downloaded) = fetch(
        request.host,
        path,
        &mut request.packet,
        size,
        Some(size),
        &mut |bytes| {
            for chunk in bytes.chunks(MAX_STAGE_CHUNK) {
                stage[..chunk.len()].copy_from_slice(chunk);
                stage_call(STAGE_WRITE, &mut stage[..chunk.len()])
                    .map_err(|_| FetchError::Stage)?;
            }
            Ok(())
        },
    )
    .map_err(|error| error.message())?;
    if downloaded != digest {
        return Err("package SHA-256 does not match the signed index");
    }
    window.check(utc()?)
}

fn utc() -> Result<u64, &'static str> {
    platform_word(TASK_UNIX_TIME).ok_or("guest UTC clock unavailable")
}

fn stage_message(status: u64) -> &'static str {
    match status {
        TASK_DIRECTORY_FULL => "the data disk has too few free package slots",
        TASK_FILE_EXISTS => "a package source on the data disk conflicts with the download",
        TASK_PACKAGE_DEPENDENCY_CYCLE => "package dependency cycle",
        TASK_PACKAGE_DEPENDENCY_UNSATISFIED => "package dependency missing or too old",
        TASK_PACKAGE_VERSION_NOT_NEWER => {
            "requested version is not newer than the installed package"
        }
        _ => "package staging failed",
    }
}

fn stage_call(operation: u64, bytes: &mut [u8]) -> Result<u64, u64> {
    let status: u64;
    let value: u64;
    // SAFETY: Every nonempty slice points to the live ABI stack transfer buffer.
    // The kernel copies to or from it synchronously after checking the range.
    unsafe {
        asm!(
            "int {vector}", vector = const TASK_CONTROL_VECTOR,
            inlateout("rax") TASK_STAGE_PACKAGE => status,
            in("rdi") bytes.as_mut_ptr(), in("rsi") bytes.len(),
            inlateout("rdx") operation => value, options(nostack, preserves_flags)
        );
    }
    if status == TASK_OK {
        Ok(value)
    } else {
        Err(status)
    }
}

struct Buffer<'a> {
    data: &'a mut [u8],
    length: usize,
}

impl<'a> Buffer<'a> {
    fn new(data: &'a mut [u8]) -> Self {
        Self { data, length: 0 }
    }

    fn bytes(&self) -> &[u8] {
        &self.data[..self.length]
    }

    fn append(&mut self, bytes: &[u8]) -> fmt::Result {
        let end = self.length + bytes.len();
        self.data
            .get_mut(self.length..end)
            .ok_or(fmt::Error)?
            .copy_from_slice(bytes);
        self.length = end;
        Ok(())
    }
}

impl fmt::Write for Buffer<'_> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.append(text.as_bytes())
    }
}
