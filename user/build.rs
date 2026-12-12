fn main() {
    println!("cargo:rerun-if-changed=link.ld");
    println!("cargo:rerun-if-changed=link-general.ld");
    println!("cargo:rerun-if-changed=link-extended.ld");
    println!("cargo:rerun-if-env-changed=NOVA_HTTPS_CA");
    if std::env::var_os("CARGO_FEATURE_HTTPS").is_some() {
        let certificate = match std::env::var_os("NOVA_HTTPS_CA") {
            Some(path) => {
                let path = std::path::PathBuf::from(path);
                println!("cargo:rerun-if-changed={}", path.display());
                let bytes = std::fs::read(path).expect("read configured HTTPS root");
                assert!(
                    (1..=2048).contains(&bytes.len()),
                    "invalid HTTPS root length"
                );
                bytes
            }
            None => Vec::new(),
        };
        let output = std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("Cargo OUT_DIR"));
        std::fs::write(output.join("https-ca.der"), certificate).expect("write HTTPS root");
    }
    println!("cargo:rerun-if-env-changed=NOVA_REPO_KEY");
    if std::env::var_os("CARGO_FEATURE_REPOSITORY").is_some() {
        let key = match std::env::var_os("NOVA_REPO_KEY") {
            Some(path) => {
                let path = std::path::PathBuf::from(path);
                println!("cargo:rerun-if-changed={}", path.display());
                let bytes = std::fs::read(path).expect("read configured repository public key");
                assert_eq!(bytes.len(), 32, "invalid Ed25519 public key length");
                bytes
            }
            None => Vec::new(),
        };
        let output = std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("Cargo OUT_DIR"));
        std::fs::write(output.join("repo-key"), key).expect("write repository public key");
    }
    for bin in [
        "nova-user",
        "nova-hello",
        "nova-shell",
        "nova-app",
        "nova-heap",
        "nova-echo",
        "nova-cat",
        "nova-write",
        "nova-ls",
        "nova-fs",
        "nova-udp",
        "nova-tcp",
        "nova-tcp-stream",
        "nova-https",
        "nova-desktop",
        "nova-notes",
        "nova-session",
        "nova-domains",
        "nova-manager",
        "nova-workload",
        "nova-bss",
    ] {
        let layout = if bin == "nova-shell" {
            "link-extended.ld"
        } else if matches!(
            bin,
            "nova-heap"
                | "nova-echo"
                | "nova-cat"
                | "nova-write"
                | "nova-ls"
                | "nova-fs"
                | "nova-udp"
                | "nova-tcp"
                | "nova-tcp-stream"
                | "nova-https"
                | "nova-desktop"
                | "nova-notes"
                | "nova-session"
                | "nova-domains"
                | "nova-manager"
                | "nova-workload"
                | "nova-bss"
        ) || (bin == "nova-app"
            && (cfg!(feature = "shell-app-fault-probe") || cfg!(feature = "desktop-fault-probe")))
        {
            "link-general.ld"
        } else {
            "link.ld"
        };
        // An absolute path keeps the link working whatever directory rustc runs in.
        let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(layout);
        println!("cargo:rustc-link-arg-bin={bin}=-T{}", script.display());
        println!("cargo:rustc-link-arg-bin={bin}=-zmax-page-size=4096");
        println!("cargo:rustc-link-arg-bin={bin}=-s");
    }
}
