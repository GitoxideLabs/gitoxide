#!/usr/bin/env bash
set -eu -o pipefail

function tick () {
  if test -z "${tick+set}"
  then
    tick=1112911993
  else
    tick=$(($tick + 60))
  fi
  GIT_COMMITTER_DATE="$tick -0700"
  GIT_AUTHOR_DATE="$tick -0700"
  export GIT_COMMITTER_DATE GIT_AUTHOR_DATE
}

GIT_AUTHOR_EMAIL=author@example.com
GIT_AUTHOR_NAME='A U Thor'
GIT_AUTHOR_DATE='1112354055 +0200'
TEST_COMMITTER_LOCALNAME=committer
TEST_COMMITTER_DOMAIN=example.com
GIT_COMMITTER_EMAIL=committer@example.com
GIT_COMMITTER_NAME='C O Mitter'
GIT_COMMITTER_DATE='1112354055 +0200'

# runup to the correct count for ambiguous commits
tick; tick; tick; tick; tick

git init base
(
  cd base
  tick

  echo g > file
  git add file && git commit -m $'G\n\n initial message'
  git branch g

  tick
  git checkout --orphan=h
  echo h > file
  git add file && git commit -m H

  tick
  git checkout main
  git merge h --allow-unrelated-histories || :
  { echo g && echo h && echo d; } > file
  git add file
  git commit -m D
  git branch d

  tick
  git checkout --orphan=i
  echo i > file
  git add file && git commit -m I
  git tag -m I-tag i-tag

  tick
  git checkout --orphan=j
  echo j > file
  git add file && git commit -m J

  tick
  git checkout i
  git merge j --allow-unrelated-histories || :
  { echo i && echo j && echo f; } > file
  git add file
  git commit -m F
  git branch f

  tick
  git checkout --orphan=e
  echo e > file
  git add file && git commit -m E

  tick
  git checkout main
  git merge e i --allow-unrelated-histories || :
  { echo g && echo h && echo i && echo j && echo d && echo e && echo f && echo b; } > file
  git add file && git commit -m B
  git tag -m b-tag b-tag && git branch b

  tick
  git checkout i
  echo c >> file
  git add file && git commit -m $'C\n\n message recent'
  git branch c
  git reset --hard i-tag

  tick
  git checkout main
  git merge c || :
  { echo g && echo h && echo i && echo j && echo d && echo e && echo f && echo b && echo c && echo a; } > file
  git add file && git commit -m A
  git branch a

  git checkout --orphan detached
  git rm -rf .
  git commit --allow-empty -am "detached"
  git tag detached-tag
  git tag -m on-detached-graph annotated-detached-tag

  git checkout -b tmp main
  git branch -D detached
  git commit --allow-empty -m "something new"
  git tag future-tag
  git tag -m on-future-graph annotated-future-tag

  git checkout main
  git branch -D tmp
)

git clone --shared --depth 2 "file://$PWD/base" base.shallow


git clone --shared base clone
(cd clone
  git remote add myself .
)

git clone --shared base head-ref
(cd head-ref
  git rev-parse @ > .git/refs/heads/HEAD
)

git clone --no-tags --shared base clone-no-tags
(cd clone-no-tags
  git remote add --no-tags myself-no-tags .
  git remote add --tags myself-with-tags .
)

git clone --shared base push-default
(cd push-default

  git remote add myself .
  git remote rename origin new-origin
  git config remote.pushDefault myself
)

git clone --shared base push-url
(cd push-url
  git config remote.origin.pushUrl .
  git config remote.origin.push refs/tags/*:refs/tags/*
)

git clone --shared base many-fetchspecs
(cd many-fetchspecs
  git config --add remote.origin.fetch @
  git config --add remote.origin.fetch refs/tags/*:refs/tags/*
  git config --add remote.origin.fetch HEAD
)

git clone --shared base branch-push-remote
(cd branch-push-remote

  git remote rename origin new-origin
  git remote add myself .
  git config branch.main.pushRemote myself
)

git clone --shared base branch-dot-remote
(cd branch-dot-remote

  git config branch.main.remote .
)

# A dot fallback is matched as written, not as the repository's absolute path.
git init --bare -b main branch-dot-rewrite
(cd branch-dot-rewrite
  git config branch.main.remote .
  git config url.https://fetch.example/repo.insteadOf .
  git config url.ssh://push.example/repo.pushInsteadOf .
  git ls-remote --get-url > expected-fetch-url
  git config remote...fetch refs/heads/main:refs/heads/main
  git remote get-url --push . > expected-push-url
  git config --remove-section remote..
)

# A URL-like clone source retains the spelling that matched `insteadOf`.
clone_url=https://MiXeD.example:443/repo
git -c protocol.https.allow=never -c "url.$PWD/base.insteadOf=$clone_url" clone -q --bare "$clone_url" clone-url-rewrite
git -C clone-url-rewrite config remote.origin.url > expected-clone-url
rm -r clone-url-rewrite

git init --bare url-rewriting
(cd url-rewriting

  git remote add origin https://github.com/foobar/gitoxide
  cat <<EOF >> config

[remote "origin"]
  pushUrl = "file://dev/null"

[url "ssh://"]
  insteadOf = "https://"
  pushInsteadOf = "file://"

[url "https://github.com/byron/"]
  insteadOf = https://github.com/foobar/
  pushInsteadOf = ssh://example.com/
EOF

  {
    git remote get-url origin
    git remote get-url origin --push
  } > baseline.git
)

# Note that the URLs used to make rewrites fail carry no name before the `::`, as `name::address`
# is the remote-helper syntax documented at https://git-scm.com/docs/gitremote-helpers
# and parses successfully.
git init --bare bad-url-rewriting
(cd bad-url-rewriting

  git remote add origin https://github.com/foobar/gitoxide
  cat <<EOF >> config

[remote "origin"]
  pushUrl = "file://dev/null"

[url ":://"]
  pushInsteadOf = "file://"

[url "https://github.com/byron/"]
  insteadOf = https://github.com/foobar/
EOF

  {
    git remote get-url origin
    git remote get-url origin --push
  } > baseline.git
)

git init --bare multiple-urls
(cd multiple-urls

  git config --add remote.origin.url alias:one
  git config --add remote.origin.url alias:two
  git config --add url.https://fetch.example/.insteadOf alias:
  git config --add url.ssh://push.example/.pushInsteadOf alias:

  {
    git remote get-url origin
    git remote get-url --all origin
    git remote get-url --push origin
    git remote get-url --push --all origin
  } > baseline.git
)

git init --bare url-rewrite-matching
(cd url-rewrite-matching
  # Rewrites use literal input bytes, even when parsing would change the spelling.
  # The first base wins ties even when its matching prefix is added in a later section.
  cat <<'EOF' >> config
[remote "spelling"]
  url = ext://host/repo
  url = https://MiXeD.example:443/repo
  url = https://mixed.example:443/repo
[remote "explicit"]
  url = https://MiXeD.example:443/repo
  pushUrl = ext://host/repo
[remote "mixed-push"]
  url = alias:unmatched-by-push
  url = ext://host/repo
[remote "tie"]
  url = alias:repo/sub
[url "https://fetch.example/"]
  insteadOf = ext://host/
[url "ssh://push.example/"]
  pushInsteadOf = ext://host/
[url "https://preserved.example/"]
  insteadOf = https://MiXeD.example:443/
[url "https://lowercase.example/"]
  insteadOf = https://mixed.example:443/
[url "https://first.example/"]
  insteadOf = unrelated:
[url "https://second.example/"]
  insteadOf = alias:repo
[url "https://short.example/"]
  insteadOf = alias:
[url "https://first.example/"]
  insteadOf = alias:repo
[url "https://chained.example/"]
  insteadOf = https://first.example/
EOF
  for name in spelling explicit mixed-push tie
  do
    git remote get-url --all "$name" > "$name.fetch"
    git remote get-url --all --push "$name" > "$name.push"
  done
)

git init --bare multiple-bad-url-rewriting
(cd multiple-bad-url-rewriting

  git config --add remote.origin.url https://github.com/foobar/gitoxide
  git config --add remote.origin.url bad:gitoxide
  git config --add url.https://github.com/byron/.insteadOf https://github.com/foobar/
  git config --add url.:://.insteadOf bad:
)

git init --bare multiple-urls-with-empty-reset
(cd multiple-urls-with-empty-reset

  git config --add remote.origin.url :://old
  git config --add remote.origin.url ""
  git config --add remote.origin.url alias:new
  git config --add remote.origin.pushUrl :://push-old
  git config --add remote.origin.pushUrl ""
  git config --add remote.origin.pushUrl push:new

  # Git 2.50.1 treats an empty URL value as a reset marker, but older Git versions
  # used in some CI containers do not. Keep this baseline stable across fixture
  # generators while documenting the modern reference behavior.
  {
    echo alias:new
    echo alias:new
    echo push:new
    echo push:new
  } > baseline.git
)

# Cover remotes without an effective fetch URL: an absent URL, URLs cleared by an
# empty reset value, a push-only remote, and URL-shaped remote names.
git init --bare missing-urls
(cd missing-urls
  git config remote.no-url.prune true
  git config --add remote.reset-url.url https://ignored.example/repo
  git config --add remote.reset-url.url ""
  git config remote.push-only.pushUrl ssh://push.example/repo
  git config remote.https://fallback.example/repo.prune true
  git config remote.relative/path.prune true
  git config remote.example.com:repo.prune true

)

git init --bare bad-push-fallback-url-rewriting
(cd bad-push-fallback-url-rewriting

  git config remote.origin.url alias:repo
  git config url.:://.pushInsteadOf alias:
)

git init --bare bad-explicit-push-url-rewriting
(cd bad-explicit-push-url-rewriting

  git config remote.origin.url alias:repo
  git config remote.origin.pushUrl bad:repo
  git config url.:://.insteadOf bad:
)

git clone --shared base protocol_denied
(cd protocol_denied
    git config protocol.allow never
)

git clone --shared base protocol_file_denied
(cd protocol_file_denied
    git config protocol.file.allow never
)

git clone --shared base protocol_file_user
(cd protocol_file_user
    git config protocol.file.allow user
)

git clone --shared base remote-as-url
(cd remote-as-url
  cat <<EOF >> .git/config
[branch "main"]
  remote = https://example.com/fetch-path.git
  pushRemote = https://example.com/push-path.git
EOF
)



git clone --shared base credential-helpers
(cd credential-helpers
    export GIT_TERMINAL_PROMPT=0
    git=$(command -v git)
    function baseline() {
      local url=${1:?need url}
      {
        echo "$url"
        echo "url=$url" | GIT_TRACE=1 "$git" credential fill 2>&1 | grep -E '^[a-z]+:' || :
      } >> baseline.git
    }

    git config credential.helper ""
    git config --add credential.helper global
    git config 'credential.https://*.helper' 'https://*'
    git config 'credential.http://*.helper' 'http://*'
    git config 'credential.http://*.com.helper' 'http://*.com'
    git config 'credential.http://example.*.helper' 'http://example.*'
    git config 'credential.http://example.?om.helper' 'http://example.?om'
    git config 'credential.http://*.example.com.helper' 'http://*.example.com'
    git config 'credential.http://a.*.example.com.helper' 'http://a.*.example.com'
    git config 'credential.HTTPS://example.com.helper' 'HTTPS://example.com'
    git config credential.http://example.com:80.helper http://example.com:80
    git config credential.https://example.com:443.helper https://example.com:443
    # Scheme-less patterns use literal fallback, retaining host case and exact port spelling.
    # Less specific normalized matches still contribute even after the path-specific match.
    git config credential.https://spelling.invalid/repo.helper spelling-path
    git config credential.Spelling.INVALID:443/repo.helper spelling-case-port
    git config credential.spelling.invalid:0443/repo.helper spelling-port-text
    git config credential.https://spelling.invalid.helper spelling-host
    git config credential.http://example.com:8080.helper http://example.com:8080
    git config credential.https://example.com:8080.helper https://example.com:8080
    git config credential.https://example.com:8080/path.helper https://example.com:8080/path
    git config credential.https://example.com:8080/path.usehttppath 1
    git config credential.https://example.com:8080/clear.helper ""
    git config --add credential.https://example.com:8080/clear.helper credential.https://example.com:8080/clear
    git config credential.https://user@example.com/with-user.helper https://user@example.com/with-user
    git config credential.https://user@example.com.helper https://user@example.com
    git config credential.ssh://user@host/with-user.helper ssh://user@host/with-user
    git config credential.ssh://host/with-user.helper ssh://host/with-user
    git config credential.ssh://host:21/path.helper ssh://host:21/path
    git config credential.ssh://host/path.helper ssh://host/path
    # SSH URL matching folds the configured scheme and checks path prefixes at slash boundaries.
    git config credential.SSH://host/scheme.helper SSH://host/scheme
    git config credential.ssh://host/repo.helper ssh://host/repo
    # Only a whole host label can be a wildcard, even when both patterns could match the same label.
    git config 'credential.ssh://*.wildcard.invalid/repo.helper' 'ssh://*.wildcard.invalid/repo'
    git config 'credential.ssh://build*.wildcard.invalid/repo.helper' 'ssh://build*.wildcard.invalid/repo'
    git config credential.git://host.org.helper git://host.org
    # The URL-scoped helper only matches ext://, not the equivalent remote-helper spelling.
    git config credential.ext://host/repo.helper ext-url

    git config credential.https://dev.azure.com.usehttppath true

    baseline "https://hit-global.helper"
    baseline "http://host"
    baseline "http://example.com:80"
    baseline "http://example.com:80/"
    baseline "http://example.com"
    baseline "http://a.example.com"
    baseline "http://b.example.com/path"
    baseline "http://c.example.com:80/path"
    baseline "http://a.a.example.com:80/path"
    baseline "http://a.b.example.com/path"
    baseline "http://b.a.example.com/path"
    baseline "https://example.com"
    baseline "https://EXAMPLE.com"
    baseline "HTTPS://example.com"
    baseline "https://example.COM"
    baseline "https://example.com/"
    baseline "https://example.com:443"
    baseline "https://example.com:443/"
    baseline "https://Spelling.INVALID:443/repo"
    baseline "https://Spelling.INVALID/repo"
    baseline "https://spelling.invalid:443/repo"
    baseline "https://spelling.invalid:0443/repo"
    baseline "http://example.com:8080/other/path"
    baseline "https://example.com:8080/other/path"
    baseline "https://example.com:8080/path"
    baseline "https://example.com:8080/PATH"
    baseline "https://example.com:8080/path/"
    baseline "https://example.com:8080/clear"
    baseline "https://example.com/with-user"
    baseline "https://user@example.com/with-user"
    baseline "ssh://host/with-user"
    baseline "ssh://user@host/with-user"
    baseline "ssh://host/path"
    baseline "ssh://host/PATH"
    baseline "ssh://host/scheme"
    baseline "ssh://host/repo"
    baseline "ssh://host/repo/sub"
    baseline "ssh://host/repository"
    baseline "ssh://builder.wildcard.invalid/repo"
    baseline "ssh://host:21/path"
    baseline "ssh://host:21"
    baseline "ssh://host"
    baseline "git://host.org"
    baseline "ext://host/repo"
    baseline "ext::ext://host/repo"
)

git clone --shared base detached-head
(cd detached-head
  git checkout @~1
)

function commit() {
  local message=${1:?first argument is the commit message}
  local file="$message.t"
  echo "$1" > "$file"
  git add -- "$file"
  tick
  git commit -m "$message"
  git tag "$message"
}

function optimize_repo() {
  git commit-graph write --no-progress --reachable
  git repack -adq
}

(mkdir multi_round && cd multi_round
  git init -q server && cd server
    commit to_fetch
  cd ..

  git init -q client && cd client
    # Import the eight histories in one Git process to avoid per-commit startup costs on Windows.
    # Orphan checkouts retained earlier root files, so root bN contains b1.c0.t through bN.c0.t.
    {
      for ((j = 0; j <= 19; j++)); do
        for ((i = 1; i <= 8; i++)); do
          message=b$i.c$j
          mark=$((j * 8 + i))
          tick
          printf 'commit refs/heads/b%s\nmark :%s\n' "$i" "$mark"
          printf 'author %s <%s> %s\n' "$GIT_AUTHOR_NAME" "$GIT_AUTHOR_EMAIL" "$GIT_AUTHOR_DATE"
          printf 'committer %s <%s> %s\n' "$GIT_COMMITTER_NAME" "$GIT_COMMITTER_EMAIL" "$GIT_COMMITTER_DATE"
          printf 'data %s\n%s\n' "$((${#message} + 1))" "$message"
          if ((j == 0)); then
            for ((k = 1; k < i; k++)); do
              root_message=b$k.c0
              printf 'M 100644 inline %s.t\ndata %s\n%s\n' "$root_message" "$((${#root_message} + 1))" "$root_message"
            done
          fi
          printf 'M 100644 inline %s.t\ndata %s\n%s\n\n' "$message" "$((${#message} + 1))" "$message"
          printf 'reset refs/tags/%s\nfrom :%s\n\n' "$message" "$mark"
        done
      done
    } >.git/multi-round-import
    git fast-import --quiet <.git/multi-round-import
    rm .git/multi-round-import
    git symbolic-ref HEAD refs/heads/b8
    git reset --hard
    optimize_repo
  cd ..
  (cd server
    git fetch --no-tags "$PWD/../client" b1:refs/heads/b1
    git checkout b1
    commit commit-on-b1
    optimize_repo
  )
)

git init unborn
(cd unborn
  git symbolic-ref refs/heads/existing-unborn-symbolic refs/heads/main
  git symbolic-ref refs/heads/existing-unborn-symbolic-other refs/heads/other
)

git init one-commit-with-symref
(cd one-commit-with-symref
  touch content && git add content && git commit -m "init"
  git checkout -b branch
  git symbolic-ref refs/heads/symbolic refs/heads/branch
  git symbolic-ref refs/heads/unborn refs/heads/non-existing
  git checkout main
)

git clone one-commit-with-symref one-commit-with-symref-missing-branch
(cd one-commit-with-symref-missing-branch
  git branch valid-locally
)

git init empty-core-askpass
(cd empty-core-askpass
  echo "    askpass =" >> .git/config
)

# `refs/remotes/<remote>/HEAD` records the default branch of a remote. `git clone` points it to the remote-tracking
# branch of the branch that the `HEAD` of the remote points to, here `refs/remotes/origin/main`.
# The other remotes change this record like `git remote set-head` does, or map it with special fetch refspecs.
# None of them is ever fetched, so nothing depends on how a particular Git version lets `git fetch` maintain it.
git clone --shared base remote-default-branch
(cd remote-default-branch

  # `HEAD` points to `a`, while the `HEAD` of the remote still points to `main`.
  git remote add other-head ../base
  git update-ref refs/remotes/other-head/a origin/a
  git remote set-head other-head a

  # The fetch refspec stores `main` of the remote as `refs/remotes/renamed/default`.
  git remote add renamed ../base
  git config remote.renamed.fetch +refs/heads/main:refs/remotes/renamed/default
  git update-ref refs/remotes/renamed/default origin/main
  git remote set-head renamed default

  # A broad glob retains the branch namespace in its destination and can be reversed offline.
  git remote add broad ../base
  git config remote.broad.fetch '+refs/*:refs/remotes/broad/*'
  git update-ref refs/remotes/broad/heads/main origin/main
  git symbolic-ref refs/remotes/broad/HEAD refs/remotes/broad/heads/main

  # Remote names may contain slashes, which also nest their remote-tracking branches.
  git remote add team/origin ../base
  git update-ref refs/remotes/team/origin/main origin/main
  git remote set-head team/origin main

  # Branches and tags of the remote map to the same remote-tracking branches,
  # so `refs/remotes/ambiguous/main` could track `refs/heads/main` or `refs/tags/main`.
  git remote add ambiguous ../base
  git config --add remote.ambiguous.fetch '+refs/tags/*:refs/remotes/ambiguous/*'
  git update-ref refs/remotes/ambiguous/main origin/main
  git remote set-head ambiguous main

  # The remote-tracking branch that `HEAD` points to was deleted.
  git remote add dangling ../base
  git update-ref refs/remotes/dangling/main origin/main
  git remote set-head dangling main
  git update-ref -d refs/remotes/dangling/main

  # There are remote-tracking branches, but no `HEAD`, as if `git remote set-head no-head --delete` was run.
  git remote add no-head ../base
  git update-ref refs/remotes/no-head/main origin/main

  # `HEAD` isn't symbolic, as if `git fetch detached HEAD:refs/remotes/detached/HEAD` wrote it.
  git remote add detached ../base
  git update-ref refs/remotes/detached/HEAD origin/main

  # `HEAD` points to a remote-tracking branch that the fetch refspec doesn't produce anymore.
  git remote add unmapped ../base
  git update-ref refs/remotes/unmapped/main origin/main
  git remote set-head unmapped main
  git remote set-branches unmapped a
)
