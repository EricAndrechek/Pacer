#!/bin/sh
# Warm builder slots (#605). The logic is bin/dev-slot.py; see its header.
exec python3 -I "$(dirname "$0")/dev-slot.py" "$@"
