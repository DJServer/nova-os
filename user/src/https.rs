#![no_std]
#![no_main]

#[cfg(not(feature = "repository"))]
use core::fmt::Write as _;
use core::{arch::asm, time::Duration};

use embedded_io::{ErrorKind, ErrorType, Read, Write};
use embedded_tls::{
    SignatureScheme,
    blocking::{
        Aes128GcmSha256, CertificateEntryRef, CertificateRef, CertificateVerifyRef, CryptoProvider,
        TlsConfig, TlsConnection, TlsContext, TlsError, TlsVerifier,
    },
};
use nova_abi::user::{TASK_CONTROL_VECTOR, TASK_OK, TASK_SECURE_RANDOM, TASK_UNIX_TIME};
use nova_user::{
    console::{self, Console},
    net::{NetworkError, TCP_MAX_PAYLOAD, TcpError, TcpStream},
    process::{self, Args},
};
use p256::ecdsa::{Signature, VerifyingKey, signature::Verifier};
use rand_core::{CryptoRng, Error as RandomError, RngCore};
use rustls_pki_types::{
    CertificateDer, DnsName, InvalidSignature, ServerName, SignatureVerificationAlgorithm,
    UnixTime,
    alg_id::{self, AlgorithmIdentifier},
};
use sha2::{Digest, Sha256};

const ROOT: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/https-ca.der"));
const MAX_LEAF: usize = 4096;
#[cfg(not(feature = "repository"))]
const MAX_RESPONSE: usize = 320 * 1024;

#[cfg(feature = "repository")]
#[path = "https_repository.rs"]
mod repository;

nova_user::entry!(main);

#[cfg(not(feature = "repository"))]
const APPLICATION_STACK: usize = 64 * 1024;
#[cfg(feature = "repository")]
// Keep the HTTP and signature verification frames within the ELF page budget.
const APPLICATION_STACK: usize = 80 * 1024;

core::arch::global_asm!(
    ".section .bss.https_stack,\"aw\",@nobits",
    ".balign 16",
    ".space {stack_bytes}",
    ".Lhttps_stack_end:",
    ".section .text.https_stack,\"ax\",@progbits",
    ".global https_on_stack",
    "https_on_stack:",
    "push r12",
    "mov r12, rsp",
    "lea rsp, [rip + .Lhttps_stack_end]",
    "call https_request",
    "mov rsp, r12",
    "pop r12",
    "ret",
    stack_bytes = const APPLICATION_STACK,
);

unsafe extern "C" {
    fn https_on_stack(request: *mut ()) -> u64;
}

struct Request<'a> {
    host: &'a str,
    #[cfg(not(feature = "repository"))]
    path: &'a str,
    #[cfg(feature = "repository")]
    selection: repository::Selection<'a>,
    #[cfg(feature = "repository")]
    stage: [u8; nova_abi::user::MAX_STAGE_CHUNK],
    packet: [u8; TCP_MAX_PAYLOAD],
}

#[cfg(not(feature = "repository"))]
fn main(args: Args<'_>) -> u64 {
    let [host, path] = args.arguments() else {
        let _ = console::write("Usage: run-tcp https.elf <dns-name> </path>\n");
        return 1;
    };
    if ROOT.is_empty()
        || DnsName::try_from(*host).is_err()
        || !path.starts_with('/')
        || !path
            .bytes()
            .all(|byte| (b'!'..=b'~').contains(&byte) && byte != b'#')
    {
        let _ =
            console::write("HTTPS: configure a trusted CA and use a DNS host and absolute path.\n");
        return 1;
    }
    let mut request = Request {
        host,
        path,
        packet: [0; TCP_MAX_PAYLOAD],
    };
    // SAFETY: This task exclusively owns the aligned application stack. The
    // request and its syscall transfer buffer stay live on the ABI stack.
    unsafe { https_on_stack((&raw mut request).cast()) }
}

#[cfg(feature = "repository")]
fn main(args: Args<'_>) -> u64 {
    let (host, name, version, destination) = match args.arguments() {
        [host, name, version] => (*host, *name, *version, None),
        [host, name, version, destination] => (*host, *name, *version, Some(*destination)),
        _ => {
            let _ = console::write(
                "Usage: run-repo repo.elf <dns-name> <name> <version> [dest.npkg]\n",
            );
            return 1;
        }
    };
    let Some(selection) = repository::Selection::new(name, version, destination)
        .filter(|_| !ROOT.is_empty() && DnsName::try_from(host).is_ok())
    else {
        let _ = console::write("Repository: invalid trust configuration or arguments.\n");
        return 1;
    };
    let mut request = Request {
        host,
        selection,
        stage: [0; nova_abi::user::MAX_STAGE_CHUNK],
        packet: [0; TCP_MAX_PAYLOAD],
    };
    // SAFETY: The request and both syscall transfer buffers remain live on the ABI stack.
    unsafe { https_on_stack((&raw mut request).cast()) }
}

/// # Safety
/// The assembly trampoline supplies the exclusive application stack and the live request.
#[unsafe(no_mangle)]
unsafe extern "C" fn https_request(request: *mut ()) -> u64 {
    // SAFETY: The trampoline passes the caller's live and exclusively borrowed request.
    let request = unsafe { &mut *request.cast::<Request<'_>>() };
    #[cfg(feature = "repository")]
    return repository::run(request);
    #[cfg(not(feature = "repository"))]
    match fetch(
        request.host,
        request.path,
        &mut request.packet,
        MAX_RESPONSE,
        None,
        &mut |_| Ok(()),
    ) {
        Ok((count, hash)) => {
            let _ = write!(Console, "HTTPS: {count} bytes, SHA-256 ");
            for byte in hash {
                let _ = write!(Console, "{byte:02x}");
            }
            let _ = console::write("\n");
            0
        }
        Err(error) => {
            let _ = writeln!(Console, "HTTPS: {}.", error.message());
            1
        }
    }
}

enum FetchError {
    Platform,
    Transport,
    Certificate,
    Tls,
    Http,
    #[cfg(feature = "repository")]
    Stage,
}

impl FetchError {
    fn message(&self) -> &'static str {
        match self {
            Self::Platform => "secure entropy or guest UTC clock unavailable",
            Self::Transport => "TCP connection unavailable",
            Self::Certificate => "server certificate rejected",
            Self::Tls => "TLS exchange failed",
            Self::Http => "invalid, incomplete or unsupported HTTP response",
            #[cfg(feature = "repository")]
            Self::Stage => "package staging failed",
        }
    }
}

// Share the TLS frame between the index and package GETs.
#[inline(never)]
fn fetch(
    host: &str,
    path: &str,
    packet: &mut [u8; TCP_MAX_PAYLOAD],
    limit: usize,
    expected: Option<usize>,
    consume: &mut dyn FnMut(&[u8]) -> Result<(), FetchError>,
) -> Result<(usize, [u8; 32]), FetchError> {
    let time = platform_word(TASK_UNIX_TIME).ok_or(FetchError::Platform)?;
    platform_word(TASK_SECURE_RANDOM).ok_or(FetchError::Platform)?;
    let root = CertificateDer::from(ROOT);
    let anchor = webpki::anchor_from_trusted_cert(&root).map_err(|_| FetchError::Certificate)?;
    let stream = TcpStream::connect().map_err(|_| FetchError::Transport)?;
    let config = TlsConfig::new().with_server_name(host);
    let mut provider = Provider {
        rng: CpuRandom,
        verifier: CertificateCheck {
            anchor,
            name: ServerName::DnsName(
                DnsName::try_from(host).map_err(|_| FetchError::Certificate)?,
            ),
            time: UnixTime::since_unix_epoch(Duration::from_secs(time)),
            leaf: [0; MAX_LEAF],
            leaf_size: 0,
            transcript: None,
            authenticated: false,
        },
    };
    let mut rx = [0; 16640];
    let mut tx = [0; 2048];
    let transport = Transport { stream, packet };
    let mut tls = TlsConnection::new(transport, &mut rx, &mut tx);
    tls.open(TlsContext::new(&config, &mut provider))
        .map_err(|error| match error {
            TlsError::InvalidCertificate | TlsError::InvalidSignature => FetchError::Certificate,
            _ => FetchError::Tls,
        })?;
    // Require a successful peer proof even if the TLS provider returns from
    // a malformed handshake that omitted either certificate message.
    if !provider.verifier.authenticated {
        return Err(FetchError::Certificate);
    }
    for bytes in [
        b"GET ".as_slice(),
        path.as_bytes(),
        b" HTTP/1.1\r\nHost: ",
        host.as_bytes(),
        b"\r\nConnection: close\r\nAccept-Encoding: identity\r\n\r\n",
    ] {
        tls.write_all(bytes).map_err(|_| FetchError::Tls)?;
    }
    tls.flush().map_err(|_| FetchError::Tls)?;
    let result = response(&mut tls, limit, expected, consume);
    if let Ok(mut transport) = tls.close() {
        let _ = transport.stream.finish();
    }
    result
}

fn response(
    source: &mut impl Read,
    limit: usize,
    expected: Option<usize>,
    consume: &mut dyn FnMut(&[u8]) -> Result<(), FetchError>,
) -> Result<(usize, [u8; 32]), FetchError> {
    let mut header = [0; 4096];
    let mut used = 0;
    let end = loop {
        let count = source
            .read(&mut header[used..])
            .map_err(|_| FetchError::Http)?;
        if count == 0 {
            return Err(FetchError::Http);
        }
        used += count;
        if let Some(end) = header[..used]
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
        {
            break end;
        }
    };
    let headers = core::str::from_utf8(&header[..end]).map_err(|_| FetchError::Http)?;
    let mut lines = headers.split("\r\n");
    let mut status = lines
        .next()
        .ok_or(FetchError::Http)?
        .split_ascii_whitespace();
    if !matches!(status.next(), Some("HTTP/1.0" | "HTTP/1.1")) || status.next() != Some("200") {
        return Err(FetchError::Http);
    }
    let mut length = None;
    for line in lines {
        let (name, value) = line.split_once(':').ok_or(FetchError::Http)?;
        if name.eq_ignore_ascii_case("transfer-encoding")
            || name.eq_ignore_ascii_case("content-encoding")
        {
            return Err(FetchError::Http);
        }
        if name.eq_ignore_ascii_case("content-length") {
            let value = value.trim();
            let count = value.parse::<usize>().map_err(|_| FetchError::Http)?;
            if length.replace(count).is_some()
                || count > limit
                || expected.is_some_and(|expected| count != expected)
                || !value.bytes().all(|byte| byte.is_ascii_digit())
            {
                return Err(FetchError::Http);
            }
        }
    }
    let length = length.ok_or(FetchError::Http)?;
    let buffered = &header[end + 4..used];
    let mut remaining = length.checked_sub(buffered.len()).ok_or(FetchError::Http)?;
    let mut hash = Sha256::new();
    hash.update(buffered);
    consume(buffered)?;
    let mut chunk = [0; 1024];
    while remaining != 0 {
        let wanted = remaining.min(chunk.len());
        let count = source
            .read(&mut chunk[..wanted])
            .map_err(|_| FetchError::Http)?;
        if count == 0 {
            return Err(FetchError::Http);
        }
        hash.update(&chunk[..count]);
        consume(&chunk[..count])?;
        remaining -= count;
    }
    Ok((length, hash.finalize().into()))
}

#[derive(Debug)]
struct EcdsaP256;

impl SignatureVerificationAlgorithm for EcdsaP256 {
    fn verify_signature(
        &self,
        key: &[u8],
        message: &[u8],
        signature: &[u8],
    ) -> Result<(), InvalidSignature> {
        let key = VerifyingKey::from_sec1_bytes(key).map_err(|_| InvalidSignature)?;
        let signature = Signature::from_der(signature).map_err(|_| InvalidSignature)?;
        key.verify(message, &signature)
            .map_err(|_| InvalidSignature)
    }
    fn public_key_alg_id(&self) -> AlgorithmIdentifier {
        alg_id::ECDSA_P256
    }
    fn signature_alg_id(&self) -> AlgorithmIdentifier {
        alg_id::ECDSA_SHA256
    }
}

struct CertificateCheck<'a> {
    anchor: rustls_pki_types::TrustAnchor<'a>,
    name: ServerName<'a>,
    time: UnixTime,
    leaf: [u8; MAX_LEAF],
    leaf_size: usize,
    transcript: Option<Sha256>,
    authenticated: bool,
}

impl TlsVerifier<Aes128GcmSha256> for CertificateCheck<'_> {
    fn set_hostname_verification(&mut self, host: &str) -> Result<(), TlsError> {
        let name =
            ServerName::DnsName(DnsName::try_from(host).map_err(|_| TlsError::InvalidCertificate)?);
        (self.name == name)
            .then_some(())
            .ok_or(TlsError::InvalidCertificate)
    }

    fn verify_certificate(
        &mut self,
        transcript: &Sha256,
        chain: CertificateRef<'_>,
    ) -> Result<(), TlsError> {
        let Some((CertificateEntryRef::X509(leaf), rest)) = chain.entries.split_first() else {
            return Err(TlsError::InvalidCertificate);
        };
        if self.leaf_size != 0 || leaf.len() > self.leaf.len() {
            return Err(TlsError::InvalidCertificate);
        }
        let leaf_der = CertificateDer::from(*leaf);
        let cert =
            webpki::EndEntityCert::try_from(&leaf_der).map_err(|_| TlsError::InvalidCertificate)?;
        let mut intermediates = core::array::from_fn::<_, 15, _>(|_| CertificateDer::from(&[][..]));
        for (entry, slot) in rest.iter().zip(&mut intermediates) {
            let CertificateEntryRef::X509(bytes) = entry else {
                return Err(TlsError::InvalidCertificate);
            };
            *slot = CertificateDer::from(*bytes);
        }
        cert.verify_for_usage(
            &[&EcdsaP256],
            core::slice::from_ref(&self.anchor),
            &intermediates[..rest.len()],
            self.time,
            webpki::KeyUsage::server_auth(),
            None,
            None,
        )
        .map_err(|_| TlsError::InvalidCertificate)?;
        cert.verify_is_valid_for_subject_name(&self.name)
            .map_err(|_| TlsError::InvalidCertificate)?;
        self.leaf[..leaf.len()].copy_from_slice(leaf);
        self.leaf_size = leaf.len();
        self.transcript = Some(transcript.clone());
        Ok(())
    }

    fn verify_signature(&mut self, verify: CertificateVerifyRef<'_>) -> Result<(), TlsError> {
        if verify.signature_scheme != SignatureScheme::EcdsaSecp256r1Sha256 {
            return Err(TlsError::InvalidSignature);
        }
        let hash = self
            .transcript
            .take()
            .ok_or(TlsError::InvalidSignature)?
            .finalize();
        let context = b"TLS 1.3, server CertificateVerify\0";
        let mut message = [0x20; 64 + 34 + 32];
        let end = 64 + context.len();
        message[64..end].copy_from_slice(context);
        message[end..end + hash.len()].copy_from_slice(&hash);
        let leaf = CertificateDer::from(&self.leaf[..self.leaf_size]);
        let cert =
            webpki::EndEntityCert::try_from(&leaf).map_err(|_| TlsError::InvalidCertificate)?;
        cert.verify_signature(&EcdsaP256, &message[..end + hash.len()], verify.signature)
            .map_err(|_| TlsError::InvalidSignature)?;
        self.authenticated = true;
        Ok(())
    }
}

struct Provider<'a> {
    rng: CpuRandom,
    verifier: CertificateCheck<'a>,
}

impl CryptoProvider for Provider<'_> {
    type CipherSuite = Aes128GcmSha256;
    type Signature = [u8; 0];
    fn rng(&mut self) -> impl embedded_tls::CryptoRngCore {
        &mut self.rng
    }
    fn verifier(&mut self) -> Result<&mut impl TlsVerifier<Aes128GcmSha256>, TlsError> {
        Ok(&mut self.verifier)
    }
}

struct CpuRandom;

impl CryptoRng for CpuRandom {}
impl RngCore for CpuRandom {
    fn next_u32(&mut self) -> u32 {
        self.next_u64() as u32
    }
    fn next_u64(&mut self) -> u64 {
        platform_word(TASK_SECURE_RANDOM).unwrap_or_else(|| process::exit(102))
    }
    fn fill_bytes(&mut self, output: &mut [u8]) {
        if self.try_fill_bytes(output).is_err() {
            process::exit(102);
        }
    }
    fn try_fill_bytes(&mut self, output: &mut [u8]) -> Result<(), RandomError> {
        for chunk in output.chunks_mut(8) {
            let value = platform_word(TASK_SECURE_RANDOM).ok_or_else(|| {
                RandomError::from(
                    core::num::NonZeroU32::new(RandomError::CUSTOM_START).expect("nonzero error"),
                )
            })?;
            chunk.copy_from_slice(&value.to_ne_bytes()[..chunk.len()]);
        }
        Ok(())
    }
}

fn platform_word(operation: u64) -> Option<u64> {
    let status: u64;
    let value: u64;
    // SAFETY: Both platform operations take no pointers and return scalar registers.
    unsafe {
        asm!("int {vector}", vector = const TASK_CONTROL_VECTOR, inlateout("rax") operation => status,
             lateout("rdx") value, options(nostack, preserves_flags));
    }
    (status == TASK_OK).then_some(value)
}

struct Transport<'a> {
    stream: TcpStream,
    packet: &'a mut [u8; TCP_MAX_PAYLOAD],
}

impl ErrorType for Transport<'_> {
    type Error = ErrorKind;
}

impl Read for Transport<'_> {
    fn read(&mut self, output: &mut [u8]) -> Result<usize, ErrorKind> {
        let limit = output.len().min(self.packet.len());
        if limit == 0 {
            return Ok(0);
        }
        for _ in 0..4 {
            match self.stream.read_packet(&mut self.packet[..limit]) {
                Ok(count) => {
                    output[..count].copy_from_slice(&self.packet[..count]);
                    return Ok(count);
                }
                Err(TcpError::Exchange(NetworkError::TimedOut)) => {}
                Err(_) => return Err(ErrorKind::ConnectionAborted),
            }
        }
        Err(ErrorKind::TimedOut)
    }
}

impl Write for Transport<'_> {
    fn write(&mut self, input: &[u8]) -> Result<usize, ErrorKind> {
        let limit = input.len().min(self.packet.len());
        if limit == 0 {
            return Ok(0);
        }
        self.packet[..limit].copy_from_slice(&input[..limit]);
        self.stream
            .write_packet(&mut self.packet[..limit])
            .map_err(|_| ErrorKind::ConnectionAborted)
    }
    fn flush(&mut self) -> Result<(), ErrorKind> {
        Ok(())
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    process::exit(101)
}
