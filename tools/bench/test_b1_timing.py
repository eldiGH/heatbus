"""Checks b1_timing.py against synthetic captures with known timing.

Run: python3 tools/bench/test_b1_timing.py
"""

import os
import sys
import tempfile
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import b1_timing as b1  # noqa: E402

LEAD = 104e-6  # coordinator: RSE high one bit before the first start bit
RELEASE = 20e-6  # driver off this long after the last stop bit
TURNAROUND = 7e-3  # room unit: request end to its first start bit


def frame(*body):
    crc = b1.crc16(bytes(body))
    return bytes(body) + bytes([crc & 0xFF, crc >> 8])


def read_request(start, count):
    return frame(1, 0x03, start >> 8, start & 0xFF, count >> 8, count & 0xFF)


def read_reply(count):
    return frame(1, 0x03, 2 * count, *([0x12] * (2 * count)))


class Capture:
    """Edges of six signals: the coordinator's (C) and the room unit's (R)."""

    NAMES = ["CTX", "CRX", "CRSE", "RTX", "RRX", "RRSE"]

    def __init__(self):
        self.edges = {n: [(0.0, 1 if n.endswith(("TX", "RX")) else 0)] for n in self.NAMES}

    def set(self, name, t, v):
        self.edges[name].append((t, v))

    def uart(self, names, t0, data):
        """Characters back to back from t0, on every line in `names`. Returns the end of the last stop bit."""
        t = t0
        for byte in data:
            bits = [0] + [(byte >> k) & 1 for k in range(8)] + [1]
            for k, v in enumerate(bits):
                for n in names:
                    self.set(n, t + k * b1.TBIT, v)
            t += b1.TCHAR
        return t

    def transaction(self, t, request, reply, contention=0.0):
        """A request from the coordinator at t and, unless reply is None, the
        room unit's reply. Returns when the line is free again."""
        self.set("CRSE", t, 1)
        end = self.uart(["CTX", "RRX"], t + LEAD, request)
        self.set("CRSE", end + RELEASE, 0)
        if reply is None:
            return end
        r0 = end + TURNAROUND
        # The room unit raises RSE just before its first start bit; with
        # contention, before the coordinator has let go.
        self.set("RRSE", end + RELEASE - contention if contention else r0 - 5e-6, 1)
        rend = self.uart(["RTX", "CRX"], r0, reply)
        self.set("RRSE", rend + RELEASE, 0)
        return rend

    def write(self, path, t_end):
        changes = []
        for i, n in enumerate(self.NAMES):
            for t, v in self.edges[n]:
                changes.append((round(t * 1e9), i, v))
        changes.sort()
        with open(path, "w") as f:
            f.write("$timescale 1 ns $end\n$scope module bench $end\n")
            for i, n in enumerate(self.NAMES):
                f.write(f"$var wire 1 {chr(33 + i)} {n} $end\n")
            f.write("$upscope $end\n$enddefinitions $end\n")
            for t, i, v in changes:
                f.write(f"#{t} {v}{chr(33 + i)}\n")
            f.write(f"#{round(t_end * 1e9)}\n")


HEADER, HOT, FULL = read_request(0, 3), read_request(0x70, 6), read_request(0, 125)


def poll_session(contention=0.0):
    """First contact, steady polling, a knob turn, a lost reply and its retry."""
    c = Capture()
    free = c.transaction(0.010, HEADER, read_reply(3), contention)
    c.transaction(free + 0.004, FULL, read_reply(125), contention)
    c.transaction(1.010, HOT, read_reply(6), contention)
    free = c.transaction(2.010, HOT, read_reply(6), contention)
    c.transaction(free + 0.004, FULL, read_reply(125), contention)  # change_counter moved
    free = c.transaction(3.010, HOT, None)  # lost: retried after the timeout
    c.transaction(free + 0.104, HOT, read_reply(6), contention)
    c.transaction(4.010, HOT, read_reply(6), contention)
    return c


def analyse(capture):
    with tempfile.NamedTemporaryFile("w", suffix=".vcd", delete=False) as f:
        path = f.name
    try:
        capture.write(path, 5.0)
        signals, t_end = b1.parse_vcd(path)
    finally:
        os.unlink(path)
    master = b1.side(signals, "C")
    slave = b1.side(signals, "R")
    return master, slave, t_end


class MasterSide(unittest.TestCase):
    def test_a_poll_session(self):
        master, slave, t_end = analyse(poll_session())
        rows, problems = b1.master_side(*master, t_end)
        self.assertEqual(problems, [])
        groups = b1.cycles(rows)
        self.assertEqual(
            [b1.describe_cycle(c) for c in groups],
            ["header + full", "hot", "hot + full", "hot (no reply) + hot", "hot"],
        )
        starts = [c[0]["t"] for c in groups]
        for a, b in zip(starts, starts[1:]):
            self.assertAlmostEqual(b - a, 1.0, places=3)
        for row in rows:
            self.assertAlmostEqual(row["lead"], LEAD, delta=2e-6)
            self.assertAlmostEqual(row["release"], RELEASE, delta=2e-6)
            self.assertAlmostEqual(row["max_char_gap"], 0.0, delta=1e-6)
            self.assertEqual(row["echo_edges"], 0)
            if row["gap"] is not None:
                self.assertGreaterEqual(row["gap"], b1.T35)
            if row["outcome"] == "ok":
                self.assertAlmostEqual(row["reply_delay"], TURNAROUND, delta=2e-6)

    def test_the_slave_side_of_the_same_capture(self):
        master, slave, t_end = analyse(poll_session())
        rows, problems, _, _, _, unanswered = b1.slave_side(*slave, t_end)
        self.assertEqual(problems, [])
        self.assertEqual((len(rows), unanswered), (7, 1))
        for row in rows:
            self.assertAlmostEqual(row["gap"], TURNAROUND, delta=2e-6)

    def test_drivers_never_on_together(self):
        master, slave, t_end = analyse(poll_session())
        m, s = master[2].pulses(t_end), slave[2].pulses(t_end)
        self.assertEqual(b1.overlap(m, s), 0.0)
        self.assertTrue(all(h > 6e-3 for h in b1.handovers(m, s)))
        self.assertTrue(all(h > 3e-3 for h in b1.handovers(s, m)))

    def test_contention_is_caught(self):
        master, slave, t_end = analyse(poll_session(contention=50e-6))
        m, s = master[2].pulses(t_end), slave[2].pulses(t_end)
        self.assertGreater(b1.overlap(m, s), 6 * 49e-6)

    def test_request_kinds(self):
        self.assertEqual(b1.request_kind(HEADER), "header")
        self.assertEqual(b1.request_kind(HOT), "hot")
        self.assertEqual(b1.request_kind(FULL), "full")
        self.assertEqual(b1.request_kind(read_request(0x10, 2)), "read 0x0010+2")


if __name__ == "__main__":
    unittest.main()
