use std::{
    fs,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

use crate::{Result, TARGET, artifact, build_dir, cargo, checked, read_regular};

pub fn build(root: &Path, output: &Path) -> Result<()> {
    build_client(root, None, output)
}

pub fn build_repository(root: &Path, key: &Path, output: &Path) -> Result<()> {
    if output.exists() && fs::canonicalize(key)? == fs::canonicalize(output)? {
        return Err("expected a public key and a separate output file".into());
    }
    let scratch = crate::repository::Scratch::new()?;
    let raw_key = scratch.write("key", &crate::repository::public_key(key)?)?;
    build_client(root, Some(&raw_key), output)
}

fn build_client(root: &Path, key: Option<&Path>, output: &Path) -> Result<()> {
    if read_regular(root, 2048)?.is_empty()
        || output.exists() && fs::canonicalize(root)? == fs::canonicalize(output)?
    {
        return Err("expected a nonempty root certificate and a separate output file".into());
    }
    let root = fs::canonicalize(root)?;
    let feature = if key.is_some() { "repository" } else { "https" };
    let mut command = cargo();
    command
        .env("CARGO_TARGET_DIR", build_dir(Some(feature)))
        .env("CARGO_PROFILE_RELEASE_OPT_LEVEL", "s")
        .env("CARGO_PROFILE_RELEASE_LTO", "thin")
        .env("NOVA_HTTPS_CA", root)
        .args([
            "build",
            "--locked",
            "--release",
            "--target",
            TARGET,
            "-p",
            "nova-user",
            "--features",
            feature,
            "--bin",
            "nova-https",
        ]);
    if let Some(key) = key {
        command.env("NOVA_REPO_KEY", key);
    }
    checked(&mut command)?;
    let binary = artifact("nova-https", Some(feature));
    let bytes = read_regular(&binary, nova_abi::elf::MAX_FILE_SIZE)?;
    nova_abi::elf::UserElf::parse(&bytes)
        .map_err(|error| format!("HTTPS client is not a valid NovaOS ELF: {error}"))?;
    fs::write(output, bytes)?;
    println!("{feature} client {}", output.display());
    Ok(())
}

pub struct Fixture {
    directory: PathBuf,
    server: Option<Child>,
    pub trusted_port: u16,
    pub rogue_port: u16,
}

impl Fixture {
    pub fn start() -> Result<Self> {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let directory =
            std::env::temp_dir().join(format!("nova-https-{}-{stamp}", std::process::id()));
        fs::create_dir(&directory)?;
        let mut fixture = Self {
            directory,
            server: None,
            trusted_port: 0,
            rogue_port: 0,
        };
        for (root, leaf) in [("root", "trusted"), ("rogue-root", "rogue")] {
            fixture.certificates(root, leaf)?;
        }
        let mut server = Command::new("python3")
            .args(["-u", "-c", include_str!("https_fixture.py")])
            .current_dir(&fixture.directory)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()?;
        let stdout = server
            .stdout
            .take()
            .ok_or("HTTPS fixture lost its stdout")?;
        fixture.server = Some(server);
        let mut ports = String::new();
        BufReader::new(stdout).read_line(&mut ports)?;
        let (trusted, rogue) = ports
            .trim()
            .split_once(' ')
            .ok_or("HTTPS fixture did not report both ports")?;
        fixture.trusted_port = trusted.parse()?;
        fixture.rogue_port = rogue.parse()?;
        Ok(fixture)
    }

    pub fn root(&self) -> PathBuf {
        self.directory.join("root.der")
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.directory.join(name)
    }

    fn certificates(&self, root: &str, leaf: &str) -> Result<()> {
        let run = |args: &[&str]| -> Result<()> {
            let result = Command::new("openssl")
                .args(args)
                .current_dir(&self.directory)
                .stdin(Stdio::null())
                .output()?;
            if !result.status.success() {
                return Err(format!(
                    "OpenSSL HTTPS fixture: {}",
                    String::from_utf8_lossy(&result.stderr)
                )
                .into());
            }
            Ok(())
        };
        let root_key = format!("{root}.key");
        let root_pem = format!("{root}.pem");
        let leaf_key = format!("{leaf}.key");
        let leaf_pem = format!("{leaf}.pem");
        let request = format!("{leaf}.csr");
        run(&[
            "req",
            "-x509",
            "-new",
            "-newkey",
            "ec",
            "-pkeyopt",
            "ec_paramgen_curve:P-256",
            "-nodes",
            "-days",
            "2",
            "-sha256",
            "-subj",
            &format!("/CN=NovaOS {root}"),
            "-addext",
            "basicConstraints=critical,CA:TRUE",
            "-addext",
            "keyUsage=critical,keyCertSign",
            "-keyout",
            &root_key,
            "-out",
            &root_pem,
        ])?;
        run(&[
            "req",
            "-new",
            "-newkey",
            "ec",
            "-pkeyopt",
            "ec_paramgen_curve:P-256",
            "-nodes",
            "-sha256",
            "-subj",
            "/CN=packages.nova.test",
            "-keyout",
            &leaf_key,
            "-out",
            &request,
        ])?;
        fs::write(
            self.directory.join("server.ext"),
            concat!(
                "basicConstraints=critical,CA:FALSE\n",
                "keyUsage=critical,digitalSignature\n",
                "extendedKeyUsage=serverAuth\n",
                "subjectAltName=DNS:packages.nova.test\n",
            ),
        )?;
        run(&[
            "x509",
            "-req",
            "-in",
            &request,
            "-CA",
            &root_pem,
            "-CAkey",
            &root_key,
            "-set_serial",
            "2",
            "-days",
            "1",
            "-sha256",
            "-extfile",
            "server.ext",
            "-out",
            &leaf_pem,
        ])?;
        run(&[
            "x509",
            "-in",
            &root_pem,
            "-outform",
            "DER",
            "-out",
            &format!("{root}.der"),
        ])
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Some(server) = &mut self.server {
            let _ = server.kill();
            let _ = server.wait();
        }
        let _ = fs::remove_dir_all(&self.directory);
    }
}
