#!/usr/bin/env bash
set -eu -o pipefail

# Read the shared config by itself to exercise hostname matching outside a repository.
# The unconditional include exposes duplicate resolution even when hostname lookup fails.
# Any nonempty hostname matches ?*, while an empty pattern and a trailing slash do not.
cat >shared.config <<'EOF'
[test]
    value = shared
[include]
    path = unconditional.config
[includeIf "hostname:?*"]
    path = ~/machine.config
[includeIf "hostname:"]
    path = inactive.config
[includeIf "hostname:?*/"]
    path = inactive.config
EOF
printf '[test]\n    value = unconditional\n' >unconditional.config
printf '[test]\n    value = machine\n' >machine.config
printf '[test]\n    value = inactive\n' >inactive.config

# An unknown variable triggers usage (129), whereas a known but unavailable one returns 1.
status=0
git var GIT_HOSTNAME >/dev/null 2>&1 || status=$?
case $status in
    0|1) HOME="$PWD" git config --includes --file shared.config --get-all test.value >expected ;;
    129) printf 'shared\nunconditional\nmachine\n' >expected ;;
    *) exit "$status" ;;
esac
