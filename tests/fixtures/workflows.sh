#!/bin/sh
set -eu

data="$GOLDFISH_WORK_DIR/workflow"

case "$1" in
    prepare)
        if [ -f broken-source-fixture ] && [ "$GOLDFISH_SOURCE" = 1.2.0 ]; then
            echo 'could not provision the 1.2 fixture' >&2
            exit 1
        fi
        sh "$GOLDFISH_SOURCE_DIR/write-workflow.sh" "$data"
        if [ -f clean-legacy-fixture ] && [ "$GOLDFISH_SOURCE" = 1.1.0 ]; then
            printf '%s\n' notify dispatch > "$data"
        fi
        ;;
    upgrade)
        case "$GOLDFISH_SOURCE:$GOLDFISH_TARGET" in
            1.1.0:1.4.0|1.2.0:1.4.0)
                if [ ! -f accept-unsupported ] && { [ -f sequential ] || {
                    [ "$GOLDFISH_SOURCE" = 1.1.0 ] && [ ! -f extend-window ];
                }; }; then
                    if [ -f crash-unsupported ]; then exit 1; fi
                    if [ -f mutate-unsupported ]; then printf '%s\n' bad >> "$data"; fi
                    echo 'unsupported upgrade source' >&2
                    exit 42
                fi
                ;;
        esac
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
    legacy)
        grep -qx check-cameras "$data" || { echo 'fixture has no retired step' >&2; exit 1; }
        ;;
    snapshot) cat "$data" ;;
    *) exit 2 ;;
esac
