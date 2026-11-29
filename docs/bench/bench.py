#!/usr/bin/env python3
"""amacs against Emacs, by the clock on the wall.

Each editor runs in a terminal of 120 by 32 in a tmux of its own, is sent
the same keys, and is timed from the keys to the last change of what the
terminal shows. Emacs is started with -Q and bench.el, which gives it
tree-sitter for Rust; amacs with -q, as a server with a terminal client.
Needs tmux, emacs and a release build of amacs. From the checkout:

    cargo build --release
    find crates -name '*.rs' -path '*/src/*' | sort | xargs cat > /tmp/big.rs
    python3 docs/bench/bench.py /tmp/big.rs

Prints the medians of seven runs in milliseconds, and the memory of each
editor after them in megabytes. Starting, and the two languages:

    hyperfine -N 'emacs -Q --batch --eval (kill-emacs)' \
                 'target/release/amacs -q --batch --eval 1'
    emacs -Q --batch -l docs/bench/fib.el --eval \
      '(progn (byte-compile (quote fib)) (princ (car (benchmark-run 1 (fib 30)))))'
    target/release/amacs -q --batch -l docs/bench/fib.scm --eval '(fib-time)'
"""
import json, os, re, statistics, subprocess, sys, tempfile, time

BIG = os.path.abspath(sys.argv[1])
DIR = os.path.dirname(os.path.abspath(__file__))
AMACS = os.path.abspath("target/release/amacs")
CLIENT = os.path.abspath("target/release/amacsclient")
NAME = os.path.basename(BIG)
SOCK = os.path.join(tempfile.mkdtemp(prefix="amacs-bench-"), "a.sock")
TMUX = ["tmux", "-L", "amacsbench", "-f", "/dev/null"]
RUNS = 7
QUIET = 1.0  # seconds without a change that count as done


def tmux(*args, **kw):
    return subprocess.run(TMUX + list(args), capture_output=True, text=True, **kw)


def screen(pane):
    return tmux("capture-pane", "-e", "-p", "-t", pane).stdout


def settle(pane, act, until=None):
    """Seconds from `act` to the last change of the pane. With `until`, a
    test of what the pane shows, the pane is not done before it holds."""
    before = screen(pane)
    start = time.perf_counter()
    act()
    last_change, last = start, before
    while True:
        now_screen = screen(pane)
        now = time.perf_counter()
        if now_screen != last:
            last, last_change = now_screen, now
        elif now - last_change > QUIET and (until is None or until(now_screen)):
            return last_change - start
        if now - start > 120:
            sys.exit(f"{pane}: nothing came of it in two minutes:\n{now_screen}")
        time.sleep(0.001)


def mode_line(shown):
    lines = [line for line in shown.splitlines() if NAME in line and "Rust" in line]
    return lines[-1] if lines else None


def file_shown(shown):
    """The file is in a window, in a mode for Rust, with colours."""
    return mode_line(shown) is not None and "\x1b[38" in shown


def file_gone(shown):
    return mode_line(shown) is None


def keys(pane, *names):
    tmux("send-keys", "-t", pane, *names)


def text(pane, string):
    tmux("send-keys", "-t", pane, "-l", string)


def median_ms(samples):
    if min(samples) <= 0:
        sys.exit(f"a run saw no change of the screen: {samples}")
    return round(statistics.median(samples) * 1000, 1)


def rss_kb(pattern):
    out = subprocess.run(["pgrep", "-f", pattern], capture_output=True, text=True).stdout.split()
    total = 0
    for pid in out:
        try:
            for line in open(f"/proc/{pid}/status"):
                if line.startswith("VmRSS:"):
                    total += int(line.split()[1])
        except OSError:
            pass
    return total


def start():
    tmux("kill-server")
    time.sleep(0.3)
    if os.path.exists(SOCK):
        os.remove(SOCK)
    env = "env TERM=xterm-256color COLORTERM=truecolor "
    tmux("new-session", "-d", "-s", "e", "-x", "120", "-y", "32",
         env + f"emacs -Q -nw -l {os.path.join(DIR, 'bench.el')}")
    subprocess.Popen([AMACS, "--daemon", "-q"], env=dict(os.environ, AMACS_SOCKET=SOCK),
                     stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    for _ in range(200):
        if os.path.exists(SOCK):
            break
        time.sleep(0.02)
    tmux("new-session", "-d", "-s", "a", "-x", "120", "-y", "32",
         env + f"{CLIENT} -s {SOCK} -t")
    time.sleep(2.5)


def open_file(pane):
    def act():
        keys(pane, "C-x", "C-f")
        text(pane, "/" + BIG)  # after the directory offered: // starts anew
        keys(pane, "Enter")
    return act


def close_file(pane):
    settle(pane, lambda: keys(pane, "C-x", "k", "Enter"), file_gone)


def run(pane):
    out = {}
    # Open the file and see its first screen, coloured.
    samples = []
    for _ in range(RUNS):
        samples.append(settle(pane, open_file(pane), file_shown))
        close_file(pane)
    out["open"] = median_ms(samples)

    # With the file open: to its end, coloured, and back.
    settle(pane, open_file(pane), file_shown)
    samples = []
    for _ in range(RUNS):
        samples.append(settle(pane, lambda: keys(pane, "M->")))
        settle(pane, lambda: keys(pane, "M-<"))
    out["end"] = median_ms(samples)

    # A hundred pages down.
    samples = []
    for _ in range(RUNS):
        samples.append(settle(pane, lambda: keys(pane, *(["C-v"] * 100))))
        settle(pane, lambda: keys(pane, "M-<"))
    out["pages"] = median_ms(samples)

    # Five hundred lines down, one key each.
    samples = []
    for _ in range(RUNS):
        samples.append(settle(pane, lambda: keys(pane, *(["C-n"] * 500))))
        settle(pane, lambda: keys(pane, "M-<"))
    out["lines"] = median_ms(samples)

    # Into the middle of the file, on a line of its own.
    settle(pane, lambda: keys(pane, *(["C-v"] * 300)))
    settle(pane, lambda: keys(pane, "C-e", "Enter"))

    def plain(shown):
        # The same capture that the changes are looked for in, without its
        # colours: a later one could have what this one does not.
        return re.sub(r"\x1b\[[0-9;]*[A-Za-z]", "", shown)

    # Type 200 chars on a line.
    piece = "x1 + y2 * "
    samples = []
    for run_number in range(RUNS):
        mark = f"q{run_number}z"
        samples.append(settle(pane, lambda: text(pane, piece * 20 + mark),
                              lambda shown: mark in plain(shown).replace("\\\n", "")))
        settle(pane, lambda: keys(pane, "Enter"))
    out["chars"] = median_ms(samples)

    # Type 20 lines of code, each ended with RET: 440 keys.
    samples = []
    for run_number in range(RUNS):
        # No ; at the end of a word for tmux, which would take it for
        # the end of its command.
        mark = f"let done{run_number} = 1; // end"
        typed = []
        for _ in range(19):
            typed += ["let x1 = y2 * 3; // n", "Enter"]
        typed += [mark, "Enter"]
        samples.append(settle(pane, lambda: keys(pane, *typed),
                              lambda shown: mark in plain(shown)))
    out["code"] = median_ms(samples)
    return out


def main():
    start()
    results = {"emacs": run("e"), "amacs": run("a")}
    results["emacs"]["rss_mb"] = round(rss_kb("emacs -Q -nw") / 1024, 1)
    results["amacs"]["rss_mb"] = round(
        (rss_kb(f"{AMACS} --daemon") + rss_kb(f"{CLIENT} -s {SOCK}")) / 1024, 1)
    subprocess.run([CLIENT, "-s", SOCK, "--kill-server"], capture_output=True)
    tmux("kill-server")
    print(json.dumps(results, indent=2))


main()
