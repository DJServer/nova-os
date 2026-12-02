"""Write the deterministic NovaOS distribution ZIP from xtask's checked outputs."""

from hashlib import sha256
from pathlib import Path
import sys
from zipfile import ZIP_STORED, ZipFile, ZipInfo


def main(version, disk, kernel, user):
    bundle = Path(disk).with_name(f"novaos-{version}-x86_64.zip")
    members = {
        "LICENSE": Path("LICENSE"),
        "LIMINE.LIC": Path("boot/vendor/limine/LICENSE"),
        "README.md": Path("docs/milestones/016-prototype.md"),
        "kernel.elf": Path(kernel),
        "novaos.img": Path(disk),
        "user.elf": Path(user),
    }
    staging = bundle.with_suffix(".zip.tmp")
    checksums = []
    with ZipFile(staging, "w", compression=ZIP_STORED) as archive:
        for name, path in sorted(members.items()):
            data = path.read_bytes()
            add_file(archive, name, data)
            checksums.append(f"{sha256(data).hexdigest()}  {name}\n")
        add_file(archive, "SHA256SUMS", "".join(checksums).encode("ascii"))
    digest = sha256(staging.read_bytes()).hexdigest()
    checksum = bundle.with_suffix(".zip.sha256")
    checksum_staging = checksum.with_suffix(".sha256.tmp")
    checksum_staging.write_bytes(f"{digest}  {bundle.name}\n".encode("ascii"))
    staging.replace(bundle)
    checksum_staging.replace(checksum)
    print(f"Release {bundle}")


def add_file(archive, name, data):
    member = ZipInfo(name, date_time=(2000, 1, 1, 0, 0, 0))
    member.create_system = 3
    member.external_attr = 0o100644 << 16
    archive.writestr(member, data)


if __name__ == "__main__":
    main(*sys.argv[1:])
