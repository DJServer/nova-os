use std::{
    fmt::Write as _,
    fs,
    io::Write as _,
    os::unix::fs::DirBuilderExt as _,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::atomic::{AtomicU64, Ordering},
};

use nova_abi::package::{MAX_PACKAGE_SIZE, Version, valid_name};

use crate::{Result, package, read_regular, storage};

const MAGIC: &str = "NOVA-REPO-1\n";
const INDEX: &str = "index.nri";
const SIGNATURE_BYTES: usize = 64;
const MAX_ENTRIES: usize = 16;
const MAX_INDEX_BYTES: usize = 2048;
const ED25519_SPKI: [u8; 12] = [0x30, 0x2a, 0x30, 5, 6, 3, 0x2b, 0x65, 0x70, 3, 0x21, 0];

struct Entry<'a> {
    name: &'a str,
    version: Version,
    size: usize,
    digest: [u8; 32],
}

impl Entry<'_> {
    fn filename(&self) -> String {
        format!("{}-{}.npkg", self.name, self.version)
    }
}

pub fn build(directory: &Path, key: &Path, inputs: &[PathBuf]) -> Result<()> {
    if !(1..=MAX_ENTRIES).contains(&inputs.len()) {
        return Err("expected 1 to 16 repository packages".into());
    }
    let packages = inputs
        .iter()
        .map(|path| read_regular(path, MAX_PACKAGE_SIZE))
        .collect::<Result<Vec<_>>>()?;
    let mut entries = inputs
        .iter()
        .zip(&packages)
        .map(|(path, bytes)| {
            let package = package::parse(path, bytes)?;
            let entry = Entry {
                name: package.name(),
                version: package.version(),
                size: bytes.len(),
                digest: sha256(bytes)?,
            };
            Ok((entry, bytes))
        })
        .collect::<Result<Vec<_>>>()?;
    entries.sort_by_key(|(entry, _)| (entry.name, entry.version));
    if entries
        .windows(2)
        .any(|pair| (pair[0].0.name, pair[0].0.version) == (pair[1].0.name, pair[1].0.version))
    {
        return Err("duplicate repository name and version".into());
    }

    let mut index = String::from(MAGIC);
    for (entry, _) in &entries {
        writeln!(
            index,
            "{} {} {} {}",
            entry.name,
            entry.version,
            entry.size,
            hex(&entry.digest)
        )?;
    }
    let public = openssl(
        Command::new("openssl")
            .args(["pkey", "-pubout", "-outform", "DER", "-in"])
            .arg(key)
            .stdin(Stdio::null())
            .output()?,
    )?;
    check_key(&public)?;
    let scratch = Scratch::new()?;
    let index_path = scratch.write("index", index.as_bytes())?;
    let signature = openssl(
        Command::new("openssl")
            .args(["pkeyutl", "-sign", "-rawin", "-inkey"])
            .arg(key)
            .arg("-in")
            .arg(&index_path)
            .stdin(Stdio::null())
            .output()?,
    )?;
    verify(&scratch, &index_path, &signature, &public)?;

    fs::create_dir(directory)?;
    for (entry, bytes) in &entries {
        fs::write(directory.join(entry.filename()), bytes)?;
    }
    let mut published = signature;
    published.extend_from_slice(index.as_bytes());
    let pending = directory.join("index.pending");
    fs::write(&pending, published)?;
    fs::rename(pending, directory.join(INDEX))?;
    println!(
        "Published {} verified package entries in {}",
        entries.len(),
        directory.display()
    );
    Ok(())
}

pub fn stage(
    directory: &Path,
    trusted_key: &Path,
    disk: &Path,
    name: &str,
    version: Version,
    destination: &str,
) -> Result<()> {
    if !valid_name(name)
        || !nova_abi::ramfs::valid_name(destination)
        || !destination.ends_with(".npkg")
    {
        return Err("expected a package name and a valid .npkg destination".into());
    }
    let bytes = verified_package(directory, trusted_key, name, version)?;
    storage::store_binary(disk, destination, &bytes)?;
    println!("Verified and staged {name} {version} as {destination}");
    Ok(())
}

fn verified_package(
    directory: &Path,
    trusted_key: &Path,
    name: &str,
    version: Version,
) -> Result<Vec<u8>> {
    let signed = read_regular(&directory.join(INDEX), SIGNATURE_BYTES + MAX_INDEX_BYTES)?;
    let (signature, index) = signed
        .split_at_checked(SIGNATURE_BYTES)
        .ok_or("truncated signed index")?;
    let pem = read_regular(trusted_key, 4096)?;
    let public = openssl_input(
        [
            "pkey", "-pubin", "-inform", "PEM", "-pubout", "-outform", "DER",
        ],
        &pem,
    )?;
    check_key(&public)?;
    let scratch = Scratch::new()?;
    let index_path = scratch.write("index", index)?;
    verify(&scratch, &index_path, signature, &public)?;
    let entry = parse_index(index)?
        .into_iter()
        .find(|entry| entry.name == name && entry.version == version)
        .ok_or("package and version absent from the signed repository")?;
    let path = directory.join(entry.filename());
    let bytes = read_regular(&path, MAX_PACKAGE_SIZE)?;
    if bytes.len() != entry.size || sha256(&bytes)? != entry.digest {
        return Err("repository package does not match its signed SHA-256 and length".into());
    }
    let package = package::parse(&path, &bytes)?;
    if package.name() != name || package.version() != version {
        return Err("repository entry does not match its package manifest".into());
    }
    Ok(bytes)
}

fn parse_index(bytes: &[u8]) -> Result<Vec<Entry<'_>>> {
    let index = std::str::from_utf8(bytes)?
        .strip_prefix(MAGIC)
        .ok_or("invalid repository index header")?;
    let rows = index
        .strip_suffix('\n')
        .ok_or("incomplete repository index")?;
    let mut entries: Vec<Entry<'_>> = Vec::new();
    for row in rows.split('\n') {
        let mut fields = row.split(' ');
        let name = fields
            .next()
            .filter(|name| valid_name(name))
            .ok_or("invalid index package name")?;
        let version = fields.next().ok_or("missing index version")?.parse()?;
        let size: usize = fields.next().ok_or("missing index size")?.parse()?;
        let digest = decode_digest(fields.next().ok_or("missing index SHA-256")?)?;
        if fields.next().is_some()
            || !(1..=MAX_PACKAGE_SIZE).contains(&size)
            || entries.len() == MAX_ENTRIES
            || entries
                .last()
                .is_some_and(|prior| (prior.name, prior.version) >= (name, version))
        {
            return Err("invalid or unsorted repository index entry".into());
        }
        entries.push(Entry {
            name,
            version,
            size,
            digest,
        });
    }
    Ok(entries)
}

fn decode_digest(value: &str) -> Result<[u8; 32]> {
    if value.len() != 64
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err("invalid repository SHA-256".into());
    }
    let mut digest = [0; 32];
    for (index, byte) in digest.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&value[2 * index..2 * index + 2], 16)?;
    }
    Ok(digest)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn check_key(public: &[u8]) -> Result<()> {
    if public.len() != ED25519_SPKI.len() + 32 || !public.starts_with(&ED25519_SPKI) {
        return Err("repository requires an Ed25519 key".into());
    }
    Ok(())
}

fn verify(scratch: &Scratch, index: &Path, signature: &[u8], public: &[u8]) -> Result<()> {
    if signature.len() != SIGNATURE_BYTES {
        return Err("invalid Ed25519 signature size".into());
    }
    let sig = scratch.write("signature", signature)?;
    let key = scratch.write("public.der", public)?;
    let result = Command::new("openssl")
        .args([
            "pkeyutl", "-verify", "-pubin", "-keyform", "DER", "-rawin", "-inkey",
        ])
        .arg(key)
        .arg("-in")
        .arg(index)
        .arg("-sigfile")
        .arg(sig)
        .stdin(Stdio::null())
        .output()?;
    if !result.status.success() {
        return Err("repository signature verification failed".into());
    }
    Ok(())
}

fn sha256(bytes: &[u8]) -> Result<[u8; 32]> {
    openssl_input(["dgst", "-sha256", "-binary"], bytes)?
        .try_into()
        .map_err(|_| "expected a 32-byte SHA-256 digest".into())
}

fn openssl_input<const N: usize>(args: [&str; N], bytes: &[u8]) -> Result<Vec<u8>> {
    let mut child = Command::new("openssl")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let sent = child
        .stdin
        .take()
        .expect("piped OpenSSL input")
        .write_all(bytes);
    let output = openssl(child.wait_with_output()?)?;
    sent?;
    Ok(output)
}

fn openssl(output: Output) -> Result<Vec<u8>> {
    if !output.status.success() {
        return Err(format!(
            "OpenSSL failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )
        .into());
    }
    Ok(output.stdout)
}

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let index = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir()
                .join(format!("nova-repository-{}-{index}", std::process::id()));
            match fs::DirBuilder::new().mode(0o700).create(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.into()),
            }
        }
    }

    fn write(&self, name: &str, bytes: &[u8]) -> Result<PathBuf> {
        let path = self.0.join(name);
        fs::write(&path, bytes)?;
        Ok(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub(super) fn test_and_stage(disk: &Path, bytes: &[u8]) -> Result<()> {
    let scratch = Scratch::new()?;
    let key = test_key(&scratch, "key.pem")?;
    let public = public_pem(&scratch, &key, "trusted.pem")?;
    let other_key = test_key(&scratch, "other.pem")?;
    let wrong = public_pem(&scratch, &other_key, "wrong.pem")?;
    let package_file = scratch.write("input.npkg", bytes)?;
    let directory = scratch.0.join("repository");
    let copy = scratch.0.join("copy");
    build(&directory, &key, std::slice::from_ref(&package_file))?;
    build(&copy, &key, &[package_file])?;
    let index_path = directory.join(INDEX);
    let index = fs::read(&index_path)?;
    if index != fs::read(copy.join(INDEX))? {
        return Err("signed repository index was not reproducible".into());
    }
    let package = package::parse(&directory, bytes)?;
    let name = package.name();
    let version = package.version();
    let expect_failure = |trusted: &Path, reason: &str| -> Result<()> {
        let untouched = scratch.0.join("rejected.img");
        match stage(&directory, trusted, &untouched, name, version, "inbox.npkg") {
            Err(error) if error.to_string().contains(reason) && !untouched.exists() => Ok(()),
            result => Err(format!(
                "repository accepted invalid data or touched the disk: {result:?}"
            )
            .into()),
        }
    };

    expect_failure(&wrong, "signature verification failed")?;
    for offset in [0, SIGNATURE_BYTES + MAGIC.len()] {
        let mut altered = index.clone();
        altered[offset] ^= 1;
        fs::write(&index_path, altered)?;
        expect_failure(&public, "signature verification failed")?;
    }
    fs::write(&index_path, index)?;
    let payload = directory.join(format!("{name}-{version}.npkg"));
    let mut changed = bytes.to_vec();
    *changed.last_mut().ok_or("missing package bytes")? ^= 1;
    fs::write(&payload, changed)?;
    expect_failure(&public, "signed SHA-256 and length")?;
    fs::write(&payload, bytes)?;
    stage(&directory, &public, disk, name, version, "inbox.npkg")
}

fn test_key(scratch: &Scratch, filename: &str) -> Result<PathBuf> {
    let key = openssl(
        Command::new("openssl")
            .args(["genpkey", "-algorithm", "ED25519"])
            .stdin(Stdio::null())
            .output()?,
    )?;
    scratch.write(filename, &key)
}

fn public_pem(scratch: &Scratch, key: &Path, filename: &str) -> Result<PathBuf> {
    let public = openssl(
        Command::new("openssl")
            .args(["pkey", "-pubout", "-in"])
            .arg(key)
            .stdin(Stdio::null())
            .output()?,
    )?;
    scratch.write(filename, &public)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_is_sorted_and_contains_no_embedded_paths() {
        let digest = "ab".repeat(32);
        let row = |name: &str, version: &str| format!("{name} {version} 123 {digest}\n");
        let good = format!("{MAGIC}{}{}", row("tool", "1.9.0"), row("tool", "1.10.0"));
        let entries = parse_index(good.as_bytes()).unwrap();
        assert_eq!(entries[1].filename(), "tool-1.10.0.npkg");
        for bad in [
            format!("{MAGIC}{}", row("../tool", "1.9.0")),
            format!("{MAGIC}{}{}", row("tool", "1.10.0"), row("tool", "1.9.0")),
            format!("{MAGIC}{}{}", row("tool", "1.9.0"), row("tool", "1.9.0")),
            format!("{MAGIC}tool 1.9.0 123 deadbeef\n"),
        ] {
            assert!(parse_index(bad.as_bytes()).is_err());
        }
    }
}
