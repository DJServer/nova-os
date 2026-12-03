fn main() {
    println!("cargo:rerun-if-changed=link.ld");
    println!("cargo:rerun-if-changed=link-general.ld");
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
    ] {
        let layout = if matches!(
            bin,
            "nova-heap" | "nova-echo" | "nova-cat" | "nova-write" | "nova-ls" | "nova-fs"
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
