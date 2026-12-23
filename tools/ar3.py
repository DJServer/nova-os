"""Extract numeric AR3 evidence from a fresh, successful local matrix."""
import csv
import hashlib
import itertools
import re
import sys
from pathlib import Path

ROOT = Path("target/genesis")
CPUS = (1, 2, 4, 8)


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def sample(text, prefix):
    rows = [s.removeprefix(prefix) for s in text.splitlines() if s.startswith(prefix)]
    require(len(rows) == 1, f"{prefix} expected one row, got {len(rows)}")
    return rows[0]


def ledger(text):
    row = sample(text, "CPU time: tasks were charged ")
    bsp, aps, _, busiest, elapsed, retired, domains, _, _ = map(int, re.findall(r"\d+", row))
    require(retired == domains and abs(bsp + aps - retired) <= 1 and retired > 0,
            "CPU conservation failure")
    require(bsp <= elapsed and busiest <= elapsed, f"charged CPU exceeds elapsed time: {row}")
    return bsp, aps, busiest, elapsed, retired


def report():
    for image in ("benchmark", "task-scale", "lock-profile", "cpu-demand"):
        print(image, hashlib.sha256((ROOT / f"{image}.img").read_bytes()).hexdigest())

    with (ROOT / "benchmark.csv").open() as f:
        rows = list(csv.DictReader(f))
    expected = set(itertools.product(CPUS, ("idle", "cpu", "storage"), range(3), range(2)))
    print("benchmark vCPU load trial enabled elapsed_ns n p50_ns p95_ns p99_ns p999_ns max_ns")
    for r in rows:
        if r["metric"] != "ipc":
            continue
        key = int(r["cpus"]), r["load"], int(r["trial"]), int(r["enabled"])
        require(key in expected and r["n"] == "1024", f"unexpected window {key}")
        expected.remove(key)
        print("ipc", *key, r["elapsed_ns"], r["n"], r["p50_ns"], r["p95_ns"],
              r["p99_ns"], r["p999_ns"], r["max_ns"])
    require(not expected, f"missing windows {expected}")

    print("benchmark-clock vCPU bsp_us aps_us busiest_us elapsed_us retired_us")
    for cpu in CPUS:
        text = (ROOT / f"benchmark.bench-{cpu}.serial").read_text(errors="replace")
        print("benchmark-clock", cpu, *ledger(text))

    print("scale vCPU peak64_ns bsp_us aps_us busiest_us elapsed_us retired_us")
    for cpu in CPUS:
        t = (ROOT / f"task-scale.task-scale-{cpu}.serial").read_text(errors="replace")
        peak = int(sample(t, "Scale: 64 peak replies in ").split()[0])
        require("1280 cancelled," in t and "1024 live across 16 owners" in t, "missing churn")
        print("scale", cpu, peak, *ledger(t))

    print("profile vCPU observer attempts inactive withdrawn expired eligibility retained yields timers overlap admissions first second repeated settlements extended")
    payer_coverage = [False] * 3
    remote_coverage = [0, 0]
    backlog_direct = 0
    retained_waits = 0
    for cpu, mode in itertools.product((4, 8), ("false", "true")):
        t = (ROOT / f"lock-profile.lock-{cpu}-{mode}.serial").read_text(errors="replace")
        ledger(t)
        decisions = list(map(int, sample(t, "BSP decisions: ").split()))
        turns = list(map(int, sample(t, "BSP mixed switches: ").split()))
        require(len(decisions) == 6 and len(turns) == 4 and
                decisions[0] == sum(decisions[1:]) + sum(turns[:2]), "decision imbalance")
        relays = int(sample(t, "AP competing yields: "))
        starts = int(sample(t, "AP loans: ").split()[0])
        direct = int(sample(t, "AP direct switches: "))
        timers = int(sample(t, "AP timer switches: "))
        queued = int(sample(t, "AP task queue switches: "))
        weighted = int(sample(t, "AP weighted switches: "))
        require(0 < weighted <= queued, "weighted AP dispatch")
        print("ap_weighted", cpu, mode, weighted)
        require(0 < relays <= min(queued, starts - direct, direct - timers), "AP competing yields")
        print("ap_competing", cpu, mode, relays)
        remote_y, remote_t = map(int, sample(t, "AP remote placement switches: ").split())
        require(0 <= remote_y <= direct - timers - relays and 0 <= remote_t <= timers
                and remote_y + remote_t + relays <= queued, "remote dispatch imbalance")
        empty, own, remote, advanced, busy, claimed = map(
            int, sample(t, "AP timer placement: ").split())
        require(min(empty, own) >= 0 and remote_t <= claimed <= busy <= advanced <= remote,
                "AP remote timer funnel imbalance")
        weighted_min, ordinary_min = map(int, sample(t, "Scale: timer CPU minima ").split())
        require(min(weighted_min, ordinary_min) > 0, "stalled timer participant")
        print("ap_timer", cpu, mode, empty, own, remote, advanced, busy, claimed,
              remote_t, weighted_min, ordinary_min)
        remote_coverage[0] += remote_y
        remote_coverage[1] += remote_t
        print("ap_remote", cpu, mode, remote_y, remote_t)
        groups = []
        for name in ("arrivals", "backlog", "mailbox wakes"):
            counts = list(map(int, sample(t, f"AP {name}: ").split()))
            require(len(counts) == 4 and min(counts) >= 0 and counts[0] == sum(counts[1:]),
                    f"AP {name} imbalance")
            groups.append(counts)
        arrivals, backlog, wakes = groups
        # A mailbox wake can also be a backlog admission.
        require(all(max(b, w) <= a for a, b, w in zip(arrivals, backlog, wakes))
                and arrivals[1] <= queued and arrivals[2] <= starts - direct,
                "AP admission subset imbalance")
        backlog_direct += backlog[1]
        print("ap_admissions", cpu, mode, *arrivals, *backlog, *wakes)
        py, pt = map(int, sample(t, "BSP worker peers: ").split())
        require(0 < py <= turns[0] and 0 < pt <= turns[1], "worker-only dispatch")
        supervised = sum(turns[:2]) - py - pt
        print("workers", cpu, mode, py, pt)
        mixed = list(map(int, sample(t, "BSP mixed payers: ").split()))
        y, tick, priority = mixed
        elapsed, a, b = map(int, sample(t, "Scale: sibling progress ").split())
        require(0 <= y <= turns[0] - py and 0 <= tick <= turns[1] - pt and 0 <= priority <= y + tick
                and 0 < elapsed <= 10_000_000_000 and min(a, b) > 0, "invalid sibling progress")
        payer_coverage = [seen or n > 0 for seen, n in zip(payer_coverage, mixed)]
        print("siblings", cpu, mode, *mixed, elapsed, a, b)
        elapsed, a, b = map(int, sample(t, "Scale: timed progress ").split())
        require(0 < elapsed <= 10_000_000_000 and min(a, b) > 0, "timed siblings")
        print("timed", cpu, mode, elapsed, a, b)
        y, tick = map(int, sample(t, "BSP remote competition: ").split())
        elapsed, a, b = map(int, sample(t, "Scale: pressure progress ").split())
        least = sample(t, "Scale: minimum pressure CPU ")
        require(0 < y <= turns[0] and 0 <= tick <= turns[1] and least.endswith(" ns.")
                and 0 < elapsed <= 10_000_000_000 and min(a, b, int(least[:-4])) > 0,
                "missing dispatch under remote competition or stalled pressure tenant")
        print("pressure", cpu, mode, y, tick, elapsed, a, b, least[:-4])
        first, second, repeated = map(int, sample(t, "BSP turns: ").split())
        require(0 <= second <= first <= turns[3] and repeated >= 0
                and (not repeated or second > 0) and first + second + repeated == sum(turns[:2]),
                "BSP turn imbalance")
        resumes, waits = map(int, sample(t, "BSP retained across AP IPC: ").split())
        served = re.search(r"served (\d+) system calls, .*? (\d+) at a served mailbox wait",
                           sample(t, "AP loans: "))
        require(served and 0 <= waits <= int(served[2]) and resumes >= 0
                and resumes + waits <= int(served[1]), "invalid detached AP IPC counts")
        retained_waits += waits
        print("ap_ipc_retained", cpu, mode, resumes, waits)
        settlements = int(sample(t, "BSP concurrent settlements: "))
        require(settlements >= 0 and (mode == "true" or (settlements and repeated)),
                "missing detached settlement or repeat")
        extended = int(sample(t, "BSP restart windows: "))
        require(0 <= extended <= turns[3] and (mode == "true" or extended > 0),
                "invalid BSP restart windows")
        print("profile", cpu, mode, *decisions, *turns, first, second, repeated, settlements, extended)
        offered, accepted, withdrawn = map(int, sample(t, "BSP restart offers: ").split())
        require(0 < accepted <= first and withdrawn >= 0 and first + withdrawn <= turns[3]
                and offered == accepted + withdrawn, "restart offer imbalance")
        print("offers", cpu, mode, offered, accepted, withdrawn)
        last, started, cancelled = map(int, sample(t, "BSP last returns: ").split())
        require(last == started + cancelled and 0 < started <= accepted
                and 0 <= cancelled <= withdrawn, "last-return imbalance")
        single = int(sample(t, "Scale: 8 single clock yields in ").split()[0])
        require(0 < single <= 10_000_000_000, "invalid single-worker duration")
        print("last", cpu, mode, last, started, cancelled, single)
        queue = list(map(int, sample(t, "BSP queue: ").split()))
        published, started, returned, rotations, peers = queue
        require(min(queue) >= 0 and published == started + returned
                and 0 < started <= rotations <= supervised
                and peers <= min(rotations, turns[1] - pt), "invalid BSP queue")
        print("queue", cpu, mode, *queue)
        renewals = int(sample(t, "BSP service renewals: "))
        ns = int(sample(t, "Scale: 512 competing clock yields in ").split()[0])
        fifo = int(sample(t, "BSP FIFO renewals: "))
        require(0 < fifo <= renewals and renewals + fifo <= supervised // 2
                and 0 < ns <= 10_000_000_000,
                "invalid service renewal coverage")
        print("service", cpu, mode, renewals, fifo, ns)
        paths = list(map(int, sample(t, "BSP paths: ").split()))
        ly, sy, ty, lt, st, tt = paths
        migratable = int(sample(t, "BSP migratable ticks: "))
        renewed = int(sample(t, "BSP local ticks: "))
        require(0 < migratable <= renewed <= lt, "migratable BSP timer accounting")
        print("migratable", cpu, mode, migratable, renewed)
        require(min(paths) >= 0 and ly + sy + lt + st == decisions[0]
                and ly >= turns[0] and lt >= turns[1] + decisions[5]
                and all(n <= tickets and bool(n) == bool(tickets)
                        for n, tickets in ((sy, ty), (st, tt))), "dispatch path imbalance")
        shared = list(map(int, sample(t, "BSP shared outcomes: ").split()))
        require(len(shared) == 48 and min(shared) >= 0 and not shared[5],
                "invalid BSP shared outcomes")
        destinations = list(map(int, sample(t, "BSP handoff destinations: ").split()))
        require(len(destinations) == 18 and min(destinations) >= 0, "invalid handoff destinations")
        totals = []
        for i, kind in enumerate(("yield", "tick", "roll")):
            events = shared[16*i:16*i+8]
            attempts = shared[16*i+8:16*i+16]
            require(all(a >= e and bool(a) == bool(e) for e, a in zip(events, attempts)),
                    "invalid shared attempts")
            totals.extend([sum(events), sum(attempts)])
            targets = destinations[6*i:6*i+6]
            retries = attempts[4] - events[4]
            require(sum(targets) == events[4] and sum(targets[3:]) <= retries
                    and bool(sum(targets[3:])) == bool(retries), "handoff imbalance")
            print("destinations", cpu, mode, kind, *targets)
            print("shared", cpu, mode, kind, *events, *attempts)
        require(totals[:2] == [sy, ty] and totals[2]+totals[4] == st
                and totals[3]+totals[5] == tt, "shared outcome imbalance")
        # Count actual tickets, including retries, by initial outcome.
        # Period roll is a subset, never an additional dispatch.
        tickets = [sum(shared[j::16]) for j in range(8, 16)]
        groups = (sum(tickets[:4]), tickets[4], tickets[5], sum(tickets[6:]))
        require(sum(groups) == ty + tt, "ticket attribution imbalance")
        print("tickets", cpu, mode, *groups, ty + tt - sy - st, totals[5])
        print("paths", cpu, mode, *paths)
        for cause in ("wait", "ap_wait", "hold", "select"):
            print("ns", cpu, mode, cause, sample(t, f"METRIC {cause} "))

    require(retained_waits > 0, "no AP wait retained BSP ownership")
    require(backlog_direct > 0, "missing direct AP backlog dispatch")
    require(all(remote_coverage), "missing AP remote yield or timer switch")
    require(all(payer_coverage), "missing mixed payer coverage")
    print("demand vCPU round periods longest_us min_service_us")
    for cpu, trial in itertools.product(CPUS, range(1, 4)):
        t = (ROOT / f"cpu-demand.demand-{trial}-{cpu}.serial").read_text(errors="replace")
        ledger(t)
        periods = re.findall(r"^Periods: (.+)$", t, re.M)
        require(len(periods) == 2, f"incomplete periods {cpu}/{trial}")
        require(periods[0] == periods[1], "period replay mismatch")
        print("demand", cpu, trial, *periods[0].split()[:3])


if __name__ == "__main__":
    if len(sys.argv) != 1:
        raise SystemExit("run from workspace root after the four xtask commands")
    report()
