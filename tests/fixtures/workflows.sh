#!/bin/sh
set -eu

data="$GOLDFISH_WORK_DIR/workflow"

case "$1" in
    prepare)
        case "$GOLDFISH_SOURCE" in
            1.1.0) printf '%s\n' notify check-cameras dispatch > "$data" ;;
            1.2.0|1.3.0) printf '%s\n' notify dispatch > "$data" ;;
            *) exit 2 ;;
        esac
        ;;
    upgrade)
        if [ ! -f lazy-migration ]; then
            grep -vx check-cameras "$data" > "$data.next"
            mv "$data.next" "$data"
        fi
        if [ -f non-idempotent-migration ]; then
            printf '%s\n' duplicate >> "$data"
        fi
        ;;
    assert)
        if grep -qx check-cameras "$data"; then
            echo 'retired step remains in stored data' >&2
            exit 1
        fi
        ;;
    snapshot) cat "$data" ;;
    *) exit 2 ;;
esac
