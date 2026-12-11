#!/usr/bin/env bash
set -euo pipefail

if [[ $(getconf LONG_BIT) != 32 ]]; then
    echo 'The QA job requires a 32-bit Debian userspace.' >&2
    exit 1
fi

# The 64-bit cargo-nextest binary from the runner needs its own C++ runtime.
dpkg --add-architecture "$RUNNER_ARCHITECTURE"
prerequisites=(build-essential ca-certificates cmake curl git jq libssl-dev "libstdc++6:$RUNNER_ARCHITECTURE" pkgconf python3-minimal)
# Signing tests skip themselves unless `gpg`, `gpgsm` and `ssh-keygen` can be run.
prerequisites+=(gnupg openssh-client)
if [[ $QA_XZ == true ]]; then
    prerequisites+=(liblzma-dev)
fi
apt-get update
apt-get install --no-install-recommends -y -- "${prerequisites[@]}"

# Keep the host Cargo cache writable by the runner and install separate 32-bit Rust tools.
export HOME=/tmp/qa-home RUSTUP_HOME=/tmp/qa-home/.rustup
install -d -o "$QA_UID" -g "$QA_GID" "$HOME"
# `ssh-keygen` refuses to run for a user without a passwd entry.
getent group "$QA_GID" >/dev/null || groupadd --gid "$QA_GID" qa
getent passwd "$QA_UID" >/dev/null || useradd --uid "$QA_UID" --gid "$QA_GID" --home-dir "$HOME" --no-create-home qa
setpriv --reuid "$QA_UID" --regid "$QA_GID" --clear-groups bash -e -o pipefail <<'BASH'
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs |
    CARGO_HOME="$HOME/.cargo" sh -s -- -y --default-host "$HOST_TRIPLE" --default-toolchain stable --profile minimal
export PATH="$HOME/.cargo/bin:$CARGO_HOME/bin:$PATH"
rustc -vV | grep -Fx "host: $HOST_TRIPLE"
if [[ $GIX_QA_COVERAGE == collect ]]; then
    rustup component add llvm-tools-preview --toolchain stable || echo '::warning::Could not install optional coverage tools'
fi
exec cargo run --profile qa --locked -p internal-tools --no-default-features --bin qa -- run --from-env
BASH
