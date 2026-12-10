"""The interface bench's console (firmware/ui-bench): sends keys to the
board's USB serial port and copies the board's defmt log to stdout, for
`defmt-print -e ELF stdin` to decode. One program does both because
defmt-print opens a serial port exclusively.

Interactive, keys go to the board as they are typed (Ctrl-C ends):

  python3 tools/bench/ui_console.py PORT | defmt-print -e ELF stdin

Scripted, for a repeatable run: each STEP is SECONDS:KEYS, sent that many
seconds after the start, and the run ends after --seconds:

  python3 tools/bench/ui_console.py PORT --seconds 12 1:p 2:++ 4:p | ...

The keys are listed in firmware/ui-bench/src/console.rs:
+ - p t l > < [ ] { } h k g d f y a w c @HHMM #YYYYMMDD.

The script sets the board's clock as a coordinator would: it sends the PC's
local time and date as @HHMM#YYYYMMDD when it starts, again as the next
minute starts (so the board's clock turns over with the PC's), and then
every hour. --no-clock leaves the clock unset.
"""

import argparse
import os
import select
import sys
import termios
import time
import tty


def parse_step(text):
    at, sep, keys = text.partition(":")
    if not sep or not keys:
        raise argparse.ArgumentTypeError(f"{text!r} is not SECONDS:KEYS")
    try:
        return float(at), keys.encode()
    except ValueError:
        raise argparse.ArgumentTypeError(f"{at!r} is not a number of seconds") from None


def clock_keys(now):
    """The console's keys that set the clock and the date to the local time
    `now`: the time first, as the board refuses a date without a clock."""
    t = time.localtime(now)
    return f"@{t.tm_hour:02}{t.tm_min:02}#{t.tm_year:04}{t.tm_mon:02}{t.tm_mday:02}".encode()


def next_minute(now):
    """When the next local minute starts, as a time.time() value."""
    return (int(now) // 60 + 1) * 60


def next_hour(now):
    """When the next local hour starts, as a time.time() value."""
    t = time.localtime(now)
    return int(now) - t.tm_min * 60 - t.tm_sec + 3600


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("port", help="the board's serial port, e.g. /dev/serial/by-id/usb-heatbus_heatbus_ui_bench_*-if00")
    parser.add_argument("steps", nargs="*", type=parse_step, help="SECONDS:KEYS to send, instead of the keyboard")
    parser.add_argument("--seconds", type=float, help="end the run after this long")
    parser.add_argument("--no-clock", action="store_true", help="do not send the PC's time")
    args = parser.parse_args()

    port = os.open(args.port, os.O_RDWR | os.O_NOCTTY)
    try:
        tty.setraw(port)
    except termios.error:
        sys.exit(f"{args.port} is not a serial port")
    plan = sorted(args.steps)
    keyboard = None if plan or not sys.stdin.isatty() else sys.stdin.fileno()
    saved = termios.tcgetattr(keyboard) if keyboard is not None else None
    if keyboard is not None:
        # Keys without Enter and without echo; output still ends lines as usual.
        tty.setcbreak(keyboard)
    out = sys.stdout.buffer
    start = time.monotonic()
    # The next time to send the clock, and whether one was sent as a
    # minute started; the first goes now, a few seconds behind at most.
    clock_at = None if args.no_clock else time.time()
    on_the_minute = False
    try:
        while args.seconds is None or time.monotonic() - start < args.seconds:
            now = time.monotonic() - start
            while plan and plan[0][0] <= now:
                os.write(port, plan.pop(0)[1])
            if clock_at is not None and time.time() >= clock_at:
                os.write(port, clock_keys(time.time()))
                clock_at = next_hour(time.time()) if on_the_minute else next_minute(time.time())
                on_the_minute = True
            watched = [port] + ([keyboard] if keyboard is not None else [])
            ready, _, _ = select.select(watched, [], [], 0.05)
            if port in ready:
                out.write(os.read(port, 4096))
                out.flush()
            if keyboard is not None and keyboard in ready:
                os.write(port, os.read(keyboard, 64))
    except KeyboardInterrupt:
        pass
    finally:
        if saved is not None:
            termios.tcsetattr(keyboard, termios.TCSADRAIN, saved)
        os.close(port)


if __name__ == "__main__":
    main()
