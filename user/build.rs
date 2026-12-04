fn main() {
    println!("cargo:rerun-if-changed=link.ld");
    println!("cargo:rerun-if-changed=link-general.ld");
    println!("cargo:rerun-if-changed=link-extended.ld");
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
        ) || (bin == "nova-app" && cfg!(feature = "shell-app-fault-probe"))
        {
            "link-general.ld"
        } else {
            "link.ld"
        };
        println!("cargo:rustc-link-arg-bin={bin}=-Tuser/{layout}");
        println!("cargo:rustc-link-arg-bin={bin}=-zmax-page-size=4096");
        println!("cargo:rustc-link-arg-bin={bin}=-s");
    }
}
