#!/usr/bin/env bash
set -euo pipefail

if [[ $(getconf LONG_BIT) != 32 ]]; then
    echo 'The QA job requires a 32-bit Debian userspace.' >&2
    exit 1
fi

# The 64-bit cargo-nextest binary from the runner needs its own C++ runtime.
dpkg --add-architecture "$RUNNER_ARCHITECTURE"
prerequisites=(build-essential ca-certificates cmake curl git jq libcurl4-openssl-dev libexpat1-dev libssl-dev "libstdc++6:$RUNNER_ARCHITECTURE" pkgconf python3-minimal xz-utils zlib1g-dev)
# Signing tests skip themselves unless `gpg`, `gpgsm` and `ssh-keygen` can be run.
prerequisites+=(gnupg openssh-client)
if [[ $QA_XZ == true ]]; then
    prerequisites+=(liblzma-dev)
fi
apt-get update
apt-get install --no-install-recommends -y -- "${prerequisites[@]}"

# Git parity tests require the current release, not Debian stable's Git 2.47.
git_version=2.56.0
git_build_dir=$(mktemp -d)
trap 'rm -rf "$git_build_dir"' EXIT
git_archive="$git_build_dir/git-$git_version.tar.xz"
curl --proto '=https' --tlsv1.2 -fsSL "https://www.kernel.org/pub/software/scm/git/git-$git_version.tar.xz" -o "$git_archive"
printf '%s  %s\n' 26c56c296b38c0695b26fa95f475f1d01704d2d38e73465ca30b0b2f5dc789d3 "$git_archive" | sha256sum -c -
tar -xJf "$git_archive" -C "$git_build_dir"
make -C "$git_build_dir/git-$git_version" -j"$(nproc)" prefix=/usr/local CFLAGS="-O2 -D_FILE_OFFSET_BITS=64 -D_TIME_BITS=64" NO_GETTEXT=YesPlease NO_TCLTK=YesPlease NO_RUST=YesPlease all
make -C "$git_build_dir/git-$git_version" prefix=/usr/local CFLAGS="-O2 -D_FILE_OFFSET_BITS=64 -D_TIME_BITS=64" NO_GETTEXT=YesPlease NO_TCLTK=YesPlease NO_RUST=YesPlease install
test "$(git --version)" = "git version $git_version"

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
