#!/usr/bin/env bash
set -eu -o pipefail

git init http-config
(cd http-config
  git config http.extraHeader "ExtraHeader: value1"
  git config --add http.extraHeader ""
  git config --add http.extraHeader "ExtraHeader: value2"
  git config --add http.extraHeader "ExtraHeader: value3"
  git config http.followRedirects true
  git config http.lowSpeedLimit 5k
  git config http.lowSpeedTime 10
  git config http.postBuffer 8k
  git config http.proxy http://localhost:9090
  git config http.proxyAuthMethod basic
  git config http.userAgent agentJustForHttp
  git config gitoxide.http.connectTimeout 60k
  git config http.schannelCheckRevoke true
  git config http.sslCAInfo ./CA.pem
  git config http.sslVersion sslv2
  git config http.version HTTP/1.1
)

git init http-url-match
(cd http-url-match
  # Git ranks each key separately. A longer host beats a longer path, a longer
  # path beats a username, and the last occurrence wins at equal specificity.
  # Headers retain entries already accepted, but a later, worse match cannot reset them.
  cat <<'EOF' >> .git/config
[http]
    userAgent = default
    extraHeader = "X-Default: cleared"
    sslVerify = false
    followRedirects = false
[http "https://sub.example.test/Area"]
    extraHeader =
    extraHeader = "X-Short: retained"
[http "https://sub.example.test/Area/a%2Fb"]
    userAgent = earlier-tie
    proxy = http://path-proxy
    extraHeader = "X-Path: first"
    followRedirects
[http "https://SUB.example.test/Area/a%2fb/"]
    USERAGENT = later-tie
    extraHeader = "X-Path: second"
[http "https://user@*.example.test/Area/a%2Fb/child"]
    userAgent = wildcard
    extraHeader =
[http "https://user@sub.example.test/Area"]
    userAgent = username-shorter-path
    lowSpeedLimit = 20
[http "https://sub.example.test/Area"]
    lowSpeedLimit = 30
[http "https://sub.example.test/Area/a/b"]
    userAgent = different-path
[http "sub.example.test"]
    userAgent = not-a-url
[http]
    userAgent = later-default
    extraHeader =
EOF
  url='https://user@sub.example.test:443/Area/a%2fb/child'
  {
    git config --get-urlmatch http.userAgent "$url"
    git config --get-urlmatch http.proxy "$url"
    git config --int --get-urlmatch http.lowSpeedLimit "$url"
    git config --bool --get-urlmatch http.followRedirects "$url"
    git config --bool --get-urlmatch http.sslVerify "$url"
  } > matched-http.git
)

git clone --shared http-config http-remote-override
(cd http-remote-override

  git config http.followRedirects initial

  git config http.proxy http://localhost:9090
  git config http.proxyAuthMethod basic

  git config remote.origin.proxy overridden
  git config remote.origin.proxyAuthMethod negotiate
)

git init http-no-proxy
(cd http-no-proxy
  git config gitoxide.http.noProxy "no validation done here"
)

git init http-ssl-version-min-max
(cd http-ssl-version-min-max
  git config http.sslVersion sslv3
  git config gitoxide.http.sslVersionMin tlsv1.1
  git config gitoxide.http.sslVersionMax tlsv1.2
)

git init http-ssl-version-default
(cd http-ssl-version-default
  git config http.sslVersion default
)

git init http-disabled-cainfo
(cd http-disabled-cainfo
  git config http.sslCAInfo ./CA.pem
  git config http.schannelUseSSLCAInfo false
)

git init http-proxy-empty
(cd http-proxy-empty
  git config http.followRedirects false

  git config http.proxy localhost:9090
  git config --add http.proxy "" # a value override disabling it later
)

git init ssh-all-options
(cd ssh-all-options
  git config ssh.variant ssh
  git config core.sshCommand "ssh -VVV"
  git config gitoxide.ssh.commandWithoutShellFallback "does not matter as it is a fallback"
)

git init ssh-command-fallback
(cd ssh-command-fallback
  git config ssh.variant putty
  git config gitoxide.ssh.commandWithoutShellFallback "ssh --fallback"
)

git init https-proxy-only
(cd https-proxy-only
  git config gitoxide.https.proxy https
)

git init gitoxide-http-proxy-only
(cd gitoxide-http-proxy-only
  git config gitoxide.http.proxy http-fallback
)

git init gitoxide-all-proxy-only
(cd gitoxide-all-proxy-only
  git config gitoxide.http.allProxy all-proxy-fallback
)

git init gitoxide-all-proxy
(cd gitoxide-all-proxy
  git config http.proxy http
  git config gitoxide.http.allProxy all-proxy-fallback
)

git init gitoxide-http-proxy
(cd gitoxide-http-proxy
  git config gitoxide.http.proxy http-fallback
  git config http.proxy http
)

git init https-proxy
(cd https-proxy
  git config gitoxide.https.proxy https
  git config --add http.proxy "http"  # only for HTTP urls
)

git init https-proxy-empty
(cd https-proxy-empty
  git config gitoxide.https.proxy https
  git config --add gitoxide.https.proxy "" # empty strings disable it
)

git init http-proxy-auto-prefix
(cd http-proxy-auto-prefix
  git config http.proxy localhost:9090 # http:// is prefixed automatically
)

git init http-verbose
(cd http-verbose
  git config gitoxide.http.verbose true
)

git init http-proxy-authenticated
(cd http-proxy-authenticated
  git config http.proxy user@localhost:9090
  cat <<EOF >> .git/config
[http]
  followRedirects
EOF
)

git init object-caches
(cd object-caches
  git config core.deltaBaseCacheLimit 128m
  git config gitoxide.objects.cacheLimit 16m
)

git init disabled-object-caches
(cd disabled-object-caches
  git config core.deltaBaseCacheLimit 0
  git config gitoxide.objects.cacheLimit 0
)

git init --bare bare-no-config
(cd bare-no-config
  rm config
  git config -l >/dev/null
)

git init worktree-no-config
(cd worktree-no-config
  rm .git/config
  git config -l >/dev/null
)

mkdir not-a-repo-empty-dir;
mkdir not-a-repo-with-files;
(cd not-a-repo-with-files
  touch this that
)

for format in sha1 sha256; do
  git init "objectformat-$format-with-repository-format-v0"
  (cd "objectformat-$format-with-repository-format-v0"
    # use overrides to get a repository that Git refuses to open/edit.
    cat <<EOF >>.git/config
[core]
	repositoryFormatVersion = 0
[extensions]
	objectFormat = $format
EOF
  )
done

git init repository-format-v2-with-objectformat-sha1
(cd repository-format-v2-with-objectformat-sha1
  # Future repository formats may change invariants beyond the object hash. Git
  # refuses such repositories before interpreting extensions; gix should too.
  cat <<EOF >>.git/config
[core]
	repositoryFormatVersion = 2
[extensions]
	objectFormat = sha1
EOF
)

# relativeWorktrees is a v1-only boolean extension, even when set to false.
# Format 0 requires SHA-1; the invalid v1 case uses the selected fixture hash.
for value in false true; do
  git init --object-format=sha1 "relative-worktrees-$value-with-repository-format-v0"
  (cd "relative-worktrees-$value-with-repository-format-v0"
    # Write invalid configurations directly so Git need not accept the extension.
    cat <<EOF >>.git/config
[core]
	repositoryFormatVersion = 0
[extensions]
	relativeWorktrees = $value
EOF
  )
done

git init relative-worktrees-invalid-with-repository-format-v1
(cd relative-worktrees-invalid-with-repository-format-v1
  cat <<EOF >>.git/config
[core]
	repositoryFormatVersion = 1
[extensions]
	relativeWorktrees = invalid
EOF
)

# compatObjectFormat makes Git record each object's ID in a second object format,
# which gix doesn't do. It is v1-only, and format 0 requires SHA-1.
for version in 0 1; do
  git init --object-format=sha1 "compat-object-format-with-repository-format-v$version"
  (cd "compat-object-format-with-repository-format-v$version"
    cat <<EOF >>.git/config
[core]
	repositoryFormatVersion = $version
[extensions]
	compatObjectFormat = sha256
EOF
  )
done

# Git falls back to ordinary SHA-1 and ignores the extension when the format version is absent.
git init --object-format=sha1 compat-object-format-without-repository-format-version
(cd compat-object-format-without-repository-format-version
  git config --unset core.repositoryFormatVersion
  git config extensions.compatObjectFormat sha256
)

# Exercise the same extension negotiation as Git's t1302-repo-version.sh.
init_extension_repo() (
  git init --object-format=sha1 "$1"
  cd "$1"
  if test "$2" = unversioned; then
    git config --unset core.repositoryFormatVersion
  else
    git config core.repositoryFormatVersion "$2"
  fi
  cat >>.git/config
  status=0
  git rev-parse --show-object-format >git-object-format.stdout 2>git-object-format.stderr || status=$?
  printf '%s\n' "$status" >git-object-format.status
)

for version in unversioned 0 1; do
  init_extension_repo "unknown-extension-$version" "$version" <<'EOF'
[ExTenSions]
	futureExtension
EOF
done

for version in 0 1; do
  init_extension_repo "noop-v1-extension-$version" "$version" <<'EOF'
[extensions]
	NoOp
	NoOp-v1
EOF
done

init_extension_repo extension-subsection 1 <<'EOF'
[extensions "scope"]
	noop = true
EOF

init_extension_repo unversioned-format-extensions unversioned <<'EOF'
[extensions]
	objectFormat = sha256
	relativeWorktrees = true
EOF

init_extension_repo alternate-object-storage 1 <<'EOF'
[extensions]
	objectStorage = files://alternate-objects
EOF

git init ssl-verify-disabled
(cd ssl-verify-disabled
  git config http.sslVerify false
)

git init ssl-no-verify-enabled
(cd ssl-no-verify-enabled
  git config http.sslVerify true
  git config gitoxide.http.sslNoVerify true
)


git init --bare with-hasconfig
(cd with-hasconfig
  cat >include-with-url <<-\EOF
  [user]
    name = "works"
    email = "works@example.com"
EOF
  cat >system.config <<-\EOF
  [includeIf "hasconfig:remote.*.url:anyurl"]
    path = "include-with-url"
EOF

  echo $'[remote "any"]\n\turl=anyurl' >>config

)

git init big-file-threshold
(cd big-file-threshold
  git config core.bigFileThreshold 42
)

git init --bare bare-repo
mkdir bare-link
(cd bare-link
  echo "gitdir: ../bare-repo" >.git
  echo hi >file-ignored-by-status
)
