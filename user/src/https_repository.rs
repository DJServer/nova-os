use core::fmt::{self, Write as _};

use ed25519_dalek::{Signature, VerifyingKey};
use nova_abi::{
    package::{self, Version},
    ramfs,
    repository::{MAX_INDEX_BYTES, SIGNATURE_BYTES, parse_index},
    user::{MAX_STAGE_CHUNK, STAGE_BEGIN, STAGE_COMMIT, STAGE_WRITE, TASK_STAGE_PACKAGE},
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
    destination: &'a str,
}

impl<'a> Selection<'a> {
    pub(super) fn new(name: &'a str, version: &str, destination: &'a str) -> Option<Self> {
        (package::valid_name(name)
            && ramfs::valid_name(destination)
            && destination.ends_with(".npkg"))
        .then_some(Self {
            name,
            version: version.parse().ok()?,
            destination,
        })
    }
}

pub(super) fn run(request: &mut Request<'_>) -> u64 {
    match download(request) {
        Ok(()) => {
            let _ = writeln!(
                Console,
                "Repository: staged {} {} as {}.",
                request.selection.name, request.selection.version, request.selection.destination
            );
            0
        }
        Err(error) => {
            let _ = writeln!(Console, "Repository: {error}.");
            1
        }
    }
}

fn download(request: &mut Request<'_>) -> Result<(), &'static str> {
    let Request {
        host,
        selection:
            Selection {
                name,
                version,
                destination,
            },
        packet,
        stage,
    } = request;
    let key = VerifyingKey::from_bytes(KEY.try_into().map_err(|_| "missing trusted signing key")?)
        .map_err(|_| "invalid trusted signing key")?;
    let mut signed_bytes = [0; MAX_SIGNED_INDEX_BYTES];
    let mut signed = Buffer::new(&mut signed_bytes);
    fetch(
        host,
        "/index.nri",
        packet,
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
    let entry = index
        .entries()
        .find(|entry| entry.name == *name && entry.version == *version)
        .ok_or("package and version absent from the signed repository")?;

    let mut path_bytes = [0; 64];
    let mut path = Buffer::new(&mut path_bytes);
    write!(path, "/{name}-{version}.npkg").map_err(|_| "package path is too long")?;
    let path = core::str::from_utf8(path.bytes()).map_err(|_| "invalid package path")?;

    let mut metadata = Buffer::new(stage);
    write!(metadata, "{destination} {name} {version} {}", entry.size)
        .map_err(|_| "package metadata is too long")?;
    stage_call(STAGE_BEGIN, metadata.bytes()).map_err(|error| error.message())?;

    let (_, digest) = fetch(
        host,
        path,
        packet,
        entry.size,
        Some(entry.size),
        &mut |bytes| {
            for chunk in bytes.chunks(MAX_STAGE_CHUNK) {
                stage[..chunk.len()].copy_from_slice(chunk);
                stage_call(STAGE_WRITE, &stage[..chunk.len()])?;
            }
            Ok(())
        },
    )
    .map_err(|error| error.message())?;
    if digest != entry.digest {
        return Err("package SHA-256 does not match the signed index");
    }
    window.check(utc()?)?;
    stage_call(STAGE_COMMIT, &stage[..0]).map_err(|error| error.message())
}

fn utc() -> Result<u64, &'static str> {
    platform_word(TASK_UNIX_TIME).ok_or("guest UTC clock unavailable")
}

fn stage_call(operation: u64, bytes: &[u8]) -> Result<(), FetchError> {
    let status: u64;
    // SAFETY: Every nonempty slice points to the live ABI stack transfer buffer.
    // The kernel copies it synchronously after checking the range.
    unsafe {
        asm!(
            "int {vector}", vector = const TASK_CONTROL_VECTOR,
            inlateout("rax") TASK_STAGE_PACKAGE => status,
            in("rdi") bytes.as_ptr(), in("rsi") bytes.len(),
            inlateout("rdx") operation => _, options(nostack, preserves_flags)
        );
    }
    (status == TASK_OK).then_some(()).ok_or(FetchError::Stage)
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
