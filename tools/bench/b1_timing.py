"""B1 timing on an RS-485 link, from a sigrok VCD capture (§16, B1).

Each side is captured at its MCU's pins: the UART's TX (to the transceiver's
DI), RX (from RO) and the direction pin RSE (DE and /RE). A side's channels
are named <prefix>TX, <prefix>RX and <prefix>RSE.

  --slave PREFIX   the room unit's channels: its replies (bench step 1)
  --master PREFIX  the coordinator's channels: its requests and the poll
                   cadence (bench step 3)

With both, the two drivers are also checked never to be on at once. With
neither, the slave side is read from channels named TX, RX and RSE.

8N1 characters are decoded from the edges, every frame's CRC is checked, and
each metric is reported with its Modbus RTU limit.
"""

import argparse
import bisect
import statistics
import sys

BAUD = 9600
TBIT = 1.0 / BAUD
TCHAR = 10 * TBIT  # 8N1
T35 = 3.5 * TCHAR  # 3.646 ms
T15 = 1.5 * TCHAR  # 1.563 ms
# Requests further apart than this belong to different poll cycles.
CYCLE_SPLIT = 0.5


def parse_vcd(path):
    """Signals by name, each as (times, values) of its changes; and the end time."""
    units = {"s": 1.0, "ms": 1e-3, "us": 1e-6, "ns": 1e-9, "ps": 1e-12}
    ids, scale, t = {}, None, 0
    signals = {}
    with open(path) as f:
        header = True
        for line in f:
            tok = line.split()
            if not tok:
                continue
            if header:
                if tok[0] == "$timescale":
                    if len(tok) >= 3 and tok[2] != "$end":
                        scale = float(tok[1]) * units[tok[2]]
                    else:  # "1ns" in one token
                        num = tok[1].rstrip("munps")
                        scale = float(num) * units[tok[1][len(num):]]
                elif tok[0] == "$var":
                    ids[tok[3]] = tok[4]
                    signals[tok[4]] = ([], [])
                elif tok[0] == "$enddefinitions":
                    header = False
                continue
            for x in tok:
                if x[0] == "#":
                    t = int(x[1:]) * scale
                elif x[0] in "01" and x[1:] in ids:
                    times, vals = signals[ids[x[1:]]]
                    v = int(x[0])
                    if not vals or vals[-1] != v:
                        times.append(t)
                        vals.append(v)
    return signals, t


class Line:
    def __init__(self, times, vals):
        self.t, self.v = times, vals

    def level(self, at):
        i = bisect.bisect_right(self.t, at) - 1
        return self.v[max(i, 0)]

    def edges(self, value, start, end):
        i = bisect.bisect_left(self.t, start)
        while i < len(self.t) and self.t[i] <= end:
            if self.v[i] == value:
                yield self.t[i]
            i += 1

    def count_edges(self, start, end):
        return sum(1 for _ in self.edges(0, start, end)) + sum(1 for _ in self.edges(1, start, end))

    def pulses(self, t_end):
        """(rise, fall) of every high pulse that ends inside the capture."""
        rises = list(self.edges(1, 0, t_end))
        falls = list(self.edges(0, 0, t_end))
        out = []
        for r in rises:
            i = bisect.bisect_right(falls, r)
            if i < len(falls):
                out.append((r, falls[i]))
        return out

    def chars(self):
        """8N1 characters: (start-bit time, byte, stop bit ok)."""
        out, i = [], 0
        while i < len(self.t):
            if self.v[i] != 0:
                i += 1
                continue
            t0 = self.t[i]
            byte = sum(self.level(t0 + (1.5 + k) * TBIT) << k for k in range(8))
            stop_ok = self.level(t0 + 9.5 * TBIT) == 1
            out.append((t0, byte, stop_ok))
            i = bisect.bisect_left(self.t, t0 + 9.5 * TBIT)
        return out


def crc16(data):
    crc = 0xFFFF
    for b in data:
        crc ^= b
        for _ in range(8):
            crc = (crc >> 1) ^ 0xA001 if crc & 1 else crc >> 1
    return crc


def crc_ok(frame):
    return len(frame) >= 4 and crc16(frame[:-2]) == frame[-2] | frame[-1] << 8


def side(signals, prefix):
    names = [prefix + n for n in ("TX", "RX", "RSE")]
    missing = [n for n in names if n not in signals]
    if missing:
        sys.exit(f"no channel {', '.join(missing)} in the capture; it has {', '.join(sorted(signals))}")
    return tuple(Line(*signals[n]) for n in names)


def max_char_gap(chars):
    return max((b[0] - (a[0] + TCHAR) for a, b in zip(chars, chars[1:])), default=0.0)


def frames(chars):
    """Characters split into frames at silences longer than t1.5."""
    out = []
    for c in chars:
        if out and c[0] - (out[-1][-1][0] + TCHAR) <= T15:
            out[-1].append(c)
        else:
            out.append([c])
    return out


def slave_side(tx, rx, rse, t_end):
    """One row per reply (an RSE pulse), with the request before it.
    Requests that got no reply are counted, not paired."""
    tx_chars, rx_chars = tx.chars(), rx.chars()
    rows, problems = [], []
    unanswered = 0
    prev_end = 0.0
    for r, f in rse.pulses(t_end):
        reply = [c for c in tx_chars if r <= c[0] <= f]
        before = frames([c for c in rx_chars if prev_end <= c[0] < r])
        unanswered += max(len(before) - 1, 0)
        request = before[-1] if before else []
        prev_end = f
        if not reply or not request:
            problems.append(f"{r * 1e3:10.3f} ms: RSE pulse without {'reply' if not reply else 'request'}")
            continue
        req_bytes = bytes(c[1] for c in request)
        rep_bytes = bytes(c[1] for c in reply)
        bad_stop = [c for c in request + reply if not c[2]]
        if not crc_ok(req_bytes) or not crc_ok(rep_bytes) or bad_stop:
            problems.append(
                f"{r * 1e3:10.3f} ms: request {req_bytes.hex(' ')} crc {crc_ok(req_bytes)}, "
                f"reply crc {crc_ok(rep_bytes)}, {len(bad_stop)} framing errors"
            )
        req_end = request[-1][0] + TCHAR
        rep_end = reply[-1][0] + TCHAR
        rows.append(
            {
                "kind": f"fn 0x{rep_bytes[1]:02x}, {len(rep_bytes)}-byte reply",
                "gap": reply[0][0] - req_end,  # bus silence before the reply
                "lead": reply[0][0] - r,  # RSE high -> first start bit
                "release": f - rep_end,  # last stop bit end -> RSE low
                "max_char_gap": max_char_gap(reply),
                "echo_edges": rx.count_edges(r, f),
            }
        )
    stray = [c for c in rx_chars if c[0] >= prev_end]
    return rows, problems, len(rx_chars), len(tx_chars), stray, unanswered


def request_kind(frame):
    """What a request asks, in the poller's terms (§5.4)."""
    if len(frame) == 8 and frame[1] == 0x03:
        start, count = frame[2] << 8 | frame[3], frame[4] << 8 | frame[5]
        return {(0x0000, 3): "header", (0x0070, 6): "hot", (0x0000, 125): "full"}.get(
            (start, count), f"read {start:#06x}+{count}"
        )
    return f"fn 0x{frame[1]:02x}" if len(frame) > 1 else "?"


def master_side(tx, rx, rse, t_end):
    """One row per request (an RSE pulse), with the reply after it."""
    tx_chars, rx_chars = tx.chars(), rx.chars()
    pulses = rse.pulses(t_end)
    rows, problems = [], []
    line_free_at = None  # end of the last activity on the line
    for i, (r, f) in enumerate(pulses):
        request = [c for c in tx_chars if r <= c[0] <= f]
        until = pulses[i + 1][0] if i + 1 < len(pulses) else t_end
        reply = [c for c in rx_chars if f < c[0] < until]
        if not request:
            problems.append(f"{r * 1e3:10.3f} ms: RSE pulse without a request")
            continue
        req_bytes = bytes(c[1] for c in request)
        rep_bytes = bytes(c[1] for c in reply)
        if not crc_ok(req_bytes) or any(not c[2] for c in request):
            problems.append(f"{r * 1e3:10.3f} ms: request {req_bytes.hex(' ')} damaged")
        req_start, req_end = request[0][0], request[-1][0] + TCHAR
        if not reply:
            outcome = "no reply"
        elif not crc_ok(rep_bytes) or any(not c[2] for c in reply):
            outcome = "bad reply"
            problems.append(f"{r * 1e3:10.3f} ms: reply {rep_bytes[:12].hex(' ')}… damaged")
        elif rep_bytes[1] & 0x80:
            outcome = f"exception {rep_bytes[2]:02}"
        else:
            outcome = "ok"
        rows.append(
            {
                "t": req_start,
                "kind": request_kind(req_bytes),
                "outcome": outcome,
                "gap": None if line_free_at is None else req_start - line_free_at,
                "lead": req_start - r,
                "release": f - req_end,
                "max_char_gap": max_char_gap(request),
                "echo_edges": rx.count_edges(r, f),
                "reply_delay": reply[0][0] - req_end if reply else None,
            }
        )
        line_free_at = reply[-1][0] + TCHAR if reply else req_end
    return rows, problems


def cycles(rows):
    """Requests grouped into poll cycles."""
    out = []
    for row in rows:
        if out and row["t"] - out[-1][0]["t"] < CYCLE_SPLIT:
            out[-1].append(row)
        else:
            out.append([row])
    return out


def describe_cycle(cycle):
    return " + ".join(r["kind"] + ("" if r["outcome"] == "ok" else f" ({r['outcome']})") for r in cycle)


def overlap(a, b):
    """Total time two lists of (rise, fall) pulses are high together."""
    total = 0.0
    for r, f in a:
        for r2, f2 in b:
            if r2 < f and f2 > r:
                total += min(f, f2) - max(r, r2)
    return total


def handovers(first, second):
    """For each pulse of `second`: time since the last pulse of `first` ended."""
    falls = sorted(f for _, f in first)
    out = []
    for r, _ in second:
        i = bisect.bisect_right(falls, r)
        if i:
            out.append(r - falls[i - 1])
    return out


def print_stat(name, vals, limit_text, ok, unit=1e3, fmt="{:8.3f}"):
    vals = [v for v in vals if v is not None]
    if not vals:
        return
    lo, med, hi = min(vals), statistics.median(vals), max(vals)
    verdict = "" if ok is None else ("PASS" if all(ok(v) for v in vals) else "FAIL")
    print(f"  {name:<36} {fmt.format(lo * unit)} {fmt.format(med * unit)} {fmt.format(hi * unit)}   {limit_text:<22} {verdict}")


def print_header():
    print(f"  {'metric':<36} {'min':>8} {'median':>8} {'max':>8}   {'requirement':<22} verdict")


def report_slave(name, lines, t_end):
    rows, problems, n_rx, n_tx, stray, unanswered = slave_side(*lines, t_end)
    print(
        f"slave side ({name}): {n_rx} RX chars, {n_tx} TX chars, {len(rows)} replies, "
        f"{unanswered} requests without one, {len(problems)} problems"
    )
    kinds = {}
    for row in rows:
        kinds[row["kind"]] = kinds.get(row["kind"], 0) + 1
    for k, n in sorted(kinds.items()):
        print(f"  {n:5d} x {k}")
    for p in problems[:20]:
        print("  PROBLEM", p)
    if len(stray) > 1:
        print(f"  note: {len(stray)} RX chars after the last reply (an unanswered request at the end?)")
    print()
    print_header()
    col = lambda k: [r[k] for r in rows]  # noqa: E731
    print_stat("gap before reply (ms)", col("gap"), ">= t3.5 = 3.646 ms", lambda v: v >= T35)
    print_stat("RSE high -> first start bit (us)", col("lead"), "> 0", lambda v: v > 0, 1e6, "{:8.1f}")
    print_stat("last stop bit -> RSE low (us)", col("release"), ">= 0, << t3.5", lambda v: 0 <= v < T35, 1e6, "{:8.1f}")
    print_stat("longest gap inside reply (ms)", col("max_char_gap"), "<= t1.5 = 1.563 ms", lambda v: v <= T15)
    print_stat("RX edges while RSE high", col("echo_edges"), "0", lambda v: v == 0, 1, "{:8.0f}")
    print()


def report_master(name, lines, t_end):
    rows, problems = master_side(*lines, t_end)
    groups = cycles(rows)
    outcomes = {}
    for row in rows:
        outcomes[row["outcome"]] = outcomes.get(row["outcome"], 0) + 1
    print(
        f"master side ({name}): {len(rows)} requests in {len(groups)} poll cycles; replies: "
        + ", ".join(f"{k} {v}" for k, v in sorted(outcomes.items()))
    )
    shapes = {}
    for c in groups:
        shapes[describe_cycle(c)] = shapes.get(describe_cycle(c), 0) + 1
    for k, n in sorted(shapes.items(), key=lambda kv: -kv[1]):
        print(f"  {n:5d} x {k}")
    full = [(c[0]["t"], describe_cycle(c)) for c in groups if any(r["kind"] == "full" for r in c)]
    print("  full reads: " + ", ".join(f"{t:.1f} s ({shape})" for t, shape in full))
    for p in problems[:20]:
        print("  PROBLEM", p)
    print()
    print_header()
    col = lambda k: [r[k] for r in rows]  # noqa: E731
    starts = [c[0]["t"] for c in groups]
    print_stat("poll cycle period (ms)", [b - a for a, b in zip(starts, starts[1:])], "1000 (§5.4)", None)
    print_stat("gap before request (ms)", col("gap"), ">= t3.5 = 3.646 ms", lambda v: v >= T35)
    print_stat("RSE high -> first start bit (us)", col("lead"), "> 0", lambda v: v > 0, 1e6, "{:8.1f}")
    print_stat("last stop bit -> RSE low (us)", col("release"), ">= 0, << t3.5", lambda v: 0 <= v < T35, 1e6, "{:8.1f}")
    print_stat("longest gap inside request (ms)", col("max_char_gap"), "<= t1.5 = 1.563 ms", lambda v: v <= T15)
    print_stat("RX edges while RSE high", col("echo_edges"), "0", lambda v: v == 0, 1, "{:8.0f}")
    print_stat("request end -> reply (ms)", col("reply_delay"), "< 100 (reply timeout)", lambda v: v < 0.1)
    print()


def report_both(master, slave, t_end):
    m, s = master[2].pulses(t_end), slave[2].pulses(t_end)
    both = overlap(m, s)
    print("both drivers")
    print_header()
    print_stat("both RSE high at once (us)", [both], "0", lambda v: v == 0, 1e6, "{:8.1f}")
    print_stat("master off -> slave on (ms)", handovers(m, s), "> 0", lambda v: v > 0)
    print_stat("slave off -> master on (ms)", handovers(s, m), "> 0", lambda v: v > 0)
    print()


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("capture", help="sigrok VCD export")
    ap.add_argument("--slave", metavar="PREFIX", help="channel name prefix of the room unit's TX, RX, RSE")
    ap.add_argument("--master", metavar="PREFIX", help="channel name prefix of the coordinator's TX, RX, RSE")
    args = ap.parse_args(argv)
    if args.slave is None and args.master is None:
        args.slave = ""
    signals, t_end = parse_vcd(args.capture)
    print(f"capture {t_end:.1f} s\n")
    master = side(signals, args.master) if args.master is not None else None
    slave = side(signals, args.slave) if args.slave is not None else None
    if master:
        report_master(args.master or "unprefixed", master, t_end)
    if slave:
        report_slave(args.slave or "unprefixed", slave, t_end)
    if master and slave:
        report_both(master, slave, t_end)


if __name__ == "__main__":
    main()
