use std::{
    fmt::Write as _,
    fs,
    io::{BufRead as _, BufReader, Read as _, Write as _},
    os::unix::fs::DirBuilderExt as _,
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use nova_abi::package::{MAX_PACKAGE_SIZE, Version, valid_name};

use crate::{Result, package, read_regular, storage};

const MAGIC: &str = "NOVA-REPO-1\n";
const TIMED_MAGIC: &str = "NOVA-REPO-2\n";
const MAX_VALIDITY_SECONDS: u64 = 7 * 24 * 60 * 60;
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

#[derive(Clone, Copy)]
pub struct Validity {
    from: u64,
    until: u64,
}

impl Validity {
    pub fn parse(from: &str, until: &str) -> Result<Self> {
        let from = from.parse::<u64>()?;
        let until = until.parse::<u64>()?;
        if !until
            .checked_sub(from)
            .is_some_and(|span| (1..=MAX_VALIDITY_SECONDS).contains(&span))
        {
            return Err("repository validity must span between one second and seven days".into());
        }
        Ok(Self { from, until })
    }

    fn check(self, now: u64) -> Result<()> {
        if now < self.from {
            return Err("repository index is not yet valid".into());
        }
        if now >= self.until {
            return Err("repository index has expired".into());
        }
        Ok(())
    }
}

fn unix_time() -> Result<u64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
}

pub fn build(
    directory: &Path,
    key: &Path,
    inputs: &[PathBuf],
    validity: Option<Validity>,
) -> Result<()> {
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

    let mut index = String::from(if validity.is_some() {
        TIMED_MAGIC
    } else {
        MAGIC
    });
    if let Some(validity) = validity {
        writeln!(index, "{} {}", validity.from, validity.until)?;
    }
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
    validate_selection(name, destination)?;
    let bytes = verified_package(trusted_key, name, version, false, |file, limit| {
        read_regular(&directory.join(file), limit)
    })?;
    store(disk, name, version, destination, &bytes)
}

pub struct HttpsRepository<'a> {
    base: &'a str,
    test_ca: Option<&'a Path>,
}

impl<'a> HttpsRepository<'a> {
    pub fn new(url: &'a str) -> Result<Self> {
        let address = url
            .strip_prefix("https://")
            .ok_or("repository URL must use HTTPS")?;
        let authority = address.split('/').next().unwrap_or_default();
        if authority.is_empty()
            || authority.contains('@')
            || url.contains(['?', '#', '\\'])
            || url
                .bytes()
                .any(|byte| byte.is_ascii_whitespace() || byte.is_ascii_control())
        {
            return Err(
                "expected an HTTPS directory URL without credentials, query, or fragment".into(),
            );
        }
        Ok(Self {
            base: url.trim_end_matches('/'),
            test_ca: None,
        })
    }

    pub fn fetch(
        &self,
        trusted_key: &Path,
        disk: &Path,
        name: &str,
        version: Version,
        destination: &str,
    ) -> Result<()> {
        validate_selection(name, destination)?;
        let bytes = verified_package(trusted_key, name, version, true, |file, limit| {
            self.download(file, limit)
        })?;
        store(disk, name, version, destination, &bytes)
    }

    fn download(&self, file: &str, limit: usize) -> Result<Vec<u8>> {
        let mut command = Command::new("curl");
        command
            .args([
                "--disable",
                "--proto",
                "=https",
                "--globoff",
                "--fail",
                "--silent",
                "--show-error",
                "--connect-timeout",
                "10",
                "--max-time",
                "30",
                "--write-out",
                "%{http_code}",
                "--max-filesize",
            ])
            .arg(limit.to_string());
        if let Some(ca) = self.test_ca {
            command.arg("--cacert").arg(ca).args(["--noproxy", "*"]);
        }
        let mut child = command
            .arg("--url")
            .arg(format!("{}/{file}", self.base))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()?;
        // Bound the response even with older curl versions and an unknown content length.
        const STATUS_LEN: usize = 3;
        let bound = limit + STATUS_LEN;
        let mut bytes = Vec::new();
        let read = child
            .stdout
            .take()
            .expect("piped curl output")
            .take((bound + 1) as u64)
            .read_to_end(&mut bytes);
        if read.is_err() || bytes.len() > bound {
            let _ = child.kill();
        }
        let status = child.wait()?;
        read?;
        if bytes.len() > bound {
            return Err(format!("repository download {file} exceeds {limit} bytes").into());
        }
        if !status.success() {
            return Err(format!("HTTPS download of {file} failed with {status}").into());
        }
        if !bytes.ends_with(b"200") {
            return Err(format!("repository download {file} requires HTTP 200").into());
        }
        bytes.truncate(bytes.len() - STATUS_LEN);
        Ok(bytes)
    }
}

fn validate_selection(name: &str, destination: &str) -> Result<()> {
    if !valid_name(name)
        || !nova_abi::ramfs::valid_name(destination)
        || !destination.ends_with(".npkg")
    {
        return Err("expected a package name and a valid .npkg destination".into());
    }
    Ok(())
}

fn store(disk: &Path, name: &str, version: Version, destination: &str, bytes: &[u8]) -> Result<()> {
    storage::store_binary(disk, destination, bytes)?;
    println!("Verified and staged {name} {version} as {destination}");
    Ok(())
}

fn verified_package(
    trusted_key: &Path,
    name: &str,
    version: Version,
    require_validity: bool,
    mut load: impl FnMut(&str, usize) -> Result<Vec<u8>>,
) -> Result<Vec<u8>> {
    let signed = load(INDEX, SIGNATURE_BYTES + MAX_INDEX_BYTES)?;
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
    let (validity, entries) = parse_index(index)?;
    if require_validity && validity.is_none() {
        return Err("network repository requires a signed validity window".into());
    }
    if let Some(validity) = validity {
        validity.check(unix_time()?)?;
    }
    let entry = entries
        .into_iter()
        .find(|entry| entry.name == name && entry.version == version)
        .ok_or("package and version absent from the signed repository")?;
    let filename = entry.filename();
    let bytes = load(&filename, entry.size)?;
    if bytes.len() != entry.size || sha256(&bytes)? != entry.digest {
        return Err("repository package does not match its signed SHA-256 and length".into());
    }
    let package = package::parse(Path::new(&filename), &bytes)?;
    if package.name() != name || package.version() != version {
        return Err("repository entry does not match its package manifest".into());
    }
    if let Some(validity) = validity {
        validity.check(unix_time()?)?;
    }
    Ok(bytes)
}

fn parse_index(bytes: &[u8]) -> Result<(Option<Validity>, Vec<Entry<'_>>)> {
    let text = std::str::from_utf8(bytes)?;
    let (validity, index) = if let Some(index) = text.strip_prefix(TIMED_MAGIC) {
        let (window, rows) = index
            .split_once('\n')
            .ok_or("missing repository validity")?;
        let (from, until) = window
            .split_once(' ')
            .ok_or("invalid repository validity")?;
        (Some(Validity::parse(from, until)?), rows)
    } else {
        (
            None,
            text.strip_prefix(MAGIC)
                .ok_or("invalid repository index header")?,
        )
    };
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
    Ok((validity, entries))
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
    build(&directory, &key, std::slice::from_ref(&package_file), None)?;
    build(&copy, &key, std::slice::from_ref(&package_file), None)?;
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
    let local_disk = scratch.0.join("local.img");
    stage(
        &directory,
        &public,
        &local_disk,
        name,
        version,
        "inbox.npkg",
    )?;
    test_fetch(
        &scratch,
        &key,
        &public,
        &package_file,
        (name, version),
        disk,
    )
}

struct FixtureServer(Child);

impl Drop for FixtureServer {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn test_fetch(
    scratch: &Scratch,
    key: &Path,
    public: &Path,
    input: &Path,
    (name, version): (&str, Version),
    disk: &Path,
) -> Result<()> {
    let now = unix_time()?;
    let web_root = scratch.0.join("public");
    fs::create_dir(&web_root)?;
    fs::rename(scratch.0.join("repository"), web_root.join("repository"))?;
    for (directory, validity) in [
        (
            "fresh",
            Validity {
                from: now - 60,
                until: now + 600,
            },
        ),
        (
            "expired",
            Validity {
                from: now - 120,
                until: now - 60,
            },
        ),
        (
            "future",
            Validity {
                from: now + 600,
                until: now + 1200,
            },
        ),
    ] {
        build(
            &web_root.join(directory),
            key,
            &[input.to_path_buf()],
            Some(validity),
        )?;
    }
    let cert = scratch.0.join("tls.pem");
    let cert_key = scratch.0.join("tls-key.pem");
    openssl(
        Command::new("openssl")
            .args([
                "req",
                "-x509",
                "-newkey",
                "rsa:2048",
                "-nodes",
                "-days",
                "1",
                "-subj",
                "/CN=localhost",
                "-addext",
                "subjectAltName=IP:127.0.0.1",
                "-addext",
                "extendedKeyUsage=serverAuth",
                "-out",
            ])
            .arg(&cert)
            .arg("-keyout")
            .arg(&cert_key)
            .stdin(Stdio::null())
            .output()?,
    )?;
    let requests = scratch.0.join("requests.log");
    let mut server = FixtureServer(
        Command::new("python3")
            .args(["-u", "-c", include_str!("repository_fixture.py")])
            .arg(&web_root)
            .arg(&cert)
            .arg(&cert_key)
            .arg(&requests)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()?,
    );
    let stdout = server.0.stdout.take().ok_or("missing TLS fixture output")?;
    let mut port = String::new();
    BufReader::new(stdout).read_line(&mut port)?;
    let base = format!("https://127.0.0.1:{}", port.trim().parse::<u16>()?);

    let fetch = |directory: &str, disk: &Path| -> Result<()> {
        let url = format!("{base}/{directory}");
        let mut repo = HttpsRepository::new(&url)?;
        repo.test_ca = Some(&cert);
        repo.fetch(public, disk, name, version, "inbox.npkg")
    };
    let rejected = scratch.0.join("rejected-fetch.img");
    for (directory, error_text) in [
        ("repository", "requires a signed validity window"),
        ("expired", "has expired"),
        ("future", "is not yet valid"),
    ] {
        fs::write(&requests, "")?;
        match fetch(directory, &rejected) {
            Err(error) if error.to_string().contains(error_text) && !rejected.exists() => {}
            result => {
                return Err(format!("invalid network repository {directory}: {result:?}").into());
            }
        }
        if fs::read_to_string(&requests)? != format!("/{directory}/{INDEX}\n") {
            return Err("index rejection did not stop the package download".into());
        }
    }
    let payload = web_root
        .join("fresh")
        .join(format!("{name}-{version}.npkg"));
    let bytes = fs::read(&payload)?;
    let mut altered = bytes.clone();
    *altered.last_mut().ok_or("empty test package")? ^= 1;
    fs::write(&payload, altered)?;
    match fetch("fresh", &rejected) {
        Err(error)
            if error.to_string().contains("signed SHA-256 and length") && !rejected.exists() => {}
        result => {
            return Err(format!("network accepted altered package content: {result:?}").into());
        }
    }
    fs::write(&payload, bytes)?;
    fetch("fresh", disk)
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
    fn signed_validity_has_exact_boundaries() {
        let max = (123 + MAX_VALIDITY_SECONDS).to_string();
        assert!(Validity::parse("123", &max).is_ok());
        assert!(Validity::parse("122", &max).is_err());
        assert!(Validity::parse("123", "123").is_err());
        assert!(Validity::parse("124", "123").is_err());
        let window = Validity::parse("123", "125").unwrap();
        assert!(window.check(122).is_err());
        assert!(window.check(123).is_ok());
        assert!(window.check(124).is_ok());
        assert!(window.check(125).is_err());
    }

    #[test]
    fn repository_requires_a_plain_https_directory_url() {
        assert!(HttpsRepository::new("https://example.org/packages/").is_ok());
        for invalid in [
            "http://example.org/",
            "https:///packages",
            "https://user:secret@example.org/packages",
            "https://example.org/packages?key=value",
            "https://example.org/packages#fragment",
        ] {
            assert!(HttpsRepository::new(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn index_is_sorted_and_contains_no_embedded_paths() {
        let digest = "ab".repeat(32);
        let row = |name: &str, version: &str| format!("{name} {version} 123 {digest}\n");
        let good = format!("{MAGIC}{}{}", row("tool", "1.9.0"), row("tool", "1.10.0"));
        let (validity, entries) = parse_index(good.as_bytes()).unwrap();
        assert!(validity.is_none());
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
