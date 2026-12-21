"""Screen linked x86-64 rotation prologues for large fixed stack reservations."""
import re
import shutil
import subprocess
import sys
from pathlib import Path

LIMIT = 4096


def frames(dump):
    for section in re.split(r"(?m)^[0-9a-f]+ <", dump)[1:]:
        name, _, body = section.partition(">:\n")
        match = re.search(r"tasks::rotation::(publish|install|restore)(?:$|::|_active)", name)
        if match:
            prefix = "\n".join(body.splitlines()[:25])
            sizes = re.findall(r"subq\s+\$(0x[0-9a-f]+|[0-9]+), %rsp", prefix)
            yield match[1], name, sum(int(n, 0) for n in sizes)


def check(tool, image):
    dump = subprocess.check_output(
        [tool, "-d", "--demangle", "--no-show-raw-insn", image], text=True
    )
    print(image)
    seen = set()
    ok = True
    for kind, name, size in frames(dump):
        print(size, name)
        seen.add(kind)
        ok &= size <= LIMIT
    if seen != {"publish", "install", "restore"}:
        print("Missing dispatch symbols. Check the image and disassembler.")
        return False
    return ok


if __name__ == "__main__":
    if len(sys.argv) < 2:
        sys.exit("Pass linked, unstripped dispatch kernel ELF paths")
    tool = shutil.which("llvm-objdump") or Path("/opt/homebrew/opt/llvm/bin/llvm-objdump")
    sys.exit(int(not all([check(tool, path) for path in sys.argv[1:]])))
