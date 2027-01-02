#!/usr/bin/env bash
set -eu -o pipefail

# list of urls that should be tested for all platforms
tests=()
# urls only intended for testing on Unix platforms
tests_unix=()
# urls only intended for testing on Windows
tests_windows=()
# HTTP URLs whose decoded paths are obtained through Git's credential plumbing.
credential_urls=(
  "https://example.com/a%2Fb/"
  "https://example.com/%3Fquery"
  "https://example.com/%23fragment"
  "https://example.com/%252F"
  "https://host?@redirected/repo"
  "https://host#@redirected/repo"
  "https://example.com/a%20b"
  "https://example.com/caf%C3%A9"
  "https://[2001:db8::1]:8443/repo"
  "https://example.com/%2f%3f%23%25"
)

# The contents and structure of this loop are an adaption
# from git's own test suite (t/t5500-fetch-pack.sh).
# Please do not change this loop and instead add additional
# test cases at the bottom of this file.
for path in "repo" "re:po" "re/po"; do
  # normal urls
  for protocol in "ssh+git" "git+ssh" "git" "ssh"; do
    for host in "host" "user@host" "user_name@host" "user.name@host" "user@[::1]" "user@::1"; do
      for port_separator in "" ":"; do
        tests+=("$protocol://$host$port_separator/$path")

        tests+=("$protocol://$host$port_separator/~$path")
      done
    done
    for host in "host" "User@host" "User@[::1]"; do
      tests+=("$protocol://$host:22/$path")
    done
  done
  # file protocol urls
  for protocol in "file"; do
    tests_unix+=("$protocol://$host/$path")

    tests_windows+=("$protocol://$host/$path")
    tests_windows+=("$protocol:///$path")

    tests_unix+=("$protocol://$host/~$path")
    tests_windows+=("$protocol://$host/~$path")
  done
  # local paths
  for host in "nohost" "nohost:12" "[::1]" "[::1]:23" "[" "[:aa"; do
    tests+=("./$host:$path")
    tests+=("./$protocol:$host/~$path")
  done
  # SCP like urls
  for host in "user@name@host" "user_name@host" "host" "[::1]" "user@[::1]" "[fe80::1%Eth0]"; do
    tests+=("$host:$path")
    tests+=("$host:/~$path")
  done
done

# These two test cases are from git's test suite as well.
tests_windows+=("file://c:/repo")
tests_windows+=("c:repo")
tests+=("ssh://[fe80::1%25Eth0]/repo")
tests+=(
  "ssh://host?@redirected/repo"
  "ssh://host#@redirected/repo"
  "ssh://host%2ename/repo"
  "git://host%2ename/repo"
  "ssh://host:0/repo"
  "ssh://foo:bar:baz/repo"
  "ssh://[not-ip]/repo"
  "file://::1/repo"
  "ssh://host:1/repo"
  "ssh://host:65535/repo"
  "ssh://user@[2001:db8::1]:2222/repo"
  "ssh://user@2001:db8::1/repo"
  "ssh://::1/repo"
  "git://::1/repo"
  "ssh://host/a%2Fb"
  "ssh://host/%3Fquery"
  "ssh://host/%23fragment"
  "ssh://host/%252F"
  "git://host/a%2Fb"
)
# Non-HTTP transports keep the host's case, including after percent decoding.
tests+=(
  "User@C:/repo.git"
  "ssh://MiXeDcase.xz/repo.git"
  "ssh://MiXeDcase.xz:2222/repo.git"
  "ssh://ex%41mple.xz/repo.git"
  "ssh://[2001:DB8::A]/repo"
  "ssh://[2001:DB8::A]:2222/repo"
  "ssh://2001:DB8::A/repo"
  "ssh://[FE80::A%25Eth0]/repo"
  "User@[2001:DB8::A]:repo"
  "git://ex%41mple.xz:9419/repo.git"
  "git://[2001:DB8::A]/repo"
)
# Git preserves whitespace in usernames and paths, and only decodes valid, non-NUL percent escapes.
tests+=(
  "git://host.xz/a b"
  "ssh://us er@host.xz/repo with spaces"
  "ssh://host.xz:22/a b"
  "ssh://host.xz/100%/done"
  "ssh://host.xz/%zz"
  "ssh://host.xz/%"
  "ssh://host.xz/%2"
  "ssh://host.xz/%00"
  "ssh://host.xz/a%00%252F"
  "git://host.xz/a%00%252F"
  "ssh://host.xz/a%20b%zz"
  "ssh://user@host%zz:22/repo"
  "ssh://user@host%00.xz/repo"
  "git://host%/"
  "ssh://[fe80::1%eth0]/repo"
)
# The path of a `file://` URL is decoded by the same rules, while local paths are taken literally.
tests+=(
  "/a%20b"
  "./a%20b"
)
for url in "file:///a%20b" "file:///a%2520b" "file:///a%2Fb" "file:///100%/done" "file:///%zz" "file:///a%00%41"; do
  tests_unix+=("$url")
  tests_windows+=("$url")
done
# Only brackets at the start of the host can hide colons from the SCP separator search.
tests+=(
  "foo[bar:baz]"
  "team[ops@host:repo]"
  "team[ops]@[::1]:repo"
)
# The first `@[` can start a bracketed SCP host even after a colon in the user name.
tests+=(
  "user:name@[::1]:repo"
  "user:p@ss@[2001:db8::1]:repo"
  "x@y:z@[::1]:repo"
  "user:name@[v1.x]:22:repo"
  "host:foo@[bar]:x"
  "[::1]:a@[::2]:repo"
  "a:b@[fe80::1%Eth0]:/repo"
  # A slash after the first colon can be part of the user name.
  "a:b/c@[::1]:repo"
)
tests_unix+=(
  "file:///repo"
  "file://host/repo"
  "file://localhost/repo"
  "file://[::1]/repo"
  "file://x:/repo"
)
tests_windows+=(
  "file:///repo"
  "file://host/repo"
  "file://localhost/repo"
  "file://[::1]/repo"
)

# We will run `git fetch-pack` in this repo instead of the outer gitoxide repo,
# for full isolation. This avoids assuming there *is* a gitoxide repo, and also
# avoids `safe.directory` errors if the gitoxide repo has unusual ownership.
git init -q temp-repo

for url in "${tests_unix[@]}"
do
  echo ";" # there are no `;` in the tested urls
  git -C temp-repo fetch-pack --diag-url "$url"
done >git-baseline.unix

for url in "${tests_windows[@]}"
do
  echo ";" # there are no `;` in the tested urls
  git -C temp-repo fetch-pack --diag-url "$url"
done >git-baseline.windows

# Shared URLs produce identical diagnostics on this host. Append them to both
# baselines after their platform-specific cases without invoking Git twice.
for url in "${tests[@]}"
do
  echo ";"
  git -C temp-repo fetch-pack --diag-url "$url"
done | tee -a git-baseline.unix >>git-baseline.windows

# A user-qualified IPv6 host without an SCP separator fails before Git emits a `Diag:` record.
{
  url="user@[::1]"
  printf '%s\n' "$url"
  LC_ALL=C git -C temp-repo fetch-pack --diag-url "$url" 2>&1 || :
} >git-baseline.scp-missing-path

# Keep known deviations separate from the parity baseline so a change on either side is visible.
for url in "./user@[::1]" "[::1]" "user@[::1]:"
do
  printf '%s\n' "$url"
  status=0
  LC_ALL=C git -C temp-repo fetch-pack --diag-url "$url" 2>&1 || status=$?
  printf 'Git exit: %s\n\n' "$status"
done >git-baseline.scp-deviations

# `fetch-pack --diag-url` rejects remote-helper syntax before reaching Git's remote-helper
# dispatch. Use a minimal helper to record how Git splits `<helper>::<address>` instead.
remote_helper_baseline="$PWD/git-baseline.remote-helper"
mkdir remote-helper-bin
cat >remote-helper-bin/helper <<'EOF'
#!/bin/sh
helper=${0##*/}
helper=${helper##*\\}
printf '%s\t%s\t%s\n' "${helper#git-remote-}" "$1" "$2" >>"$REMOTE_HELPER_BASELINE"
while read -r command
do
  case "$command" in
    capabilities|list) echo ;;
    '') exit ;;
  esac
done
EOF
remote_helper_names=(baseline CodeCommit SSH GIT HTTP HTTPS FILE)
remote_helper_addresses=(address https://example.com/repo)
: >"$remote_helper_baseline"
for helper in "${remote_helper_names[@]}"
do
  cp remote-helper-bin/helper "remote-helper-bin/git-remote-$helper"
  chmod +x "remote-helper-bin/git-remote-$helper"
  for address in "${remote_helper_addresses[@]}"
  do
    for url in "$helper::$address" "$helper://$address"
    do
      REMOTE_HELPER_BASELINE="$remote_helper_baseline" GIT_EXEC_PATH="$PWD/remote-helper-bin" \
        PATH="$PWD/remote-helper-bin:$PATH" git ls-remote "$url"
    done
  done
done
rm -rf remote-helper-bin

# `fetch-pack --diag-url` doesn't support HTTP, so use Git's credential parser as the baseline oracle.
for url in "${credential_urls[@]}"
do
  block=$(
    echo ";"
    echo "Diag: url=$url"
    printf 'url=%s\n\n' "$url" |
      git -c credential.useHttpPath=true \
        -c 'credential.helper=!f() { echo username=baseline; echo password=baseline; }; f' credential fill |
      sed -n 's/^protocol=/Diag: protocol=/p; s/^host=/Diag: hostandport=/p; s/^path=/Diag: path=/p'
  )
  printf '%s\n' "$block" | tee -a git-baseline.unix >>git-baseline.windows
done

# HTTP config uses Git's URL normalizer (url_normalize in http.c), unlike `credential fill`,
# which reports the host as entered. Use the canonical URL as the value of a URL-scoped
# option to record which URL Git matched, without making an HTTP request.
while read -r url canonical
do
  printf '%s\t' "$url"
  git -C temp-repo -c "http.$canonical.proxy=$canonical" config --get-urlmatch http.proxy "$url"
done >git-baseline.http-host-case <<'EOF'
http://MiXeDcase.xz/repo.git http://mixedcase.xz/repo.git
https://MiXeDcase.xz/repo.git https://mixedcase.xz/repo.git
http://[2001:DB8::A]/repo http://[2001:db8::a]/repo
https://[2001:DB8::A]:8443/repo https://[2001:db8::a]:8443/repo
EOF

# Exercise Git's generic URL matcher (urlmatch.c) with an arbitrary config key, never a transport.
# Without a global value, a nonmatch exits 1. For patterns Git cannot normalize, also
# provide a global value to record that Git ignores the URL-scoped subsection.
while read -r pattern url fallback
do
  case "$pattern" in ''|\#*) continue ;; esac
  config=(-c "urlmatchbaseline.$pattern.value=matched")
  if [[ $fallback == fallback ]]; then
    config+=(-c urlmatchbaseline.value=fallback)
  fi
  status=0
  result=$(git -C temp-repo "${config[@]}" config --get-urlmatch urlmatchbaseline.value "$url") || status=$?
  case "$status:$result" in
    0:matched|0:fallback) ;;
    1:) result=no-match ;;
    *)
      printf 'Unexpected Git result for %s against %s: %s:%s\n' "$pattern" "$url" "$status" "$result" >&2
      exit 1
      ;;
  esac
  printf '%s\t%s\t%s\n' "$pattern" "$url" "$result"
done >git-baseline.urlmatch <<'EOF'
# Scheme and host fold even for SSH. Each wildcard consumes exactly one label.
SSH://MiXeD.test/repo sSh://mixed.TEST/repo/sub
ssh://*.MiXeD.test/repo ssh://one.mixed.test/repo
ssh://*.mixed.test/repo ssh://mixed.test/repo
ssh://*.mixed.test/repo ssh://two.one.mixed.test/repo
ssh://api.*.mixed.test/repo ssh://api.one.mixed.test/repo
ssh://*.mixed.*/repo ssh://one.mixed.test/repo
ssh://on*.mixed.test/repo ssh://one.mixed.test/repo
ssh://mixed.test./repo ssh://mixed.test/repo
ssh://*.mixed.test/repo ssh://.mixed.test/repo

# HTTP(S) default ports normalize away, but SSH has no default in urlmatch.c.
http://example.test:080/repo http://example.test/repo
https://example.test/repo https://example.test:0443/repo
https://example.test/repo https://example.test:8443/repo
https://example.test/repo http://example.test/repo
ssh://mixed.test/repo ssh://mixed.test:22/repo
ssh://[2001:DB8::A]:065535/repo ssh://[2001:db8::a]:65535/repo
ssh://[2001:DB8::A]/repo ssh://[2001:db8:0:0:0:0:0:a]/repo
file://:/repo file:///repo

# Passwords do not participate, but a specified username must match exactly.
https://User:one@example.test/repo https://User:two@example.test/repo
https://User:one@example.test/repo https://User@example.test/repo
https://User@example.test/repo https://user@example.test/repo
https://User@example.test/repo https://example.test/repo
https://example.test/repo https://User:two@example.test/repo
https://@example.test/repo https://:password@example.test/repo
https://@example.test/repo https://example.test/repo
https://%41b(^):%70+d@example.test/repo https://Ab(%5E):other@example.test/repo
https://A%3aB:one@example.test/repo https://A:B@example.test/repo

# Compare normalized path prefixes at slash boundaries, without decoding escaped delimiters.
https://example.test/repo/ https://example.test/repo
https://example.test/repo https://example.test/repository
https://example.test/repo https://example.test/Repo
https://example.test/dir/%2e/other/%2e%2E/%7Euser/a%2fb https://example.test/skip/../dir/~user/a%2Fb/child
https://example.test/dir/~user/a%2Fb https://example.test/dir/~user/a/b/child
https://example.test/? https://example.test/a/./b/.././../c/././.././.?
https://example.test/a? https://example.test/a/.?
https://example.test/a? https://example.test/a/./?
https://example.test/a/?/././.. https://example.test/a/./?/././..
https://example.test// https://example.test/repo
https://example.test// https://example.test//repo
https://example.test/~A%5E%3A https://example.test/%7e%41^%3a
https://example.test/caf%C3%A9 https://example.test/café

# Query and fragment bytes participate in the prefix comparison, even slashes in a fragment.
https://example.test/repo https://example.test/repo?query#frag
https://example.test/repo https://example.test/repo#frag
https://example.test/repo https://example.test/repo/sub?query#frag
https://example.test/repo?query https://example.test/repo?other
https://example.test/repo?query https://example.test/repo?query#frag
https://example.test/repo?query#frag https://example.test/repo?query#frag
https://example.test/repo?query#frag https://example.test/repo?query#other
https://example.test/repo#frag https://example.test/repo#frag/sub
https://example.test/repo%3fquery https://example.test/repo?query
https://example.test/repo%23frag https://example.test/repo#frag

# Git ignores scoped patterns that fail URL normalization.
https://ex%61mple.test/repo https://example.test/repo fallback
https://ex+ample.test/repo https://example.test/repo fallback
https://example.test:65536/repo https://example.test/repo fallback
https://example.test:000/repo https://example.test/repo fallback
file://:555/repo file:///repo fallback
https://user:%fg@example.test/repo https://user@example.test/repo fallback
https://example.test/repo?%fg https://example.test/repo fallback
https://example.test/a/./b/.././../c/././.././.. https://example.test fallback
EOF

# Compare overlapping matches (see Git's t1300-config.sh). Each pattern's value is its
# position in config order, so Git reports which one wins, even for identical patterns.
# A dash represents an unscoped value.
while read -r -a fields
do
  case "${fields[0]:-}" in ''|\#*) continue ;; esac
  config=()
  patterns=("${fields[@]:2}")
  for i in "${!patterns[@]}"
  do
    pattern=${patterns[i]}
    if [[ $pattern == - ]]; then
      config+=(-c "urlmatchbaseline.value=$i")
    else
      config+=(-c "urlmatchbaseline.$pattern.value=$i")
    fi
  done
  result=$(git -C temp-repo "${config[@]}" config --get-urlmatch urlmatchbaseline.value "${fields[1]}")
  printf '%s\t%s\t%s' "${fields[0]}" "${fields[1]}" "$result"
  printf '\t%s' "${patterns[@]}"
  printf '\n'
done >git-baseline.urlmatch-specificity <<'EOF'
host-before-path-and-user https://user@sub.example.com/deep/dir https://sub.example.com https://user@*.example.com/deep/dir -
longer-wildcard-host https://sub.example.com/deep https://*.example.com https://*.example.*/deep
path-before-user https://user@example.com/deep/dir https://example.com/deep https://user@example.com/
user-breaks-tie https://user@example.com/deep https://user@example.com/deep https://example.com/deep/
empty-user-breaks-tie https://@example.com/deep https://@example.com/deep https://example.com/deep/
implicit-slash-tie https://example.com/deep/dir https://example.com/deep/ https://example.com/deep
normalized-tie https://user@example.com/deep HTTPS://user:one@EXAMPLE.com:0443/%64eep/ https://user:two@example.com/deep
wildcard-and-one-byte-label-tie https://x.example.com https://x.example.com https://*.example.com
trailing-dot-counts https://example.com https://example.com. https://example.com
suffix-length https://example.com/repo#frag/sub/leaf https://example.com/repo#frag/sub https://example.com/repo#frag
scoped-hostless-root-beats-unscoped file:///repo file:// -
last-unscoped-wins-without-match https://example.com/repo - https://example.com/other - https://*.example.com/repo
EOF

rm -rf temp-repo
