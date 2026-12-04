use nova_abi::{
    elf::MAX_FILE_SIZE,
    package::{Dependencies, Dependency, MAX_NAME, MAX_PACKAGE_SIZE, Package, Version},
};

#[path = "support/package.rs"]
mod support;
use support::{elf, encode};

#[test]
fn round_trips_a_native_package_with_fixed_byte_order() {
    let elf = elf();
    let encoded = encode(&Package::new("echo", Version(1, 256, 3), &elf).unwrap());
    assert_eq!(
        &encoded[..26],
        b"NOVA-PK1\x01\x00\x04\x00\x01\x00\x00\x01\x03\x00\x01\x10\x00\x00echo"
    );
    let package = Package::parse(&encoded).unwrap();
    assert_eq!(package.name(), "echo");
    assert_eq!(package.version(), Version(1, 256, 3));
    assert_eq!(package.executable(), elf);
    assert_eq!(encode(&package), encoded);
}

#[test]
fn rejects_foreign_abi_corrupt_headers_and_unloadable_elfs() {
    let elf = elf();
    let mut encoded = encode(&Package::new("echo", Version(1, 0, 0), &elf).unwrap());
    for end in [0, 21, 22, 25, 26, encoded.len() - 1] {
        assert!(Package::parse(&encoded[..end]).is_err());
    }
    for (offset, value) in [
        (0, 0),
        (8, 2),
        (10, 255),
        (11, 1),
        (18, 0xff),
        (22, b'/'),
        (26 + 18, 183),
    ] {
        let mut corrupt = encoded.clone();
        corrupt[offset] = value;
        assert!(
            Package::parse(&corrupt).is_err(),
            "accepted changed byte {offset}"
        );
    }
    encoded.push(0);
    assert!(Package::parse(&encoded).is_err());
}

#[test]
fn bounds_names_executables_and_version_components() {
    let mut elf = elf();
    for name in [
        "",
        "a/b",
        "../a",
        "a_b",
        "-a",
        "a-",
        "A",
        "a.elf",
        "кириллица",
    ] {
        assert!(
            Package::new(name, Version(1, 0, 0), &elf).is_err(),
            "{name}"
        );
    }
    for version in [
        "1",
        "1.2",
        "1.2.3.4",
        "+1.2.3",
        "1.02.3",
        "1..3",
        "65536.0.0",
    ] {
        assert!(version.parse::<Version>().is_err(), "{version}");
    }
    assert_eq!("65535.0.1".parse(), Ok(Version(65535, 0, 1)));

    let name = "a".repeat(MAX_NAME);
    elf.resize(MAX_FILE_SIZE, 0);
    let package = Package::new(&name, Version(0, 0, 0), &elf).unwrap();
    assert_eq!(encode(&package).len(), MAX_PACKAGE_SIZE);
    assert!(Package::new(&("a".repeat(MAX_NAME + 1)), Version(0, 0, 0), &elf).is_err());
    elf.push(0);
    assert!(Package::new(&name, Version(0, 0, 0), &elf).is_err());
}

#[test]
fn round_trips_dependencies_and_rejects_duplicate_or_invalid_records() {
    use nova_abi::package::DEPENDENCY_BYTES;

    let elf = elf();
    let dependency = Dependency::new("base", Version(1, 10, 0)).unwrap();
    let second = Dependency::new("other", Version(2, 0, 0)).unwrap();
    let dependencies = Dependencies::new("demo", [dependency, second]).unwrap();
    let package = Package::new("demo", Version(1, 0, 0), &elf)
        .unwrap()
        .with_dependencies(dependencies)
        .unwrap();
    let bytes = encode(&package);
    assert_eq!(&bytes[..8], b"NOVA-PK2");
    assert_eq!(Package::parse(&bytes).unwrap().dependencies(), dependencies);

    let mut duplicate = bytes.clone();
    duplicate[26 + DEPENDENCY_BYTES..26 + 2 * DEPENDENCY_BYTES]
        .copy_from_slice(&dependency.encode());
    assert!(Package::parse(&duplicate).is_err());
    assert!(Package::parse(&bytes[..26 + DEPENDENCY_BYTES]).is_err());
    assert!(Dependencies::new("base", [dependency]).is_err());
    assert!(Dependencies::new("demo", [dependency, second, dependency]).is_err());
}
