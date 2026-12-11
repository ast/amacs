# Run `just` to list the recipes.

# The socket of the server these recipes start and stop, kept apart from
# one that may be running for real work. Same as in .envrc.
export AMACS_SOCKET := env("AMACS_SOCKET", env("XDG_RUNTIME_DIR", "/tmp") / "amacs/dev.sock")

# The init file of the server that these recipes start: init.local.scm,
# which is not committed and holds what is private, if it is there, and
# else the example. AMACS_INIT names another. Same as in .envrc.
export AMACS_INIT := env("AMACS_INIT", if path_exists(justfile_directory() / "init.local.scm") == "true" { justfile_directory() / "init.local.scm" } else { justfile_directory() / "examples/init.scm" })

# "dev" or "release". The dev loop builds dev: incremental, with optimised
# dependencies, and shared with `cargo test`. Same as in .envrc and .mcp.json.
profile := env("AMACS_PROFILE", "dev")
bindir := "target" / (if profile == "dev" { "debug" } else { profile })

log := "target/amacs-daemon.log"

# The programs that `build` builds besides the editor, with spaces between
# them: "amacs-mail amacs-matrix", or one of the two. A file `.env` here,
# which is not committed, can say it for this checkout:
#   AMACS_PROGRAMS="amacs-mail"
set dotenv-load := true
programs := trim(env("AMACS_PROGRAMS", ""))

default:
    @just --list

# Build, stop the server that is running and start a new one.
restart: build stop start

# Build the binaries of the chosen profile, and the programs that
# AMACS_PROGRAMS names.
build:
    cargo build --profile {{profile}}
    {{ if programs != "" { "cargo build --profile " + profile + " -p " + replace_regex(programs, '\s+', " -p ") } else { "" } }}

# Stop the server, if one is running.
stop:
    #!/usr/bin/env bash
    set -u
    {{bindir}}/amacsclient --kill-server >/dev/null 2>&1 || true
    # A new server cannot take the socket until the old one has let go.
    for _ in $(seq 50); do
        [ -S "$AMACS_SOCKET" ] || exit 0
        sleep 0.1
    done
    echo "the old server still holds $AMACS_SOCKET" >&2
    exit 1

# Start a server in the background. What it prints goes to a log.
start:
    #!/usr/bin/env bash
    set -eu
    mkdir -p "$(dirname "$AMACS_SOCKET")"
    # The Scheme that is part of the editor is read from this checkout,
    # so that a restart picks up changes to it without a build.
    # It is set up by the init file that AMACS_INIT names, above.
    AMACS_RUNTIME="$PWD/runtime" \
        setsid nohup {{bindir}}/amacs --daemon >"{{log}}" 2>&1 </dev/null &
    for _ in $(seq 50); do
        if [ -S "$AMACS_SOCKET" ]; then
            echo "amacs is running on $AMACS_SOCKET (log: {{log}})"
            exit 0
        fi
        sleep 0.1
    done
    echo "the server did not start; see {{log}}:" >&2
    cat "{{log}}" >&2
    exit 1

# Open a window on the server, with any files given.
open *files:
    {{bindir}}/amacsclient -c -n {{files}}

# Build the program for Matrix, which `build` leaves out unless
# AMACS_PROGRAMS names it: the Matrix SDK takes long to build.
build-matrix:
    cargo build --profile {{profile}} -p amacs-matrix

# Build the program for mail, which `build` leaves out unless
# AMACS_PROGRAMS names it.
build-mail:
    cargo build --profile {{profile}} -p amacs-mail

# What the commit routine checks, short of the flake. The programs for
# Matrix and for mail are left out; `check-all` has them.
check:
    cargo fmt --all -- --check
    cargo clippy --all-targets -- -D warnings
    cargo test
    cargo deny check

# `check` with the programs for Matrix and for mail, as the flake check has
# it.
check-all:
    cargo fmt --all -- --check
    cargo clippy --workspace --all-targets -- -D warnings
    cargo test --workspace
    cargo deny check

# The same checks on evo, from a copy of this working tree, committed or not.
check-remote host="evo":
    rsync -a --delete --exclude target --exclude .direnv ./ {{host}}:src/amacs-dev/
    ssh {{host}} 'cd src/amacs-dev && nix develop -c just check'
