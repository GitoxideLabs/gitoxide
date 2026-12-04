#!/usr/bin/env bash
set -eu -o pipefail

git init -q
export GIT_TERMINAL_PROMPT=0
while read -r mode url pattern
do
  case "$mode" in ''|\#*) continue ;; esac
  printf '%s\t%s\t%s\t' "$mode" "$url" "$pattern"
  printf 'url=%s\n\n' "$url" |
    git -c credential.username=baseline -c "credential.$pattern.helper=!f() { echo password=matched; }; f" \
      -c 'credential.helper=!f() { echo password=missed; }; f' credential fill |
    sed -n 's/^password=//p'
done >baseline.git <<'EOF'
# An underscore is escaped in the reconstructed lookup URL, so only a non-normalizable
# pattern can match it. The fallback is case-sensitive and requires exactly the given path.
both ssh://Build_Box.example/repo ssh://Build_Box.example/repo
both ssh://Build_Box.example/repo ssh://*.example/repo
both ssh://Build_Box.example/repo ssh://Build%5FBox.example/repo
both ssh://Build_Box.example/repo ssh://build%5Fbox.example/repo
both ssh://Build_Box.example/repo ssh://Build%5FBox.example/nonmatching
both ssh://Build_Box.example/repo ssh://Build%5FBox.example
both ssh://Build_Box.example/repo/sub ssh://Build%5FBox.example/repo
both ssh://Prod+Blue.example/repo ssh://prod+blue.example/repo
both ssh://Prod+Blue.example/repo ssh://Prod+Blue.example

# Git's partial URL grammar supports protocol, host, username, and path independently.
both https://User@example.test/org/repo.git example.test
both https://User@example.test/org/repo.git https://
both https://User@example.test/org/repo.git http://
both https://User@example.test/org/repo.git /org/repo.git/
both https://User@example.test/org/repo.git /org
both https://User@example.test/org/repo.git User@example.test
both https://User@example.test/org/repo.git user@example.test
both https://User@example.test/org/repo.git User@
both https://User@example.test/org/repo.git https:///org/repo.git
both https://User@example.test/org/repo.git User:ignored@example.test/org/repo.git
both https://User@example.test/org/repo.git User:bad%0Avalue@example.test/org/repo.git

# Decode the credential host and path before re-encoding for normalization.
both https://%65xample.test/repo https://example.test/repo
both https://%65xample.test/repo %65xample.test/repo
both https://example.test/%2566.git https://example.test/%2566.git
both https://example.test/a%2Fb https://example.test/a/b
both https://example.test/a%2Fb https://example.test/a%2Fb
both https://example.test/%2Frepo https://example.test//repo
both https://example.test/%2Frepo https://example.test/repo
both https://example.test?foo https://example.test/%3Ffoo
both https://example.test/a%00b https://example.test/a%2500b

# A raw credential URL also retains spelling that the transport can canonicalize.
raw https://Mixed.example.test/repo Mixed.example.test
raw https://Mixed.example.test/repo mixed.example.test
raw https://example.test:443/repo example.test:443
raw https://example.test:443/repo example.test
raw ssh://Build_Box.example:0022/repo Build_Box.example:0022
raw ssh://Build_Box.example:0022/repo Build_Box.example:22
EOF
