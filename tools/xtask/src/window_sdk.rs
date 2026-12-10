use std::{fs, path::Path};

use nova_abi::package::{MAX_PACKAGE_SIZE, Package, Version};

use crate::{Result, TARGET, cargo, checked, package, read_regular, repository::Scratch};

pub const EXAMPLE_NAME: &str = "sdk-window";
const EXAMPLE_VERSION: Version = Version(1, 0, 0);

/// Initialize an independent workspace that uses this checkout's runtime.
pub fn initialize(destination: &Path) -> Result<()> {
    let runtime = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../user")
        .canonicalize()?;
    let runtime = runtime
        .to_str()
        .ok_or("the NovaOS runtime path must be UTF-8")?;
    if runtime.chars().any(char::is_control) {
        return Err("the NovaOS runtime path contains control characters".into());
    }
    let quoted_runtime = format!("\"{}\"", runtime.replace('\\', "\\\\").replace('"', "\\\""));
    let manifest = include_str!("../../../sdk/window-example/Cargo.toml.in")
        .replace("@NOVA_USER@", &quoted_runtime);
    fs::create_dir(destination)?;
    fs::create_dir(destination.join("src"))?;
    fs::create_dir(destination.join(".cargo"))?;
    for (name, content) in [
        ("Cargo.toml", manifest.as_bytes()),
        (
            ".cargo/config.toml",
            include_bytes!("../../../sdk/window-example/config.toml"),
        ),
        (
            "build.rs",
            include_bytes!("../../../sdk/window-example/build.rs"),
        ),
        (
            "src/main.rs",
            include_bytes!("../../../sdk/window-example/main.rs"),
        ),
        ("link.ld", include_bytes!("../../../user/link-general.ld")),
        (
            "rust-toolchain.toml",
            include_bytes!("../../../rust-toolchain.toml"),
        ),
    ] {
        fs::write(destination.join(name), content)?;
    }
    checked(
        cargo()
            .current_dir(destination)
            .args(["generate-lockfile", "--offline"]),
    )?;
    Ok(())
}

pub fn example_package() -> Result<Vec<u8>> {
    let scratch = Scratch::named("nova-window-sdk")?;
    // Spaces exercise Cargo and the generated linker-script argument.
    let project = scratch.path().join("Window SDK Example");
    initialize(&project)?;
    checked(
        cargo()
            .current_dir(&project)
            .args(["build", "--locked", "--offline", "--release"]),
    )?;
    let executable = project
        .join("target")
        .join(TARGET)
        .join("release")
        .join(EXAMPLE_NAME);
    package::encode(&executable, EXAMPLE_NAME, EXAMPLE_VERSION)
}

pub fn read_example(path: &Path) -> Result<Vec<u8>> {
    let bytes = read_regular(path, MAX_PACKAGE_SIZE)?;
    let app = Package::parse(&bytes)?;
    if app.name() != EXAMPLE_NAME || app.version() != EXAMPLE_VERSION {
        return Err(
            format!("expected the {EXAMPLE_NAME} {EXAMPLE_VERSION} example package").into(),
        );
    }
    Ok(bytes)
}
