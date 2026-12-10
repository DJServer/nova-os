use nova_abi::{
    package::{Dependencies, Dependency, Package, Version},
    storage::{
        CATALOG_SECTORS, MAX_TEXT, RECORD_SECTORS, Sector,
        block::{BlockDevice, Error},
        installed::REGISTRY_SECTORS,
        volume::Volume,
    },
};

#[path = "support/package.rs"]
mod package_fixture;

struct SourceDisk(Vec<Sector>);

impl BlockDevice for &SourceDisk {
    fn read(&mut self, sector: u64) -> Result<Sector, Error> {
        self.0.get(sector as usize).copied().ok_or(Error::Device)
    }

    fn write(&mut self, _: u64, _: &Sector) -> Result<(), Error> {
        panic!("reading the legacy source must never write to it");
    }
}

#[path = "../fixtures/load_066.rs"]
mod load_066;

fn fixture() -> SourceDisk {
    SourceDisk(load_066::sectors())
}

#[test]
fn reads_every_066_object_and_preserves_package_dependencies() {
    let disk = fixture();
    let mut volume = Volume::open(&disk).unwrap();
    assert_eq!(
        volume.read_note(&mut [0; MAX_TEXT]).unwrap(),
        b"Milestone 066 note"
    );
    let directory = volume.read_directory().unwrap();
    let files: Vec<_> = directory
        .files()
        .map(|file| (file.name(), file.text()))
        .collect();
    assert_eq!(
        files,
        [
            ("plan.txt", b"first line\nsecond line".as_slice()),
            ("empty-space.txt", b"  "),
        ]
    );

    let registry = volume.installed_packages().unwrap();
    assert_eq!(registry.entries().count(), 2);
    let base = registry.find("base").unwrap();
    let app = registry.find("app").unwrap();
    assert_eq!(base.source(), "base-v2.npkg");
    assert_eq!(base.version, Version(2, 0, 0));
    assert_eq!(app.source(), "app-v1.npkg");
    assert_eq!(app.version, Version(1, 2, 3));
    assert_eq!(base.dependencies, Dependencies::default());
    let dependency = Dependency::new("base", Version(1, 0, 0)).unwrap();
    let dependencies = Dependencies::new("app", [dependency]).unwrap();
    assert_eq!(app.dependencies, dependencies);
    assert!(registry.satisfies(dependencies));

    let elf = package_fixture::elf();
    for (source, name, version, dependencies, registration) in [
        (
            "base-v1.npkg",
            "base",
            Version(1, 0, 0),
            Dependencies::default(),
            None,
        ),
        (
            "base-v2.npkg",
            "base",
            Version(2, 0, 0),
            base.dependencies,
            Some(base),
        ),
        (
            "app-v1.npkg",
            "app",
            Version(1, 2, 3),
            app.dependencies,
            Some(app),
        ),
    ] {
        let expected = package_fixture::encode(
            &Package::new(name, version, &elf)
                .unwrap()
                .with_dependencies(dependencies)
                .unwrap(),
        );
        let mut file = volume.open_binary(source).unwrap();
        if let Some(entry) = registration {
            assert_eq!(file.info(), entry.binary);
        }
        let mut bytes = vec![0; file.info().bytes];
        assert_eq!(file.read_at(0, &mut bytes).unwrap(), expected.len());
        assert_eq!(bytes, expected);
    }
    let mut extra = volume.open_binary("extra.bin").unwrap();
    let mut bytes = [0; 20];
    assert_eq!(extra.read_at(0, &mut bytes).unwrap(), bytes.len());
    assert_eq!(&bytes, b"unregistered\0binary\xff");
}

#[test]
fn damaged_latest_records_expose_the_066_fallback_without_a_write() {
    let mut disk = fixture();
    for sector in [
        RECORD_SECTORS[1],
        CATALOG_SECTORS[1] + 1,
        REGISTRY_SECTORS[1],
    ] {
        disk.0[sector as usize][0] ^= 1;
    }
    let mut volume = Volume::open(&disk).unwrap();
    assert_eq!(
        volume.read_note(&mut [0; MAX_TEXT]).unwrap(),
        b"previous note"
    );
    assert_eq!(
        volume.read_directory().unwrap().file(0).unwrap().text(),
        b"previous plan"
    );
    let registry = volume.installed_packages().unwrap();
    let base = registry.find("base").unwrap();
    assert_eq!(base.source(), "base-v1.npkg");
    assert_eq!(base.version, Version(1, 0, 0));
    assert_eq!(
        volume.open_binary(base.source()).unwrap().info(),
        base.binary
    );
    assert!(registry.satisfies(registry.find("app").unwrap().dependencies));
}
