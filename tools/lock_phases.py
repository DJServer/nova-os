"""Split cumulative Runtime hold snapshots of a lock-profile log by phase.

Usage: python3 tools/lock_phases.py LOG...
Each row covers the time since the previous snapshot and is labelled with
the workload line that ended it.
"""
import re
import sys

START = re.compile(r"Runtime holds: at (\d+) ns, (\d+) unlisted")
SITE = re.compile(r"Runtime hold: (\S+) (\d+) (\d+) (\d+)")


def snapshots(lines):
    found = []
    for line in map(str.strip, lines):
        if m := START.fullmatch(line):
            found.append([int(m[1]), {}, "program end"])
        elif found and (m := SITE.fullmatch(line)):
            found[-1][1][m[1]] = int(m[2]), int(m[3])
        elif found and line.startswith("Scale: ") and found[-1][2] == "program end":
            found[-1][2] = line.removeprefix("Scale: ")
    return found


def main():
    for path in sys.argv[1:]:
        with open(path, errors="replace") as log:
            rows = snapshots(log)
        if not rows:
            sys.exit(f"{path}: no Runtime hold snapshots")
        print(path)
        before, base = 0, {}
        for at, sites, label in rows:
            delta = {site: (n - base.get(site, (0, 0))[0], t - base.get(site, (0, 0))[1])
                     for site, (n, t) in sites.items()}
            held = sum(t for _, t in delta.values())
            span = max(at - before, 1)
            print(f"{span / 1e6:9.1f} ms, held {held / 1e6:8.1f} ms ({100 * held / span:3.0f}%), "
                  f"{sum(n for n, _ in delta.values()):6} holds | {label}")
            for site, (n, t) in sorted(delta.items(), key=lambda row: -row[1][1])[:4]:
                if t:
                    print(f"            {site:24} {n:6} {t / 1e6:9.1f} ms")
            before, base = at, sites


if __name__ == "__main__":
    main()
