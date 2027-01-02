# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## 0.64.0 (2027-01-02)

### Documentation

- <csr-id-88ae838f43e0ed6651ae9cbac327d4e29d8e535b/> remove the repeated summary of `format`
  `rustdoc` joins documentation from where a module is declared with
  documentation in its own file, without a paragraph break. The page
  therefore opened with the same sentence twice.

### New Features

- <csr-id-1a2510610694f8c17f1d2fd75189a33b24e5b734/> allow writing metadata before filtered sections
  <!-- agent -->
  `gix config show` wrote sections by hand to annotate their sources.
  An unterminated line could swallow the next annotation or header.
  Let the shared writer handle line boundaries and call the annotation
  hook only for sections that pass the filter.
- <csr-id-e7bba7cafe5aed6f927277d8159d62266a3bb508/> support hostname-based conditional includes
  <!-- agent -->
  People sharing one `.gitconfig` across machines need to keep settings
  such as work-specific identities on the machines where they apply.
  Resolve `includeIf "hostname:<glob>"` in the common include resolver
  so that it works for standalone config and normal repository opens.
  
  Git introduced the condition in `199f1a41b70` and exposes the value
  it matches through `git var GIT_HOSTNAME` in `de8036be898`. Use its
  case-sensitive wildmatch mode and the OS hostname on Unix and Windows.
  
  The regression initially loaded only the shared value. It now loads the
  matching machine-specific file and skips the nonmatching ones, matching
  Git's fixture output. The `gix-config` tests, `gix` repository config
  tests, ARM64 Windows cross-check, and `gix-config` Clippy check passed.
- <csr-id-762562fff2cf6e838638574f88b1ee1f8a7c1557/> expose the `SectionFilter` trait
  <!-- agent -->
  Let downstream helpers name the configuration section predicate bound
  without giving up direct calls with stateful closures. Use it for the
  generic section filters in `gix-config` and `gix`, leaving function
  pointer APIs unchanged.
- <csr-id-6d8c7f378daea5aa3fdd7cb847ad279f05fa3764/> add `File::strings_implicit()`
  A multivalued key can contain both bare entries and explicit empty
  strings. Add the plural counterpart to `File::string_implicit()` so
  callers can distinguish those cases for every occurrence, in config
  order. Normalize explicit values, including continued lines.
  
  Cover repeated sections, implicit entries, and explicit empty values
  in both lossless and lossy parsing.

### Bug Fixes

- <csr-id-13134f9bd41504981077411272eb010dd60d8f8b/> anchor `gitdir:./` patterns at the real config parent
  <!-- agent -->
  Git matches the directory containing the resolved config file literally,
  even if it contains glob characters. Relative include targets still use
  the spelling of the filename through which the config was loaded.
  
  Apply the trailing-slash rule *after* expanding the prefix so empty
  `gitdir:` and `gitdir/i:` patterns continue to match descendants.
- <csr-id-1097b6c764d4f44b0a4e8ccb5a8c5f8d286a937a/> check include targets before enforcing the depth limit
  <!-- agent -->
  Git reads the tenth included file even when it names a missing eleventh
  file. Count existing targets and honor the caller’s I/O error policy.
  
  A bare `path` lacks a required value. An explicit empty value resolves
  relative to the including file and can name a directory. Report these
  errors instead of silently skipping the directive.
- <csr-id-dd9f777fb6eb654460f9b3681cb649ae71aa6926/> reject remote URLs in conditional includes during the `hasconfig` scan
  <!-- agent -->
  A conditional file could supply the URL that decides whether to load
  it. Git checks even deferred branches for forbidden URLs during its
  lookahead. Follow them for validation without reporting inactive paths
  to observers, and share hostname lookups across both passes.
- <csr-id-710f55f74c0ae0d3ca4cd095fdba9565185a054a/> resolve `hasconfig` across configuration sources
  <!-- agent -->
  Repository opening already collects file and environment settings
  together. The standalone loaders still resolved each source separately,
  so a global condition could miss a remote URL in a later local include.
  
  Resolve the combined input once. When insertion displaces the next
  source’s leading comments, put them after the entire expansion, even
  if its final comment lacks a newline.
- <csr-id-6a9b8535d33bdc2659df3051f43b1351afa28a96/> expand includes at each `path` directive
  <!-- agent -->
  The two sibling paths in #3384 already take effect in declaration order
  since `8b38ce3fe7`. The resolver still placed all keys in their parent
  section before the included files. A later key in that section must be
  able to override a value from an intervening include.
  
  Resume the parent at the next key with the same metadata. Insert a
  comment-only file directly into the body so its comments stay with the
  directive without adding a section. Compare the resulting value order
  with Git before and after serialization.
- <csr-id-b1a0dd5b4a3a3bfdd9ebebe7412604a242e5d441/> accept a stray carriage return before a quoted subsection
  `Git` skips every whitespace byte but a line ending between the name of
  a section and a quoted subsection, so it reads `[remote\r"origin"]`.
  `gix-config` only skipped spaces and tabs there and rejected the whole
  file. #3345 moved the two other places where this matters to
  `take_git_whitespace1()`; the section header was left out.
  
  The header uses it as well now. A line ending is still an error there,
  and so is a carriage return that is not followed by a quote, as in
  `Git`.
  
  Six rows of `make_parse_baseline.sh` are answered by `Git` itself, like
  the other rows; three of them fail without this change.
  
  Of 10,956 generated configuration files, 18 differed from `Git` for
  this reason. With the change, `gix-config` and `Git 2.53.0` accept and
  reject the same files and list the same values, except for 59 files
  with a NUL byte, which `git config --list` does not show in full. Git
  2.43.0 gives the same answers on all 18.
- <csr-id-ef0dcabe2129c0c8595b2214256c4668fbaa5c72/> skip carriage returns between lines like Git
  Git treats a carriage return that isn't part of a line ending as whitespace
  between lines, after section headers and after values. `gix-config` only skipped
  spaces and tabs there, so it rejected the entire file.
  
  This affects files whose line endings were converted to `CRLF` twice, which leaves
  `\r\r\n` behind, as well as values followed by a single `\r` at the end of the file.
  
  A carriage return between a key and its `=` is still rejected, like in Git.
- <csr-id-9aadfea1aa5fc9c3aeefc1a4dcce6bb129ec0184/> resolve rooted includes on the current Windows drive
  <!-- agent -->
  Treating a drive-less rooted include as relative to the including file
  can redirect it to that file's drive. It also rejects the include if a
  configuration source supplies no filename.
  
  Use `Path::has_root()` to pass rooted includes through for filesystem
  resolution, as Git does.
- <csr-id-5801c94ad877114f3ee1923f3b56df9d860e9034/> filter serialized sections once in file order
  <!-- agent -->
  With unterminated frontmatter, the serializer called the filter on
  sections in map order to decide whether to write a separator. It
  then called the same predicate again in file order, so a stateful
  filter could drop or select the wrong section.
  
  Write the frontmatter separator just before the first accepted
  section. If no section is accepted, leave the frontmatter as-is.
- <csr-id-db6a524f6a9c87ba7db06d6adb6358846b6ad4cb/> edit multivalues in file order
  <!-- agent -->
  Includes can insert sections between existing ones, so allocation
  order can differ from file order. Sorting mutable multivalue entries
  by section ID made their indices disagree with read-only lookup and
  could edit a different value than the caller selected.
  
  Collect entries directly in file order and verify that indexed edits
  still target the included value after either form of include resolution.
- <csr-id-8b38ce3fe70ab47b8d057c268f44f73b03452346/> resolve sibling include paths in declaration order
  Each `path` in a single include section used the same insertion point,
  so the first file took precedence over later files. Reuse the insertion
  cursor from `append_or_insert` to place each sibling after the entire
  preceding file, including any nested includes. Keep resolving relative
  paths against the declaring section, regardless of where they are
  inserted.
- <csr-id-0bbf42d86287fe0db6e25813d4f61b6ef8af9331/> honor case-insensitive include section names
  Compare `include` and `includeIf` section names without regard to ASCII
  case when resolving includes. Otherwise a valid `[INCLUDE]` or
  `[includeif "onbranch:main"]` silently skips the referenced file.
  Leave the subsection condition case-sensitive, as in Git.
- <csr-id-f4cf81dc403bb71fb509c619cb4741fc9e60eaeb/> keep appended frontmatter in file order
  The last allocated section ID is not necessarily the last section in the
  file. Removing that section made leading comments in an appended file
  disappear; resolving an include before the end of the file could put
  them in the middle instead.
  
  Read the predecessor from `section_order` before appending any sections.
  With no surviving sections, extend the file frontmatter instead. Drop
  postmatter when its section is removed rather than retaining events
  that can no longer be serialized.

### Other

- <csr-id-e93b934560df1c0ef2b8f87d2ccfa27be2e3abe7/> skip the tab-continuation baseline record on Git older than 2.45.0

### Changed (BREAKING)

- <csr-id-648758c12520b32d367881007f3d3c70afe31756/> require an explicit base for relative include resolution
  <!-- agent -->
  Use the supplied directory for global paths, root files and their includes.
  Otherwise the process directory can select an unrelated root file before
  include resolution even starts.
  
  Resolve the including file strictly for `gitdir:./` rather than retrying
  with missing parents. Keep its original spelling for include targets.

### Bug Fixes (BREAKING)

- <csr-id-51f34b77886bb1c6ad1e7beaecfd70c5c9510f3d/> resolve Git directories before matching conditional includes
  <!-- agent -->
  Matching the supplied path first could load an include for a Git
  directory with an unresolvable parent. Match `gitdir` and `gitdir/i`
  against the strictly resolved path first. If it resolves but does not
  match, try its absolute spelling with symlinks intact. Anchor relative
  paths to the supplied working directory so both matches use the same
  base.
  
  Repository opening supplies the working directory it already captured.
  When `gix::config()` loads settings before `init`, allow missing parent
  directories so a conditional include can still set
  `core.sharedRepository` for the destination.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 42 commits contributed to the release over the course of 40 calendar days.
- 41 days passed between releases.
- 21 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Merge pull request #3391 from GitoxideLabs/include-order ([`4f32397`](https://github.com/GitoxideLabs/gitoxide/commit/4f323975695616ac9639da4fb3a72ddc87d6c4a8))
  - Require an explicit base for relative include resolution ([`648758c`](https://github.com/GitoxideLabs/gitoxide/commit/648758c12520b32d367881007f3d3c70afe31756))
  - Anchor `gitdir:./` patterns at the real config parent ([`13134f9`](https://github.com/GitoxideLabs/gitoxide/commit/13134f9bd41504981077411272eb010dd60d8f8b))
  - Allow writing metadata before filtered sections ([`1a25106`](https://github.com/GitoxideLabs/gitoxide/commit/1a2510610694f8c17f1d2fd75189a33b24e5b734))
  - Check include targets before enforcing the depth limit ([`1097b6c`](https://github.com/GitoxideLabs/gitoxide/commit/1097b6c764d4f44b0a4e8ccb5a8c5f8d286a937a))
  - Reject remote URLs in conditional includes during the `hasconfig` scan ([`dd9f777`](https://github.com/GitoxideLabs/gitoxide/commit/dd9f777fb6eb654460f9b3681cb649ae71aa6926))
  - Resolve `hasconfig` across configuration sources ([`710f55f`](https://github.com/GitoxideLabs/gitoxide/commit/710f55f74c0ae0d3ca4cd095fdba9565185a054a))
  - Expand includes at each `path` directive ([`6a9b853`](https://github.com/GitoxideLabs/gitoxide/commit/6a9b8535d33bdc2659df3051f43b1351afa28a96))
  - Merge pull request #3392 from GitoxideLabs/implicit-core-autocrlf ([`47d1db0`](https://github.com/GitoxideLabs/gitoxide/commit/47d1db0d9049a8ad67f9976c426ddf682bfbcb8f))
  - Merge pull request #3390 from GitoxideLabs/ceiling-dirs ([`265dac6`](https://github.com/GitoxideLabs/gitoxide/commit/265dac67d3b0dbd177843c9a3254b9132a715b39))
  - Merge pull request #3422 from EliahKagan/claude/undoubled-module-docs ([`47eca4e`](https://github.com/GitoxideLabs/gitoxide/commit/47eca4ec75fb346c06549b38ba644ff312f7c5ea))
  - Remove the repeated summary of `format` ([`88ae838`](https://github.com/GitoxideLabs/gitoxide/commit/88ae838f43e0ed6651ae9cbac327d4e29d8e535b))
  - Merge pull request #3397 from GitoxideLabs/include-hostname ([`07b0625`](https://github.com/GitoxideLabs/gitoxide/commit/07b0625ea85f68d04a77283e3b2128b63ce7cc34))
  - Support hostname-based conditional includes ([`e7bba7c`](https://github.com/GitoxideLabs/gitoxide/commit/e7bba7cafe5aed6f927277d8159d62266a3bb508))
  - Merge pull request #3368 from Meloneat/fix-gix-config-stray-cr-before-quoted-subsection ([`bd8a4b3`](https://github.com/GitoxideLabs/gitoxide/commit/bd8a4b3fd87366a568a13618bbfe0459b5259428))
  - Accept a stray carriage return before a quoted subsection ([`b1a0dd5`](https://github.com/GitoxideLabs/gitoxide/commit/b1a0dd5b4a3a3bfdd9ebebe7412604a242e5d441))
  - Merge pull request #3345 from crimson1c/fix/config-stray-cr ([`ffcd876`](https://github.com/GitoxideLabs/gitoxide/commit/ffcd876a05886e260d15107dcaab194202d74651))
  - Review ([`def1fb4`](https://github.com/GitoxideLabs/gitoxide/commit/def1fb4252a6b4cb1fdf6da50ebe66e0efb4014c))
  - Skip carriage returns between lines like Git ([`ef0dcab`](https://github.com/GitoxideLabs/gitoxide/commit/ef0dcabe2129c0c8595b2214256c4668fbaa5c72))
  - Merge pull request #3328 from GitoxideLabs/sharednet-review/5da5bfb1-F-18 ([`a7f25d2`](https://github.com/GitoxideLabs/gitoxide/commit/a7f25d257108f597ea24242b22088a52eb9509d7))
  - Test Windows `gitdir` includes through a missing detour ([`7e60945`](https://github.com/GitoxideLabs/gitoxide/commit/7e6094537c9fda09dededcb6f2551e9533a7aaa4))
  - Resolve Git directories before matching conditional includes ([`51f34b7`](https://github.com/GitoxideLabs/gitoxide/commit/51f34b77886bb1c6ad1e7beaecfd70c5c9510f3d))
  - Resolve rooted includes on the current Windows drive ([`9aadfea`](https://github.com/GitoxideLabs/gitoxide/commit/9aadfea1aa5fc9c3aeefc1a4dcce6bb129ec0184))
  - Merge pull request #3324 from gabrielvfonseca/docs/fix-typos ([`537804b`](https://github.com/GitoxideLabs/gitoxide/commit/537804b9f2c6bb67743ddf46e688eb365f597258))
  - Review ([`797bdfd`](https://github.com/GitoxideLabs/gitoxide/commit/797bdfdbc958423c4f5a9cb0725edee63320b067))
  - Fix typos in documentation and comments, and make `typos` pass cleanly ([`f8d13d2`](https://github.com/GitoxideLabs/gitoxide/commit/f8d13d2eab463852557a186715dfb26c568b9b67))
  - Merge pull request #3265 from MarkBlum-Shopify/perf/pack-zlib-hashtable ([`8b8bb8b`](https://github.com/GitoxideLabs/gitoxide/commit/8b8bb8b2ad093351c48f4a3a28fd1de74e03c600))
  - Expose the `SectionFilter` trait ([`762562f`](https://github.com/GitoxideLabs/gitoxide/commit/762562fff2cf6e838638574f88b1ee1f8a7c1557))
  - Add `File::strings_implicit()` ([`6d8c7f3`](https://github.com/GitoxideLabs/gitoxide/commit/6d8c7f378daea5aa3fdd7cb847ad279f05fa3764))
  - Merge pull request #3262 from MarkBlum-Shopify/fix/pack-odb-hash-zlib ([`af6331f`](https://github.com/GitoxideLabs/gitoxide/commit/af6331fb44ab4b7e7925e91760f12403fa2a874f))
  - Filter serialized sections once in file order ([`5801c94`](https://github.com/GitoxideLabs/gitoxide/commit/5801c94ad877114f3ee1923f3b56df9d860e9034))
  - Edit multivalues in file order ([`db6a524`](https://github.com/GitoxideLabs/gitoxide/commit/db6a524f6a9c87ba7db06d6adb6358846b6ad4cb))
  - Review ([`752335c`](https://github.com/GitoxideLabs/gitoxide/commit/752335c6a61ec204ac0ef030ea49999b42b4d7fb))
  - Resolve sibling include paths in declaration order ([`8b38ce3`](https://github.com/GitoxideLabs/gitoxide/commit/8b38ce3fe70ab47b8d057c268f44f73b03452346))
  - Review ([`361d22a`](https://github.com/GitoxideLabs/gitoxide/commit/361d22a345a53fd4999906b71f18da0695dc683b))
  - Honor case-insensitive include section names ([`0bbf42d`](https://github.com/GitoxideLabs/gitoxide/commit/0bbf42d86287fe0db6e25813d4f61b6ef8af9331))
  - Review ([`aa04069`](https://github.com/GitoxideLabs/gitoxide/commit/aa04069459069eab073c54fd156f02c69bb9686c))
  - Keep appended frontmatter in file order ([`f4cf81d`](https://github.com/GitoxideLabs/gitoxide/commit/f4cf81dc403bb71fb509c619cb4741fc9e60eaeb))
  - Merge pull request #3291 from hossamradwaneg87-max/fix/gix-config-baseline-git-version-gate ([`a6ad136`](https://github.com/GitoxideLabs/gitoxide/commit/a6ad1362446dfa022c2c854141ad895091be7bdf))
  - Review ([`1f379ce`](https://github.com/GitoxideLabs/gitoxide/commit/1f379ce5faf6e35a5d19361f13ef9eee5b1c0c60))
  - Skip the tab-continuation baseline record on Git older than 2.45.0 ([`e93b934`](https://github.com/GitoxideLabs/gitoxide/commit/e93b934560df1c0ef2b8f87d2ccfa27be2e3abe7))
  - Merge pull request #3151 from GitoxideLabs/report ([`2f9654e`](https://github.com/GitoxideLabs/gitoxide/commit/2f9654ef6058482fa8ad17da4a86bcb998ba02ad))

</details>

## 0.63.0 (2026-11-22)

### New Features

- <csr-id-a5944aeb3311ef928cdddf5edc684751bd8f1ec0/> expose resolved include paths through an observer
  This minimal addition provides callers with to-be-included paths right before
  it attempts to include them. This reveals even those paths that don't exist yet,
  or otherwise can't yet be included.
  
  Is it slightly paranoid to not just rely on the files that are actually included?
  Certainly... but it's also the most correct way of doing it.
- <csr-id-24be03bdb3c8fb172fa939148d40c437ff5bb780/> add implicit-aware string lookups
  <!-- agent -->
  Optional configuration settings may need to distinguish an absent key from
  a present key without an `=` separator. Previously, callers had to resolve
  sections manually to retain that distinction and apply metadata filters.
  
  Add `File::string_implicit()` with component and filtered variants, returning
  `None` for absence, `Some(None)` for an implicit value, and `Some(Some(value))`
  for normalized explicit bytes. The last accepted occurrence wins, including
  implicit occurrences. Reuse this resolution for boolean access without
  changing existing `string()` or `raw_value()` behavior.

### Bug Fixes

- <csr-id-3304b2b0cc10ed6c7f6838f5013dc01dc6aa8f62/> treat empty `GIT_CONFIG_COUNT` as zero
  <!-- agent -->
  Paperclip reported that exporting an empty `GIT_CONFIG_COUNT` worked with
  Git but stopped Gitoxide from loading configuration. Git 2.54.0 ignores
  injected pairs when the count is empty, just as it does for `0`. Git's
  `t/t1300-config.sh` also checks both cases with a pair present.
  
  Skip parsing when the count is empty so that `File::from_env` returns
  `Ok(None)`. Extend the zero-count regression test to check both values
  with an injected pair. The empty case failed before this change with an
  integer parse error. Keep the existing validation of malformed counts.
- <csr-id-14d3755a774c107121451fd17fd642e4b8c7b687/> reject unterminated quotes before an EOF continuation
  <!-- agent -->
  The trailing-backslash path ended parsing successfully without checking
  whether a quote was still open. Reject that malformed input before
  emitting continuation events, matching Git's config parser.
- <csr-id-3d3aa94b70b2bda3d5a44de241acfe481458b4a9/> reject extra tokens after implicit values
  This removes a long-standing 'leniency' that I thought was a feature.
  But probably it can always be turned into something surprising that
  better doesn't exist.
  
  <!-- agent -->
  GitPython's native gix backend exposed submodule settings from malformed
  `.gitmodules` files that Git refuses to read. In particular, a line such
  as `x url = ../evil` could override an earlier URL and make a consumer
  clone from that location. This work was motivated by
  https://github.com/gitpython-developers/GitPython/pull/2345.
  
  Require an implicit value to end at EOF, LF, or CRLF after the existing
  space/tab handling. Extra names, attached or spaced comments, and section
  headers are errors unless the key has an explicit `=`. Keep valid
  header-line settings, implicit booleans, quoting, and continuations.
  
  Add a read-only, 25-case baseline generated by `git config --file -
  --list`, including winning URLs for accepted files. Compare the public
  event and file parsers, including filtered events, and add a public
  `gix-submodule::File::from_bytes()` regression. Both new regressions failed
  before the fix. Update the old permissive comment expectation, diagnostics,
  and malformed fuzz fixtures while retaining the memory budget check.
- <csr-id-ecff93cdf36cf4dc69a7a9b65538b48a22c0c7bf/> return canonical names from `subsection_name()`
  Lot's of improvements to `gix-testtools`, but some of the tests were kind of overkill
  and yet I left them in just to be rather safe than sorry.
  
  <!-- agent -->
  Names returned by `HeaderRef::subsection_name()` must be usable as configuration
  lookup keys. `[remote.Origin]` is indexed as `origin`, but returning `Origin`
  makes enumeration disagree with lookup. Default remote selection can then lose
  its configured URL, and submodule names fail to resolve their paths.
  
  Return borrowed canonical names from `subsection_name()` and expose original
  legacy spelling through `subsection_name_original()`. Legacy names are lowercase;
  quoted names are decoded and retain their case. Store the canonical legacy value
  in the existing raw/decoded representation so neither accessor allocates and the
  header type stays the same size. Parser event views, serialization, diagnostics,
  and spelling-sensitive Tix metadata use the original spelling. File equality
  compares effective subsection names.
  
  Regression tests cover remote enumeration and saving, branch removal, submodules,
  filter/diff/merge drivers, protocol permissions, URL rewrites, credential selectors,
  and snapshot path normalization. Git fixture checks verify effective keys and URL
  rewrites while serialization tests verify that headers retain their exact syntax.
- <csr-id-1b7a5c4b36922b5e5707b38134f5a261c93bf1ea/> look up legacy subsections like `[section.SubSection]` in lower case, like git
  git turns the subsection name of a legacy header into lower case and compares it case-sensitively, so `[Remote.Origin]` is found as `remote.origin.url` and not as `remote.Origin.url`. gix-config used the subsection name as written for the section lookup, so it was the other way around, and the documented case-insensitive comparison did not happen either. The lookup now uses the lower-case subsection name of legacy headers, while the header keeps its original case.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 23 commits contributed to the release.
- 31 days passed between releases.
- 7 commits were understood as [conventional](https://www.conventionalcommits.org).
- 1 unique issue was worked on: [#3224](https://github.com/GitoxideLabs/gitoxide/issues/3224)

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **[#3224](https://github.com/GitoxideLabs/gitoxide/issues/3224)**
  - Treat empty `GIT_CONFIG_COUNT` as zero ([`3304b2b`](https://github.com/GitoxideLabs/gitoxide/commit/3304b2b0cc10ed6c7f6838f5013dc01dc6aa8f62))
- **Uncategorized**
  - Release gix-date v0.19.0, gix-actor v0.45.0, gix-trace v0.3.2, gix-validate v0.13.2, gix-path v0.14.2, gix-utils v0.5.3, gix-quote v0.10.2, gix-command v0.12.2, gix-hash v0.29.0, gix-hashtable v0.19.0, gix-parallel v0.50.2, gix-fs v1.0.0, gix-tempfile v27.0.0, gix-object v0.67.0, gix-glob v0.30.0, gix-attributes v0.38.0, gix-zlib v0.4.1, gix-encoding v0.1.0, gix-packetline v0.24.2, gix-filter v0.37.0, gix-chunk v0.10.2, gix-commitgraph v0.43.0, gix-revwalk v0.39.0, gix-traverse v0.65.0, gix-worktree-stream v0.40.0, gix-archive v0.40.0, gix-bitmap v0.6.2, gix-lock v27.0.0, gix-index v0.59.0, gix-config-value v0.21.2, gix-pathspec v0.23.0, gix-ignore v0.25.0, gix-worktree v0.60.0, gix-imara-diff v0.3.4, gix-diff v0.71.0, gix-blame v0.21.0, gix-ref v0.70.0, gix-sec v0.17.0, gix-config v0.63.0, gix-prompt v0.19.2, gix-url v0.41.0, gix-credentials v0.43.0, gix-discover v0.58.0, gix-dir v0.33.0, gix-fsck v0.28.0, gix-notify v0.1.0, gix-fsmonitor v0.1.0, gix-mailmap v0.36.2, gix-revision v0.53.0, gix-merge v0.24.0, gix-negotiate v0.39.0, gix-note v0.4.0, gix-pack v0.78.0, gix-odb v0.88.0, gix-refspec v0.48.0, gix-shallow v0.16.0, gix-transport v0.63.0, gix-protocol v0.69.0, gix-status v0.38.0, gix-submodule v0.37.0, gix-worktree-state v0.38.0, gix v0.91.0, gitoxide-core v0.65.0, gix-tix v0.7.0, gitoxide v0.62.0, safety bump 14 crates ([`541b4db`](https://github.com/GitoxideLabs/gitoxide/commit/541b4db0a59644b617a8b706b83af23e0b17f7f3))
  - Release gix-error v0.5.3, gix-macros v0.2.2, gix-date v0.19.0, gix-actor v0.45.0, gix-trace v0.3.2, gix-validate v0.13.2, gix-path v0.14.2, gix-utils v0.5.3, gix-quote v0.10.2, gix-command v0.12.2, gix-hash v0.29.0, gix-hashtable v0.19.0, gix-parallel v0.50.2, gix-fs v1.0.0, gix-tempfile v27.0.0, gix-object v0.67.0, gix-glob v0.30.0, gix-attributes v0.38.0, gix-zlib v0.4.1, gix-encoding v0.1.0, gix-packetline v0.24.2, gix-filter v0.37.0, gix-chunk v0.10.2, gix-commitgraph v0.43.0, gix-revwalk v0.39.0, gix-traverse v0.65.0, gix-worktree-stream v0.40.0, gix-archive v0.40.0, gix-bitmap v0.6.2, gix-lock v27.0.0, gix-index v0.59.0, gix-config-value v0.21.2, gix-pathspec v0.23.0, gix-ignore v0.25.0, gix-worktree v0.60.0, gix-imara-diff v0.3.4, gix-diff v0.71.0, gix-blame v0.21.0, gix-ref v0.70.0, gix-sec v0.17.0, gix-config v0.63.0, gix-prompt v0.19.2, gix-url v0.41.0, gix-credentials v0.43.0, gix-discover v0.58.0, gix-dir v0.33.0, gix-fsck v0.28.0, gix-notify v0.1.0, gix-fsmonitor v0.1.0, gix-mailmap v0.36.2, gix-revision v0.53.0, gix-merge v0.24.0, gix-negotiate v0.39.0, gix-note v0.4.0, gix-pack v0.78.0, gix-odb v0.88.0, gix-refspec v0.48.0, gix-shallow v0.16.0, gix-transport v0.63.0, gix-protocol v0.69.0, gix-status v0.38.0, gix-submodule v0.37.0, gix-worktree-state v0.38.0, gix v0.91.0, gitoxide-core v0.65.0, gix-tix v0.7.0, gitoxide v0.62.0, safety bump 44 crates ([`df27410`](https://github.com/GitoxideLabs/gitoxide/commit/df27410adf06a49413eb84b9d6bc0a633ff94b78))
  - Merge pull request #3226 from GitoxideLabs/fix-config-count-parsing ([`c33eebd`](https://github.com/GitoxideLabs/gitoxide/commit/c33eebd4c4965733afd84ca738bfe6c9c037a8ce))
  - Merge pull request #3218 from GitoxideLabs/fix-issues ([`3599c4e`](https://github.com/GitoxideLabs/gitoxide/commit/3599c4e9f044f85828d1f0b1f55213538d729e7d))
  - Reject unterminated quotes before an EOF continuation ([`14d3755`](https://github.com/GitoxideLabs/gitoxide/commit/14d3755a774c107121451fd17fd642e4b8c7b687))
  - Merge pull request #3191 from GitoxideLabs/notify-and-more ([`ab7c5dc`](https://github.com/GitoxideLabs/gitoxide/commit/ab7c5dc0596943b42fe9294813a8cdc0383c403a))
  - Expose resolved include paths through an observer ([`a5944ae`](https://github.com/GitoxideLabs/gitoxide/commit/a5944aeb3311ef928cdddf5edc684751bd8f1ec0))
  - Merge pull request #3211 from GitoxideLabs/jiff-upgrade ([`12eff45`](https://github.com/GitoxideLabs/gitoxide/commit/12eff45f0e16fa7a9f75086034ccb0198f55b9f3))
  - Merge pull request #3203 from GitoxideLabs/fix-config-parsing ([`154ffbc`](https://github.com/GitoxideLabs/gitoxide/commit/154ffbc62bc5c69113dc1176a15acd73ecf71bfa))
  - Reject extra tokens after implicit values ([`3d3aa94`](https://github.com/GitoxideLabs/gitoxide/commit/3d3aa94b70b2bda3d5a44de241acfe481458b4a9))
  - Merge pull request #3174 from GitoxideLabs/windows-system-prefix-without-git ([`3347b23`](https://github.com/GitoxideLabs/gitoxide/commit/3347b237900daabedccfb892c03d6e15b5acb880))
  - Merge pull request #3143 from GitoxideLabs/fast-ci ([`c4a28f8`](https://github.com/GitoxideLabs/gitoxide/commit/c4a28f8c9331603ee2e2928974ee587a23026c49))
  - Test `gix-config` when Git has no installation configuration ([`ab7b1d5`](https://github.com/GitoxideLabs/gitoxide/commit/ab7b1d52a062d8268236722dd68fde3e96f05e24))
  - Discover QA work from manifests and share it between local runs and CI ([`8bf25a2`](https://github.com/GitoxideLabs/gitoxide/commit/8bf25a232d00f71f73b964f39d509ac9ae976efe))
  - Merge pull request #3125 from wleeaf/config-legacy-subsection-lower-case ([`8d90449`](https://github.com/GitoxideLabs/gitoxide/commit/8d904499951179c591b102338497385026b04d1b))
  - Return canonical names from `subsection_name()` ([`ecff93c`](https://github.com/GitoxideLabs/gitoxide/commit/ecff93cdf36cf4dc69a7a9b65538b48a22c0c7bf))
  - Look up legacy subsections like `[section.SubSection]` in lower case, like git ([`1b7a5c4`](https://github.com/GitoxideLabs/gitoxide/commit/1b7a5c4b36922b5e5707b38134f5a261c93bf1ea))
  - Merge pull request #3117 from GitoxideLabs/release-testtools ([`8929480`](https://github.com/GitoxideLabs/gitoxide/commit/89294801971c59a8379344ca4404aa36f0305761))
  - Release gix-utils v0.5.2, gix-parallel v0.50.1, gix-hashtable v0.18.1, gix-sec v0.16.1, gix-config v0.62.2, gix-ignore v0.24.1, gix-imara-diff v0.3.3, gix-testtools v0.22.0 ([`584a602`](https://github.com/GitoxideLabs/gitoxide/commit/584a602385dd3ad4dacfdd9fd77a13c193a87dfe))
  - Merge pull request #3087 from 10ne1/sha256-init-default-format ([`4dd8f2b`](https://github.com/GitoxideLabs/gitoxide/commit/4dd8f2bd72d809e9ea8c60fc434a98b675a9505c))
  - Add implicit-aware string lookups ([`24be03b`](https://github.com/GitoxideLabs/gitoxide/commit/24be03bdb3c8fb172fa939148d40c437ff5bb780))
  - Merge pull request #3083 from GitoxideLabs/report-october ([`e87b6ee`](https://github.com/GitoxideLabs/gitoxide/commit/e87b6eefbcaa77156ddee85576c847e395ec0586))

</details>

## 0.62.1 (2026-10-22)

### Commit Statistics

<csr-read-only-do-not-edit/>

- 4 commits contributed to the release over the course of 14 calendar days.
- 14 days passed between releases.
- 0 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-error v0.5.2, gix-date v0.18.1, gix-actor v0.44.1, gix-trace v0.3.1, gix-validate v0.13.1, gix-path v0.14.1, gix-quote v0.10.1, gix-command v0.12.1, gix-hash v0.28.1, gix-fs v0.24.1, gix-tempfile v26.0.1, gix-object v0.66.1, gix-glob v0.29.1, gix-attributes v0.37.1, gix-packetline v0.24.1, gix-filter v0.36.1, gix-chunk v0.10.1, gix-commitgraph v0.42.0, gix-revwalk v0.38.0, gix-traverse v0.64.0, gix-worktree-stream v0.39.0, gix-archive v0.39.0, gix-bitmap v0.6.1, gix-lock v26.0.1, gix-index v0.58.0, gix-config-value v0.21.1, gix-pathspec v0.22.1, gix-worktree v0.59.0, gix-imara-diff v0.3.2, gix-diff v0.70.0, gix-blame v0.20.0, gix-ref v0.69.1, gix-config v0.62.1, gix-prompt v0.19.1, gix-url v0.40.1, gix-credentials v0.42.1, gix-discover v0.57.1, gix-dir v0.32.0, gix-mailmap v0.36.1, gix-revision v0.52.0, gix-merge v0.23.0, gix-negotiate v0.38.0, gix-note v0.3.1, gix-zlib v0.4.0, gix-pack v0.77.0, gix-odb v0.87.0, gix-refspec v0.47.1, gix-shallow v0.15.1, gix-transport v0.62.0, gix-protocol v0.68.0, gix-status v0.37.0, gix-submodule v0.36.1, gix-worktree-state v0.37.0, gix v0.90.0, gix-fsck v0.27.1, gitoxide-core v0.64.0, gix-tix v0.6.0, gitoxide v0.61.0, safety bump 21 crates ([`dd39fb6`](https://github.com/GitoxideLabs/gitoxide/commit/dd39fb66e3b1551c9fe849043e39b357a9799ca1))
  - Merge pull request #3053 from GitoxideLabs/various-improvements ([`2d8dcc4`](https://github.com/GitoxideLabs/gitoxide/commit/2d8dcc466750e474e6c51ac636c24259563a26cf))
  - Release gix-error v0.5.1, gix-utils v0.5.1 ([`6d1b686`](https://github.com/GitoxideLabs/gitoxide/commit/6d1b68632cec55fa5d3f752ca97daca4e5485b6c))
  - Merge pull request #3048 from GitoxideLabs/new-release ([`5fccccf`](https://github.com/GitoxideLabs/gitoxide/commit/5fccccfdedd17f7d4b0cc57039d118a3496aa8aa))

</details>

## 0.62.0 (2026-10-08)

### New Features

- <csr-id-f83b9691daa38ab38665bd4e3284e9242dbb6408/> add `File::new_section_with_meta()` for explicit section origins
  Creating a section with its own source, path, include level, or trust previously
  required changing the file's metadata first. Add `File::new_section_with_meta()`
  to attach owned or shared metadata directly to one new section, leaving the
  file's origin and the defaults for subsequent sections unchanged.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 11 commits contributed to the release over the course of 13 calendar days.
- 13 days passed between releases.
- 1 commit was understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-error v0.5.0, gix-date v0.18.0, gix-actor v0.44.0, gix-trace v0.3.0, gix-validate v0.13.0, gix-path v0.14.0, gix-utils v0.5.0, gix-quote v0.10.0, gix-command v0.12.0, gix-hash v0.28.0, gix-hashtable v0.18.0, gix-parallel v0.50.0, gix-fs v0.24.0, gix-tempfile v26.0.0, gix-object v0.66.0, gix-glob v0.29.0, gix-attributes v0.37.0, gix-packetline v0.24.0, gix-filter v0.36.0, gix-chunk v0.10.0, gix-commitgraph v0.41.0, gix-revwalk v0.37.0, gix-traverse v0.63.0, gix-worktree-stream v0.38.0, gix-archive v0.38.0, gix-bitmap v0.6.0, gix-lock v26.0.0, gix-index v0.57.0, gix-config-value v0.21.0, gix-pathspec v0.22.0, gix-ignore v0.24.0, gix-worktree v0.58.0, gix-imara-diff v0.3.1, gix-diff v0.69.0, gix-blame v0.19.0, gix-ref v0.69.0, gix-sec v0.16.0, gix-config v0.62.0, gix-prompt v0.19.0, gix-url v0.40.0, gix-credentials v0.42.0, gix-discover v0.57.0, gix-dir v0.31.0, gix-mailmap v0.36.0, gix-revision v0.51.0, gix-merge v0.22.0, gix-negotiate v0.37.0, gix-note v0.3.0, gix-zlib v0.3.0, gix-pack v0.76.0, gix-odb v0.86.0, gix-refspec v0.47.0, gix-shallow v0.15.0, gix-transport v0.61.0, gix-protocol v0.67.0, gix-status v0.36.0, gix-submodule v0.36.0, gix-worktree-state v0.36.0, gix v0.89.0, gix-fsck v0.27.0, gitoxide-core v0.63.0, gix-tix v0.5.0, gitoxide v0.60.0, safety bump 62 crates ([`0115e90`](https://github.com/GitoxideLabs/gitoxide/commit/0115e902fd0334b8f370766993eb17babed3157f))
  - Prepare changelogs prior to release ([`794eeef`](https://github.com/GitoxideLabs/gitoxide/commit/794eeef835f8dde0fc8f4fd1d215f304d28d7f77))
  - Merge pull request #3032 from GitoxideLabs/sec-audit ([`1d7bac7`](https://github.com/GitoxideLabs/gitoxide/commit/1d7bac742f70b72ddda0c7294f4a97566b8db596))
  - Add `File::new_section_with_meta()` for explicit section origins ([`f83b969`](https://github.com/GitoxideLabs/gitoxide/commit/f83b9691daa38ab38665bd4e3284e9242dbb6408))
  - Merge pull request #3046 from GitoxideLabs/gix-error-optional-bstr ([`9272d45`](https://github.com/GitoxideLabs/gitoxide/commit/9272d45a1b08ca6f26779389954bd718f8308a80))
  - Merge pull request #3033 from GitoxideLabs/gix-cli-progress-cleanup ([`80f4b03`](https://github.com/GitoxideLabs/gitoxide/commit/80f4b03257da9a664468e7b75247023187565a34))
  - Merge pull request #3035 from any-victor/fix/clone-ignores-caller-repository-env ([`d2d078f`](https://github.com/GitoxideLabs/gitoxide/commit/d2d078f25ec2abb18a28a0e635c21d082ef5a830))
  - Review ([`95043b9`](https://github.com/GitoxideLabs/gitoxide/commit/95043b9895c760fb2cf1f9d7bd8c0d7f84c3e619))
  - Merge pull request #3022 from GitoxideLabs/release-testtools ([`f819565`](https://github.com/GitoxideLabs/gitoxide/commit/f819565c2c4c56619c4888acef6cf3b8144cbccb))
  - Use existing error helpers for guards and conversions ([`1c25831`](https://github.com/GitoxideLabs/gitoxide/commit/1c25831152a4ea5a1a016c9b7670a5d1abe25878))
  - Merge pull request #3020 from GitoxideLabs/report-september ([`5fb3dcf`](https://github.com/GitoxideLabs/gitoxide/commit/5fb3dcf6a86ac0c403776c8820bf5d23f187f7e1))

</details>

## 0.61.0 (2026-09-25)

### Bug Fixes

- <csr-id-4e0f8ff9b920e75d9554eb58c76e396e50502346/> Keep rust workspace tests inside disposable repositories and isolated environments
  <!-- agent -->
  Direct Git launches inherited repository selectors and user configuration even
  when tests supplied a fixture working directory. Tests of default-environment
  APIs and local Git transports also shared the runner's environment. A few
  journey tests wrote beneath source directories or used the source checkout as
  the repository under test.
  
  Use the shared `gix-testtools` Git command builder for subprocess setup, isolated
  repository options for fixtures, and isolated child processes where the real
  environment-reading API must be exercised. Scope CWD changes, copy the fixture
  used by an object-write test, and run shell journeys through `jtt run`. Keep
  journey worktrees and example output within their disposable sandboxes and
  replace the attributes checkout test with a representative fixture repository.
  Prompt examples also run in isolated children and must build successfully; the
  old tests could ignore build failures and execute stale cached binaries.
  
  The affected Rust crate suites, internal test-tool build, and `max-pure` journey
  suite pass from a source copy without Git metadata. Signing and Git-daemon
  checks use only disposable keys, repositories, and local sockets.
- <csr-id-01e9d06173b38b2911c2ca66781bc80da3cc5414/> track semantic emptiness across continuations
  A bunch of refactoring, and more white-space and continuation related conformance with Git.
  
  <!-- agent -->
  Quote delimiters do not append bytes to Git's parsed value, so a raw non-empty
  continuation chunk may still leave the value empty. Track logical bytes and open
  quote state when deciding whether continuation indentation is significant.
- <csr-id-a441bb2419cf959068fd4db227f3a7bd79aadeb2/> don't indent a value that starts on a continuation line
  `git` discards whitespace for as long as the value it has accumulated is
  still empty, so the indentation of the line a value *starts* on is
  insignificant — whether that is the line with the `=` on it, or a later
  line reached through a `\` continuation. `parse::from_bytes::value()` only
  applied this to the first line: after a continuation it set `value_start`
  to the first byte of the next line, so the indentation became part of the
  value.
  
  Given this `.git/config`:
  
  ```ini
  [alias]
  lg = \
  log --oneline --graph
  ```
  
  `git config --get alias.lg` reports `log --oneline --graph`, while
  `File::raw_value("alias.lg")` reported `\t\tlog --oneline --graph`. The
  leading tabs are silently carried into whatever runs the alias, and the
  same happens to any continued value written in this shape, such as a
  `core.pager` set over two lines.
  
  `value()` now emits that indentation as `Event::Whitespace` for as long as
  every chunk seen so far has been empty — the very sequence that
  `Event::ValueNotDone` already documents ("A `Newline` event usually
  follows, followed by either `ValueDone`, `Whitespace`, or another
  `ValueNotDone`"). Because the events keep the bytes, `to_bstring()` still
  round-trips the file unchanged, and every consumer already ignores
  `Whitespace` when concatenating value chunks.
  
  Indentation that follows actual content is untouched, matching `git`:
  `k = abc\` + `\n\tdef` stays `abc\tdef`, and multi-line aliases that begin
  on the `=` line keep their interior whitespace.

### Changed (BREAKING)

- <csr-id-7670cefb7809ceaf2bc63b538fb4b9dd569395a2/> migrate errors to gix-error
  <!-- Byron -->
  rubberstamp
- <csr-id-4b42e0ce80ae934cae4f102f44c392581758608f/> raise MSRV to Rust 1.88
  <!-- agent -->
  The newly published `dua-core` 3.3 release used by linked-worktree removal
  requires Rust 1.88, so raise every workspace crate and the advertised badge
  together.
  
  Keep the MSRV checks buildable by selecting the latest `sysinfo` and `rusqlite`
  release lines that support Rust 1.88.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 21 commits contributed to the release over the course of 33 calendar days.
- 34 days passed between releases.
- 5 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-error v0.4.0, gix-date v0.17.0, gix-actor v0.43.0, gix-trace v0.2.0, gix-validate v0.12.0, gix-path v0.13.0, gix-utils v0.4.0, gix-quote v0.9.0, gix-command v0.11.0, gix-features v0.50.0, gix-hash v0.27.0, gix-hashtable v0.17.0, gix-fs v0.23.0, gix-tempfile v25.0.0, gix-object v0.65.0, gix-glob v0.28.0, gix-attributes v0.36.0, gix-packetline v0.23.0, gix-filter v0.35.0, gix-chunk v0.9.0, gix-commitgraph v0.40.0, gix-revwalk v0.36.0, gix-traverse v0.62.0, gix-worktree-stream v0.37.0, gix-archive v0.37.0, gix-bitmap v0.5.0, gix-lock v25.0.0, gix-index v0.56.0, gix-config-value v0.20.0, gix-pathspec v0.21.0, gix-ignore v0.23.0, gix-worktree v0.57.0, gix-imara-diff v0.3.0, gix-diff v0.68.0, gix-blame v0.18.0, gix-ref v0.68.0, gix-sec v0.15.0, gix-config v0.61.0, gix-prompt v0.18.0, gix-url v0.39.0, gix-credentials v0.41.0, gix-discover v0.56.0, gix-dir v0.30.0, gix-mailmap v0.35.0, gix-revision v0.50.0, gix-merge v0.21.0, gix-negotiate v0.36.0, gix-note v0.2.0, gix-zlib v0.2.0, gix-pack v0.75.0, gix-odb v0.85.0, gix-macros v0.2.0, gix-refspec v0.46.0, gix-shallow v0.14.0, gix-transport v0.60.0, gix-protocol v0.66.0, gix-status v0.35.0, gix-submodule v0.35.0, gix-worktree-state v0.35.0, gix v0.88.0, gix-fsck v0.26.0, gitoxide-core v0.62.0, gix-tix v0.4.0, gitoxide v0.59.0, safety bump 60 crates ([`37860b3`](https://github.com/GitoxideLabs/gitoxide/commit/37860b34db26096c8187ef55bdf4b76705142733))
  - Merge pull request #2847 from GitoxideLabs/gix-error-completion ([`6356013`](https://github.com/GitoxideLabs/gitoxide/commit/6356013bca0987c6c97ad7ba9d5347271979b51e))
  - Use borrowed error inspection throughout the workspace ([`daf73b5`](https://github.com/GitoxideLabs/gitoxide/commit/daf73b5fe5a21e3ddcc58f0882c2d880f48b7860))
  - Migrate errors to gix-error ([`7670cef`](https://github.com/GitoxideLabs/gitoxide/commit/7670cefb7809ceaf2bc63b538fb4b9dd569395a2))
  - Merge pull request #2993 from youdie006/fix-blank-space-character-classes ([`65c5dfe`](https://github.com/GitoxideLabs/gitoxide/commit/65c5dfe8895a5de3984070140579165eb373ebd8))
  - Review ([`0695cd5`](https://github.com/GitoxideLabs/gitoxide/commit/0695cd5b57363cb54c57c4144e97b2c748600ad0))
  - Merge pull request #2990 from GitoxideLabs/various-improvements ([`c609062`](https://github.com/GitoxideLabs/gitoxide/commit/c609062db5e7030e922a7554143a6bfc52ba317c))
  - Keep rust workspace tests inside disposable repositories and isolated environments ([`4e0f8ff`](https://github.com/GitoxideLabs/gitoxide/commit/4e0f8ff9b920e75d9554eb58c76e396e50502346))
  - Merge pull request #2984 from justonemorenight/fix/config-path-tilde-parity ([`92b6508`](https://github.com/GitoxideLabs/gitoxide/commit/92b65081dee8d9f744485e2bbb267f222745c29f))
  - Auto-review ([`2742f05`](https://github.com/GitoxideLabs/gitoxide/commit/2742f05e95555134318f022715acce377c600b15))
  - Review ([`181297c`](https://github.com/GitoxideLabs/gitoxide/commit/181297cfa7026fd0dd27b8147250a37911e63582))
  - Merge pull request #2964 from GitoxideLabs/error-conversion-review ([`36b6310`](https://github.com/GitoxideLabs/gitoxide/commit/36b6310a99f8544c71b16c807ad753c2531b932d))
  - Merge pull request #2949 from GitoxideLabs/error-conversion-review ([`a095334`](https://github.com/GitoxideLabs/gitoxide/commit/a0953348e4d27f59222c1782119d2539a778cd4d))
  - Raise MSRV to Rust 1.88 ([`4b42e0c`](https://github.com/GitoxideLabs/gitoxide/commit/4b42e0ce80ae934cae4f102f44c392581758608f))
  - Merge pull request #2955 from GitoxideLabs/transport-url-encoding ([`7e35849`](https://github.com/GitoxideLabs/gitoxide/commit/7e35849b36646cff9722f6906a4527d64818a374))
  - Release gix-path v0.12.6, gix-error v0.3.2, gix-command v0.10.1, gix-transport v0.59.2 ([`888677a`](https://github.com/GitoxideLabs/gitoxide/commit/888677ad2d63a2e3930a02add2de0b4b667a5581))
  - Merge pull request #2950 from jaideeppyne/fix/config-continuation-indentation ([`2f154e2`](https://github.com/GitoxideLabs/gitoxide/commit/2f154e2be33df1cf568c9c1e71fed9246e4b5ffd))
  - Refactor config parsing to advance input slices ([`26e8c68`](https://github.com/GitoxideLabs/gitoxide/commit/26e8c68ec0517c80d9513ae529ddc35fe4ee7b04))
  - Track semantic emptiness across continuations ([`01e9d06`](https://github.com/GitoxideLabs/gitoxide/commit/01e9d06173b38b2911c2ca66781bc80da3cc5414))
  - Don't indent a value that starts on a continuation line ([`a441bb2`](https://github.com/GitoxideLabs/gitoxide/commit/a441bb2419cf959068fd4db227f3a7bd79aadeb2))
  - Merge pull request #2933 from GitoxideLabs/report-august ([`b8914ff`](https://github.com/GitoxideLabs/gitoxide/commit/b8914ffda5bc8f6ea851aaf1f720140acfe96dbb))

</details>

## 0.60.0 (2026-08-22)

### Bug Fixes

- <csr-id-f3986683be2ab089608dbed3d2248a3dd33207ac/> keep standalone comments separate when replacing continued values
  <!-- agent -->
  Replacing a continued value that ended at a comment on the next physical line
  removed the continuation newline, turning the standalone comment into an inline
  comment on the replacement value.
  
  Retain the final continuation newline when an empty ValueDone event is followed
  by a comment. Cover hash and semicolon comments with LF and CRLF, along with
  quoted comment markers that remain value content. This matches git config
  parsing behavior.
- <csr-id-d1ef42904e94d254d0027fa6da3659dbf6466d21/> decode the config \b escape to the backspace byte, matching git
  normalize decoded a \b escape in a quoted config value with out.pop(),
  deleting the preceding byte, so \"x\bic{}y\" normalized to \"y\" and a
  leading \b was silently dropped.
  
  git decodes \b to the backspace character (0x08). Push 0x08 to match,
  alongside \n and \t.
- <csr-id-cf934f16420018899fa2f4d273ab0352d5b6bc92/> an implicit boolean followed by whitespace is `true`, like in Git.
  A key without `=` is an implicit boolean and reads as `true`, but only if
  nothing at all follows it on the line. A single trailing space or tab turned
  it into `false`:
  
  $ printf '[core]\n\tbare \n' > f
  $ git config --file f --bool core.bare
  true                                    # git 2.50.1 (Apple Git-155)
  
  File::boolean("core.bare")  ->  Ok(Some(false))
  File::string("core.bare")   ->  Some("")
  
  Trailing whitespace after a key is easy to produce by hand or with an editor
  that does not strip it, and the mistake reaches porcelain: with
  `[core]\n\tfileMode \n` in `.git/config`, `Repository::filesystem_options()`
  reports `executable_bit: false`, so `gix` stops honouring the executable bit
  on a repository where Git still honours it.
  
  `key_and_value_range_by_in()` decided implicit-vs-explicit by looking at
  whether the value event sits directly behind the value name. The parser emits
  a `Whitespace` event between `SectionValueName` and the synthetic empty
  `Value` when the key has trailing spaces or tabs, which pushed the value one
  slot further and made the pair look explicit. Decide on the presence of a
  `KeyValueSeparator` between name and value instead, which is what the
  distinction is actually about.
  
  Explicit values are unaffected: `bare =`, `bare = ` and `bare=""` still read
  as `false` with an empty string value, matching Git. Lines that Git accepts
  only gain the classification Git gives them; lines Git rejects as bad config
  (a key followed by a bare word or a comment, with no `=`) also become
  implicit, which is a change but not one Git constrains — see the PR
  description.
- <csr-id-32df2dba854f1f2c5060a2a8751faef5113d8440/> keep the value when a line continuation is followed by an empty line
  A value ending in a continuation backslash was parsed as the empty string
  when the continuation line turned out to be empty, discarding everything
  accumulated before the backslash. With `[core]\n\tk = abc\` as the file
  content plus the bytes below, `git config --file f core.k` prints `abc`
  in every case:
  
  | bytes after the continuation backslash | git   | gix-config |
  |----------------------------------------|-------|------------|
  | `\n\n` (empty line)                    | `abc` | `` (empty) |
  | `\n; comment`                          | `abc` | `` (empty) |
  | `\n` then EOF                          | `abc` | `` (empty) |
  | `\n\n[other]\n`                        | `abc` | `` (empty) |
  | `\r\n` then EOF                        | `abc` | `` (empty) |
  | EOF, no trailing newline               | `abc` | `abc`      |
  | `\n   \n` (blank line with spaces)     | `abc` | `abc`      |
  
  `value()` emits one `ValueNotDone` per continued chunk and terminates the
  sequence with `ValueDone`, which is what every consumer concatenates. When
  the final chunk was empty it took the empty-value shortcut and dispatched a
  bare `Event::Value` instead, and a bare `Value` reads as a complete value,
  so the preceding `ValueNotDone` chunks were dropped. That also broke the
  invariant documented on `Event::ValueNotDone`, that `ValueDone` follows it.
  
  The shortcut now dispatches `ValueDone` when a continuation was seen and
  `Value` otherwise, matching the distinction the non-empty path already
  makes. Values without a continuation are unaffected, as are continuation
  lines holding only whitespace - those never reached the shortcut, because
  the whitespace is trimmed after the branch rather than before it.
  
  Rows 1, 2 and 4 are a regression from 91c854e7b (`fix!: remove winnow and
  replace it with hand-implemented parsers everywhere`), which first shipped
  in gix-config 0.56.0. Verified by building f26762623, whose `gix-config/src`
  tree (b2fda5bc7) is identical to the one tagged gix-config-v0.55.0, so that
  measurement is of released 0.55.0 and 0.55.0 is demonstrably the last
  release with the correct behaviour. It is also the last building ancestor:
  the immediate parent b060eb24a does not build in isolation, as `gix-object`
  fails against the changed `gix-actor` API until its "adapt to changes"
  follow-up. Rows 3 and 5 were already wrong at f26762623, so those two are
  long-standing rather than regressed. Row 6 was a parse error before the
  rewrite, fixed by 51279734f.
- <csr-id-e7548bad2f7c521c72242c4e54cca6f8c3721671/> normalize expanded git-dir paths on Windows during include matching.
  <!-- agent -->
  Git matches includeIf.gitdir conditions against forward-slash paths on
  Windows. Relative git-dir contexts in gix-config were initially normalized,
  but their realpath-expanded fallback retained native backslashes and failed to
  match forward-slash conditions. Normalize that fallback as Git does and make
  the environment test use the matching form explicitly.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 19 commits contributed to the release over the course of 30 calendar days.
- 30 days passed between releases.
- 5 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Update manifests prior to release ([`ebe9095`](https://github.com/GitoxideLabs/gitoxide/commit/ebe9095f2888d3c12447ea5eed9d0afdb0fd5aeb))
  - Merge pull request #2905 from GitoxideLabs/various-improvements ([`f3bbfad`](https://github.com/GitoxideLabs/gitoxide/commit/f3bbfadd4b4f1d72c85c62eb3d7ae337c922f945))
  - Adapt to changes in `gix-testtools` ([`0cbe539`](https://github.com/GitoxideLabs/gitoxide/commit/0cbe53971687fb3b1959925aa9d8dc89deb5b474))
  - Merge pull request #2903 from GitoxideLabs/traverse-dupl-tip ([`70e98a0`](https://github.com/GitoxideLabs/gitoxide/commit/70e98a0c967a57a4f06bcd0cae66863d766124d6))
  - Keep standalone comments separate when replacing continued values ([`f398668`](https://github.com/GitoxideLabs/gitoxide/commit/f3986683be2ab089608dbed3d2248a3dd33207ac))
  - Merge pull request #2867 from GitoxideLabs/fix-url-authority-parsing ([`cc3ee80`](https://github.com/GitoxideLabs/gitoxide/commit/cc3ee8060ad7a32ee8d2eb9139854be7f7561b70))
  - Release gix-path v0.12.4, gix-command v0.9.2, gix-config-value v0.19.1, gix-url v0.37.1, gix-credentials v0.39.1, gix-transport v0.58.1 ([`ab4fcb0`](https://github.com/GitoxideLabs/gitoxide/commit/ab4fcb0364ec4d01115595198f383b1ad9c29808))
  - Merge pull request #2858 from shuvamk/fix/config-implicit-boolean-trailing-whitespace ([`77dc1ff`](https://github.com/GitoxideLabs/gitoxide/commit/77dc1ff87fc9c95fda40134e7ff4aff132c966a8))
  - Review ([`1bea62a`](https://github.com/GitoxideLabs/gitoxide/commit/1bea62aec0a10f3d7f7175f0c56d5d7d65551d9d))
  - Merge pull request #2860 from hdimer/fix/config-backspace-escape ([`484ebac`](https://github.com/GitoxideLabs/gitoxide/commit/484ebac1fc590a92131293cf26715918d74ab0d7))
  - Review ([`4a17fdd`](https://github.com/GitoxideLabs/gitoxide/commit/4a17fdd4ffac882cf5e660ffc0ef8aca84ff8563))
  - Decode the config \b escape to the backspace byte, matching git ([`d1ef429`](https://github.com/GitoxideLabs/gitoxide/commit/d1ef42904e94d254d0027fa6da3659dbf6466d21))
  - An implicit boolean followed by whitespace is `true`, like in Git. ([`cf934f1`](https://github.com/GitoxideLabs/gitoxide/commit/cf934f16420018899fa2f4d273ab0352d5b6bc92))
  - Merge pull request #2856 from shuvamk/fix/config-empty-line-continuation ([`b95db7c`](https://github.com/GitoxideLabs/gitoxide/commit/b95db7ca8f7037e0ba570e2329bdbe4dc10a24c8))
  - Review ([`afe2234`](https://github.com/GitoxideLabs/gitoxide/commit/afe2234c79095428c59bf46a416e540e1b064ab3))
  - Keep the value when a line continuation is followed by an empty line ([`32df2db`](https://github.com/GitoxideLabs/gitoxide/commit/32df2dba854f1f2c5060a2a8751faef5113d8440))
  - Merge pull request #2846 from GitoxideLabs/open-options-on-clone ([`50713b0`](https://github.com/GitoxideLabs/gitoxide/commit/50713b017a455431b504c5b2afb65949c8ad9261))
  - Normalize expanded git-dir paths on Windows during include matching. ([`e7548ba`](https://github.com/GitoxideLabs/gitoxide/commit/e7548bad2f7c521c72242c4e54cca6f8c3721671))
  - Merge pull request #2812 from GitoxideLabs/report-july ([`ae8845a`](https://github.com/GitoxideLabs/gitoxide/commit/ae8845a47c4c87e0996a119822106cf09036340b))

</details>

## 0.59.0 (2026-07-23)

### New Features

- <csr-id-d125a59a25540f5945ce235a897b8ef6709624bb/> add `parse::format` to normalize git-config whitespace.
  Adds `gix_config::parse::format::normalize(input, &Options)`, which re-emits a
  single config file with sanitized whitespace without resolving includes. Values,
  comments and section headers are preserved verbatim; only insignificant
  whitespace, the `=` separator and newlines are rewritten.
  
  `Options` controls indentation (two spaces by default; tabs or none also
  available), spacing around `=`, the newline sequence (detect/LF/CRLF), the
  trailing newline, and optional blank-line collapsing.
  
  This is the library portion; the CLI will follow separately.
- <csr-id-ec2895f89f0f76f95ed84d1bc14ccfa927bce504/> return config values with their containing sections via `File::*_with_sections()` methods.
  That way it's easier to know where a value is coming from.
  Also streamline arguments and available methods for concistency.
- <csr-id-1ce5b56af685e34ccfc564649b51d357b2e24073/> add `SectionMut::rename()` for precise single-section renames.
  This is important now that `File::rename_section*()` renames all matching
  sections.

### Bug Fixes

- <csr-id-b92d0ffe44234894b8f531c2c05406c0eaa30afa/> rename all matching sections in File::rename_section(), instead of just the last matching one.
  This is the correct behaviour and is what Git uses, even though it could break previous users in a setting
  where there are global configurations, like remote sections.

### Changed (BREAKING)

- <csr-id-0887485bbd735ba442138deb58f6a0f858d7915c/> validate config value names internally and use `AsBStrOpt` for value pushes.
  This makes using the APIs much more convenient.

### Chore (BREAKING)

- <csr-id-6aa934a3f7734902b6c3c7baaff84b51b3cf0226/> adapt to changes in `gix-config`
  Marked as breaking explicitly to as we know paramter types were
  changed to use convenience traits.

### New Features (BREAKING)

- <csr-id-0e3b35bd461ec64867068a548a85d50944abd870/> make parsed configuration files lifetime-free
  Store parsed configuration data in a self-contained backing buffer, with
  event payloads represented as compact spans into it. This removes the
  input lifetime from `File` and `Events`, making parsed configurations
  easier to return, store, move, and combine.
  
  Expose data through lightweight `EventRef`, `SectionRef`, `HeaderRef`,
  and `BodyRef` views. This retains efficient borrowed access while keeping
  ownership details out of the primary API.
  
  - Unify parsing under `Events::from_bytes()` and remove
  `from_bytes_owned()`.
  - Add `Events::iter()`, `frontmatter()`, and `sections()` for
  non-consuming traversal.
  - Return owned `BString` values from lookups, avoiding `Cow` handling.
  - Simplify optional typed lookups from `Option<Result<T, E>>` to
  `Result<Option<T>, E>`.
  - Accept common string and byte-string inputs through `AsBStr` and
  `IntoBStringOpt`.
  - Allow concise calls such as `new_section("remote", "origin")` without
  constructing `Option<Cow<...>>`.
  - Reduce mutable value and section handles to the lifetime of their
  active file borrow.
  
  Introduce explicit section ownership: `Section` is self-contained and
  can be removed, edited, and inserted into another file, while
  `SectionRef` and `SectionMut` provide borrowed access.
  
  Preserve original subsection spelling for serialization while retaining
  decoded names for lookup. Configuration equality now also compares
  section and value names case-insensitively, matching Git semantics.
  
  Add benchmarks covering section, value, subsection, and multi-value
  lookups across configurations of varying sizes.

### Bug Fixes (BREAKING)

- <csr-id-784323a088a7d98d08c17ddfc1e078b98431d2bf/> simplify gix-config section lookup acceleration
  breaking change for safety, as parameter types were changed.
  
  --- agent
  
  Replace the terminal/non-terminal enum vector with a direct boxed lookup
  record, use a Vec for section order, and centralize ordered insertion and
  removal. Empty lookup buckets are removed instead of becoming special cases.
  
  This removes 137 production lines, including 108 lines from the lookup
  utility, while adding targeted ordering and cleanup coverage.
  
  Back-to-back lookup benchmarks against the previous revision show:
  
  - section-name lookup: +0.4% at 10 and 100 sections, +4.2% at 1,000
  - subsection lookup: 5.7% to 9.1% faster
  - all-sections lookup: between 5.5% faster and 4.7% slower
  - isolated complete-value lookup: +0.8%, with no significant change
  
  Thus all lookup groups remain within the 5% parity target, with subsection
  lookup becoming consistently faster.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 22 commits contributed to the release.
- 31 days passed between releases.
- 8 commits were understood as [conventional](https://www.conventionalcommits.org).
- 1 unique issue was worked on: [#2594](https://github.com/GitoxideLabs/gitoxide/issues/2594)

### Thanks Clippy

<csr-read-only-do-not-edit/>

[Clippy](https://github.com/rust-lang/rust-clippy) helped 1 time to make code idiomatic. 

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **[#2594](https://github.com/GitoxideLabs/gitoxide/issues/2594)**
  - Add `parse::format` to normalize git-config whitespace. ([`d125a59`](https://github.com/GitoxideLabs/gitoxide/commit/d125a59a25540f5945ce235a897b8ef6709624bb))
- **Uncategorized**
  - Release gix-actor v0.41.2, gix-features v0.49.0, gix-hash v0.26.0, gix-hashtable v0.16.0, gix-object v0.63.0, gix-glob v0.27.0, gix-attributes v0.34.0, gix-packetline v0.22.0, gix-filter v0.33.0, gix-fs v0.22.0, gix-chunk v0.7.3, gix-commitgraph v0.38.0, gix-revwalk v0.34.0, gix-traverse v0.60.0, gix-worktree-stream v0.35.0, gix-archive v0.35.0, gix-bitmap v0.3.3, gix-tempfile v24.0.0, gix-lock v24.0.0, gix-index v0.54.0, gix-pathspec v0.19.0, gix-ignore v0.22.0, gix-worktree v0.55.0, gix-imara-diff v0.2.4, gix-diff v0.66.0, gix-blame v0.16.0, gix-ref v0.66.0, gix-config v0.59.0, gix-discover v0.54.0, gix-dir v0.28.0, gix-mailmap v0.33.2, gix-revision v0.48.0, gix-merge v0.19.0, gix-negotiate v0.34.0, gix-zlib v0.1.0, gix-pack v0.73.0, gix-odb v0.83.0, gix-refspec v0.44.0, gix-shallow v0.13.0, gix-transport v0.58.0, gix-protocol v0.64.0, gix-status v0.33.0, gix-submodule v0.33.0, gix-worktree-state v0.33.0, gix v0.86.0, gix-fsck v0.24.0, gitoxide-core v0.60.0, gix-tix v0.1.0, gitoxide v0.56.0, safety bump 40 crates ([`842bc44`](https://github.com/GitoxideLabs/gitoxide/commit/842bc447e3aeacf5d9d36f7f8a01068eda4b7999))
  - Update changelogs prior to release ([`cb6ec7d`](https://github.com/GitoxideLabs/gitoxide/commit/cb6ec7dce283943d811b1600b577f586d7a13e1f))
  - Release gix-trace v0.1.21, gix-validate v0.11.3, gix-path v0.12.3, gix-utils v0.3.5, gix-config-value v0.19.0, gix-prompt v0.16.0, gix-sec v0.14.2, gix-url v0.37.0, gix-credentials v0.39.0, safety bump 18 crates ([`f0ec710`](https://github.com/GitoxideLabs/gitoxide/commit/f0ec71076aa1cef3181b77946ee556a89c651b8e))
  - Merge pull request #2636 from ameyypawar/gix-config-formatter ([`cfd3899`](https://github.com/GitoxideLabs/gitoxide/commit/cfd389911b33a80576519a228e60d51a789df857))
  - Review ([`1825e85`](https://github.com/GitoxideLabs/gitoxide/commit/1825e858f5145f536dc7b78f756e65857ae96f2d))
  - Merge pull request #2725 from GitoxideLabs/gix-config-improvements ([`5982dfe`](https://github.com/GitoxideLabs/gitoxide/commit/5982dfe4fdc1f0375fea540b308f9a248e0c7218))
  - Adapt to changes in `gix-config` ([`6aa934a`](https://github.com/GitoxideLabs/gitoxide/commit/6aa934a3f7734902b6c3c7baaff84b51b3cf0226))
  - Return config values with their containing sections via `File::*_with_sections()` methods. ([`ec2895f`](https://github.com/GitoxideLabs/gitoxide/commit/ec2895f89f0f76f95ed84d1bc14ccfa927bce504))
  - Validate config value names internally and use `AsBStrOpt` for value pushes. ([`0887485`](https://github.com/GitoxideLabs/gitoxide/commit/0887485bbd735ba442138deb58f6a0f858d7915c))
  - Add `SectionMut::rename()` for precise single-section renames. ([`1ce5b56`](https://github.com/GitoxideLabs/gitoxide/commit/1ce5b56af685e34ccfc564649b51d357b2e24073))
  - Rename all matching sections in File::rename_section(), instead of just the last matching one. ([`b92d0ff`](https://github.com/GitoxideLabs/gitoxide/commit/b92d0ffe44234894b8f531c2c05406c0eaa30afa))
  - Simplify gix-config section lookup acceleration ([`784323a`](https://github.com/GitoxideLabs/gitoxide/commit/784323a088a7d98d08c17ddfc1e078b98431d2bf))
  - Merge pull request #2722 from GitoxideLabs/reasons ([`c16b5a1`](https://github.com/GitoxideLabs/gitoxide/commit/c16b5a1892704b7c72a253bdd74a6848dd61032a))
  - Replace lint allowances with expectations ([`43ff87a`](https://github.com/GitoxideLabs/gitoxide/commit/43ff87a73897b70313e3a58e7de82231be5b59ad))
  - Merge pull request #2667 from GitoxideLabs/lifetime-free-config-parser ([`55b5158`](https://github.com/GitoxideLabs/gitoxide/commit/55b51580c2b018f9f35b4b865fe86a28a5c0ff84))
  - Make parsed configuration files lifetime-free ([`0e3b35b`](https://github.com/GitoxideLabs/gitoxide/commit/0e3b35bd461ec64867068a548a85d50944abd870))
  - Merge pull request #2714 from GitoxideLabs/fix-credentials-parsing ([`cf3053a`](https://github.com/GitoxideLabs/gitoxide/commit/cf3053a3c18e2de788cdaa9f41b5bd343bdc0091))
  - Release gix-path v0.12.2, gix-error v0.2.5, gix-utils v0.3.4, gix-date v0.15.6, gix-url v0.36.2, gix-credentials v0.38.2 ([`27aec47`](https://github.com/GitoxideLabs/gitoxide/commit/27aec474c113cc885d44631b329454dc1ad0fed2))
  - Merge pull request #2702 from ameyypawar/fix/2694-exn-source-chain ([`e9c973d`](https://github.com/GitoxideLabs/gitoxide/commit/e9c973d9476bef293bec89cd683cb60b02a85e52))
  - Thanks clippy ([`d533f0c`](https://github.com/GitoxideLabs/gitoxide/commit/d533f0c7a6a6b20cbcfe5a755d472b921e38b4a1))
  - Merge pull request #2646 from GitoxideLabs/report ([`1b1541e`](https://github.com/GitoxideLabs/gitoxide/commit/1b1541ed7a457afd48385c1ee39113949a9f5263))

</details>

## 0.58.0 (2026-06-22)

### Commit Statistics

<csr-read-only-do-not-edit/>

- 2 commits contributed to the release over the course of 27 calendar days.
- 27 days passed between releases.
- 0 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-date v0.15.5, gix-hashtable v0.15.2, gix-object v0.62.0, gix-attributes v0.33.2, gix-filter v0.32.0, gix-revwalk v0.33.0, gix-traverse v0.59.0, gix-worktree-stream v0.34.0, gix-archive v0.34.0, gix-tempfile v23.0.2, gix-index v0.53.0, gix-worktree v0.54.0, gix-imara-diff v0.2.3, gix-diff v0.65.0, gix-blame v0.15.0, gix-ref v0.65.0, gix-config v0.58.0, gix-discover v0.53.0, gix-dir v0.27.0, gix-revision v0.47.0, gix-merge v0.18.0, gix-negotiate v0.33.0, gix-pack v0.72.0, gix-odb v0.82.0, gix-refspec v0.43.0, gix-transport v0.57.2, gix-protocol v0.63.0, gix-status v0.32.0, gix-submodule v0.32.0, gix-worktree-state v0.32.0, gix v0.85.0, gix-fsck v0.23.0, gitoxide-core v0.59.0, gitoxide v0.55.0, safety bump 28 crates ([`6428edc`](https://github.com/GitoxideLabs/gitoxide/commit/6428edc82fc8a16d5ef34ca2d49aa6fdff3645fe))
  - Merge pull request #2618 from GitoxideLabs/report ([`f7d4f33`](https://github.com/GitoxideLabs/gitoxide/commit/f7d4f33b58503996ae90497b69ce4c3a757982ac))

</details>

## 0.57.0 (2026-05-26)

### Commit Statistics

<csr-read-only-do-not-edit/>

- 13 commits contributed to the release over the course of 28 calendar days.
- 28 days passed between releases.
- 0 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-error v0.2.4, gix-date v0.15.4, gix-actor v0.41.1, gix-trace v0.1.20, gix-validate v0.11.2, gix-path v0.12.1, gix-utils v0.3.3, gix-features v0.48.1, gix-hash v0.25.1, gix-hashtable v0.15.1, gix-object v0.61.0, gix-glob v0.26.1, gix-quote v0.7.2, gix-attributes v0.33.1, gix-command v0.9.1, gix-packetline v0.21.4, gix-filter v0.31.0, gix-fs v0.21.2, gix-chunk v0.7.2, gix-commitgraph v0.37.1, gix-revwalk v0.32.0, gix-traverse v0.58.0, gix-worktree-stream v0.33.0, gix-archive v0.33.0, gix-bitmap v0.3.2, gix-tempfile v23.0.1, gix-lock v23.0.1, gix-index v0.52.0, gix-config-value v0.18.1, gix-pathspec v0.18.1, gix-ignore v0.21.1, gix-worktree v0.53.0, gix-imara-diff v0.2.2, gix-diff v0.64.0, gix-blame v0.14.0, gix-ref v0.64.0, gix-sec v0.14.1, gix-config v0.57.0, gix-prompt v0.15.1, gix-url v0.36.1, gix-credentials v0.38.1, gix-discover v0.52.0, gix-dir v0.26.0, gix-mailmap v0.33.1, gix-revision v0.46.0, gix-merge v0.17.0, gix-negotiate v0.32.0, gix-pack v0.71.0, gix-odb v0.81.0, gix-refspec v0.42.0, gix-shallow v0.12.1, gix-transport v0.57.1, gix-protocol v0.62.0, gix-status v0.31.0, gix-submodule v0.31.0, gix-worktree-state v0.31.0, gix v0.84.0, gix-fsck v0.22.0, gitoxide-core v0.58.0, gitoxide v0.54.0, safety bump 27 crates ([`10c58bb`](https://github.com/GitoxideLabs/gitoxide/commit/10c58bb56597d9335611da121aac21f9b09b6e5b))
  - Merge pull request #2590 from GitoxideLabs/independent-testtools ([`575113d`](https://github.com/GitoxideLabs/gitoxide/commit/575113dfb10b3ba12eb57f57a81b241e773968bd))
  - Move single-file directories in tests to simple module files. ([`1bc4ce3`](https://github.com/GitoxideLabs/gitoxide/commit/1bc4ce34214455968d00a3c94da2d7582a664a41))
  - Adapt to changes in `gix-testtools` ([`ce9e6bd`](https://github.com/GitoxideLabs/gitoxide/commit/ce9e6bded2cb47cc9b995f8882d98c09ba5c2c8b))
  - Merge pull request #2573 from cruessler/run-gix-traverse-tests-with-sha-256 ([`278d7ec`](https://github.com/GitoxideLabs/gitoxide/commit/278d7ec395124b3ce00db6f3e029265bfec8ccd1))
  - Cleanup `sha1` feature in `gix` to just set what's needed. ([`16a6fc4`](https://github.com/GitoxideLabs/gitoxide/commit/16a6fc44cf331464ee42c78a9c9ccb07aaf05aa1))
  - Merge pull request #2575 from SarthakB11/fix/issue-2316 ([`4743361`](https://github.com/GitoxideLabs/gitoxide/commit/4743361e69238245b77f5687620b20652e62a23c))
  - Review ([`1980190`](https://github.com/GitoxideLabs/gitoxide/commit/19801900fdce7b7db3ab4da9866c44d7fea5598e))
  - Document why each fixture archive is .gitignored ([`e3d5a04`](https://github.com/GitoxideLabs/gitoxide/commit/e3d5a0474574dbb546a61eefc91a03c2df72df74))
  - Merge pull request #2568 from GitoxideLabs/dependabot/cargo/cargo-56d6b174d8 ([`ab2fee1`](https://github.com/GitoxideLabs/gitoxide/commit/ab2fee14651202fcb7b3d8178932090c73492014))
  - Update crates to Rust 2024 edition ([`2cb17b2`](https://github.com/GitoxideLabs/gitoxide/commit/2cb17b2e7f6009693a55af907614f705a29d8c29))
  - Raise MSRV for hash dependency updates ([`3675a8d`](https://github.com/GitoxideLabs/gitoxide/commit/3675a8d61b17845a783bc27912a3f52ac273a4af))
  - Merge pull request #2546 from GitoxideLabs/fix-2545 ([`adb8328`](https://github.com/GitoxideLabs/gitoxide/commit/adb8328952478c443ead5f5a8c6851928b377b37))

</details>

## 0.56.0 (2026-04-28)

### Bug Fixes

- <csr-id-51279734f848600ccd76b8256e77bf06f429dd60/> Allow more pathological cases during parsing just like Git
  This improves Git conformity, which is also pretty lenient.

### Bug Fixes (BREAKING)

- <csr-id-d4439cd5b5aa82c126198aa57de6a9ebbc15d371/> Limit Commit and Tag parsing to a given `gix_hash::Kind`
  Doing so adds conformity with Git, but also simplifies the parser
  which now only parse hex-hashes of a single valid length.
- <csr-id-91c854e7b9f41738d0fde825cd474b8c00c1a49b/> remove `winnow` and replace it with hand-implemented parsers everywhere.
  This will allow for simplified maintenance and editing (both human and machine)
  down the road, and enable additional performance optimisations.
  
  Parser compbinators to me ultimately were a failed experiment as I couldn't maintain
  them anyway, with it being too difficult for me to grasp and express everything
  in its very own kind of language, with a lot of different things to consider.
  
  Note that this also removes detailed errors from all parsers that previously
  used `winnow`, with the option to re-add those if there is demand.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 5 commits contributed to the release over the course of 2 calendar days.
- 4 days passed between releases.
- 3 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-error v0.2.3, gix-date v0.15.3, gix-actor v0.41.0, gix-path v0.12.0, gix-features v0.48.0, gix-hash v0.25.0, gix-hashtable v0.15.0, gix-object v0.60.0, gix-glob v0.26.0, gix-attributes v0.33.0, gix-command v0.9.0, gix-filter v0.30.0, gix-fs v0.21.0, gix-commitgraph v0.37.0, gix-revwalk v0.31.0, gix-traverse v0.57.0, gix-worktree-stream v0.32.0, gix-archive v0.32.0, gix-tempfile v23.0.0, gix-lock v23.0.0, gix-index v0.51.0, gix-config-value v0.18.0, gix-pathspec v0.18.0, gix-ignore v0.21.0, gix-worktree v0.52.0, gix-imara-diff v0.2.1, gix-diff v0.63.0, gix-blame v0.13.0, gix-ref v0.63.0, gix-sec v0.14.0, gix-config v0.56.0, gix-prompt v0.15.0, gix-url v0.36.0, gix-credentials v0.38.0, gix-discover v0.51.0, gix-dir v0.25.0, gix-mailmap v0.33.0, gix-revision v0.45.0, gix-merge v0.16.0, gix-negotiate v0.31.0, gix-pack v0.70.0, gix-odb v0.80.0, gix-refspec v0.41.0, gix-shallow v0.12.0, gix-transport v0.57.0, gix-protocol v0.61.0, gix-status v0.30.0, gix-submodule v0.30.0, gix-worktree-state v0.30.0, gix v0.83.0, gix-fsck v0.21.0, gitoxide-core v0.57.0, gitoxide v0.53.0, safety bump 48 crates ([`53f880c`](https://github.com/GitoxideLabs/gitoxide/commit/53f880c7604232c367870088176e42efd8a5b783))
  - Limit Commit and Tag parsing to a given `gix_hash::Kind` ([`d4439cd`](https://github.com/GitoxideLabs/gitoxide/commit/d4439cd5b5aa82c126198aa57de6a9ebbc15d371))
  - Allow more pathological cases during parsing just like Git ([`5127973`](https://github.com/GitoxideLabs/gitoxide/commit/51279734f848600ccd76b8256e77bf06f429dd60))
  - Remove `winnow` and replace it with hand-implemented parsers everywhere. ([`91c854e`](https://github.com/GitoxideLabs/gitoxide/commit/91c854e7b9f41738d0fde825cd474b8c00c1a49b))
  - Merge pull request #2540 from GitoxideLabs/reporting ([`4d5ba23`](https://github.com/GitoxideLabs/gitoxide/commit/4d5ba231685e8ff36195603c57193aa1cd21fa8e))

</details>

## 0.55.0 (2026-04-24)

### Documentation

- <csr-id-b1102c24055bbf15987a6a8c2e66338aa8a56438/> add crate-root doctests

### Bug Fixes (BREAKING)

- <csr-id-672d7cd853fcb25223d750261aac4e4f0f8e528c/> accept owned `AsKey` inputs in raw setters
  `set_raw_value()` and `set_raw_value_filter()` no longer require`
  config's `'event` lifetime internally.
  
  This makes the setter APIs consistent with the read-only raw accessors
  and allows short-lived key inputs, such as String-backed values, to be
  used without forcing an extra borrow at the call site.
  
  Add a regression test covering short-lived keys passed to
  set_raw_value()
- <csr-id-cf6c4035e40ca8790a010f4e268ffe51004eeecb/> allow `&str` to be parsed as key properly
  Previously there were lifetime issue because the key
  needed the same lifetime as the underlying parsed file,
  which was hard to accomplish even with `&'static str'`
  as it really needed "&'static &'static str".
  
  However, this also means that owned keys can't be passed
  anymore.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 16 commits contributed to the release over the course of 32 calendar days.
- 33 days passed between releases.
- 3 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Update changelogs prior to release ([`f9fbcba`](https://github.com/GitoxideLabs/gitoxide/commit/f9fbcba28278f3fb2ad7969c2d00ac6765165724))
  - Run more fuzz artifacts as part of the test-suite ([`a1ad31b`](https://github.com/GitoxideLabs/gitoxide/commit/a1ad31bd5767a0528c7fd023de3b75ee1a3f9bf5))
  - Merge pull request #2530 from GitoxideLabs/advisories ([`63b8419`](https://github.com/GitoxideLabs/gitoxide/commit/63b841907ce30b36bb50da5aae3a9e1a06eadf64))
  - Add corpus-builder scripts when corpus files are available; auto-run artifacts in test suite ([`e64e3b8`](https://github.com/GitoxideLabs/gitoxide/commit/e64e3b8c3454e1c2da3e349e413397775088387e))
  - Add fuzz tests for 10 more crates, and related fixes ([`0396152`](https://github.com/GitoxideLabs/gitoxide/commit/03961523d0208a12b7b480b14d57793049600283))
  - Merge pull request #2518 from GitoxideLabs/improvements ([`444a92b`](https://github.com/GitoxideLabs/gitoxide/commit/444a92b0fa1df406cf2f36f8dbe82c2859e04e0b))
  - Make `package.include` patterns more specific so they don't match ignored files ([`c2c917f`](https://github.com/GitoxideLabs/gitoxide/commit/c2c917fce56c40a9af0d06bd603b7d1d2e51474f))
  - Merge pull request #2499 from GitoxideLabs/dependabot/cargo/cargo-17cc682121 ([`44020e0`](https://github.com/GitoxideLabs/gitoxide/commit/44020e01d2f037d94a3625fbc323d203718dcc66))
  - Bump the cargo group with 26 updates ([`9d04035`](https://github.com/GitoxideLabs/gitoxide/commit/9d040352ca432b23e666eb0163267170d0926401))
  - Merge pull request #2494 from GitoxideLabs/improvements ([`50fb46f`](https://github.com/GitoxideLabs/gitoxide/commit/50fb46f17acba7d75d4ed6795b7b9cef484e34c6))
  - Accept owned `AsKey` inputs in raw setters ([`672d7cd`](https://github.com/GitoxideLabs/gitoxide/commit/672d7cd853fcb25223d750261aac4e4f0f8e528c))
  - Merge pull request #2493 from GitoxideLabs/improvements ([`af1ad55`](https://github.com/GitoxideLabs/gitoxide/commit/af1ad55a12a949bdcb77688757690020b23188c9))
  - Allow `&str` to be parsed as key properly ([`cf6c403`](https://github.com/GitoxideLabs/gitoxide/commit/cf6c4035e40ca8790a010f4e268ffe51004eeecb))
  - Merge pull request #2487 from GitoxideLabs/top-level-examples ([`29c275e`](https://github.com/GitoxideLabs/gitoxide/commit/29c275e934e145120cf6f4412a568e629ada80ce))
  - Add crate-root doctests ([`b1102c2`](https://github.com/GitoxideLabs/gitoxide/commit/b1102c24055bbf15987a6a8c2e66338aa8a56438))
  - Merge pull request #2480 from GitoxideLabs/report ([`98bae84`](https://github.com/GitoxideLabs/gitoxide/commit/98bae84fe534879899489c6f2c5e8cfcc863116d))

</details>

## 0.54.0 (2026-03-22)

### New Features

- <csr-id-383291689c659a2cc0bee7687f5a9b9f7a3659a4/> add `sha1` and `sha256` features to `gix`.
  This way one can control which hashes are compiled in exactly,
  while having reasonable defaults automatically.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 9 commits contributed to the release.
- 28 days passed between releases.
- 1 commit was understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-error v0.2.1, gix-date v0.15.1, gix-path v0.11.2, gix-features v0.46.2, gix-hash v0.23.0, gix-hashtable v0.13.0, gix-object v0.58.0, gix-packetline v0.21.2, gix-filter v0.28.0, gix-fs v0.19.2, gix-commitgraph v0.35.0, gix-revwalk v0.29.0, gix-traverse v0.55.0, gix-worktree-stream v0.30.0, gix-archive v0.30.0, gix-tempfile v21.0.2, gix-lock v21.0.2, gix-index v0.49.0, gix-pathspec v0.16.1, gix-ignore v0.19.1, gix-worktree v0.50.0, gix-diff v0.61.0, gix-blame v0.11.0, gix-ref v0.61.0, gix-sec v0.13.2, gix-config v0.54.0, gix-prompt v0.14.1, gix-credentials v0.37.1, gix-discover v0.49.0, gix-dir v0.23.0, gix-revision v0.43.0, gix-merge v0.14.0, gix-negotiate v0.29.0, gix-pack v0.68.0, gix-odb v0.78.0, gix-refspec v0.39.0, gix-shallow v0.10.0, gix-transport v0.55.1, gix-protocol v0.59.0, gix-status v0.28.0, gix-submodule v0.28.0, gix-worktree-state v0.28.0, gix v0.81.0, gix-fsck v0.19.0, gitoxide-core v0.55.0, gitoxide v0.52.0, safety bump 31 crates ([`c389a2c`](https://github.com/GitoxideLabs/gitoxide/commit/c389a2ccb32b36c1178a1352a2bb3229aef3b016))
  - Merge pull request #2454 from GitoxideLabs/dependabot/cargo/cargo-da044b9bb0 ([`6183fd0`](https://github.com/GitoxideLabs/gitoxide/commit/6183fd092d7acd43763fe15be400ce81e7172775))
  - Bump the cargo group with 68 updates ([`6bdb331`](https://github.com/GitoxideLabs/gitoxide/commit/6bdb33145e8aa81ba0dae5caafc675c591569715))
  - Merge pull request #2441 from cruessler/remove-sha-1-from-default-features ([`e8bf096`](https://github.com/GitoxideLabs/gitoxide/commit/e8bf096c07205a41089a697a9726f075d3515643))
  - Add `sha1` and `sha256` features to `gix`. ([`3832916`](https://github.com/GitoxideLabs/gitoxide/commit/383291689c659a2cc0bee7687f5a9b9f7a3659a4))
  - Adapt to sha1 not being default feature of `gix-hash` ([`e71c703`](https://github.com/GitoxideLabs/gitoxide/commit/e71c703f0b8ca209f8aa912cbaf5aa26551496ef))
  - Merge pull request #2445 from GitoxideLabs/improvements ([`6a7287c`](https://github.com/GitoxideLabs/gitoxide/commit/6a7287c9247120167e49154463f7e86c25100649))
  - Add `cargo machete` CI job including exclusions ([`abd0724`](https://github.com/GitoxideLabs/gitoxide/commit/abd072444ff076557aa7e4c5b76ad7c47d488a4a))
  - Merge pull request #2442 from GitoxideLabs/report ([`f7277f3`](https://github.com/GitoxideLabs/gitoxide/commit/f7277f3c9e3e5130edb714ff5bd3db06b7f589b3))

</details>

## 0.53.0 (2026-02-22)

### Commit Statistics

<csr-read-only-do-not-edit/>

- 6 commits contributed to the release over the course of 31 calendar days.
- 31 days passed between releases.
- 0 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-error v0.2.0, gix-date v0.15.0, gix-actor v0.40.0, gix-object v0.57.0, gix-quote v0.7.0, gix-attributes v0.31.0, gix-command v0.8.0, gix-filter v0.27.0, gix-chunk v0.7.0, gix-commitgraph v0.34.0, gix-revwalk v0.28.0, gix-traverse v0.54.0, gix-worktree-stream v0.29.0, gix-archive v0.29.0, gix-bitmap v0.3.0, gix-index v0.48.0, gix-pathspec v0.16.0, gix-worktree v0.49.0, gix-diff v0.60.0, gix-blame v0.10.0, gix-ref v0.60.0, gix-config v0.53.0, gix-prompt v0.14.0, gix-url v0.35.2, gix-credentials v0.37.0, gix-discover v0.48.0, gix-dir v0.22.0, gix-mailmap v0.32.0, gix-revision v0.42.0, gix-merge v0.13.0, gix-negotiate v0.28.0, gix-pack v0.67.0, gix-odb v0.77.0, gix-refspec v0.38.0, gix-shallow v0.9.0, gix-transport v0.55.0, gix-protocol v0.58.0, gix-status v0.27.0, gix-submodule v0.27.0, gix-worktree-state v0.27.0, gix v0.80.0, gix-fsck v0.18.0, gitoxide-core v0.54.0, gitoxide v0.51.0, safety bump 42 crates ([`ecf90fc`](https://github.com/GitoxideLabs/gitoxide/commit/ecf90fccb9d43bff320c17f46fdc3f5832533a52))
  - Merge branch 'release' ([`9327b73`](https://github.com/GitoxideLabs/gitoxide/commit/9327b73785227f1322a327cb48fbb0800e1286ae))
  - Release gix-error v0.1.0, gix-date v0.14.0, gix-actor v0.39.0, gix-trace v0.1.18, gix-path v0.11.1, gix-features v0.46.1, gix-hash v0.22.1, gix-object v0.56.0, gix-quote v0.6.2, gix-attributes v0.30.1, gix-command v0.7.1, gix-packetline v0.21.1, gix-filter v0.26.0, gix-fs v0.19.1, gix-chunk v0.6.0, gix-commitgraph v0.33.0, gix-revwalk v0.27.0, gix-traverse v0.53.0, gix-worktree-stream v0.28.0, gix-archive v0.28.0, gix-bitmap v0.2.16, gix-tempfile v21.0.1, gix-lock v21.0.1, gix-index v0.47.0, gix-config-value v0.17.1, gix-pathspec v0.15.1, gix-worktree v0.48.0, gix-diff v0.59.0, gix-blame v0.9.0, gix-ref v0.59.0, gix-sec v0.13.1, gix-config v0.52.0, gix-prompt v0.13.1, gix-url v0.35.1, gix-credentials v0.36.0, gix-discover v0.47.0, gix-dir v0.21.0, gix-mailmap v0.31.0, gix-revision v0.41.0, gix-merge v0.12.0, gix-negotiate v0.27.0, gix-pack v0.66.0, gix-odb v0.76.0, gix-refspec v0.37.0, gix-shallow v0.8.1, gix-transport v0.54.0, gix-protocol v0.57.0, gix-status v0.26.0, gix-submodule v0.26.0, gix-worktree-state v0.26.0, gix v0.79.0, safety bump 35 crates ([`d66ac10`](https://github.com/GitoxideLabs/gitoxide/commit/d66ac1057a5b7bfb608d4e6be585c69fb692bfee))
  - Merge pull request #2407 from GitoxideLabs/dependabot/cargo/cargo-fb4135702f ([`8bceefb`](https://github.com/GitoxideLabs/gitoxide/commit/8bceefbfc5f897517bfdd24744695a82cfa0d5be))
  - Bump the cargo group with 59 updates ([`7ce3c55`](https://github.com/GitoxideLabs/gitoxide/commit/7ce3c5587aec1ca813039c047783b9cb2a106826))
  - Merge pull request #2393 from GitoxideLabs/report ([`f7d0975`](https://github.com/GitoxideLabs/gitoxide/commit/f7d09758d245aaa89409e39bb6ba1ed6b7118ea5))

</details>

## 0.52.0 (2026-02-10)

## 0.51.0 (2026-01-22)

### Commit Statistics

<csr-read-only-do-not-edit/>

- 6 commits contributed to the release over the course of 21 calendar days.
- 22 days passed between releases.
- 0 commits were understood as [conventional](https://www.conventionalcommits.org).
- 1 unique issue was worked on: [#2363](https://github.com/GitoxideLabs/gitoxide/issues/2363)

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **[#2363](https://github.com/GitoxideLabs/gitoxide/issues/2363)**
  - Regenerate all changelogs with a more recent CSR version ([`cbbdef5`](https://github.com/GitoxideLabs/gitoxide/commit/cbbdef5095b894a944a526fb57dfebeb0f3ab5eb))
- **Uncategorized**
  - Release gix-error v0.0.0, gix-date v0.13.0, gix-actor v0.38.0, gix-validate v0.11.0, gix-path v0.11.0, gix-features v0.46.0, gix-hash v0.22.0, gix-hashtable v0.12.0, gix-object v0.55.0, gix-glob v0.24.0, gix-attributes v0.30.0, gix-command v0.7.0, gix-packetline v0.21.0, gix-filter v0.25.0, gix-fs v0.19.0, gix-chunk v0.5.0, gix-commitgraph v0.32.0, gix-revwalk v0.26.0, gix-traverse v0.52.0, gix-worktree-stream v0.27.0, gix-archive v0.27.0, gix-tempfile v21.0.0, gix-lock v21.0.0, gix-index v0.46.0, gix-config-value v0.17.0, gix-pathspec v0.15.0, gix-ignore v0.19.0, gix-worktree v0.47.0, gix-diff v0.58.0, gix-blame v0.8.0, gix-ref v0.58.0, gix-sec v0.13.0, gix-config v0.51.0, gix-prompt v0.13.0, gix-url v0.35.0, gix-credentials v0.35.0, gix-discover v0.46.0, gix-dir v0.20.0, gix-mailmap v0.30.0, gix-revision v0.40.0, gix-merge v0.11.0, gix-negotiate v0.26.0, gix-pack v0.65.0, gix-odb v0.75.0, gix-refspec v0.36.0, gix-shallow v0.8.0, gix-transport v0.53.0, gix-protocol v0.56.0, gix-status v0.25.0, gix-submodule v0.25.0, gix-worktree-state v0.25.0, gix v0.78.0, gix-fsck v0.17.0, gitoxide-core v0.53.0, gitoxide v0.50.0, safety bump 50 crates ([`562e684`](https://github.com/GitoxideLabs/gitoxide/commit/562e684319fa649db6a96c0a22d64bbe3c11e9e6))
  - Merge pull request #2364 from GitoxideLabs/changelogs ([`0a333e5`](https://github.com/GitoxideLabs/gitoxide/commit/0a333e5941a0a58727c694fcf7dc48f95d7481db))
  - Merge pull request #2346 from GitoxideLabs/release ([`c663b3f`](https://github.com/GitoxideLabs/gitoxide/commit/c663b3f05791db86d2e0a683e26e149f620bf2e4))
  - Release gix-trace v0.1.17, gix-features v0.45.2, gix-command v0.6.5, gix-hash v0.21.2, gix-date v0.12.1, gix-actor v0.37.1, gix-object v0.54.1, gix-filter v0.24.1, gix-fs v0.18.2, gix-tempfile v20.0.1, gix-lock v20.0.1, gix-traverse v0.51.1, gix-index v0.45.1, gix-diff v0.57.1, gix-pack v0.64.1 ([`7be8f90`](https://github.com/GitoxideLabs/gitoxide/commit/7be8f9068ab875ca4123300ba08df9d32fd63941))
  - Merge pull request #2322 from GitoxideLabs/report ([`211b4fb`](https://github.com/GitoxideLabs/gitoxide/commit/211b4fb5a31792eda91191789f3656c217960986))

</details>

## 0.50.0 (2025-12-31)

### Commit Statistics

<csr-read-only-do-not-edit/>

- 2 commits contributed to the release over the course of 9 calendar days.
- 9 days passed between releases.
- 0 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-date v0.12.0, gix-actor v0.37.0, gix-features v0.45.1, gix-hash v0.21.1, gix-object v0.54.0, gix-filter v0.24.0, gix-fs v0.18.1, gix-revwalk v0.25.0, gix-traverse v0.51.0, gix-worktree-stream v0.26.0, gix-archive v0.26.0, gix-index v0.45.0, gix-worktree v0.46.0, gix-diff v0.57.0, gix-blame v0.7.0, gix-ref v0.57.0, gix-config v0.50.0, gix-credentials v0.34.0, gix-discover v0.45.0, gix-dir v0.19.0, gix-mailmap v0.29.0, gix-revision v0.39.0, gix-merge v0.10.0, gix-negotiate v0.25.0, gix-pack v0.64.0, gix-odb v0.74.0, gix-refspec v0.35.0, gix-transport v0.52.0, gix-protocol v0.55.0, gix-status v0.24.0, gix-submodule v0.24.0, gix-worktree-state v0.24.0, gix v0.77.0, gix-fsck v0.16.0, gitoxide-core v0.52.0, gitoxide v0.49.0, safety bump 32 crates ([`115e208`](https://github.com/GitoxideLabs/gitoxide/commit/115e208b7bc7a96024e64ea872f2731b5125a6e0))
  - Merge pull request #2299 from GitoxideLabs/report ([`d6c5b9d`](https://github.com/GitoxideLabs/gitoxide/commit/d6c5b9d7843c24663ffcf20bd756ea3eb747ca0a))

</details>

## 0.49.0 (2025-12-22)

### Commit Statistics

<csr-read-only-do-not-edit/>

- 5 commits contributed to the release.
- 30 days passed between releases.
- 0 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-date v0.11.1, gix-actor v0.36.1, gix-trace v0.1.16, gix-features v0.45.0, gix-hash v0.21.0, gix-hashtable v0.11.0, gix-object v0.53.0, gix-glob v0.23.0, gix-attributes v0.29.0, gix-filter v0.23.0, gix-fs v0.18.0, gix-commitgraph v0.31.0, gix-revwalk v0.24.0, gix-traverse v0.50.0, gix-worktree-stream v0.25.0, gix-archive v0.25.0, gix-tempfile v20.0.0, gix-lock v20.0.0, gix-index v0.44.0, gix-config-value v0.16.0, gix-pathspec v0.14.0, gix-ignore v0.18.0, gix-worktree v0.45.0, gix-diff v0.56.0, gix-blame v0.6.0, gix-ref v0.56.0, gix-config v0.49.0, gix-prompt v0.12.0, gix-url v0.34.0, gix-credentials v0.33.0, gix-discover v0.44.0, gix-dir v0.18.0, gix-mailmap v0.28.1, gix-revision v0.38.0, gix-merge v0.9.0, gix-negotiate v0.24.0, gix-pack v0.63.0, gix-odb v0.73.0, gix-refspec v0.34.0, gix-shallow v0.7.0, gix-transport v0.51.0, gix-protocol v0.54.0, gix-status v0.23.0, gix-submodule v0.23.0, gix-worktree-state v0.23.0, gix v0.76.0, gix-fsck v0.15.0, gitoxide-core v0.51.0, gitoxide v0.48.0, safety bump 43 crates ([`21fecdf`](https://github.com/GitoxideLabs/gitoxide/commit/21fecdf928336ac5fa3dd1402f92e8200d8aff62))
  - Merge pull request #2277 from GitoxideLabs/dependabot/cargo/cargo-83105039d9 ([`f8435ea`](https://github.com/GitoxideLabs/gitoxide/commit/f8435ea4d12ea453ec750ce003ee70a040836feb))
  - Bump the cargo group with 7 updates ([`6bf895c`](https://github.com/GitoxideLabs/gitoxide/commit/6bf895c586bb557763c2335a48e56521b163a513))
  - Merge pull request #2275 from GitoxideLabs/dependabot/cargo/cargo-92eaa62a2e ([`93dd630`](https://github.com/GitoxideLabs/gitoxide/commit/93dd630ca6a2a4622ca74d7eaff42ece2750b6c5))
  - Bump the cargo group across 1 directory with 14 updates ([`703644c`](https://github.com/GitoxideLabs/gitoxide/commit/703644c8821aae161592d19495d3b3162133324f))

</details>

## 0.48.0 (2025-11-22)

### Documentation

- <csr-id-6f469a6fea59c88e6c69a5f94b0bc8a5977cb75b/> Remove `doc_auto_cfg` feature to fix docs.rs documentation.
  It is part of `doc_cfg` feature since https://github.com/rust-lang/rust/pull/138907
  
  This fixes the docs.rs build

### Commit Statistics

<csr-read-only-do-not-edit/>

- 5 commits contributed to the release.
- 31 days passed between releases.
- 1 commit was understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-date v0.11.0, gix-actor v0.36.0, gix-path v0.10.22, gix-object v0.52.0, gix-packetline v0.20.0, gix-filter v0.22.0, gix-revwalk v0.23.0, gix-traverse v0.49.0, gix-worktree-stream v0.24.0, gix-archive v0.24.0, gix-index v0.43.0, gix-worktree v0.44.0, gix-diff v0.55.0, gix-blame v0.5.0, gix-ref v0.55.0, gix-config v0.48.0, gix-url v0.33.2, gix-credentials v0.32.0, gix-discover v0.43.0, gix-dir v0.17.0, gix-mailmap v0.28.0, gix-revision v0.37.0, gix-merge v0.8.0, gix-negotiate v0.23.0, gix-pack v0.62.0, gix-odb v0.72.0, gix-refspec v0.33.0, gix-transport v0.50.0, gix-protocol v0.53.0, gix-status v0.22.0, gix-submodule v0.22.0, gix-worktree-state v0.22.0, gix v0.75.0, gix-fsck v0.14.0, gitoxide-core v0.50.0, gitoxide v0.47.0, safety bump 32 crates ([`82ff92f`](https://github.com/GitoxideLabs/gitoxide/commit/82ff92fa943bad88dc7d5bfa100404de477a3608))
  - Merge pull request #2230 from yuki0iq/doc_auto_cfg ([`fbf9c39`](https://github.com/GitoxideLabs/gitoxide/commit/fbf9c39c3ccd5e7879a2d7918aa157f7923cb8a5))
  - Release gix-date v0.10.7, gix-actor v0.35.6, gix-trace v0.1.15, gix-features v0.44.1, gix-hash v0.20.1, gix-object v0.51.1, gix-glob v0.22.1, gix-attributes v0.28.1, gix-packetline-blocking v0.19.3, gix-commitgraph v0.30.1, gix-archive v0.23.1, gix-tempfile v19.0.1, gix-index v0.42.1, gix-config-value v0.15.3, gix-ignore v0.17.1, gix-worktree v0.43.1, gix-diff v0.54.1, gix-ref v0.54.1, gix-sec v0.12.2, gix-config v0.47.1, gix-url v0.33.1, gix-credentials v0.31.1, gix-mailmap v0.27.4, gix-revision v0.36.1, gix-pack v0.61.1, gix-odb v0.71.1, gix-packetline v0.19.3, gix-transport v0.49.1, gix-protocol v0.52.1, gix-status v0.21.1, gix v0.74.1 ([`bdcce5f`](https://github.com/GitoxideLabs/gitoxide/commit/bdcce5f2c6723ebe489dbe936a4656859ce1c2a5))
  - Remove `doc_auto_cfg` feature to fix docs.rs documentation. ([`6f469a6`](https://github.com/GitoxideLabs/gitoxide/commit/6f469a6fea59c88e6c69a5f94b0bc8a5977cb75b))
  - Merge pull request #2224 from GitoxideLabs/report ([`3313233`](https://github.com/GitoxideLabs/gitoxide/commit/3313233aa4e7009aed0ddf644f4271fd2a98e8d4))

</details>

## 0.47.1 (2025-10-23)

<csr-id-6f469a6fea59c88e6c69a5f94b0bc8a5977cb75b/>

## 0.47.0 (2025-10-22)

### Bug Fixes

- <csr-id-042efa0f0b45744aeb70edb48c156b44380132ae/> on Windows, `Source::User` now produces a directory even if `HOME` is not set.
  This way it's easier to use downstream which may not have typical environment variables
  set, particularly on Windows.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 17 commits contributed to the release over the course of 99 calendar days.
- 99 days passed between releases.
- 1 commit was understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-date v0.10.6, gix-utils v0.3.1, gix-actor v0.35.5, gix-trace v0.1.14, gix-validate v0.10.1, gix-path v0.10.21, gix-features v0.44.0, gix-hash v0.20.0, gix-hashtable v0.10.0, gix-object v0.51.0, gix-glob v0.22.0, gix-quote v0.6.1, gix-attributes v0.28.0, gix-command v0.6.3, gix-packetline-blocking v0.19.2, gix-filter v0.21.0, gix-fs v0.17.0, gix-chunk v0.4.12, gix-commitgraph v0.30.0, gix-revwalk v0.22.0, gix-traverse v0.48.0, gix-worktree-stream v0.23.0, gix-archive v0.23.0, gix-bitmap v0.2.15, gix-tempfile v19.0.0, gix-lock v19.0.0, gix-index v0.42.0, gix-config-value v0.15.2, gix-pathspec v0.13.0, gix-ignore v0.17.0, gix-worktree v0.43.0, gix-diff v0.54.0, gix-blame v0.4.0, gix-ref v0.54.0, gix-sec v0.12.1, gix-config v0.47.0, gix-prompt v0.11.2, gix-url v0.33.0, gix-credentials v0.31.0, gix-discover v0.42.0, gix-dir v0.16.0, gix-mailmap v0.27.3, gix-revision v0.36.0, gix-merge v0.7.0, gix-negotiate v0.22.0, gix-pack v0.61.0, gix-odb v0.71.0, gix-refspec v0.32.0, gix-shallow v0.6.0, gix-packetline v0.19.2, gix-transport v0.49.0, gix-protocol v0.52.0, gix-status v0.21.0, gix-submodule v0.21.0, gix-worktree-state v0.21.0, gix v0.74.0, gix-fsck v0.13.0, gitoxide-core v0.49.0, gitoxide v0.46.0, safety bump 42 crates ([`89fb308`](https://github.com/GitoxideLabs/gitoxide/commit/89fb308f1283b404b55916304f7d161fbf13fe10))
  - Merge pull request #2217 from GitoxideLabs/copilot/update-msrv-to-rust-1-82 ([`4da2927`](https://github.com/GitoxideLabs/gitoxide/commit/4da2927629c7ec95b96d62a387c61097e3fc71fa))
  - Fixup Copilot commits and thank clippy ([`b188a7d`](https://github.com/GitoxideLabs/gitoxide/commit/b188a7d834979eaa940fd94ec269367cd922d16d))
  - Update MSRV to 1.82 and replace once_cell with std equivalents ([`6cc8464`](https://github.com/GitoxideLabs/gitoxide/commit/6cc84641cb7be6f70468a90efaafcf142a6b8c4b))
  - Merge pull request #2202 from GitoxideLabs/dependabot/cargo/cargo-4a7155215a ([`9365cc3`](https://github.com/GitoxideLabs/gitoxide/commit/9365cc3ae8ad92ba2703170ac2f9a1e4df2ac3be))
  - Bump the cargo group across 1 directory with 64 updates ([`838ff95`](https://github.com/GitoxideLabs/gitoxide/commit/838ff95cca60c453bd97bd458ce31b384d00347e))
  - Merge pull request #2143 from GitoxideLabs/improvements ([`eee5199`](https://github.com/GitoxideLabs/gitoxide/commit/eee5199799357b8ae94cc8a2b75218a284f63183))
  - Fix one failing test on MacOS ([`888b763`](https://github.com/GitoxideLabs/gitoxide/commit/888b76301a804f4a2ae7c9917d3198a6fcc2a5e5))
  - Merge pull request #2124 from GitoxideLabs/improvements ([`10a20d6`](https://github.com/GitoxideLabs/gitoxide/commit/10a20d6b3027179791c04a95731e1697001fb5f8))
  - On Windows, `Source::User` now produces a directory even if `HOME` is not set. ([`042efa0`](https://github.com/GitoxideLabs/gitoxide/commit/042efa0f0b45744aeb70edb48c156b44380132ae))
  - Merge pull request #2113 from GitoxideLabs/release ([`dc7343c`](https://github.com/GitoxideLabs/gitoxide/commit/dc7343c25ec6a62445e52694f7f0d3f95f31edef))
  - Release gix-actor v0.35.4, gix-fs v0.16.1, gix-object v0.50.2, gix-ref v0.53.1 ([`79ba9d0`](https://github.com/GitoxideLabs/gitoxide/commit/79ba9d009ca7536fadfe27b4fa56d1460327c906))
  - Merge pull request #2100 from GitoxideLabs/release ([`202bc6d`](https://github.com/GitoxideLabs/gitoxide/commit/202bc6da79854d1fb6bb32b9c6bb2a6f882c77f5))
  - Release gix-actor v0.35.3, gix-path v0.10.20, gix-features v0.43.1, gix-object v0.50.1 ([`d64f257`](https://github.com/GitoxideLabs/gitoxide/commit/d64f257951754ea70b0179b83f76de957b712211))
  - Merge pull request #2090 from GitoxideLabs/dependabot/cargo/cargo-f147714000 ([`473fe52`](https://github.com/GitoxideLabs/gitoxide/commit/473fe522e84569f77bf38294a412f0d13fa54d63))
  - Bump the cargo group with 41 updates ([`428412c`](https://github.com/GitoxideLabs/gitoxide/commit/428412c9ff05caabb4f8714d5de769603e18a8f9))
  - Merge pull request #2075 from GitoxideLabs/improvements ([`784c046`](https://github.com/GitoxideLabs/gitoxide/commit/784c0465bf87011fe7dbf71a590d3f9e6c8696a8))

</details>

## 0.46.0 (2025-07-15)

A maintenance release without user-facing changes.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 15 commits contributed to the release over the course of 79 calendar days.
- 80 days passed between releases.
- 0 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Thanks Clippy

<csr-read-only-do-not-edit/>

[Clippy](https://github.com/rust-lang/rust-clippy) helped 1 time to make code idiomatic. 

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-date v0.10.3, gix-actor v0.35.2, gix-trace v0.1.13, gix-path v0.10.19, gix-features v0.43.0, gix-hash v0.19.0, gix-hashtable v0.9.0, gix-object v0.50.0, gix-glob v0.21.0, gix-attributes v0.27.0, gix-command v0.6.2, gix-packetline-blocking v0.19.1, gix-filter v0.20.0, gix-fs v0.16.0, gix-commitgraph v0.29.0, gix-revwalk v0.21.0, gix-traverse v0.47.0, gix-worktree-stream v0.22.0, gix-archive v0.22.0, gix-tempfile v18.0.0, gix-lock v18.0.0, gix-index v0.41.0, gix-config-value v0.15.1, gix-pathspec v0.12.0, gix-ignore v0.16.0, gix-worktree v0.42.0, gix-diff v0.53.0, gix-blame v0.3.0, gix-ref v0.53.0, gix-sec v0.12.0, gix-config v0.46.0, gix-prompt v0.11.1, gix-url v0.32.0, gix-credentials v0.30.0, gix-discover v0.41.0, gix-dir v0.15.0, gix-mailmap v0.27.2, gix-revision v0.35.0, gix-merge v0.6.0, gix-negotiate v0.21.0, gix-pack v0.60.0, gix-odb v0.70.0, gix-refspec v0.31.0, gix-shallow v0.5.0, gix-packetline v0.19.1, gix-transport v0.48.0, gix-protocol v0.51.0, gix-status v0.20.0, gix-submodule v0.20.0, gix-worktree-state v0.20.0, gix v0.73.0, gix-fsck v0.12.0, gitoxide-core v0.48.0, gitoxide v0.45.0, safety bump 43 crates ([`5a919c4`](https://github.com/GitoxideLabs/gitoxide/commit/5a919c48393020d47c7034946108577dd213b80a))
  - Update changelogs prior to release ([`65037b5`](https://github.com/GitoxideLabs/gitoxide/commit/65037b56918b90ac07454a815b0ed136df2fca3b))
  - Merge pull request #2070 from GitoxideLabs/dependabot/cargo/cargo-827bceb7eb ([`dab97f7`](https://github.com/GitoxideLabs/gitoxide/commit/dab97f7618f160421b6e31de8f3e2f3d11dc2ef2))
  - Bump the cargo group across 1 directory with 68 updates ([`a9a8ea1`](https://github.com/GitoxideLabs/gitoxide/commit/a9a8ea1472532dde03bce4e0afdfa82924af1f96))
  - Merge pull request #2041 from cruessler/add-blame-extraction ([`dd5f0a4`](https://github.com/GitoxideLabs/gitoxide/commit/dd5f0a4811bc738051f7af164b8d2815aaa23220))
  - Thanks clippy ([`554ce13`](https://github.com/GitoxideLabs/gitoxide/commit/554ce134bc4b514b52a935f17f57f76ebf23ab97))
  - Merge pull request #2033 from GitoxideLabs/dependabot/cargo/cargo-b72232998d ([`f8d7c0a`](https://github.com/GitoxideLabs/gitoxide/commit/f8d7c0ad8fa7745c973c6b87e7eee70831300207))
  - Adapt `gix-config`/`gix-object` benches to changes in `criterion` ([`91aef25`](https://github.com/GitoxideLabs/gitoxide/commit/91aef25a9febd440a8c14ce9d73716b5b1de6257))
  - Adapt `gix-config` tests to changes in `tempfile` ([`eccd13a`](https://github.com/GitoxideLabs/gitoxide/commit/eccd13a4b5b39422e04a00cedc81c8991c9eba3e))
  - Bump the cargo group with 56 updates ([`151e3a5`](https://github.com/GitoxideLabs/gitoxide/commit/151e3a5cca06444eea4c6a362649e66c831673d6))
  - Merge pull request #2014 from GitoxideLabs/zip ([`648022b`](https://github.com/GitoxideLabs/gitoxide/commit/648022b44e12f597cae55cc45830d0a19b87eb4c))
  - Release gix-glob v0.20.1, gix-attributes v0.26.1, gix-command v0.6.1, gix-filter v0.19.2, gix-worktree-stream v0.21.2, gix-archive v0.21.2 ([`f0ed2cc`](https://github.com/GitoxideLabs/gitoxide/commit/f0ed2cc0046f866e67944bff9aef0579c12d5852))
  - Merge pull request #2009 from GitoxideLabs/release-gix-index ([`c3f06ae`](https://github.com/GitoxideLabs/gitoxide/commit/c3f06ae424ab4e1918a364cabe8276297465a73a))
  - Release gix-path v0.10.18, gix-date v0.10.2, gix-traverse v0.46.2, gix-index v0.40.1 ([`d2b4c44`](https://github.com/GitoxideLabs/gitoxide/commit/d2b4c44fcb2bf43e80d67532262631a5086f08de))
  - Merge pull request #1971 from GitoxideLabs/new-release ([`8d4c4d1`](https://github.com/GitoxideLabs/gitoxide/commit/8d4c4d1e09f84c962c29d98a686c64228196ac13))

</details>

## 0.45.1 (2025-04-26)

### Commit Statistics

<csr-read-only-do-not-edit/>

- 3 commits contributed to the release.
- 1 day passed between releases.
- 0 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-date v0.10.1, gix-utils v0.3.0, gix-actor v0.35.1, gix-validate v0.10.0, gix-path v0.10.17, gix-features v0.42.1, gix-hash v0.18.0, gix-hashtable v0.8.1, gix-object v0.49.1, gix-glob v0.20.0, gix-quote v0.6.0, gix-attributes v0.26.0, gix-command v0.6.0, gix-packetline-blocking v0.19.0, gix-filter v0.19.1, gix-fs v0.15.0, gix-commitgraph v0.28.0, gix-revwalk v0.20.1, gix-traverse v0.46.1, gix-worktree-stream v0.21.1, gix-archive v0.21.1, gix-tempfile v17.1.0, gix-lock v17.1.0, gix-index v0.40.0, gix-config-value v0.15.0, gix-pathspec v0.11.0, gix-ignore v0.15.0, gix-worktree v0.41.0, gix-diff v0.52.1, gix-blame v0.2.1, gix-ref v0.52.1, gix-sec v0.11.0, gix-config v0.45.1, gix-prompt v0.11.0, gix-url v0.31.0, gix-credentials v0.29.0, gix-discover v0.40.1, gix-dir v0.14.1, gix-mailmap v0.27.1, gix-revision v0.34.1, gix-merge v0.5.1, gix-negotiate v0.20.1, gix-pack v0.59.1, gix-odb v0.69.1, gix-refspec v0.30.1, gix-shallow v0.4.0, gix-packetline v0.19.0, gix-transport v0.47.0, gix-protocol v0.50.1, gix-status v0.19.1, gix-submodule v0.19.1, gix-worktree-state v0.19.0, gix v0.72.1, gix-fsck v0.11.1, gitoxide-core v0.47.1, gitoxide v0.44.0 ([`e104545`](https://github.com/GitoxideLabs/gitoxide/commit/e104545b78951ca882481d4a58f4425a8bc81c87))
  - Bump all prior pratch levels to majors ([`5f7f805`](https://github.com/GitoxideLabs/gitoxide/commit/5f7f80570e1a5522e76ea58cccbb957249a0dffe))
  - Merge pull request #1969 from GitoxideLabs/new-release ([`631f07a`](https://github.com/GitoxideLabs/gitoxide/commit/631f07ad0c1cb93d9da42cf2c8499584fe91880a))

</details>

## 0.45.0 (2025-04-25)

### New Features

- <csr-id-aa91f9ae4c589efb5b047c1f0d9be7fe49f55ab0/> add `File::section_ids()` iterator and `file::SectionMut::set_trust()` #(1912)
  That way it's easier to make changes to sections in a mutable instance of
  Git configuration.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 18 commits contributed to the release.
- 21 days passed between releases.
- 1 commit was understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Thanks Clippy

<csr-read-only-do-not-edit/>

[Clippy](https://github.com/rust-lang/rust-clippy) helped 1 time to make code idiomatic. 

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-path v0.10.16, gix-features v0.42.0, gix-hash v0.17.1, gix-object v0.49.0, gix-glob v0.19.1, gix-quote v0.5.1, gix-attributes v0.25.1, gix-command v0.5.1, gix-packetline-blocking v0.18.4, gix-filter v0.19.0, gix-fs v0.14.1, gix-commitgraph v0.27.1, gix-revwalk v0.20.0, gix-traverse v0.46.0, gix-worktree-stream v0.21.0, gix-archive v0.21.0, gix-tempfile v17.0.1, gix-lock v17.0.1, gix-index v0.39.1, gix-config-value v0.14.13, gix-pathspec v0.10.1, gix-ignore v0.14.1, gix-worktree v0.40.1, gix-diff v0.52.0, gix-blame v0.2.0, gix-ref v0.52.0, gix-sec v0.10.13, gix-config v0.45.0, gix-prompt v0.10.1, gix-url v0.30.1, gix-credentials v0.28.1, gix-discover v0.40.0, gix-dir v0.14.0, gix-mailmap v0.27.0, gix-revision v0.34.0, gix-merge v0.5.0, gix-negotiate v0.20.0, gix-pack v0.59.0, gix-odb v0.69.0, gix-refspec v0.30.0, gix-shallow v0.3.1, gix-packetline v0.18.5, gix-transport v0.46.1, gix-protocol v0.50.0, gix-status v0.19.0, gix-submodule v0.19.0, gix-worktree-state v0.18.1, gix v0.72.0, gix-fsck v0.11.0, gitoxide-core v0.47.0, gitoxide v0.43.0 ([`cc5b696`](https://github.com/GitoxideLabs/gitoxide/commit/cc5b696b7b73277ddcc3ef246714cf80a092cf76))
  - Adjusting changelogs prior to release of gix-path v0.10.16, gix-features v0.42.0, gix-hash v0.17.1, gix-object v0.49.0, gix-glob v0.19.1, gix-quote v0.5.1, gix-attributes v0.25.1, gix-command v0.5.1, gix-packetline-blocking v0.18.4, gix-filter v0.19.0, gix-fs v0.14.1, gix-commitgraph v0.27.1, gix-revwalk v0.20.0, gix-traverse v0.46.0, gix-worktree-stream v0.21.0, gix-archive v0.21.0, gix-tempfile v17.0.1, gix-lock v17.0.1, gix-index v0.39.1, gix-config-value v0.14.13, gix-pathspec v0.10.1, gix-ignore v0.14.1, gix-worktree v0.40.1, gix-diff v0.52.0, gix-blame v0.2.0, gix-ref v0.52.0, gix-sec v0.10.13, gix-config v0.45.0, gix-prompt v0.10.1, gix-url v0.30.1, gix-credentials v0.28.1, gix-discover v0.40.0, gix-dir v0.14.0, gix-mailmap v0.27.0, gix-revision v0.34.0, gix-merge v0.5.0, gix-negotiate v0.20.0, gix-pack v0.59.0, gix-odb v0.69.0, gix-refspec v0.30.0, gix-shallow v0.3.1, gix-packetline v0.18.5, gix-transport v0.46.1, gix-protocol v0.50.0, gix-status v0.19.0, gix-submodule v0.19.0, gix-worktree-state v0.18.1, gix v0.72.0, gix-fsck v0.11.0, gitoxide-core v0.47.0, gitoxide v0.43.0, safety bump 7 crates ([`49fa9f3`](https://github.com/GitoxideLabs/gitoxide/commit/49fa9f38110ba975d68f5ac3baefeb55f0a0501b))
  - Release gix-date v0.10.0, gix-utils v0.2.1, gix-actor v0.35.0, gix-validate v0.9.5, gix-path v0.10.15, gix-features v0.42.0, gix-hash v0.17.1, gix-object v0.49.0, gix-glob v0.19.1, gix-quote v0.5.1, gix-attributes v0.25.0, gix-command v0.5.1, gix-packetline-blocking v0.18.4, gix-filter v0.19.0, gix-fs v0.14.0, gix-commitgraph v0.27.1, gix-revwalk v0.20.0, gix-traverse v0.46.0, gix-worktree-stream v0.21.0, gix-archive v0.21.0, gix-tempfile v17.0.1, gix-lock v17.0.1, gix-index v0.39.0, gix-config-value v0.14.13, gix-pathspec v0.10.1, gix-ignore v0.14.1, gix-worktree v0.40.0, gix-diff v0.52.0, gix-blame v0.2.0, gix-ref v0.51.0, gix-sec v0.10.13, gix-config v0.45.0, gix-prompt v0.10.1, gix-url v0.30.1, gix-credentials v0.28.1, gix-discover v0.40.0, gix-dir v0.14.0, gix-mailmap v0.27.0, gix-revision v0.34.0, gix-merge v0.5.0, gix-negotiate v0.20.0, gix-pack v0.59.0, gix-odb v0.69.0, gix-refspec v0.30.0, gix-shallow v0.3.1, gix-packetline v0.18.5, gix-transport v0.46.0, gix-protocol v0.50.0, gix-status v0.19.0, gix-submodule v0.19.0, gix-worktree-state v0.18.0, gix v0.72.0, gix-fsck v0.11.0, gitoxide-core v0.46.0, gitoxide v0.43.0, safety bump 30 crates ([`db0b095`](https://github.com/GitoxideLabs/gitoxide/commit/db0b0957930e3ebb1b3f05ed8d7e7a557eb384a2))
  - Update changelogs prior to release ([`0bf84db`](https://github.com/GitoxideLabs/gitoxide/commit/0bf84dbc041f59efba06adcf422c60b5d6e350f0))
  - Merge pull request #1935 from pierrechevalier83/fix_1923 ([`3b1bef7`](https://github.com/GitoxideLabs/gitoxide/commit/3b1bef7cc40e16b61bcc117ca90ebae21df7c7b1))
  - J fmt ([`c3c6504`](https://github.com/GitoxideLabs/gitoxide/commit/c3c650448f92bcb27194ce0a51f7d604ce87920d))
  - Thanks clippy ([`6f009d7`](https://github.com/GitoxideLabs/gitoxide/commit/6f009d781da9e931d44b113a925a80e77e8788af))
  - Merge pull request #1968 from GitoxideLabs/dependabot/cargo/cargo-bd18780e40 ([`46227e6`](https://github.com/GitoxideLabs/gitoxide/commit/46227e6d1ddc0879662730e5bb21a8597716b1ca))
  - Bump the cargo group with 40 updates ([`06bf1e1`](https://github.com/GitoxideLabs/gitoxide/commit/06bf1e1552de65ce692911bdc4c501d487bbc3d7))
  - Merge pull request #1964 from GitoxideLabs/fix-1912 ([`359914c`](https://github.com/GitoxideLabs/gitoxide/commit/359914ce567d90d2db52b605bc126ad23db7f039))
  - Add `File::section_ids()` iterator and `file::SectionMut::set_trust()` #(1912) ([`aa91f9a`](https://github.com/GitoxideLabs/gitoxide/commit/aa91f9ae4c589efb5b047c1f0d9be7fe49f55ab0))
  - Merge pull request #1957 from EliahKagan/run-ci/versioning ([`5823b22`](https://github.com/GitoxideLabs/gitoxide/commit/5823b22bfcd30123b6859ec9dc62c62ce0737f72))
  - Adapt `Cargo.toml` files in workspace to `gix-features` bump ([`6315536`](https://github.com/GitoxideLabs/gitoxide/commit/63155368cc5074328314f1b3f565e5813df725cf))
  - Merge pull request #1949 from GitoxideLabs/dependabot/cargo/cargo-6893e2988a ([`b5e9059`](https://github.com/GitoxideLabs/gitoxide/commit/b5e905991155ace32ef21464e69a8369a773f02b))
  - Bump the cargo group with 21 updates ([`68e6b2e`](https://github.com/GitoxideLabs/gitoxide/commit/68e6b2e54613fe788d645ea8c942c71a39c6ede1))
  - Merge pull request #1933 from GitoxideLabs/release-gix-features ([`1612c73`](https://github.com/GitoxideLabs/gitoxide/commit/1612c73a16c8d900e1b6ef35b25bd6b3e3f6652a))
  - Release gix-features v0.41.1 ([`fc5faf2`](https://github.com/GitoxideLabs/gitoxide/commit/fc5faf24dfc6d6e1580308ec5e7c12e96e0ccb41))
  - Merge pull request #1919 from GitoxideLabs/release ([`420e730`](https://github.com/GitoxideLabs/gitoxide/commit/420e730f765b91e1d17daca6bb1f99bdb2e54fda))

</details>

## 0.44.0 (2025-04-04)

### Bug Fixes

- <csr-id-be80806fa990f7992f2c334622cd3e4abb6c36ca/> assure that sections can be deleted properly with `File::remove_section_filter()`
  The underlying issue isn't fixed, as ids in the lookup table remain even after deletion.
  However, for now it was easiest to defensively access this data, while assuring that
  the API (still) does what it claims.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 15 commits contributed to the release.
- 76 days passed between releases.
- 1 commit was understood as [conventional](https://www.conventionalcommits.org).
- 1 unique issue was worked on: [#1826](https://github.com/GitoxideLabs/gitoxide/issues/1826)

### Thanks Clippy

<csr-read-only-do-not-edit/>

[Clippy](https://github.com/rust-lang/rust-clippy) helped 1 time to make code idiomatic. 

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **[#1826](https://github.com/GitoxideLabs/gitoxide/issues/1826)**
  - Assure that sections can be deleted properly with `File::remove_section_filter()` ([`be80806`](https://github.com/GitoxideLabs/gitoxide/commit/be80806fa990f7992f2c334622cd3e4abb6c36ca))
- **Uncategorized**
  - Release gix-sec v0.10.12, gix-config v0.44.0, gix-prompt v0.10.0, gix-url v0.30.0, gix-credentials v0.28.0, gix-discover v0.39.0, gix-dir v0.13.0, gix-mailmap v0.26.0, gix-revision v0.33.0, gix-merge v0.4.0, gix-negotiate v0.19.0, gix-pack v0.58.0, gix-odb v0.68.0, gix-refspec v0.29.0, gix-shallow v0.3.0, gix-packetline v0.18.4, gix-transport v0.46.0, gix-protocol v0.49.0, gix-status v0.18.0, gix-submodule v0.18.0, gix-worktree-state v0.18.0, gix v0.71.0, gix-fsck v0.10.0, gitoxide-core v0.46.0, gitoxide v0.42.0 ([`ada5a94`](https://github.com/GitoxideLabs/gitoxide/commit/ada5a9447dc3c210afbd8866fe939c3f3a024226))
  - Release gix-date v0.9.4, gix-utils v0.2.0, gix-actor v0.34.0, gix-features v0.41.0, gix-hash v0.17.0, gix-hashtable v0.8.0, gix-path v0.10.15, gix-validate v0.9.4, gix-object v0.48.0, gix-glob v0.19.0, gix-quote v0.5.0, gix-attributes v0.25.0, gix-command v0.5.0, gix-packetline-blocking v0.18.3, gix-filter v0.18.0, gix-fs v0.14.0, gix-commitgraph v0.27.0, gix-revwalk v0.19.0, gix-traverse v0.45.0, gix-worktree-stream v0.20.0, gix-archive v0.20.0, gix-tempfile v17.0.0, gix-lock v17.0.0, gix-index v0.39.0, gix-config-value v0.14.12, gix-pathspec v0.10.0, gix-ignore v0.14.0, gix-worktree v0.40.0, gix-diff v0.51.0, gix-blame v0.1.0, gix-ref v0.51.0, gix-config v0.44.0, gix-prompt v0.10.0, gix-url v0.30.0, gix-credentials v0.28.0, gix-discover v0.39.0, gix-dir v0.13.0, gix-mailmap v0.26.0, gix-revision v0.33.0, gix-merge v0.4.0, gix-negotiate v0.19.0, gix-pack v0.58.0, gix-odb v0.68.0, gix-refspec v0.29.0, gix-shallow v0.3.0, gix-packetline v0.18.4, gix-transport v0.46.0, gix-protocol v0.49.0, gix-status v0.18.0, gix-submodule v0.18.0, gix-worktree-state v0.18.0, gix v0.71.0, gix-fsck v0.10.0, gitoxide-core v0.46.0, gitoxide v0.42.0, safety bump 48 crates ([`b41312b`](https://github.com/GitoxideLabs/gitoxide/commit/b41312b478b0d19efb330970cf36dba45d0fbfbd))
  - Update changelogs prior to release ([`38dff41`](https://github.com/GitoxideLabs/gitoxide/commit/38dff41d09b6841ff52435464e77cd012dce7645))
  - Merge pull request #1907 from EliahKagan/run-ci/raw ([`7b17da6`](https://github.com/GitoxideLabs/gitoxide/commit/7b17da6ca1dce275de0d32d0b0d6c238621e6ee3))
  - Drop trailing `,` just before `)` on same line in function calls ([`66a5ae1`](https://github.com/GitoxideLabs/gitoxide/commit/66a5ae1b586d583066402c801213a55141e2aad6))
  - Use raw literals for more strings with backslashes ([`01bd76d`](https://github.com/GitoxideLabs/gitoxide/commit/01bd76dcacb69d9c21f2fc6063e273a01aebf94f))
  - Merge pull request #1854 from GitoxideLabs/montly-report ([`16a248b`](https://github.com/GitoxideLabs/gitoxide/commit/16a248beddbfbd21621f2bb57aaa82dca35acb19))
  - Thanks clippy ([`8e96ed3`](https://github.com/GitoxideLabs/gitoxide/commit/8e96ed37db680855d194c10673ba2dab28655d95))
  - Merge pull request #1835 from GitoxideLabs/fixes ([`503098d`](https://github.com/GitoxideLabs/gitoxide/commit/503098d1f93853502083fc4bf51675784879be12))
  - Merge pull request #1822 from epage/w7 ([`11ac79c`](https://github.com/GitoxideLabs/gitoxide/commit/11ac79c068181d4ed9f6a404e4875ad7c206520c))
  - Upgrade to Winnow 0.7 ([`fdc57e7`](https://github.com/GitoxideLabs/gitoxide/commit/fdc57e79af6f7922d91ad8d7796943821f637124))
  - Resolve Winnow deprecations ([`3cd3e2a`](https://github.com/GitoxideLabs/gitoxide/commit/3cd3e2a71beb01591afe732ab4ae914ed62a4ecf))
  - Upgrade to Winnow 0.6.26 ([`783c4e6`](https://github.com/GitoxideLabs/gitoxide/commit/783c4e698234b8afaf8fbd25057aca11c5c66e75))
  - Merge pull request #1778 from GitoxideLabs/new-release ([`8df0db2`](https://github.com/GitoxideLabs/gitoxide/commit/8df0db2f8fe1832a5efd86d6aba6fb12c4c855de))

</details>

## 0.43.0 (2025-01-18)

<csr-id-17835bccb066bbc47cc137e8ec5d9fe7d5665af0/>

### Commit Statistics

<csr-read-only-do-not-edit/>

- 5 commits contributed to the release over the course of 55 calendar days.
- 55 days passed between releases.
- 1 commit was understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-utils v0.1.14, gix-actor v0.33.2, gix-hash v0.16.0, gix-trace v0.1.12, gix-features v0.40.0, gix-hashtable v0.7.0, gix-path v0.10.14, gix-validate v0.9.3, gix-object v0.47.0, gix-glob v0.18.0, gix-quote v0.4.15, gix-attributes v0.24.0, gix-command v0.4.1, gix-packetline-blocking v0.18.2, gix-filter v0.17.0, gix-fs v0.13.0, gix-chunk v0.4.11, gix-commitgraph v0.26.0, gix-revwalk v0.18.0, gix-traverse v0.44.0, gix-worktree-stream v0.19.0, gix-archive v0.19.0, gix-bitmap v0.2.14, gix-tempfile v16.0.0, gix-lock v16.0.0, gix-index v0.38.0, gix-config-value v0.14.11, gix-pathspec v0.9.0, gix-ignore v0.13.0, gix-worktree v0.39.0, gix-diff v0.50.0, gix-blame v0.0.0, gix-ref v0.50.0, gix-sec v0.10.11, gix-config v0.43.0, gix-prompt v0.9.1, gix-url v0.29.0, gix-credentials v0.27.0, gix-discover v0.38.0, gix-dir v0.12.0, gix-mailmap v0.25.2, gix-revision v0.32.0, gix-merge v0.3.0, gix-negotiate v0.18.0, gix-pack v0.57.0, gix-odb v0.67.0, gix-refspec v0.28.0, gix-shallow v0.2.0, gix-packetline v0.18.3, gix-transport v0.45.0, gix-protocol v0.48.0, gix-status v0.17.0, gix-submodule v0.17.0, gix-worktree-state v0.17.0, gix v0.70.0, gix-fsck v0.9.0, gitoxide-core v0.45.0, gitoxide v0.41.0, safety bump 42 crates ([`dea106a`](https://github.com/GitoxideLabs/gitoxide/commit/dea106a8c4fecc1f0a8f891a2691ad9c63964d25))
  - Update all changelogs prior to release ([`1f6390c`](https://github.com/GitoxideLabs/gitoxide/commit/1f6390c53ba68ce203ae59eb3545e2631dd8a106))
  - Merge pull request #1762 from GitoxideLabs/fix-1759 ([`7ec21bb`](https://github.com/GitoxideLabs/gitoxide/commit/7ec21bb96ce05b29dde74b2efdf22b6e43189aab))
  - Bump `rust-version` to 1.70 ([`17835bc`](https://github.com/GitoxideLabs/gitoxide/commit/17835bccb066bbc47cc137e8ec5d9fe7d5665af0))
  - Merge pull request #1701 from GitoxideLabs/release ([`e8b3b41`](https://github.com/GitoxideLabs/gitoxide/commit/e8b3b41dd79b8f4567670b1f89dd8867b6134e9e))

</details>

## 0.42.0 (2024-11-24)

### New Features

- <csr-id-92558a1fecae4175e599aec624b30b2be1c6db8d/> add `hasconfig:remotes.*.url:<url-glob>`

### Commit Statistics

<csr-read-only-do-not-edit/>

- 12 commits contributed to the release.
- 33 days passed between releases.
- 1 commit was understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-glob v0.17.1, gix-command v0.3.11, gix-filter v0.15.0, gix-chunk v0.4.10, gix-commitgraph v0.25.1, gix-revwalk v0.17.0, gix-traverse v0.43.0, gix-worktree-stream v0.17.0, gix-archive v0.17.0, gix-config-value v0.14.10, gix-lock v15.0.1, gix-ref v0.49.0, gix-sec v0.10.10, gix-config v0.42.0, gix-prompt v0.8.9, gix-url v0.28.1, gix-credentials v0.25.1, gix-ignore v0.12.1, gix-bitmap v0.2.13, gix-index v0.37.0, gix-worktree v0.38.0, gix-diff v0.48.0, gix-discover v0.37.0, gix-pathspec v0.8.1, gix-dir v0.10.0, gix-mailmap v0.25.1, gix-revision v0.31.0, gix-merge v0.1.0, gix-negotiate v0.17.0, gix-pack v0.55.0, gix-odb v0.65.0, gix-packetline v0.18.1, gix-transport v0.43.1, gix-protocol v0.46.1, gix-refspec v0.27.0, gix-status v0.15.0, gix-submodule v0.16.0, gix-worktree-state v0.15.0, gix v0.68.0, gix-fsck v0.8.0, gitoxide-core v0.43.0, gitoxide v0.39.0 ([`4000197`](https://github.com/GitoxideLabs/gitoxide/commit/4000197ecc8cf1a5d79361620e4c114f86476703))
  - Release gix-date v0.9.2, gix-actor v0.33.1, gix-hash v0.15.1, gix-features v0.39.1, gix-validate v0.9.2, gix-object v0.46.0, gix-path v0.10.13, gix-quote v0.4.14, gix-attributes v0.23.1, gix-packetline-blocking v0.18.1, gix-filter v0.15.0, gix-chunk v0.4.10, gix-commitgraph v0.25.1, gix-revwalk v0.17.0, gix-traverse v0.43.0, gix-worktree-stream v0.17.0, gix-archive v0.17.0, gix-config-value v0.14.10, gix-lock v15.0.1, gix-ref v0.49.0, gix-config v0.42.0, gix-prompt v0.8.9, gix-url v0.28.1, gix-credentials v0.25.1, gix-bitmap v0.2.13, gix-index v0.37.0, gix-worktree v0.38.0, gix-diff v0.48.0, gix-discover v0.37.0, gix-pathspec v0.8.1, gix-dir v0.10.0, gix-mailmap v0.25.1, gix-revision v0.31.0, gix-merge v0.1.0, gix-negotiate v0.17.0, gix-pack v0.55.0, gix-odb v0.65.0, gix-packetline v0.18.1, gix-transport v0.43.1, gix-protocol v0.46.1, gix-refspec v0.27.0, gix-status v0.15.0, gix-submodule v0.16.0, gix-worktree-state v0.15.0, gix v0.68.0, gix-fsck v0.8.0, gitoxide-core v0.43.0, gitoxide v0.39.0, safety bump 25 crates ([`8ce4912`](https://github.com/GitoxideLabs/gitoxide/commit/8ce49129a75e21346ceedf7d5f87fa3a34b024e1))
  - Prepare changelogs prior to release ([`bc9d994`](https://github.com/GitoxideLabs/gitoxide/commit/bc9d9943e8499a76fc47a05b63ac5c684187d1ae))
  - Merge pull request #1690 from EliahKagan/gitattributes ([`700cfa5`](https://github.com/GitoxideLabs/gitoxide/commit/700cfa52e7f3008036881a99fbdeb04c9ab1f2f5))
  - Fix marking `gix-packetline-blocking` copy auto-generated ([`325588e`](https://github.com/GitoxideLabs/gitoxide/commit/325588e700ec159e5139beb149127c947164fb98))
  - Merge pull request #1662 from paolobarbolini/thiserror-v2 ([`7a40648`](https://github.com/GitoxideLabs/gitoxide/commit/7a406481b072728cec089d7c05364f9dbba335a2))
  - Upgrade thiserror to v2.0.0 ([`0f0e4fe`](https://github.com/GitoxideLabs/gitoxide/commit/0f0e4fe121932a8a6302cf950b3caa4c8608fb61))
  - Merge pull request #1656 from GitoxideLabs/hasconfig ([`c5955fc`](https://github.com/GitoxideLabs/gitoxide/commit/c5955fc4ad1064c7e4b4c57de32a661e693fbe49))
  - Add `hasconfig:remotes.*.url:<url-glob>` ([`92558a1`](https://github.com/GitoxideLabs/gitoxide/commit/92558a1fecae4175e599aec624b30b2be1c6db8d))
  - Remove `gix` dev-dependency. It's not really required. ([`581ef67`](https://github.com/GitoxideLabs/gitoxide/commit/581ef672862b20b1d272d8a0ee4a9646478f3a49))
  - Move tests into new location for better readability ([`23034b0`](https://github.com/GitoxideLabs/gitoxide/commit/23034b0feed35a0d573af8947c2114b3505e249b))
  - Merge pull request #1642 from GitoxideLabs/new-release ([`db5c9cf`](https://github.com/GitoxideLabs/gitoxide/commit/db5c9cfce93713b4b3e249cff1f8cc1ef146f470))

</details>

## 0.41.0 (2024-10-22)

<csr-id-64ff0a77062d35add1a2dd422bb61075647d1a36/>

### Bug Fixes

- <csr-id-cdac4a9b04959b0fc71009b5c828cdcb10a38828/> remove workspace lints from Cargo manifests of fuzz-projects.
  They are not part of the parent workspace.

### Bug Fixes (BREAKING)

- <csr-id-9c619e48db145928ff6ac420d6bb3d79deefc9f8/> make all filter arguments non-dyn.
  Otherwise it can happen that `&mut |section| {...}` needs to be borrowed
  for `'static`, which makes it impossible to use.
  
  The coercion seems to be messing with lifetimes.
- <csr-id-17573779688e755a786546d5e42ab533088cd726/> remove all workspace dependencies
  The problem is that with them, we don't notice anymore if the crate changes,
  because a dependency changes. That also means that older versions of the dependency
  may stay even though some other crates might pick up a newer version.
  
  Ultimately, this will lead to drift and subtle incompatibilities.
  
  We declare this breaking to enforce a proper re-release.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 33 commits contributed to the release over the course of 85 calendar days.
- 91 days passed between releases.
- 4 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Thanks Clippy

<csr-read-only-do-not-edit/>

[Clippy](https://github.com/rust-lang/rust-clippy) helped 1 time to make code idiomatic. 

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-date v0.9.1, gix-utils v0.1.13, gix-actor v0.33.0, gix-hash v0.15.0, gix-trace v0.1.11, gix-features v0.39.0, gix-hashtable v0.6.0, gix-validate v0.9.1, gix-object v0.45.0, gix-path v0.10.12, gix-glob v0.17.0, gix-quote v0.4.13, gix-attributes v0.23.0, gix-command v0.3.10, gix-packetline-blocking v0.18.0, gix-filter v0.14.0, gix-fs v0.12.0, gix-chunk v0.4.9, gix-commitgraph v0.25.0, gix-revwalk v0.16.0, gix-traverse v0.42.0, gix-worktree-stream v0.16.0, gix-archive v0.16.0, gix-config-value v0.14.9, gix-tempfile v15.0.0, gix-lock v15.0.0, gix-ref v0.48.0, gix-sec v0.10.9, gix-config v0.41.0, gix-prompt v0.8.8, gix-url v0.28.0, gix-credentials v0.25.0, gix-ignore v0.12.0, gix-bitmap v0.2.12, gix-index v0.36.0, gix-worktree v0.37.0, gix-diff v0.47.0, gix-discover v0.36.0, gix-pathspec v0.8.0, gix-dir v0.9.0, gix-mailmap v0.25.0, gix-merge v0.0.0, gix-negotiate v0.16.0, gix-pack v0.54.0, gix-odb v0.64.0, gix-packetline v0.18.0, gix-transport v0.43.0, gix-protocol v0.46.0, gix-revision v0.30.0, gix-refspec v0.26.0, gix-status v0.14.0, gix-submodule v0.15.0, gix-worktree-state v0.14.0, gix v0.67.0, gix-fsck v0.7.0, gitoxide-core v0.42.0, gitoxide v0.38.0, safety bump 41 crates ([`3f7e8ee`](https://github.com/GitoxideLabs/gitoxide/commit/3f7e8ee2c5107aec009eada1a05af7941da9cb4d))
  - Merge pull request #1639 from cruessler/respect-env-variables ([`48aa74b`](https://github.com/GitoxideLabs/gitoxide/commit/48aa74b911fb874986c244712b7fd5b5cc10070b))
  - Make all filter arguments non-dyn. ([`9c619e4`](https://github.com/GitoxideLabs/gitoxide/commit/9c619e48db145928ff6ac420d6bb3d79deefc9f8))
  - Merge pull request #1624 from EliahKagan/update-repo-url ([`795962b`](https://github.com/GitoxideLabs/gitoxide/commit/795962b107d86f58b1f7c75006da256d19cc80ad))
  - Update gitoxide repo URLs in a few test cases ([`507579e`](https://github.com/GitoxideLabs/gitoxide/commit/507579ed0b9b226225eafc08d1a7c72c10aa6618))
  - Update gitoxide repository URLs ([`64ff0a7`](https://github.com/GitoxideLabs/gitoxide/commit/64ff0a77062d35add1a2dd422bb61075647d1a36))
  - Merge pull request #1612 from Byron/merge ([`37c1e4c`](https://github.com/GitoxideLabs/gitoxide/commit/37c1e4c919382c9d213bd5ca299ed659d63ab45d))
  - Thanks clippy ([`af03832`](https://github.com/GitoxideLabs/gitoxide/commit/af0383254422b70d53f27572c415eea2e4154447))
  - Merge pull request #1593 from Byron/fix-fuzz ([`72daa46`](https://github.com/GitoxideLabs/gitoxide/commit/72daa46bad9d397ef2cc48a3cffda23f414ccd8a))
  - Remove workspace lints from Cargo manifests of fuzz-projects. ([`cdac4a9`](https://github.com/GitoxideLabs/gitoxide/commit/cdac4a9b04959b0fc71009b5c828cdcb10a38828))
  - Merge pull request #1586 from Byron/fix-ci ([`22fbe70`](https://github.com/GitoxideLabs/gitoxide/commit/22fbe705968689acdc08e7472a1345cf690d1b19))
  - Update crate-status to inform about tree-editing capabilities ([`fe1eb97`](https://github.com/GitoxideLabs/gitoxide/commit/fe1eb9740c66ccb49d1c43a269f2970a721b1a34))
  - Merge pull request #1582 from Byron/gix-path-release ([`93e86f1`](https://github.com/GitoxideLabs/gitoxide/commit/93e86f12a8d0ab59ad5d885ce552d0dec9a6fba6))
  - Release gix-trace v0.1.10, gix-path v0.10.11 ([`012a754`](https://github.com/GitoxideLabs/gitoxide/commit/012a75455edebc857ff13c97c1e7603ea5ea6cdc))
  - Merge pull request #1557 from Byron/merge-base ([`649f588`](https://github.com/GitoxideLabs/gitoxide/commit/649f5882cbebadf1133fa5f310e09b4aab77217e))
  - Allow empty-docs ([`beba720`](https://github.com/GitoxideLabs/gitoxide/commit/beba7204a50a84b30e3eb81413d968920599e226))
  - Merge branch 'global-lints' ([`37ba461`](https://github.com/GitoxideLabs/gitoxide/commit/37ba4619396974ec9cc41d1e882ac5efaf3816db))
  - Workspace Clippy lint management ([`2e0ce50`](https://github.com/GitoxideLabs/gitoxide/commit/2e0ce506968c112b215ca0056bd2742e7235df48))
  - Merge pull request #1546 from nyurik/semilocons ([`f992fb7`](https://github.com/GitoxideLabs/gitoxide/commit/f992fb773b443454015bd14658cfaa2f3ac07997))
  - Add missing semicolons ([`ec69c88`](https://github.com/GitoxideLabs/gitoxide/commit/ec69c88fc119f3aa1967a7e7f5fca30e3ce97595))
  - Merge branch 'fixes' ([`46cd1ae`](https://github.com/GitoxideLabs/gitoxide/commit/46cd1aed7815d27cdc818edb87641b20b82ba048))
  - Remove all workspace dependencies ([`1757377`](https://github.com/GitoxideLabs/gitoxide/commit/17573779688e755a786546d5e42ab533088cd726))
  - Release gix-actor v0.32.0, gix-object v0.44.0, gix-filter v0.13.0, gix-revwalk v0.15.0, gix-traverse v0.41.0, gix-worktree-stream v0.15.0, gix-archive v0.15.0, gix-ref v0.47.0, gix-config v0.40.0, gix-index v0.35.0, gix-worktree v0.36.0, gix-diff v0.46.0, gix-discover v0.35.0, gix-dir v0.8.0, gix-mailmap v0.24.0, gix-negotiate v0.15.0, gix-pack v0.53.0, gix-odb v0.63.0, gix-revision v0.29.0, gix-refspec v0.25.0, gix-status v0.13.0, gix-submodule v0.14.0, gix-worktree-state v0.13.0, gix v0.66.0, gix-fsck v0.6.0, gitoxide-core v0.41.0, gitoxide v0.38.0, safety bump 26 crates ([`b3ff033`](https://github.com/GitoxideLabs/gitoxide/commit/b3ff033b602f303433f0b2e4daa2dba90b619c9e))
  - Prepare changelog prior to (yet another) release ([`209b6de`](https://github.com/GitoxideLabs/gitoxide/commit/209b6de0329dbaaf61b929d32d9d54cf13fe241e))
  - Release gix-attributes v0.22.5, gix-filter v0.12.0, gix-fs v0.11.3, gix-revwalk v0.14.0, gix-traverse v0.40.0, gix-worktree-stream v0.14.0, gix-archive v0.14.0, gix-config-value v0.14.8, gix-tempfile v14.0.2, gix-ref v0.46.0, gix-sec v0.10.8, gix-config v0.39.0, gix-prompt v0.8.7, gix-url v0.27.5, gix-credentials v0.24.5, gix-ignore v0.11.4, gix-index v0.34.0, gix-worktree v0.35.0, gix-diff v0.45.0, gix-discover v0.34.0, gix-pathspec v0.7.7, gix-dir v0.7.0, gix-mailmap v0.23.6, gix-negotiate v0.14.0, gix-pack v0.52.0, gix-odb v0.62.0, gix-packetline v0.17.6, gix-transport v0.42.3, gix-protocol v0.45.3, gix-revision v0.28.0, gix-refspec v0.24.0, gix-status v0.12.0, gix-submodule v0.13.0, gix-worktree-state v0.12.0, gix v0.65.0, gix-fsck v0.5.0, gitoxide-core v0.40.0, gitoxide v0.38.0 ([`f2b522d`](https://github.com/GitoxideLabs/gitoxide/commit/f2b522df2ddad07f065f43c2dbad49aa726714dd))
  - Release gix-glob v0.16.5, gix-filter v0.12.0, gix-fs v0.11.3, gix-revwalk v0.14.0, gix-traverse v0.40.0, gix-worktree-stream v0.14.0, gix-archive v0.14.0, gix-config-value v0.14.8, gix-tempfile v14.0.2, gix-ref v0.46.0, gix-sec v0.10.8, gix-config v0.39.0, gix-prompt v0.8.7, gix-url v0.27.5, gix-credentials v0.24.5, gix-ignore v0.11.4, gix-index v0.34.0, gix-worktree v0.35.0, gix-diff v0.45.0, gix-discover v0.34.0, gix-pathspec v0.7.7, gix-dir v0.7.0, gix-mailmap v0.23.6, gix-negotiate v0.14.0, gix-pack v0.52.0, gix-odb v0.62.0, gix-packetline v0.17.6, gix-transport v0.42.3, gix-protocol v0.45.3, gix-revision v0.28.0, gix-refspec v0.24.0, gix-status v0.12.0, gix-submodule v0.13.0, gix-worktree-state v0.12.0, gix v0.65.0, gix-fsck v0.5.0, gitoxide-core v0.40.0, gitoxide v0.38.0 ([`a65a17f`](https://github.com/GitoxideLabs/gitoxide/commit/a65a17fc396ef49663b0a75cf7b5502d370db269))
  - Release gix-date v0.9.0, gix-actor v0.31.6, gix-validate v0.9.0, gix-object v0.43.0, gix-path v0.10.10, gix-attributes v0.22.4, gix-command v0.3.9, gix-packetline-blocking v0.17.5, gix-filter v0.12.0, gix-fs v0.11.3, gix-revwalk v0.14.0, gix-traverse v0.40.0, gix-worktree-stream v0.14.0, gix-archive v0.14.0, gix-ref v0.46.0, gix-config v0.39.0, gix-prompt v0.8.7, gix-url v0.27.5, gix-credentials v0.24.5, gix-ignore v0.11.4, gix-index v0.34.0, gix-worktree v0.35.0, gix-diff v0.45.0, gix-discover v0.34.0, gix-dir v0.7.0, gix-mailmap v0.23.6, gix-negotiate v0.14.0, gix-pack v0.52.0, gix-odb v0.62.0, gix-packetline v0.17.6, gix-transport v0.42.3, gix-protocol v0.45.3, gix-revision v0.28.0, gix-refspec v0.24.0, gix-status v0.12.0, gix-submodule v0.13.0, gix-worktree-state v0.12.0, gix v0.65.0, gix-fsck v0.5.0, gitoxide-core v0.40.0, gitoxide v0.38.0, safety bump 25 crates ([`d19af16`](https://github.com/GitoxideLabs/gitoxide/commit/d19af16e1d2031d4f0100e76b6cd410a5d252af1))
  - Prepare changelogs prior to release ([`0f25841`](https://github.com/GitoxideLabs/gitoxide/commit/0f2584178ae88e425f1c629eb85b69f3b4310d9f))
  - Merge branch 'dependabot/github_actions/github-actions-c4bcf5a8e2' ([`2e00b5e`](https://github.com/GitoxideLabs/gitoxide/commit/2e00b5ef6e8a15e7f0a34d54739a5cd1c986b322))
  - Use workspace dependency for `unicode-bom` ([`89d77dc`](https://github.com/GitoxideLabs/gitoxide/commit/89d77dc262f3b576ab4f4939e65cac866da18927))
  - Make `winnow` a workspace dependency ([`78a7e32`](https://github.com/GitoxideLabs/gitoxide/commit/78a7e32c34150dece4065e513cd177356619419f))
  - Merge branch 'upgrades' ([`1d37bf6`](https://github.com/GitoxideLabs/gitoxide/commit/1d37bf6a773d56eea9003aa626ced413e8e0eaa3))
  - Update all dependencies and fix deprecations ([`f5cd3ba`](https://github.com/GitoxideLabs/gitoxide/commit/f5cd3baf57676bfee0c40fee577d2779958bbe72))

</details>

## 0.40.0 (2024-08-22)

A maintenance release without user-facing changes.

## 0.39.0 (2024-08-22)

A maintenance release without user-facing changes.

## 0.38.0 (2024-07-23)

### Bug Fixes

- <csr-id-0dc2a0c467d2bee7f345c68a56e6c89ce10faf9c/> prevent newline amplification
  A fuzzer found input sized 780kb, but the output becomes
  180MB in size, ultimately taking 48s to parse on M1 Pro.
  
  Note that the parsing itself is fast, but we seem to modify
  the input in such a way that parsing takes way longer than it
  should. That might be another issue which it will probably find
  next, let's wait for it.
- <csr-id-a9a3545db2b2cfa37f685666046c2ffd5f3fa806/> `File::from_globals()` now also provides options of the Git installation.
  That way, it's usable for learning everything about credentials for example.

### New Features (BREAKING)

- <csr-id-0ec2389e4e3c457f87cff2cbdd394a94f7d0d54a/> `gix-config` convenience initiative
  A new `gix_config::AsKey` trait allows all `gix_config::File` methods
  to receive an implementation of `AsKey` instead of the tuple of
  `(section, subsection, value_name)`. This is the default, and all
  methods that take a tuple have been renamed to `<name>_by()`, note the `_by` suffix.
  
  The terminology was reworked so that `key` is now only used to identify a value.
  
  This change also affects the public API of `gix`, which provides
  ways to set values on configuration snapshots which now by default
  will only take a `AsKey` implementation.
  
  Note that `gix::config::tree::*` keys now also implement `AsKey`,
  which allows them to be used more conveniently when setting values,
  too.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 26 commits contributed to the release over the course of 57 calendar days.
- 62 days passed between releases.
- 3 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Thanks Clippy

<csr-read-only-do-not-edit/>

[Clippy](https://github.com/rust-lang/rust-clippy) helped 1 time to make code idiomatic. 

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-actor v0.31.5, gix-filter v0.11.3, gix-fs v0.11.2, gix-commitgraph v0.24.3, gix-revwalk v0.13.2, gix-traverse v0.39.2, gix-worktree-stream v0.13.1, gix-archive v0.13.2, gix-config-value v0.14.7, gix-tempfile v14.0.1, gix-ref v0.45.0, gix-sec v0.10.7, gix-config v0.38.0, gix-prompt v0.8.6, gix-url v0.27.4, gix-credentials v0.24.3, gix-ignore v0.11.3, gix-index v0.33.1, gix-worktree v0.34.1, gix-diff v0.44.1, gix-discover v0.33.0, gix-pathspec v0.7.6, gix-dir v0.6.0, gix-mailmap v0.23.5, gix-negotiate v0.13.2, gix-pack v0.51.1, gix-odb v0.61.1, gix-transport v0.42.2, gix-protocol v0.45.2, gix-revision v0.27.2, gix-refspec v0.23.1, gix-status v0.11.0, gix-submodule v0.12.0, gix-worktree-state v0.11.1, gix v0.64.0, gix-fsck v0.4.1, gitoxide-core v0.39.0, gitoxide v0.37.0 ([`6232824`](https://github.com/GitoxideLabs/gitoxide/commit/6232824301847a9786dea0b926796a3187493587))
  - Release gix-glob v0.16.4, gix-attributes v0.22.3, gix-command v0.3.8, gix-filter v0.11.3, gix-fs v0.11.2, gix-commitgraph v0.24.3, gix-revwalk v0.13.2, gix-traverse v0.39.2, gix-worktree-stream v0.13.1, gix-archive v0.13.2, gix-config-value v0.14.7, gix-tempfile v14.0.1, gix-ref v0.45.0, gix-sec v0.10.7, gix-config v0.38.0, gix-prompt v0.8.6, gix-url v0.27.4, gix-credentials v0.24.3, gix-ignore v0.11.3, gix-index v0.33.1, gix-worktree v0.34.1, gix-diff v0.44.1, gix-discover v0.33.0, gix-pathspec v0.7.6, gix-dir v0.6.0, gix-mailmap v0.23.5, gix-negotiate v0.13.2, gix-pack v0.51.1, gix-odb v0.61.1, gix-transport v0.42.2, gix-protocol v0.45.2, gix-revision v0.27.2, gix-refspec v0.23.1, gix-status v0.11.0, gix-submodule v0.12.0, gix-worktree-state v0.11.1, gix v0.64.0, gix-fsck v0.4.1, gitoxide-core v0.39.0, gitoxide v0.37.0 ([`a1b73a6`](https://github.com/GitoxideLabs/gitoxide/commit/a1b73a67c19d9102a2c5a7f574a7a53a86d0094c))
  - Update manifests (by cargo-smart-release) ([`0470df3`](https://github.com/GitoxideLabs/gitoxide/commit/0470df3b8ebb136b219f0057f1e9a7031975cce5))
  - Prepare changelog prior to release ([`99c00cc`](https://github.com/GitoxideLabs/gitoxide/commit/99c00cc3ae9827555e2e1162328bc57038619d1f))
  - Release gix-path v0.10.9 ([`15f1cf7`](https://github.com/GitoxideLabs/gitoxide/commit/15f1cf76764221d14afa66d03a6528b19b9c30c9))
  - Be more generous with `mem::usage()` expected peak ([`7dd58b8`](https://github.com/GitoxideLabs/gitoxide/commit/7dd58b845a7bf55a0aced5cca075a22fbebec978))
  - Merge branch 'config-fuzz' ([`ed66357`](https://github.com/GitoxideLabs/gitoxide/commit/ed663574c35b7227ce2b2ca241c68dcd04088a9d))
  - Prevent newline amplification ([`0dc2a0c`](https://github.com/GitoxideLabs/gitoxide/commit/0dc2a0c467d2bee7f345c68a56e6c89ce10faf9c))
  - Reproduce a fuzz issue causing the config parsing to take too long ([`6c0364a`](https://github.com/GitoxideLabs/gitoxide/commit/6c0364a01f9c714b0616b13417bf3bbec0d747e7))
  - Merge branch 'config-globals' ([`929744a`](https://github.com/GitoxideLabs/gitoxide/commit/929744ab628c8a32ce8e357c1000df20175a5b41))
  - `File::from_globals()` now also provides options of the Git installation. ([`a9a3545`](https://github.com/GitoxideLabs/gitoxide/commit/a9a3545db2b2cfa37f685666046c2ffd5f3fa806))
  - Release gix-path v0.10.8 ([`8d89b86`](https://github.com/GitoxideLabs/gitoxide/commit/8d89b865c84d1fb153d93343d1ce4e1d64e53541))
  - Merge branch 'tar-only' ([`1dfa90d`](https://github.com/GitoxideLabs/gitoxide/commit/1dfa90d641306b4099a6ecd52e2056b231467807))
  - Remove binary files in favor of `tar` files ([`dcab79a`](https://github.com/GitoxideLabs/gitoxide/commit/dcab79a6958cbf5cd69184c24497dc27c6f94961))
  - Merge branch 'config-key' ([`5663a2c`](https://github.com/GitoxideLabs/gitoxide/commit/5663a2c9f3b23c189af7f0a30664639df4acd411))
  - `gix-config` convenience initiative ([`0ec2389`](https://github.com/GitoxideLabs/gitoxide/commit/0ec2389e4e3c457f87cff2cbdd394a94f7d0d54a))
  - Addditional fixes on top of the merge commit ([`dbe1f22`](https://github.com/GitoxideLabs/gitoxide/commit/dbe1f22373a8e60d5b124e10fd131d3921134aa5))
  - Merge branch 'main' into config-key-take-2 ([`9fa1054`](https://github.com/GitoxideLabs/gitoxide/commit/9fa1054a01071180d7b08c8c2b5bd61e9d0d32da))
  - Merge branch 'status' ([`2f9f0ac`](https://github.com/GitoxideLabs/gitoxide/commit/2f9f0ac36eb37b1736e21ee09e5a91833b80fc65))
  - Thanks clippy ([`acc1331`](https://github.com/GitoxideLabs/gitoxide/commit/acc13318731fabac8f65d604baf7e47814f92ad4))
  - Merge pull request #1361 from EliahKagan/freebsd ([`9c65d98`](https://github.com/GitoxideLabs/gitoxide/commit/9c65d9886328f53129b966aecdc91644297c54be))
  - Regenerate archives for changed scripts ([`ea12fc2`](https://github.com/GitoxideLabs/gitoxide/commit/ea12fc234e898eb15013da40d2a82f69c2d20482))
  - Make bash script shebangs more portable ([`68cbea8`](https://github.com/GitoxideLabs/gitoxide/commit/68cbea815aa979acb0b86943db83ab77bbc728c4))
  - Release gix-fs v0.11.1, gix-glob v0.16.3 ([`2cefe77`](https://github.com/GitoxideLabs/gitoxide/commit/2cefe77203131878d0d8f5346f20f0e25b76cbea))
  - Merge pull request #1385 from Byron/fix-gix-ref ([`8da55a3`](https://github.com/GitoxideLabs/gitoxide/commit/8da55a3488a3389ec02c56cb79d0f93d600905e7))
  - Release gix-ref v0.44.1 ([`2d0a352`](https://github.com/GitoxideLabs/gitoxide/commit/2d0a3520e1df80f8f6edece0884a672cbc18839d))

</details>

## 0.37.0 (2024-05-22)

A maintenance release without user-facing changes.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 6 commits contributed to the release over the course of 8 calendar days.
- 39 days passed between releases.
- 0 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-features v0.38.2, gix-actor v0.31.2, gix-validate v0.8.5, gix-object v0.42.2, gix-command v0.3.7, gix-filter v0.11.2, gix-fs v0.11.0, gix-revwalk v0.13.1, gix-traverse v0.39.1, gix-worktree-stream v0.13.0, gix-archive v0.13.0, gix-tempfile v14.0.0, gix-lock v14.0.0, gix-ref v0.44.0, gix-config v0.37.0, gix-prompt v0.8.5, gix-index v0.33.0, gix-worktree v0.34.0, gix-diff v0.44.0, gix-discover v0.32.0, gix-pathspec v0.7.5, gix-dir v0.5.0, gix-macros v0.1.5, gix-mailmap v0.23.1, gix-negotiate v0.13.1, gix-pack v0.51.0, gix-odb v0.61.0, gix-transport v0.42.1, gix-protocol v0.45.1, gix-revision v0.27.1, gix-status v0.10.0, gix-submodule v0.11.0, gix-worktree-state v0.11.0, gix v0.63.0, gitoxide-core v0.38.0, gitoxide v0.36.0, safety bump 19 crates ([`4f98e94`](https://github.com/GitoxideLabs/gitoxide/commit/4f98e94e0e8b79ed2899b35bef40f3c30b3025b0))
  - Adjust changelogs prior to release ([`9511416`](https://github.com/GitoxideLabs/gitoxide/commit/9511416a6cd0c571233f958c165329c8705c2498))
  - Merge branch 'various-fixes' ([`d6cd449`](https://github.com/GitoxideLabs/gitoxide/commit/d6cd44930fb204b06e2b70fc6965e7705530c47a))
  - Update dependencies ([`cd4de83`](https://github.com/GitoxideLabs/gitoxide/commit/cd4de8327fc195eb862ab6e138f2315a87374f85))
  - Merge branch 'status' ([`04ef31e`](https://github.com/GitoxideLabs/gitoxide/commit/04ef31e9d6f5332d49037a5a4c248ebbb5aaf92b))
  - Adapt to changes in `gix-pack` ([`bad5b48`](https://github.com/GitoxideLabs/gitoxide/commit/bad5b48e4f0d865b0b0937f136d9a0041aa88046))

</details>

## 0.36.1 (2024-04-13)

### New Features

- <csr-id-a5168aae699dca825cc0c33c0044f5465f20b02e/> display path of included configuration file that couldn't be opened.
  This will help with issues like these: https://github.com/o2sh/onefetch/issues/1277

### Commit Statistics

<csr-read-only-do-not-edit/>

- 22 commits contributed to the release.
- 48 days passed between releases.
- 1 commit was understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Thanks Clippy

<csr-read-only-do-not-edit/>

[Clippy](https://github.com/rust-lang/rust-clippy) helped 1 time to make code idiomatic. 

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-trace v0.1.9, gix-utils v0.1.12, gix-packetline-blocking v0.17.4, gix-filter v0.11.1, gix-fs v0.10.2, gix-traverse v0.39.0, gix-worktree-stream v0.12.0, gix-archive v0.12.0, gix-config v0.36.1, gix-url v0.27.3, gix-index v0.32.0, gix-worktree v0.33.0, gix-diff v0.43.0, gix-pathspec v0.7.3, gix-dir v0.4.0, gix-pack v0.50.0, gix-odb v0.60.0, gix-transport v0.42.0, gix-protocol v0.45.0, gix-status v0.9.0, gix-worktree-state v0.10.0, gix v0.62.0, gix-fsck v0.4.0, gitoxide-core v0.37.0, gitoxide v0.35.0, safety bump 14 crates ([`095c673`](https://github.com/GitoxideLabs/gitoxide/commit/095c6739b2722a8b9af90776b435ef2da454c0e6))
  - Prepare changelogs prior to release ([`5755271`](https://github.com/GitoxideLabs/gitoxide/commit/57552717f46f96c35ba4ddc0a64434354ef845e9))
  - Merge pull request #1341 from szepeviktor/typos ([`55f379b`](https://github.com/GitoxideLabs/gitoxide/commit/55f379bc47065822d078393d83d30c0835a89782))
  - Fix typos ([`f72ecce`](https://github.com/GitoxideLabs/gitoxide/commit/f72ecce45babcad2a0c9b73c79d01ff502907a57))
  - Merge branch 'add-topo-walk' ([`b590a9d`](https://github.com/GitoxideLabs/gitoxide/commit/b590a9d2b6a273f76f0320d2b9fe1f679c08f549))
  - Thanks clippy ([`7f6bee5`](https://github.com/GitoxideLabs/gitoxide/commit/7f6bee5452ee01638f89a0cec2d4ee2a6f0d0136))
  - Merge branch 'status' ([`45edd2e`](https://github.com/GitoxideLabs/gitoxide/commit/45edd2ea66035adf526cb2f617873dcba60a2a9a))
  - Merge pull request #1337 from blinxen/main ([`52efa90`](https://github.com/GitoxideLabs/gitoxide/commit/52efa90a2570e55aa266f0b6911a4c1dfcdd0f72))
  - [gix-config] Run parse::tests::section::size_of_events only on 64 bit architectures ([`0ce06a6`](https://github.com/GitoxideLabs/gitoxide/commit/0ce06a696d738fdfc151a0ff1ad6e41130ebddd5))
  - Display path of included configuration file that couldn't be opened. ([`a5168aa`](https://github.com/GitoxideLabs/gitoxide/commit/a5168aae699dca825cc0c33c0044f5465f20b02e))
  - Release gix-date v0.8.5, gix-hash v0.14.2, gix-trace v0.1.8, gix-utils v0.1.11, gix-features v0.38.1, gix-actor v0.31.0, gix-validate v0.8.4, gix-object v0.42.0, gix-path v0.10.7, gix-glob v0.16.2, gix-quote v0.4.12, gix-attributes v0.22.2, gix-command v0.3.6, gix-filter v0.11.0, gix-fs v0.10.1, gix-chunk v0.4.8, gix-commitgraph v0.24.2, gix-hashtable v0.5.2, gix-revwalk v0.13.0, gix-traverse v0.38.0, gix-worktree-stream v0.11.0, gix-archive v0.11.0, gix-config-value v0.14.6, gix-tempfile v13.1.1, gix-lock v13.1.1, gix-ref v0.43.0, gix-sec v0.10.6, gix-config v0.36.0, gix-prompt v0.8.4, gix-url v0.27.2, gix-credentials v0.24.2, gix-ignore v0.11.2, gix-bitmap v0.2.11, gix-index v0.31.0, gix-worktree v0.32.0, gix-diff v0.42.0, gix-discover v0.31.0, gix-pathspec v0.7.1, gix-dir v0.2.0, gix-macros v0.1.4, gix-mailmap v0.23.0, gix-negotiate v0.13.0, gix-pack v0.49.0, gix-odb v0.59.0, gix-packetline v0.17.4, gix-transport v0.41.2, gix-protocol v0.44.2, gix-revision v0.27.0, gix-refspec v0.23.0, gix-status v0.7.0, gix-submodule v0.10.0, gix-worktree-state v0.9.0, gix v0.60.0, safety bump 26 crates ([`b050327`](https://github.com/GitoxideLabs/gitoxide/commit/b050327e76f234b19be921b78b7b28e034319fdb))
  - Prepare changelogs prior to release ([`52c3bbd`](https://github.com/GitoxideLabs/gitoxide/commit/52c3bbd36b9e94a0f3a78b4ada84d0c08eba27f6))
  - Merge branch 'status' ([`3e5c974`](https://github.com/GitoxideLabs/gitoxide/commit/3e5c974dd62ac134711c6c2f5a5490187a6ea55e))
  - Fix lints for nightly, and clippy ([`f8ce3d0`](https://github.com/GitoxideLabs/gitoxide/commit/f8ce3d0721b6a53713a9392f2451874f520bc44c))
  - Fix docs for gix-config _by() methods. ([`e09a4ec`](https://github.com/GitoxideLabs/gitoxide/commit/e09a4ecf4d6ae342abddd037d9beabad496ec326))
  - Fixup! cargo fmt ([`e5f815a`](https://github.com/GitoxideLabs/gitoxide/commit/e5f815a3ffc284f20a92edd3fca57b7ab60c6d30))
  - Fixup! gix-config now uses a Key trait rather than Into<&BStr> ([`29e470b`](https://github.com/GitoxideLabs/gitoxide/commit/29e470b88356dbc11be4a5922269043d333f9089))
  - Use .as_refs() in gix-config to avoid unnecessary monomorphization. ([`819d7eb`](https://github.com/GitoxideLabs/gitoxide/commit/819d7ebf043d5129ef27726297a78b918c42b771))
  - Cargo fmt ([`b3556b2`](https://github.com/GitoxideLabs/gitoxide/commit/b3556b2237f4fd8298999fd6ba08a411c3a9471c))
  - Key trait docs. ([`096fd12`](https://github.com/GitoxideLabs/gitoxide/commit/096fd1215bacfaa8c798c2746716eecb1b655ac6))
  - Update gix-config setters. ([`ba3bf65`](https://github.com/GitoxideLabs/gitoxide/commit/ba3bf65808fbde44254e55955110ad43c9baedc5))
  - Gix-config now uses a Key trait rather than Into<&BStr> ([`6281e1a`](https://github.com/GitoxideLabs/gitoxide/commit/6281e1ac140c939b046ac88d536f16e076a3206c))

</details>

## 0.36.0 (2024-03-14)

A maintenance release without user-facing changes.

## 0.35.0 (2024-02-25)

A maintenance release without user-facing changes.

### Bug Fixes (BREAKING)

- <csr-id-c71d16e45ea4ed68b76a43a7ed653d73f3672878/> greatly reduce peak memory usage when reading files.
  Previously it was possible to cause a memory consumption of 2.5GB
  by merely reading a specifically tuned configuration file sized a little
  less than 1MB, a massive 2500x amplification.
  
  Data structures have been optimized and premature optimizations removed
  in favor of much more efficient memory usage.
  
  Now the same file causes a 36MB peak memory usage, still quite a lot,
  but also ~70x less than before.

### Bug Fixes

- <csr-id-b382f76a4ace08a6e743b292c4f2c383dfd94e8f/> assure excessive amounts of newlines can't lead to amplification.
  Now we won't read more than 1024 newlines in a row, which leads to
  a protection from specifically crafted configuration files which
  can amplify themselves when large amounts of edits happen on them.
  
  If somebody where to create a lot of sections based on one that
  has a huge amount of newlines before it, this whitespace would
  be retained with each new section, causing huge files to be created
  in memory that cause great delays when writing the file back
  and re-reading it.
  
  Maybe there would have been a way to avoid copying excessive amounts
  of whitespace when altering a section, or maybe one could also
  have adjusted the fuzz-test that found it [1].
  This would, however, have been much harder and time-consuming to
  implement for dubious value.

### Chore

- <csr-id-3bd09ef120945a9669321ea856db4079a5dab930/> change `rust-version` manifest field back to 1.65.
  They didn't actually need to be higher to work, and changing them
  unecessarily can break downstream CI.
  
  Let's keep this value as low as possible, and only increase it when
  more recent features are actually used.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 33 commits contributed to the release.
- 58 days passed between releases.
- 3 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Thanks Clippy

<csr-read-only-do-not-edit/>

[Clippy](https://github.com/rust-lang/rust-clippy) helped 1 time to make code idiomatic. 

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-date v0.8.4, gix-utils v0.1.10, gix-actor v0.30.1, gix-object v0.41.1, gix-path v0.10.6, gix-glob v0.16.1, gix-quote v0.4.11, gix-attributes v0.22.1, gix-command v0.3.5, gix-filter v0.10.0, gix-commitgraph v0.24.1, gix-worktree-stream v0.10.0, gix-archive v0.10.0, gix-config-value v0.14.5, gix-ref v0.42.0, gix-sec v0.10.5, gix-config v0.35.0, gix-prompt v0.8.3, gix-url v0.27.1, gix-credentials v0.24.1, gix-ignore v0.11.1, gix-index v0.30.0, gix-worktree v0.31.0, gix-diff v0.41.0, gix-discover v0.30.0, gix-pathspec v0.7.0, gix-dir v0.1.0, gix-pack v0.48.0, gix-odb v0.58.0, gix-transport v0.41.1, gix-protocol v0.44.1, gix-revision v0.26.1, gix-refspec v0.22.1, gix-status v0.6.0, gix-submodule v0.9.0, gix-worktree-state v0.8.0, gix v0.59.0, gix-fsck v0.3.0, gitoxide-core v0.36.0, gitoxide v0.34.0, safety bump 10 crates ([`45b4470`](https://github.com/GitoxideLabs/gitoxide/commit/45b447045bc826f252129c300c531acde2652c64))
  - Prepare changelogs prior to release ([`f2e111f`](https://github.com/GitoxideLabs/gitoxide/commit/f2e111f768fc1bc6182355261c20b63610cffec7))
  - Merge pull request #1290 from epage/winnow ([`a663e9f`](https://github.com/GitoxideLabs/gitoxide/commit/a663e9fcdb5a3aedc9200da77ebae17d5c3e7135))
  - Update winnow to 0.6 ([`e175b20`](https://github.com/GitoxideLabs/gitoxide/commit/e175b20d431faa6859fbcc52f78400e50f91cad1))
  - Update winnow to 0.5.40 ([`516e105`](https://github.com/GitoxideLabs/gitoxide/commit/516e105db5f22e1483b4b8a886cc4f3929ad7f6a))
  - Merge branch 'dirwalk' ([`face359`](https://github.com/GitoxideLabs/gitoxide/commit/face359443ba33e8985ec1525d5ec38b743ea7a9))
  - Adjust gitignore files with precious declarations ([`ae86a6a`](https://github.com/GitoxideLabs/gitoxide/commit/ae86a6a206074b85ff1eba32aea9c8b40c087b17))
  - Adjust test expectations to work with latest Rust version ([`53e9b4e`](https://github.com/GitoxideLabs/gitoxide/commit/53e9b4e385315270b5a6d6bf8aafce76914ed84c))
  - Thanks clippy ([`13d5602`](https://github.com/GitoxideLabs/gitoxide/commit/13d5602faa58aa6f520ebc6003ed54bc9c844f2b))
  - Merge branch 'tempfile-permissions' ([`7b44c7f`](https://github.com/GitoxideLabs/gitoxide/commit/7b44c7ff1dc0b8875214d2673c7f52948cf04ff0))
  - Release gix-tempfile v13.1.0, gix-lock v13.1.0, safety bump 12 crates ([`8430442`](https://github.com/GitoxideLabs/gitoxide/commit/84304427dfe4d170c7732161b126961719f70059))
  - Merge pull request #1267 from epage/winnow ([`69cb78b`](https://github.com/GitoxideLabs/gitoxide/commit/69cb78bd865a372c580b386766d7b61e5ca9303a))
  - Move off deprecated fold_repeat ([`b7ca4b2`](https://github.com/GitoxideLabs/gitoxide/commit/b7ca4b200fdcbd6c382a2a4a0e6e425e53d085c1))
  - Update from winnow 0.5.31 to 0.5.36 ([`9470554`](https://github.com/GitoxideLabs/gitoxide/commit/94705546cf0e4c8e38bcc96999cfa79cd8ee1acd))
  - Release gix-path v0.10.5 ([`b8cba96`](https://github.com/GitoxideLabs/gitoxide/commit/b8cba96ce57f8b6b0067d6a8cf3e37eaf280a238))
  - Assure the fuzzer can't construct expensive values ([`3edf0fe`](https://github.com/GitoxideLabs/gitoxide/commit/3edf0fe0e5e35aca8859e3f57bdc164ff20c780b))
  - Release gix-utils v0.1.9, gix-features v0.38.0, gix-actor v0.30.0, gix-object v0.41.0, gix-path v0.10.4, gix-glob v0.16.0, gix-attributes v0.22.0, gix-command v0.3.3, gix-packetline-blocking v0.17.3, gix-filter v0.9.0, gix-fs v0.10.0, gix-commitgraph v0.24.0, gix-revwalk v0.12.0, gix-traverse v0.37.0, gix-worktree-stream v0.9.0, gix-archive v0.9.0, gix-config-value v0.14.4, gix-tempfile v13.0.0, gix-lock v13.0.0, gix-ref v0.41.0, gix-sec v0.10.4, gix-config v0.34.0, gix-url v0.27.0, gix-credentials v0.24.0, gix-ignore v0.11.0, gix-index v0.29.0, gix-worktree v0.30.0, gix-diff v0.40.0, gix-discover v0.29.0, gix-mailmap v0.22.0, gix-negotiate v0.12.0, gix-pack v0.47.0, gix-odb v0.57.0, gix-pathspec v0.6.0, gix-packetline v0.17.3, gix-transport v0.41.0, gix-protocol v0.44.0, gix-revision v0.26.0, gix-refspec v0.22.0, gix-status v0.5.0, gix-submodule v0.8.0, gix-worktree-state v0.7.0, gix v0.58.0, safety bump 39 crates ([`eb6aa8f`](https://github.com/GitoxideLabs/gitoxide/commit/eb6aa8f502314f886fc4ea3d52ab220763968208))
  - Prepare changelogs prior to release ([`6a2e0be`](https://github.com/GitoxideLabs/gitoxide/commit/6a2e0bebfdf012dc2ed0ff2604086081f2a0f96d))
  - Limit the amount of work done to avoid the creation of huge file when fuzzing the section API ([`4138902`](https://github.com/GitoxideLabs/gitoxide/commit/4138902242affac8a61b6b650417401d1f18f34e))
  - Release gix-trace v0.1.7, gix-features v0.37.2, gix-commitgraph v0.23.2, gix-traverse v0.36.2, gix-index v0.28.2 ([`b6c04c8`](https://github.com/GitoxideLabs/gitoxide/commit/b6c04c87b426bf36a059df8dc52b56d384b27b79))
  - Assure excessive amounts of newlines can't lead to amplification. ([`b382f76`](https://github.com/GitoxideLabs/gitoxide/commit/b382f76a4ace08a6e743b292c4f2c383dfd94e8f))
  - Merge branch 'fix-fuzzer' ([`17a81c7`](https://github.com/GitoxideLabs/gitoxide/commit/17a81c731e72e51c7a7492bd5f11ee40697e8deb))
  - Add test for memory usage in worse-case scenario ([`6bb407f`](https://github.com/GitoxideLabs/gitoxide/commit/6bb407fe2bdc98a3a34172932642f1eff8c4c576))
  - Greatly reduce peak memory usage when reading files. ([`c71d16e`](https://github.com/GitoxideLabs/gitoxide/commit/c71d16e45ea4ed68b76a43a7ed653d73f3672878))
  - Optimize gix-config fuzzer performance ([`36f4d92`](https://github.com/GitoxideLabs/gitoxide/commit/36f4d925a1bbc39a64f4b964711698fa485ce980))
  - Merge branch 'fuzz-gix-config' ([`34e4a16`](https://github.com/GitoxideLabs/gitoxide/commit/34e4a16949710aa10dd5ab6c253016d14109d541))
  - Add gix_config::File fuzzer dictionary ([`2420547`](https://github.com/GitoxideLabs/gitoxide/commit/242054716f825fd33ae1bbb6553f5975c42c7bee))
  - Fuzz more of mutable gix_config::File API ([`9cdb461`](https://github.com/GitoxideLabs/gitoxide/commit/9cdb461deaf736e39f34551a447c3a280b32f003))
  - Release gix-date v0.8.3, gix-hash v0.14.1, gix-trace v0.1.6, gix-features v0.37.1, gix-actor v0.29.1, gix-validate v0.8.3, gix-object v0.40.1, gix-path v0.10.3, gix-glob v0.15.1, gix-quote v0.4.10, gix-attributes v0.21.1, gix-command v0.3.2, gix-packetline-blocking v0.17.2, gix-utils v0.1.8, gix-filter v0.8.1, gix-fs v0.9.1, gix-chunk v0.4.7, gix-commitgraph v0.23.1, gix-hashtable v0.5.1, gix-revwalk v0.11.1, gix-traverse v0.36.1, gix-worktree-stream v0.8.1, gix-archive v0.8.1, gix-config-value v0.14.3, gix-tempfile v12.0.1, gix-lock v12.0.1, gix-ref v0.40.1, gix-sec v0.10.3, gix-config v0.33.1, gix-prompt v0.8.2, gix-url v0.26.1, gix-credentials v0.23.1, gix-ignore v0.10.1, gix-bitmap v0.2.10, gix-index v0.28.1, gix-worktree v0.29.1, gix-diff v0.39.1, gix-discover v0.28.1, gix-macros v0.1.3, gix-mailmap v0.21.1, gix-negotiate v0.11.1, gix-pack v0.46.1, gix-odb v0.56.1, gix-pathspec v0.5.1, gix-packetline v0.17.2, gix-transport v0.40.1, gix-protocol v0.43.1, gix-revision v0.25.1, gix-refspec v0.21.1, gix-status v0.4.1, gix-submodule v0.7.1, gix-worktree-state v0.6.1, gix v0.57.1 ([`972241f`](https://github.com/GitoxideLabs/gitoxide/commit/972241f1904944e8b6e84c6aa1649a49be7a85c3))
  - Merge branch 'msrv' ([`8c492d7`](https://github.com/GitoxideLabs/gitoxide/commit/8c492d7b7e6e5d520b1e3ffeb489eeb88266aa75))
  - Change `rust-version` manifest field back to 1.65. ([`3bd09ef`](https://github.com/GitoxideLabs/gitoxide/commit/3bd09ef120945a9669321ea856db4079a5dab930))
  - Merge branch 'fuzz-gix-config' ([`ce44fe3`](https://github.com/GitoxideLabs/gitoxide/commit/ce44fe3f04fdcd01ba1d98165194431c918a80b1))
  - Refactor gix-config fuzzer ([`fee6bde`](https://github.com/GitoxideLabs/gitoxide/commit/fee6bde224ea6ee668fa5816642b767c80879985))

</details>

## 0.34.0 (2024-01-20)

### Bug Fixes

- <csr-id-b382f76a4ace08a6e743b292c4f2c383dfd94e8f/> assure excessive amounts of newlines can't lead to amplification.
  Now we won't read more than 1024 newlines in a row, which leads to
  a protection from specifically crafted configuration files which
  can amplify themselves when large amounts of edits happen on them.
  
  If somebody where to create a lot of sections based on one that
  has a huge amount of newlines before it, this whitespace would
  be retained with each new section, causing huge files to be created
  in memory that cause great delays when writing the file back
  and re-reading it.
  
  Maybe there would have been a way to avoid copying excessive amounts
  of whitespace when altering a section, or maybe one could also
  have adjusted the fuzz-test that found it [1].
  This would, however, have been much harder and time-consuming to
  implement for dubious value.

### Bug Fixes (BREAKING)

- <csr-id-c71d16e45ea4ed68b76a43a7ed653d73f3672878/> greatly reduce peak memory usage when reading files.
  Previously it was possible to cause a memory consumption of 2.5GB
  by merely reading a specifically tuned configuration file sized a little
  less than 1MB, a massive 2500x amplification.
  
  Data structures have been optimized and premature optimizations removed
  in favor of much more efficient memory usage.
  
  Now the same file causes a 36MB peak memory usage, still quite a lot,
  but also ~70x less than before.

## 0.33.1 (2023-12-30)

<csr-id-3bd09ef120945a9669321ea856db4079a5dab930/>

## 0.33.0 (2023-12-29)

<csr-id-aea89c3ad52f1a800abb620e9a4701bdf904ff7d/>
<csr-id-14460020ff5f5c6f1d5c4089d35d7d6932604d14/>
<csr-id-ebc051c1d470bbb063deb9ff57ba058b93f1e8a3/>

### New Features

- <csr-id-8053710e2940ced8ab8a7805de3bb94408352a9e/> Fuzz more of the gix-config api
- <csr-id-6738955949d82a66c070dcb65e368652898bd1d2/> `GIT_CONFIG_NOSYSTEM` now also affects the installation directory.
  It makes sense to consider it part of the 'system', and allows for proper
  isolation of `gix` operations, for example in tests.
  
  This is also a fix, as previously it checked for `...NO_SYSTEM`, instead of `NOSYSTEM`.

### Bug Fixes

- <csr-id-1fe600e72911c2f27b20be312b2e805451e7d58c/> assure that `GIT_CONFIG_NOSYTEM` is treated as boolean.
  That way, it can also be deactivated, which is exactly what `git`
  does.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 28 commits contributed to the release over the course of 22 calendar days.
- 23 days passed between releases.
- 6 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Thanks Clippy

<csr-read-only-do-not-edit/>

[Clippy](https://github.com/rust-lang/rust-clippy) helped 1 time to make code idiomatic. 

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-date v0.8.2, gix-hash v0.14.0, gix-trace v0.1.5, gix-features v0.37.0, gix-actor v0.29.0, gix-validate v0.8.2, gix-object v0.40.0, gix-path v0.10.2, gix-glob v0.15.0, gix-quote v0.4.9, gix-attributes v0.21.0, gix-command v0.3.1, gix-packetline-blocking v0.17.1, gix-utils v0.1.7, gix-filter v0.8.0, gix-fs v0.9.0, gix-chunk v0.4.6, gix-commitgraph v0.23.0, gix-hashtable v0.5.0, gix-revwalk v0.11.0, gix-traverse v0.36.0, gix-worktree-stream v0.8.0, gix-archive v0.8.0, gix-config-value v0.14.2, gix-tempfile v12.0.0, gix-lock v12.0.0, gix-ref v0.40.0, gix-sec v0.10.2, gix-config v0.33.0, gix-prompt v0.8.1, gix-url v0.26.0, gix-credentials v0.23.0, gix-ignore v0.10.0, gix-bitmap v0.2.9, gix-index v0.28.0, gix-worktree v0.29.0, gix-diff v0.39.0, gix-discover v0.28.0, gix-macros v0.1.2, gix-mailmap v0.21.0, gix-negotiate v0.11.0, gix-pack v0.46.0, gix-odb v0.56.0, gix-pathspec v0.5.0, gix-packetline v0.17.1, gix-transport v0.40.0, gix-protocol v0.43.0, gix-revision v0.25.0, gix-refspec v0.21.0, gix-status v0.4.0, gix-submodule v0.7.0, gix-worktree-state v0.6.0, gix v0.57.0, gix-fsck v0.2.0, gitoxide-core v0.35.0, gitoxide v0.33.0, safety bump 40 crates ([`e1aae19`](https://github.com/GitoxideLabs/gitoxide/commit/e1aae191d7421c748913c92e2c5883274331dd20))
  - Prepare changelogs of next release ([`e78a92b`](https://github.com/GitoxideLabs/gitoxide/commit/e78a92bfeda168b2f35bb7ba9a94175cdece12f2))
  - Merge branch 'maintenance' ([`4454c9d`](https://github.com/GitoxideLabs/gitoxide/commit/4454c9d66c32a1de75a66639016c73edbda3bd34))
  - Upgrade MSRV to v1.70 ([`aea89c3`](https://github.com/GitoxideLabs/gitoxide/commit/aea89c3ad52f1a800abb620e9a4701bdf904ff7d))
  - Thanks clippy ([`d38d1cc`](https://github.com/GitoxideLabs/gitoxide/commit/d38d1cc1aa3402629a0f182324e3310e730ce3f2))
  - Merge branch 'fix-config' ([`7ddf948`](https://github.com/GitoxideLabs/gitoxide/commit/7ddf948302c4a5b9783a5c589b0e783a739e30a1))
  - Remove unused imports ([`f89e6c4`](https://github.com/GitoxideLabs/gitoxide/commit/f89e6c4f620752f012ab6872df5439e1fed918e2))
  - Merge branch 'fuzz-gix-config' ([`0f71709`](https://github.com/GitoxideLabs/gitoxide/commit/0f717092313391ad663a41bf1a898d9970188db2))
  - Add corpus builder for config ([`27490d9`](https://github.com/GitoxideLabs/gitoxide/commit/27490d989971559a38e03f5819f990d57a57f16b))
  - Fuzz more of gix_config::File ([`c6d1635`](https://github.com/GitoxideLabs/gitoxide/commit/c6d1635b0ebb136b0ed7815a2a94386d554dc5fd))
  - Merge branch 'gix-config-fix' ([`b6d4e99`](https://github.com/GitoxideLabs/gitoxide/commit/b6d4e993b90e3fed4a9e27b6ccaa2f56c4e12ed8))
  - Disable CI fuzzing while it's broken ([`75f48d6`](https://github.com/GitoxideLabs/gitoxide/commit/75f48d6b3643b915d1538383291167f8e66bcaa1))
  - Reproduce fuzzed issue leading to stack-overflow, and fix it. ([`90219cd`](https://github.com/GitoxideLabs/gitoxide/commit/90219cd87742cd0a94fe7c4b7c9d8639e68adbdf))
  - Merge branch 'gix-config' ([`7917c13`](https://github.com/GitoxideLabs/gitoxide/commit/7917c13258d7765e06cf30ab2cbe9fcb8c2f6619))
  - Remove `file_section` test in favor of integrating reasonsable tests with `file`. ([`64a4a75`](https://github.com/GitoxideLabs/gitoxide/commit/64a4a75942e7737c2ef94edab0f593f92e58f373))
  - Add a fuzz harness for File ([`1446002`](https://github.com/GitoxideLabs/gitoxide/commit/14460020ff5f5c6f1d5c4089d35d7d6932604d14))
  - Add fuzzer for file::Section ([`ebc051c`](https://github.com/GitoxideLabs/gitoxide/commit/ebc051c1d470bbb063deb9ff57ba058b93f1e8a3))
  - Merge pull request #1186 from silvergasp/fuzz-gix-config ([`f5a0296`](https://github.com/GitoxideLabs/gitoxide/commit/f5a0296cec2eab00dc62922f3780966438cf2a2a))
  - Fuzz more of the gix-config api ([`8053710`](https://github.com/GitoxideLabs/gitoxide/commit/8053710e2940ced8ab8a7805de3bb94408352a9e))
  - Merge branch 'main' into fix-1183 ([`1691ba6`](https://github.com/GitoxideLabs/gitoxide/commit/1691ba669537f4a39ebb0891747dc509a6aedbef))
  - Release gix-ref v0.39.1 ([`c1cfe6e`](https://github.com/GitoxideLabs/gitoxide/commit/c1cfe6e4ab0d97ca98e93e1c01d9afa3b2c9a351))
  - Merge branch 'archive-handling' ([`7549559`](https://github.com/GitoxideLabs/gitoxide/commit/7549559fcbf42249939f41fd7aa34b4449eb1fec))
  - Check all git-lfs managed files into the repository ([`35439de`](https://github.com/GitoxideLabs/gitoxide/commit/35439defd2d71779d4b3795b7652cde18ff11150))
  - Merge branch '32bit' ([`ff1542c`](https://github.com/GitoxideLabs/gitoxide/commit/ff1542cedf3072a8c7c493d454aef5cc61de6d4c))
  - Assure that `GIT_CONFIG_NOSYTEM` is treated as boolean. ([`1fe600e`](https://github.com/GitoxideLabs/gitoxide/commit/1fe600e72911c2f27b20be312b2e805451e7d58c))
  - Release gix-config v0.32.1 ([`cd26fd8`](https://github.com/GitoxideLabs/gitoxide/commit/cd26fd8babb023286ed9f6a6c71a06575de8d246))
  - Merge branch 'adjustments-for-cargo' ([`56588a9`](https://github.com/GitoxideLabs/gitoxide/commit/56588a9b3e97665f1dd4c11dc74a692f35abba60))
  - `GIT_CONFIG_NOSYSTEM` now also affects the installation directory. ([`6738955`](https://github.com/GitoxideLabs/gitoxide/commit/6738955949d82a66c070dcb65e368652898bd1d2))

</details>

## 0.32.1 (2023-12-07)

### New Features

- <csr-id-6738955949d82a66c070dcb65e368652898bd1d2/> `GIT_CONFIG_NOSYSTEM` now also affects the installation directory.
  It makes sense to consider it part of the 'system', and allows for proper
  isolation of `gix` operations, for example in tests.
  
  This is also a fix, as previously it checked for `...NO_SYSTEM`, instead of `NOSYSTEM`.

## 0.32.0 (2023-12-06)

A maintenance release without user-facing changes.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 8 commits contributed to the release.
- 55 days passed between releases.
- 0 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-date v0.8.1, gix-hash v0.13.2, gix-trace v0.1.4, gix-features v0.36.1, gix-actor v0.28.1, gix-validate v0.8.1, gix-object v0.39.0, gix-path v0.10.1, gix-glob v0.14.1, gix-quote v0.4.8, gix-attributes v0.20.1, gix-command v0.3.0, gix-packetline-blocking v0.17.0, gix-utils v0.1.6, gix-filter v0.7.0, gix-fs v0.8.1, gix-chunk v0.4.5, gix-commitgraph v0.22.1, gix-hashtable v0.4.1, gix-revwalk v0.10.0, gix-traverse v0.35.0, gix-worktree-stream v0.7.0, gix-archive v0.7.0, gix-config-value v0.14.1, gix-tempfile v11.0.1, gix-lock v11.0.1, gix-ref v0.39.0, gix-sec v0.10.1, gix-config v0.32.0, gix-prompt v0.8.0, gix-url v0.25.2, gix-credentials v0.22.0, gix-ignore v0.9.1, gix-bitmap v0.2.8, gix-index v0.27.0, gix-worktree v0.28.0, gix-diff v0.38.0, gix-discover v0.27.0, gix-macros v0.1.1, gix-mailmap v0.20.1, gix-negotiate v0.10.0, gix-pack v0.45.0, gix-odb v0.55.0, gix-pathspec v0.4.1, gix-packetline v0.17.0, gix-transport v0.39.0, gix-protocol v0.42.0, gix-revision v0.24.0, gix-refspec v0.20.0, gix-status v0.3.0, gix-submodule v0.6.0, gix-worktree-state v0.5.0, gix v0.56.0, gix-fsck v0.1.0, gitoxide-core v0.34.0, gitoxide v0.32.0, safety bump 27 crates ([`55d386a`](https://github.com/GitoxideLabs/gitoxide/commit/55d386a2448aba1dd22c73fb63b3fd5b3a8401c9))
  - Prepare changelogs prior to release ([`d3dcbe5`](https://github.com/GitoxideLabs/gitoxide/commit/d3dcbe5c4e3a004360d02fbfb74a8fad52f19b5e))
  - Upgrade to `winnow` 0.5.24 ([`abcfb65`](https://github.com/GitoxideLabs/gitoxide/commit/abcfb659786425ec09eff6b644cd2ad36b7d6bc4))
  - J fmt ([`51c7abc`](https://github.com/GitoxideLabs/gitoxide/commit/51c7abc65f368b1b2bd3d82473793d3cd4fcbad5))
  - Merge branch 'check-cfg' ([`5a0d93e`](https://github.com/GitoxideLabs/gitoxide/commit/5a0d93e7522564d126c34ce5d569f9a385698513))
  - Replace all docsrs config by the document-features feature ([`bb3224c`](https://github.com/GitoxideLabs/gitoxide/commit/bb3224c25abf6df50286b3bbdf2cdef01e9eeca1))
  - Merge branch 'size-optimization' ([`c0e72fb`](https://github.com/GitoxideLabs/gitoxide/commit/c0e72fbadc0a494f47a110aebb46462d7b9f5664))
  - Remove CHANGELOG.md from all packages ([`b65a80b`](https://github.com/GitoxideLabs/gitoxide/commit/b65a80b05c9372e752e7e67fcc5c073f71da164a))

</details>

## 0.31.0 (2023-10-12)

A maintenance release without user-facing changes.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 3 commits contributed to the release over the course of 6 calendar days.
- 18 days passed between releases.
- 0 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Thanks Clippy

<csr-read-only-do-not-edit/>

[Clippy](https://github.com/rust-lang/rust-clippy) helped 1 time to make code idiomatic. 

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-hash v0.13.1, gix-features v0.36.0, gix-actor v0.28.0, gix-object v0.38.0, gix-glob v0.14.0, gix-attributes v0.20.0, gix-command v0.2.10, gix-filter v0.6.0, gix-fs v0.8.0, gix-commitgraph v0.22.0, gix-revwalk v0.9.0, gix-traverse v0.34.0, gix-worktree-stream v0.6.0, gix-archive v0.6.0, gix-tempfile v11.0.0, gix-lock v11.0.0, gix-ref v0.38.0, gix-config v0.31.0, gix-url v0.25.0, gix-credentials v0.21.0, gix-diff v0.37.0, gix-discover v0.26.0, gix-ignore v0.9.0, gix-index v0.26.0, gix-mailmap v0.20.0, gix-negotiate v0.9.0, gix-pack v0.44.0, gix-odb v0.54.0, gix-pathspec v0.4.0, gix-packetline v0.16.7, gix-transport v0.37.0, gix-protocol v0.41.0, gix-revision v0.23.0, gix-refspec v0.19.0, gix-worktree v0.27.0, gix-status v0.2.0, gix-submodule v0.5.0, gix-worktree-state v0.4.0, gix v0.55.0, safety bump 37 crates ([`68e5432`](https://github.com/GitoxideLabs/gitoxide/commit/68e54326e527a55dd5b5079921fc251615833040))
  - Prepare changelogs prior to release ([`1347a54`](https://github.com/GitoxideLabs/gitoxide/commit/1347a54f84599d8f0aa935d6e64b16c2298d25cf))
  - Thanks clippy ([`345712d`](https://github.com/GitoxideLabs/gitoxide/commit/345712dcdfddcccc630bbfef2ed4f461b21550d3))

</details>

## 0.30.0 (2023-09-24)

<csr-id-db0c4017142fd25d26d1c6860972b1ac84b24a6e/>

### Bug Fixes (BREAKING)

- <csr-id-072ee32f693a31161cd6a843da6582d13efbb20b/> use `dyn` trait where possible.
  This reduces compile time due to avoiding duplication.

### New Features

- <csr-id-2b8d09f785f471aa12fc6793f0ea40c1f8d9ea4a/> remove `log` dependency in favor of `gix-trace`

### Commit Statistics

<csr-read-only-do-not-edit/>

- 13 commits contributed to the release over the course of 33 calendar days.
- 33 days passed between releases.
- 3 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-features v0.35.0, gix-actor v0.27.0, gix-object v0.37.0, gix-glob v0.13.0, gix-attributes v0.19.0, gix-filter v0.5.0, gix-fs v0.7.0, gix-commitgraph v0.21.0, gix-revwalk v0.8.0, gix-traverse v0.33.0, gix-worktree-stream v0.5.0, gix-archive v0.5.0, gix-tempfile v10.0.0, gix-lock v10.0.0, gix-ref v0.37.0, gix-config v0.30.0, gix-url v0.24.0, gix-credentials v0.20.0, gix-diff v0.36.0, gix-discover v0.25.0, gix-ignore v0.8.0, gix-index v0.25.0, gix-mailmap v0.19.0, gix-negotiate v0.8.0, gix-pack v0.43.0, gix-odb v0.53.0, gix-pathspec v0.3.0, gix-transport v0.37.0, gix-protocol v0.40.0, gix-revision v0.22.0, gix-refspec v0.18.0, gix-status v0.1.0, gix-submodule v0.4.0, gix-worktree v0.26.0, gix-worktree-state v0.3.0, gix v0.54.0, gitoxide-core v0.32.0, gitoxide v0.30.0, safety bump 37 crates ([`7891fb1`](https://github.com/GitoxideLabs/gitoxide/commit/7891fb17348ec2f4c997665f9a25be36e2713da4))
  - Prepare changelogs prior to release ([`8a60d5b`](https://github.com/GitoxideLabs/gitoxide/commit/8a60d5b80877c213c3b646d3061e8a33e0e433ec))
  - Merge branch 'path-config' ([`9c528dc`](https://github.com/GitoxideLabs/gitoxide/commit/9c528dc8282c8b2f3a023e523dccdd0f7a711e61))
  - Add more test cases to pin behaviour around string and path handling. ([`db0c401`](https://github.com/GitoxideLabs/gitoxide/commit/db0c4017142fd25d26d1c6860972b1ac84b24a6e))
  - Release gix-date v0.8.0, gix-hash v0.13.0, gix-features v0.34.0, gix-actor v0.26.0, gix-object v0.36.0, gix-path v0.10.0, gix-glob v0.12.0, gix-attributes v0.18.0, gix-packetline-blocking v0.16.6, gix-filter v0.4.0, gix-fs v0.6.0, gix-commitgraph v0.20.0, gix-hashtable v0.4.0, gix-revwalk v0.7.0, gix-traverse v0.32.0, gix-worktree-stream v0.4.0, gix-archive v0.4.0, gix-config-value v0.14.0, gix-tempfile v9.0.0, gix-lock v9.0.0, gix-ref v0.36.0, gix-sec v0.10.0, gix-config v0.29.0, gix-prompt v0.7.0, gix-url v0.23.0, gix-credentials v0.19.0, gix-diff v0.35.0, gix-discover v0.24.0, gix-ignore v0.7.0, gix-index v0.24.0, gix-macros v0.1.0, gix-mailmap v0.18.0, gix-negotiate v0.7.0, gix-pack v0.42.0, gix-odb v0.52.0, gix-pathspec v0.2.0, gix-packetline v0.16.6, gix-transport v0.36.0, gix-protocol v0.39.0, gix-revision v0.21.0, gix-refspec v0.17.0, gix-submodule v0.3.0, gix-worktree v0.25.0, gix-worktree-state v0.2.0, gix v0.53.0, safety bump 39 crates ([`8bd0456`](https://github.com/GitoxideLabs/gitoxide/commit/8bd045676bb2cdc02624ab93e73ff8518064ca38))
  - Prepare changelogs for release ([`375db06`](https://github.com/GitoxideLabs/gitoxide/commit/375db06a8442378c3f7a922fae38e2a6694d9d04))
  - Merge branch 'optimizations' ([`6135a5e`](https://github.com/GitoxideLabs/gitoxide/commit/6135a5ea8709646f01da62939a59dd3a9750e007))
  - Optimize internal `gix` usage for faster compile time ([`9d33e2f`](https://github.com/GitoxideLabs/gitoxide/commit/9d33e2f5c6a1c370654ef0db90b29c0a023dcf3d))
  - Remove `log` dependency in favor of `gix-trace` ([`2b8d09f`](https://github.com/GitoxideLabs/gitoxide/commit/2b8d09f785f471aa12fc6793f0ea40c1f8d9ea4a))
  - Merge branch `dyn`ification ([`f658fcc`](https://github.com/GitoxideLabs/gitoxide/commit/f658fcc52dc2200ae34ca53dc10be97fb9012057))
  - Use `dyn` trait where possible. ([`072ee32`](https://github.com/GitoxideLabs/gitoxide/commit/072ee32f693a31161cd6a843da6582d13efbb20b))
  - Thanks clippy ([`5044c3b`](https://github.com/GitoxideLabs/gitoxide/commit/5044c3b87456cf58ebfbbd00f23c9ba671cb290c))
  - Merge branch 'gix-submodule' ([`363ee77`](https://github.com/GitoxideLabs/gitoxide/commit/363ee77400805f473c9ad66eadad9214e7ab66f4))

</details>

## 0.29.0 (2023-09-08)

### New Features

- <csr-id-2b8d09f785f471aa12fc6793f0ea40c1f8d9ea4a/> remove `log` dependency in favor of `gix-trace`

### Bug Fixes (BREAKING)

- <csr-id-072ee32f693a31161cd6a843da6582d13efbb20b/> use `dyn` trait where possible.
  This reduces compile time due to avoiding duplication.

## 0.28.0 (2023-08-22)

<csr-id-ef54aab9e5521add4154ee8d902d62612a9d8d4a/>

### Bug Fixes (BREAKING)

- <csr-id-d091c78aa863180ea304cd4e0b60a2193a82a546/> `File::push_section()` is now infallible.
  Previously it used a `Result` even though it couldn't fail anywhere.

### Bug Fixes

- <csr-id-c51c8daee1ab54130ae3ed83ce67d08f01c4881a/> fix incorrect s/git-config/gix-config/
  3a861c8f049f6502d3bcbdac752659aa1aeda46a just blindly replaced any
  occurence of "git-config" or "git_config" with "gix-config"/"gix_config".
  
  There is no such thing as a gix-config file.
  gix-config is a git-config file parser.
- <csr-id-66dadf807f41aa9e828639c52a7d220bf4f3df72/> regression that could cause non-linear parsing behaviour.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 51 commits contributed to the release.
- 31 days passed between releases.
- 4 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-date v0.7.3, gix-hash v0.12.0, gix-features v0.33.0, gix-actor v0.25.0, gix-object v0.35.0, gix-path v0.9.0, gix-glob v0.11.0, gix-quote v0.4.7, gix-attributes v0.17.0, gix-command v0.2.9, gix-packetline-blocking v0.16.5, gix-filter v0.3.0, gix-fs v0.5.0, gix-commitgraph v0.19.0, gix-hashtable v0.3.0, gix-revwalk v0.6.0, gix-traverse v0.31.0, gix-worktree-stream v0.3.0, gix-archive v0.3.0, gix-config-value v0.13.0, gix-tempfile v8.0.0, gix-lock v8.0.0, gix-ref v0.35.0, gix-sec v0.9.0, gix-config v0.28.0, gix-prompt v0.6.0, gix-url v0.22.0, gix-credentials v0.18.0, gix-diff v0.34.0, gix-discover v0.23.0, gix-ignore v0.6.0, gix-bitmap v0.2.7, gix-index v0.22.0, gix-mailmap v0.17.0, gix-negotiate v0.6.0, gix-pack v0.41.0, gix-odb v0.51.0, gix-pathspec v0.1.0, gix-packetline v0.16.5, gix-transport v0.35.0, gix-protocol v0.38.0, gix-revision v0.20.0, gix-refspec v0.16.0, gix-submodule v0.2.0, gix-worktree v0.24.0, gix-worktree-state v0.1.0, gix v0.52.0, gitoxide-core v0.31.0, gitoxide v0.29.0, safety bump 41 crates ([`30b2761`](https://github.com/GitoxideLabs/gitoxide/commit/30b27615047692d3ced1b2d9c2ac15a80f79fbee))
  - Update changelogs prior to release ([`f23ea88`](https://github.com/GitoxideLabs/gitoxide/commit/f23ea8828f2d9ba7559973daca388c9591bcc5fc))
  - Merge branch 'gix-submodule' ([`8f3f358`](https://github.com/GitoxideLabs/gitoxide/commit/8f3f358800f1fe77d7ba7ebd396a90b692d3c0c1))
  - More cleanup of test crates ([`73c685a`](https://github.com/GitoxideLabs/gitoxide/commit/73c685a67debcfa26a940f37bbca69cb3a4af57e))
  - Just fmt ([`0d258f4`](https://github.com/GitoxideLabs/gitoxide/commit/0d258f40afcd848509e2b0c7c264e9f346ed1726))
  - Switch `nom` to `winnow` in remaining uses in `gix-object`, `gix-ref`, and `gix-actor` for ~20% more performance. ([`ef54aab`](https://github.com/GitoxideLabs/gitoxide/commit/ef54aab9e5521add4154ee8d902d62612a9d8d4a))
  - Upgrade `winnow` to latest patch release ([`8c41848`](https://github.com/GitoxideLabs/gitoxide/commit/8c4184817e4e4364c34badc8ff0a71c6ae952efd))
  - Merge pull request #988 from not-my-profile/fix-gix-config-sub ([`7735047`](https://github.com/GitoxideLabs/gitoxide/commit/7735047198bd7cc5059ca338f5c2147dd273f711))
  - Fix incorrect s/git-config/gix-config/ ([`c51c8da`](https://github.com/GitoxideLabs/gitoxide/commit/c51c8daee1ab54130ae3ed83ce67d08f01c4881a))
  - Regression that could cause non-linear parsing behaviour. ([`66dadf8`](https://github.com/GitoxideLabs/gitoxide/commit/66dadf807f41aa9e828639c52a7d220bf4f3df72))
  - Further clarify the expectation after changing is_err() assertion to is_ok() ([`a743c5d`](https://github.com/GitoxideLabs/gitoxide/commit/a743c5d9828d8d3cf621b0f89d5b61083cf8ff04))
  - Propogate value errors to user ([`0f9af3f`](https://github.com/GitoxideLabs/gitoxide/commit/0f9af3fc904315fae61cfc2900a3f456ec81ffc2))
  - Improve config performance on degenerate cases ([`5366f79`](https://github.com/GitoxideLabs/gitoxide/commit/5366f79ff67bcef506d25c3ac0f4b53c8d822e82))
  - Improve inner loop of config value parsing ([`e208362`](https://github.com/GitoxideLabs/gitoxide/commit/e20836267101a3142e79ce89e5666f006503596f))
  - Upgrade to Winnow 0.5 ([`3f8c91f`](https://github.com/GitoxideLabs/gitoxide/commit/3f8c91fa463fbb53d54b2bf359e0dee7387afa00))
  - Switch gix to winnow 0.3 ([`ee75de1`](https://github.com/GitoxideLabs/gitoxide/commit/ee75de1e6035305fc23bdef2522ae5081272ac82))
  - Add fuzz-issue for reproduction ([`510192e`](https://github.com/GitoxideLabs/gitoxide/commit/510192e0e5750bdfe461d701b3e124c03f22b7d9))
  - Release gix-glob v0.10.2, gix-date v0.7.2, gix-validate v0.8.0, gix-object v0.34.0, gix-ref v0.34.0, gix-config v0.27.0, gix-commitgraph v0.18.2, gix-revwalk v0.5.0, gix-revision v0.19.0, gix-refspec v0.15.0, gix-submodule v0.1.0, safety bump 18 crates ([`4604f83`](https://github.com/GitoxideLabs/gitoxide/commit/4604f83ef238dc07c85aaeae097399b67f3cfd0c))
  - Prepare changelogs prior to release of `gix-submodule` ([`f3c4311`](https://github.com/GitoxideLabs/gitoxide/commit/f3c43110e8d5f16cf87e50821044d8b3edbae235))
  - Merge branch 'submodules' ([`b629f8a`](https://github.com/GitoxideLabs/gitoxide/commit/b629f8a774931d58c0a9b124fa75f85807c6c5d1))
  - `File::push_section()` is now infallible. ([`d091c78`](https://github.com/GitoxideLabs/gitoxide/commit/d091c78aa863180ea304cd4e0b60a2193a82a546))
  - Merge branch 'dev-on-linux' ([`6b4a303`](https://github.com/GitoxideLabs/gitoxide/commit/6b4a30330fe49fc97daa73f55bf56580cc0597aa))
  - Fix various tests to run properly on linux ([`ef8ccd9`](https://github.com/GitoxideLabs/gitoxide/commit/ef8ccd9d16143d37155d063747c69cade80f162d))
  - Release gix-actor v0.24.2, gix-object v0.33.2, gix-ref v0.33.3, gix-config v0.26.2, gix-prompt v0.5.5, gix-odb v0.50.2, gix-transport v0.34.2, gix-protocol v0.37.0, gix-worktree v0.23.1, gix v0.51.0, safety bump 3 crates ([`231ac1c`](https://github.com/GitoxideLabs/gitoxide/commit/231ac1c6ad5ca9a84dbeb0dee14bfbf2fef1ae1e))
  - Prepare additional changelogs ([`db63815`](https://github.com/GitoxideLabs/gitoxide/commit/db6381522395a0de047118e81df5cd3cbeb862b9))
  - Prepare changelogs ([`e4d2890`](https://github.com/GitoxideLabs/gitoxide/commit/e4d2890a85bf60e9cdb4016dddfab3c4dccbe75e))
  - Merge branch 'config' ([`daf3389`](https://github.com/GitoxideLabs/gitoxide/commit/daf338989e7d75d41efb1345ed95ee2a13c97007))
  - Minor refactor ([`224121b`](https://github.com/GitoxideLabs/gitoxide/commit/224121b036a48c18ad859600ea9315d55150c0dd))
  - Make clippy happy ([`1a1e2f5`](https://github.com/GitoxideLabs/gitoxide/commit/1a1e2f5efa7719908bb612e0534379e522b740bb))
  - Pull newline counting out of inner loop ([`beac408`](https://github.com/GitoxideLabs/gitoxide/commit/beac4083447e836d139bd4d092596fbc636a40a2))
  - Remove value_impl's explicit start index tracking ([`63552ee`](https://github.com/GitoxideLabs/gitoxide/commit/63552eea5377f5bd4672f1783dd7b36886698e62))
  - Remove value_impl's explicit end index tracking ([`8db009c`](https://github.com/GitoxideLabs/gitoxide/commit/8db009ca9a19bebccaeacb5f992d05d89893b57b))
  - Upgrade to winnow 0.5 ([`fe997c8`](https://github.com/GitoxideLabs/gitoxide/commit/fe997c8a32b0a1dc3ad3613fe8dd48a987c3a5bf))
  - Remove error creation shorthand ([`8581d25`](https://github.com/GitoxideLabs/gitoxide/commit/8581d25dc9208bb7e32104c0320a5334572d7404))
  - Simplify value_impl escape parsing ([`9e6ba0f`](https://github.com/GitoxideLabs/gitoxide/commit/9e6ba0f6f7064f7ee28ef4f3fab492e5294e54a6))
  - Clarify value_impl index handling ([`b790948`](https://github.com/GitoxideLabs/gitoxide/commit/b790948da0499ee776e23ca359d08347b97cabab))
  - Flatten value_impl ([`5fc1096`](https://github.com/GitoxideLabs/gitoxide/commit/5fc109633b7c9736323084beaa0e97ce5ef1e08b))
  - Normalize parser lifetimes ([`083efbc`](https://github.com/GitoxideLabs/gitoxide/commit/083efbc0b37b45401663074964e3f911400a065e))
  - Simplify section ([`5f2b68e`](https://github.com/GitoxideLabs/gitoxide/commit/5f2b68ec6743cbca3472d2935e5445e897fa5218))
  - Simplify section_header ([`0fe3854`](https://github.com/GitoxideLabs/gitoxide/commit/0fe385484da0d999115cc760fd4b0353e5a31ff6))
  - Simplify sub_section parsing ([`d2e06c8`](https://github.com/GitoxideLabs/gitoxide/commit/d2e06c878c2b7270a936ac225aa93e207355e86c))
  - Simplify simpler parsers ([`edb4e04`](https://github.com/GitoxideLabs/gitoxide/commit/edb4e048ba973b2c0a4410d62cc3e5723ec64597))
  - Simplify error creation ([`bdcd379`](https://github.com/GitoxideLabs/gitoxide/commit/bdcd379da821cd232cf8844d104d06901d8da450))
  - Prepare for winnow 0.5 upgrade ([`42ae766`](https://github.com/GitoxideLabs/gitoxide/commit/42ae76691eab6b5ca77354a3358e0f95b8694d34))
  - Move off deprecated parsers ([`b0287a8`](https://github.com/GitoxideLabs/gitoxide/commit/b0287a8ba8a5024350dd48e37f6fc626003382cb))
  - Upgrade to winnow 0.4 ([`a639994`](https://github.com/GitoxideLabs/gitoxide/commit/a6399948f37d5c39f15340f26acb08bb36ae247f))
  - Prepare for winnow 0.4 upgrade ([`cfc642a`](https://github.com/GitoxideLabs/gitoxide/commit/cfc642a0d1ddee4c1f38758af269bc43496ffbf1))
  - Move off of remaining deprecated parsers ([`18bee03`](https://github.com/GitoxideLabs/gitoxide/commit/18bee03bf3a1ad4c0800ece97414553e3a6a50cb))
  - Switch to Parser inherent parsers ([`6ac1b37`](https://github.com/GitoxideLabs/gitoxide/commit/6ac1b377a0d0c1b0ddabc13f3dbe5db3716a4234))
  - Switch to type-native winnow parsers ([`5b3ae94`](https://github.com/GitoxideLabs/gitoxide/commit/5b3ae94503151d33e1bae60dd82fc32bad7154b0))
  - Switch gix-config to winnow 0.3 ([`3d9ae21`](https://github.com/GitoxideLabs/gitoxide/commit/3d9ae21f97e50129576473a2682a10b793b356de))

</details>

## 0.27.0 (2023-08-07)

### Bug Fixes (BREAKING)

- <csr-id-d091c78aa863180ea304cd4e0b60a2193a82a546/> `File::push_section()` is now infallible.
  Previously it used a `Result` even though it couldn't fail anywhere.

## 0.26.2 (2023-08-02)

The parsing switches from `nom` to `winnow`, which eases maintenance and improves performances.

## 0.26.1 (2023-07-22)

A maintenance release without user-facing changes.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 12 commits contributed to the release over the course of 30 calendar days.
- 30 days passed between releases.
- 0 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-config v0.26.1, gix v0.50.0 ([`d34a4ea`](https://github.com/GitoxideLabs/gitoxide/commit/d34a4ea27cd83b916c84cf15e1c05da35576db5e))
  - Fix gix-config dependency versions ([`dbeb68d`](https://github.com/GitoxideLabs/gitoxide/commit/dbeb68da2348bf555cc959fc60d255da9f50eda5))
  - Release gix-features v0.32.0, gix-actor v0.24.0, gix-glob v0.10.0, gix-attributes v0.15.0, gix-commitgraph v0.18.0, gix-config-value v0.12.4, gix-fs v0.4.0, gix-object v0.33.0, gix-ref v0.33.0, gix-config v0.26.0, gix-command v0.2.7, gix-url v0.21.0, gix-credentials v0.17.0, gix-diff v0.33.0, gix-discover v0.22.0, gix-filter v0.1.0, gix-ignore v0.5.0, gix-revwalk v0.4.0, gix-traverse v0.30.0, gix-index v0.21.0, gix-mailmap v0.16.0, gix-negotiate v0.5.0, gix-pack v0.40.0, gix-odb v0.50.0, gix-transport v0.34.0, gix-protocol v0.36.0, gix-revision v0.18.0, gix-refspec v0.14.0, gix-worktree v0.22.0, gix v0.49.0 ([`68ae3ff`](https://github.com/GitoxideLabs/gitoxide/commit/68ae3ff9d642ec56f088a6a682a073dc16f4e8ca))
  - Adjust package versions (by cargo-smart-release) ([`c70e54f`](https://github.com/GitoxideLabs/gitoxide/commit/c70e54f163c312c87753a506eeaad462e8579bfb))
  - Prepare changelogs prior to release ([`e4dded0`](https://github.com/GitoxideLabs/gitoxide/commit/e4dded05138562f9737a7dcfb60570c55769486d))
  - Thanks clippy ([`3ef32af`](https://github.com/GitoxideLabs/gitoxide/commit/3ef32af9bf477cbc60d24da8bb3f15d20976e9e0))
  - Release gix-glob v0.9.1, gix-attributes v0.14.1, gix-config-value v0.12.3, gix-ref v0.32.1, gix-sec v0.8.3, gix-config v0.25.1, gix-url v0.20.1, gix-credentials v0.16.1, gix-discover v0.21.1, gix-ignore v0.4.1, gix-pack v0.39.1, gix-odb v0.49.1, gix-worktree v0.21.1, gix v0.48.0 ([`69c6a36`](https://github.com/GitoxideLabs/gitoxide/commit/69c6a36ba14cbef129deebda9fd8870005fefa17))
  - Prepare changelogs prior to release ([`c143cf4`](https://github.com/GitoxideLabs/gitoxide/commit/c143cf48ee1885467e3e9262a3f8823a1247bfe0))
  - Align usage of `gix-path` across all crates ([`73c1292`](https://github.com/GitoxideLabs/gitoxide/commit/73c1292be393986c4a1adde1400abf551e850da0))
  - Release gix-date v0.7.0, gix-trace v0.1.2, gix-actor v0.23.0, gix-commitgraph v0.17.1, gix-utils v0.1.4, gix-object v0.32.0, gix-ref v0.32.0, gix-config v0.25.0, gix-diff v0.32.0, gix-discover v0.21.0, gix-hashtable v0.2.3, gix-revwalk v0.3.0, gix-traverse v0.29.0, gix-index v0.20.0, gix-mailmap v0.15.0, gix-negotiate v0.4.0, gix-pack v0.39.0, gix-odb v0.49.0, gix-protocol v0.35.0, gix-revision v0.17.0, gix-refspec v0.13.0, gix-worktree v0.21.0, gix v0.48.0, safety bump 20 crates ([`27e8c18`](https://github.com/GitoxideLabs/gitoxide/commit/27e8c18db5a9a21843381c116a8ed6d9f681b3f8))
  - Prepare changelogs prior to release ([`00f96fb`](https://github.com/GitoxideLabs/gitoxide/commit/00f96fb3110a8f81a1bd0d74c757c15b8773c6f6))
  - Upgrade criterion ([`285ce12`](https://github.com/GitoxideLabs/gitoxide/commit/285ce12c5564db3917923791729641383789fe89))

</details>

## 0.26.0 (2023-07-19)

A maintenance release without user-facing changes.

## 0.25.1 (2023-06-29)

A maintenance release without user-facing changes.

## 0.25.0 (2023-06-29)

A maintenance release without user-facing changes.

## 0.24.0 (2023-06-22)

<csr-id-bcad5c22049d56a25ef69d6c7a3344e78f9a1d4d/>

### Commit Statistics

<csr-read-only-do-not-edit/>

- 6 commits contributed to the release over the course of 10 calendar days.
- 16 days passed between releases.
- 1 commit was understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-date v0.6.0, gix-hash v0.11.3, gix-trace v0.1.1, gix-features v0.31.0, gix-actor v0.22.0, gix-path v0.8.2, gix-glob v0.9.0, gix-quote v0.4.5, gix-attributes v0.14.0, gix-chunk v0.4.3, gix-commitgraph v0.17.0, gix-config-value v0.12.2, gix-fs v0.3.0, gix-tempfile v7.0.0, gix-utils v0.1.3, gix-lock v7.0.0, gix-validate v0.7.6, gix-object v0.31.0, gix-ref v0.31.0, gix-sec v0.8.2, gix-config v0.24.0, gix-command v0.2.6, gix-prompt v0.5.2, gix-url v0.20.0, gix-credentials v0.16.0, gix-diff v0.31.0, gix-discover v0.20.0, gix-hashtable v0.2.2, gix-ignore v0.4.0, gix-bitmap v0.2.5, gix-revwalk v0.2.0, gix-traverse v0.28.0, gix-index v0.19.0, gix-mailmap v0.14.0, gix-negotiate v0.3.0, gix-pack v0.38.0, gix-odb v0.48.0, gix-packetline v0.16.3, gix-transport v0.33.0, gix-protocol v0.34.0, gix-revision v0.16.0, gix-refspec v0.12.0, gix-worktree v0.20.0, gix v0.47.0, gitoxide-core v0.29.0, gitoxide v0.27.0, safety bump 30 crates ([`ea9f942`](https://github.com/GitoxideLabs/gitoxide/commit/ea9f9424e777f10da0e33bb9ffbbefd01c4c5a74))
  - Prepare changelogs prior to release ([`18b0a37`](https://github.com/GitoxideLabs/gitoxide/commit/18b0a371941aa2d4d62512437d5daa351ba99ffd))
  - Merge branch 'corpus' ([`aa16c8c`](https://github.com/GitoxideLabs/gitoxide/commit/aa16c8ce91452a3e3063cf1cf0240b6014c4743f))
  - Change MSRV to 1.65 ([`4f635fc`](https://github.com/GitoxideLabs/gitoxide/commit/4f635fc4429350bae2582d25de86429969d28f30))
  - Merge branch 'help-874-redundant-closures' ([`fe59956`](https://github.com/GitoxideLabs/gitoxide/commit/fe59956ad667303a923d7cfd9ffd72283df41d78))
  - Add `clippy::redundant-closure-for-method-calls` lint ([`bcad5c2`](https://github.com/GitoxideLabs/gitoxide/commit/bcad5c22049d56a25ef69d6c7a3344e78f9a1d4d))

</details>

## 0.23.0 (2023-06-06)

<csr-id-dbc6cbb4363c2532f81b0bd6e351c4577bb9e9a3/>

### Commit Statistics

<csr-read-only-do-not-edit/>

- 10 commits contributed to the release over the course of 38 calendar days.
- 40 days passed between releases.
- 1 commit was understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-date v0.5.1, gix-hash v0.11.2, gix-features v0.30.0, gix-actor v0.21.0, gix-path v0.8.1, gix-glob v0.8.0, gix-quote v0.4.4, gix-attributes v0.13.0, gix-chunk v0.4.2, gix-commitgraph v0.16.0, gix-config-value v0.12.1, gix-fs v0.2.0, gix-tempfile v6.0.0, gix-utils v0.1.2, gix-lock v6.0.0, gix-validate v0.7.5, gix-object v0.30.0, gix-ref v0.30.0, gix-sec v0.8.1, gix-config v0.23.0, gix-command v0.2.5, gix-prompt v0.5.1, gix-url v0.19.0, gix-credentials v0.15.0, gix-diff v0.30.0, gix-discover v0.19.0, gix-hashtable v0.2.1, gix-ignore v0.3.0, gix-bitmap v0.2.4, gix-traverse v0.26.0, gix-index v0.17.0, gix-mailmap v0.13.0, gix-revision v0.15.0, gix-negotiate v0.2.0, gix-pack v0.36.0, gix-odb v0.46.0, gix-packetline v0.16.2, gix-transport v0.32.0, gix-protocol v0.33.0, gix-refspec v0.11.0, gix-worktree v0.18.0, gix v0.45.0, safety bump 29 crates ([`9a9fa96`](https://github.com/GitoxideLabs/gitoxide/commit/9a9fa96fa8a722bddc5c3b2270b0edf8f6615141))
  - Prepare changelogs prior to release ([`8f15cec`](https://github.com/GitoxideLabs/gitoxide/commit/8f15cec1ec7d5a9d56bb158f155011ef2bb3539b))
  - Merge branch 'fix-docs' ([`420553a`](https://github.com/GitoxideLabs/gitoxide/commit/420553a10d780e0b2dc466cac120989298a5f187))
  - Cleaning up documentation ([`2578e57`](https://github.com/GitoxideLabs/gitoxide/commit/2578e576bfa365d194a23a1fb0bf09be230873de))
  - Merge branch 'auto-clippy' ([`dbf8aa1`](https://github.com/GitoxideLabs/gitoxide/commit/dbf8aa19d19109195d0274928eae4b94f248cd88))
  - Auto-fix as many 'range-plus-one' lints as possible ([`4795fcf`](https://github.com/GitoxideLabs/gitoxide/commit/4795fcf6adb06b792592a1b11a3f071e9d47b1ac))
  - Merge branch 'main' into auto-clippy ([`3ef5c90`](https://github.com/GitoxideLabs/gitoxide/commit/3ef5c90aebce23385815f1df674c1d28d58b4b0d))
  - Merge pull request #864 from nyurik/lint-fmt ([`279dc09`](https://github.com/GitoxideLabs/gitoxide/commit/279dc09446f41d7f1d76350fbfafb444e53cd7da))
  - Inline format args ([`dbc6cbb`](https://github.com/GitoxideLabs/gitoxide/commit/dbc6cbb4363c2532f81b0bd6e351c4577bb9e9a3))
  - Release gix-ref v0.29.1 ([`13e01f5`](https://github.com/GitoxideLabs/gitoxide/commit/13e01f5742ed2121f00f4b16c1df0cce5e7708ef))

</details>

## 0.22.0 (2023-04-27)

A maintenance release without user-facing changes.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 3 commits contributed to the release.
- 1 day passed between releases.
- 0 commits were understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-path v0.8.0, gix-glob v0.7.0, gix-attributes v0.12.0, gix-config-value v0.12.0, gix-ref v0.29.0, gix-sec v0.8.0, gix-config v0.22.0, gix-prompt v0.5.0, gix-url v0.18.0, gix-credentials v0.14.0, gix-discover v0.18.0, gix-ignore v0.2.0, gix-pack v0.35.0, gix-odb v0.45.0, gix-transport v0.31.0, gix-protocol v0.32.0, gix-refspec v0.10.1, gix-worktree v0.17.0, gix v0.44.1 ([`7ebc9f7`](https://github.com/GitoxideLabs/gitoxide/commit/7ebc9f734ec4371dd27daa568c0244185bb49eb5))
  - Prepare changelogs prior to release ([`0135158`](https://github.com/GitoxideLabs/gitoxide/commit/013515897215400539bfd53c25548bd054186ba6))
  - Bump gix-path v0.8.0, safety bump 20 crates (gix set to 0.44.1 manually) ([`43ebaf2`](https://github.com/GitoxideLabs/gitoxide/commit/43ebaf267557218865862538ffc7bdf00558492f))

</details>

## 0.21.0 (2023-04-26)

### Documentation

- <csr-id-02c4659984fa6423bc76cc4980a143edaba8ace0/> fix minor typos
- <csr-id-cc48c35d0ecf35824910c5b6ecc62fe9b2aff1b5/> fix minor typos

### Bug Fixes

- <csr-id-13edfe96696636c30040ec81ebc4e235ac689429/> use `home` in `env::home_dir()`
- <csr-id-da9009f807acfe50000724589853a112fc5ab9a4/> Use `gix-path` for obtaining some shared directories as base for path generation.
  This will make system wide configuration available on windows at least when using the migw builds.
- <csr-id-d1bd513f27e17787eb223f7b0521f954c518153e/> $HOME detection on windows
- <csr-id-603776ecf487ef087d25774d74e49465177aa370/> binary config output parsing can now deal with quotes on windows.
  Previously we would return paths that contained quotes.
  Note that we don't properly unquote C-style strings
  (which this is: https://github.com/git/git/blob/d9d677b2d8cc5f70499db04e633ba7a400f64cbf/builtin/config.c#L197)
  thinking that the git-binary configuration paths are well-known and don't need the complete decoding.
  If so, this is already implemented in `gix_quote::ansi_c::undo()`.

### New Features (BREAKING)

- <csr-id-b83ee366a3c65c717beb587ad809268f1c54b8ad/> Rename `serde1` cargo feature to `serde` and use the weak-deps cargo capability.
  With it it's possible to not automatically declare all optional dependencies externally visible
  features, and thus re-use feature names that oterwise are also a crate name.
  
  Previously I thought that `serde1` is for future-proofing and supporting multiple serde versions
  at the same time. However, it's most definitely a burden I wouldn't want anyway, so using
  `serde` seems to be the way to go into the future.
- <csr-id-e55f4ee230ed3164df5145c7a2b212464bb9db99/> allow to ignore IO errors when reading configuration files.
  Sometimes, IO errors can occour consistently when reading from certain
  paths (on Windows, really), and it should be possible to not only see
  which path that is but also to ignore them entirely.
  
  Now IO errors contain the path of the failed configuration file.
  There is also a new option flag to ignore errors (off by default).

### Commit Statistics

<csr-read-only-do-not-edit/>

- 41 commits contributed to the release.
- 64 days passed between releases.
- 8 commits were understood as [conventional](https://www.conventionalcommits.org).
- 2 unique issues were worked on: [#790](https://github.com/GitoxideLabs/gitoxide/issues/790), [#814](https://github.com/GitoxideLabs/gitoxide/issues/814)

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **[#790](https://github.com/GitoxideLabs/gitoxide/issues/790)**
  - Binary config output parsing can now deal with quotes on windows. ([`603776e`](https://github.com/GitoxideLabs/gitoxide/commit/603776ecf487ef087d25774d74e49465177aa370))
  - Allow to ignore IO errors when reading configuration files. ([`e55f4ee`](https://github.com/GitoxideLabs/gitoxide/commit/e55f4ee230ed3164df5145c7a2b212464bb9db99))
- **[#814](https://github.com/GitoxideLabs/gitoxide/issues/814)**
  - Rename `serde1` cargo feature to `serde` and use the weak-deps cargo capability. ([`b83ee36`](https://github.com/GitoxideLabs/gitoxide/commit/b83ee366a3c65c717beb587ad809268f1c54b8ad))
- **Uncategorized**
  - Release gix-hash v0.11.1, gix-path v0.7.4, gix-glob v0.6.0, gix-attributes v0.11.0, gix-config-value v0.11.0, gix-fs v0.1.1, gix-tempfile v5.0.3, gix-utils v0.1.1, gix-lock v5.0.1, gix-object v0.29.1, gix-ref v0.28.0, gix-sec v0.7.0, gix-config v0.21.0, gix-prompt v0.4.0, gix-url v0.17.0, gix-credentials v0.13.0, gix-diff v0.29.0, gix-discover v0.17.0, gix-hashtable v0.2.0, gix-ignore v0.1.0, gix-bitmap v0.2.3, gix-traverse v0.25.0, gix-index v0.16.0, gix-mailmap v0.12.0, gix-pack v0.34.0, gix-odb v0.44.0, gix-packetline v0.16.0, gix-transport v0.30.0, gix-protocol v0.31.0, gix-revision v0.13.0, gix-refspec v0.10.0, gix-worktree v0.16.0, gix v0.44.0, safety bump 7 crates ([`91134a1`](https://github.com/GitoxideLabs/gitoxide/commit/91134a11c8ba0e942f692488ec9bce9fa1086324))
  - Prepare changelogs prior to release ([`30a1a71`](https://github.com/GitoxideLabs/gitoxide/commit/30a1a71f36f24faac0e0b362ffdfedea7f9cdbf1))
  - Merge branch 'utkarshgupta137/main' ([`74cb5ee`](https://github.com/GitoxideLabs/gitoxide/commit/74cb5ee03d7a5fbba312c0a5c782489a6fc039a7))
  - Use `home` in `env::home_dir()` ([`13edfe9`](https://github.com/GitoxideLabs/gitoxide/commit/13edfe96696636c30040ec81ebc4e235ac689429))
  - Release gix-utils v0.1.0, gix-hash v0.11.0, gix-date v0.5.0, gix-features v0.29.0, gix-actor v0.20.0, gix-object v0.29.0, gix-archive v0.1.0, gix-fs v0.1.0, safety bump 25 crates ([`8dbd0a6`](https://github.com/GitoxideLabs/gitoxide/commit/8dbd0a60557a85acfa231800a058cbac0271a8cf))
  - Merge branch 'main' into dev ([`cdef398`](https://github.com/GitoxideLabs/gitoxide/commit/cdef398c4a3bd01baf0be2c27a3f77a400172b0d))
  - Rename the serde1 feature to serde ([`19338d9`](https://github.com/GitoxideLabs/gitoxide/commit/19338d934b6712b7d6bd3fa3b2e4189bf7e6c8a1))
  - Merge branch 'main' into dev ([`23ee47f`](https://github.com/GitoxideLabs/gitoxide/commit/23ee47fb24c197f8437bd426544b2aa74e005bdc))
  - Merge branch 'worktree-stack' ([`3d47919`](https://github.com/GitoxideLabs/gitoxide/commit/3d47919c1a2f83fc7c1fd7ae590d098057a22626))
  - Use `gix-path` for obtaining some shared directories as base for path generation. ([`da9009f`](https://github.com/GitoxideLabs/gitoxide/commit/da9009f807acfe50000724589853a112fc5ab9a4))
  - Merge branch 'patch-1' ([`d0052c1`](https://github.com/GitoxideLabs/gitoxide/commit/d0052c13cabcde8058177d2439053b50ea5adbfc))
  - Upgrade various dependencies ([`f9ad837`](https://github.com/GitoxideLabs/gitoxide/commit/f9ad83712deb53e0f8ac2be3cd35df8edcc5253c))
  - Upgrade serial-test to v2 ([`6932017`](https://github.com/GitoxideLabs/gitoxide/commit/69320174685e72940cd0fe600c94abb948a62bdd))
  - Release gix-path v0.7.3, gix-config-value v0.10.2, gix-config v0.20.1, gix-discover v0.16.2, gix-index v0.15.1, gix-odb v0.43.1, gix-packetline v0.15.1, gix-protocol v0.30.2, gix-worktree v0.15.2, gix v0.43.1 ([`38eed1d`](https://github.com/GitoxideLabs/gitoxide/commit/38eed1d06e7cbb8fbcd54b2cad3163ca45e0baf1))
  - Merge branch 'pascalkuthe/main' ([`d47cebe`](https://github.com/GitoxideLabs/gitoxide/commit/d47cebe3b23080c45829cb307b867220e3af20db))
  - Refactor ([`d1e5e12`](https://github.com/GitoxideLabs/gitoxide/commit/d1e5e12d54f79c030325860838c1cfadac1a7ac5))
  - $HOME detection on windows ([`d1bd513`](https://github.com/GitoxideLabs/gitoxide/commit/d1bd513f27e17787eb223f7b0521f954c518153e))
  - Fix minor typos ([`02c4659`](https://github.com/GitoxideLabs/gitoxide/commit/02c4659984fa6423bc76cc4980a143edaba8ace0))
  - Fix minor typos ([`cc48c35`](https://github.com/GitoxideLabs/gitoxide/commit/cc48c35d0ecf35824910c5b6ecc62fe9b2aff1b5))
  - Release gix-ref v0.27.2 ([`e965b18`](https://github.com/GitoxideLabs/gitoxide/commit/e965b18aedcf13ec4538bc7bc700269a56ca615e))
  - Be sure to clear the buffer after an intermediate read error happened and we ignore it. ([`877951a`](https://github.com/GitoxideLabs/gitoxide/commit/877951aa0009ab5e2a814c95f4c5d3662305cb27))
  - Release gix-tempfile v5.0.2, gix-validate v0.7.4, gix-config v0.20.0, gix-prompt v0.3.3, gix-diff v0.28.1, gix-discover v0.16.1, gix-pack v0.33.2, gix-transport v0.29.1, gix-protocol v0.30.1, gix-revision v0.12.1, gix-worktree v0.15.1, gix v0.43.0, safety bump gix v0.43.0 ([`5dc1f9f`](https://github.com/GitoxideLabs/gitoxide/commit/5dc1f9f2bcb8b3e147115fcb6f76558e8f48ffef))
  - Prepare changelogs prior to release ([`3016a28`](https://github.com/GitoxideLabs/gitoxide/commit/3016a285f566bdfe7de2774fa6f2254c1b1a2c51))
  - Merge branch 'fix-790' ([`ee36e5b`](https://github.com/GitoxideLabs/gitoxide/commit/ee36e5bb985e9ad90bc382cdd051a8b5295ca18c))
  - Less dependencies for tests (via `serial_test` no default features) ([`8f2accd`](https://github.com/GitoxideLabs/gitoxide/commit/8f2accdf738def9aa4abdf08fc299d0e9807bc3e))
  - Correct more typos with `typos` tool. ([`2321eb9`](https://github.com/GitoxideLabs/gitoxide/commit/2321eb971c2b89551506e2016a3495fafd15b47d))
  - Merge branch 'fix-cred-helper' ([`01277a6`](https://github.com/GitoxideLabs/gitoxide/commit/01277a681e4997896e04567490c572b5af606f35))
  - Release gix-tempfile v5.0.0, gix-lock v5.0.0, gix-ref v0.27.0, gix-config v0.19.0, gix-url v0.16.0, gix-credentials v0.12.0, gix-discover v0.16.0, gix-index v0.15.0, gix-pack v0.33.0, gix-odb v0.43.0, gix-transport v0.28.0, gix-protocol v0.29.0, gix-worktree v0.15.0, gix v0.41.0, safety bump 12 crates ([`29a0870`](https://github.com/GitoxideLabs/gitoxide/commit/29a087043d1feb2f127b065341c8028d0bd0301e))
  - Prepare changelogs prior to release ([`e06f5f5`](https://github.com/GitoxideLabs/gitoxide/commit/e06f5f523e83f4da390eddbebcb9a2d58674587b))
  - Release gix-attributes v0.10.0, gix-ref v0.26.0, gix-config v0.18.0, gix-url v0.15.0, gix-credentials v0.11.0, gix-discover v0.15.0, gix-index v0.14.0, gix-mailmap v0.11.0, gix-odb v0.42.0, gix-transport v0.27.0, gix-protocol v0.28.0, gix-revision v0.12.0, gix-refspec v0.9.0, gix-worktree v0.14.0, gix v0.39.0 ([`93e75fe`](https://github.com/GitoxideLabs/gitoxide/commit/93e75fed454ed8b342231bde4638db90e407ce52))
  - Prepare changelogs prior to release ([`895e482`](https://github.com/GitoxideLabs/gitoxide/commit/895e482badf01e953bb9144001eebd5e1b1c4d84))
  - Release gix-features v0.28.0, gix-actor v0.19.0, gix-object v0.28.0, gix-diff v0.28.0, gix-traverse v0.24.0, gix-pack v0.32.0, safety bump 20 crates ([`0f411e9`](https://github.com/GitoxideLabs/gitoxide/commit/0f411e93ec812592bb9d3a52b751399dd86f76f7))
  - Release gix-tempfile v4.1.0, gix-lock v4.0.0, gix-ref v0.25.0, gix-config v0.17.0, gix-url v0.14.0, gix-credentials v0.10.0, gix-diff v0.27.0, gix-discover v0.14.0, gix-hashtable v0.1.2, gix-bitmap v0.2.2, gix-traverse v0.23.0, gix-index v0.13.0, gix-mailmap v0.10.0, gix-pack v0.31.0, gix-odb v0.41.0, gix-transport v0.26.0, gix-protocol v0.27.0, gix-revision v0.11.0, gix-refspec v0.8.0, gix-worktree v0.13.0, gix v0.38.0, safety bump 6 crates ([`ea9fd1d`](https://github.com/GitoxideLabs/gitoxide/commit/ea9fd1d9b60e1e9e17042e9e37c06525823c40a5))
  - Release gix-features v0.27.0, gix-actor v0.18.0, gix-quote v0.4.3, gix-attributes v0.9.0, gix-object v0.27.0, gix-ref v0.25.0, gix-config v0.17.0, gix-url v0.14.0, gix-credentials v0.10.0, gix-diff v0.27.0, gix-discover v0.14.0, gix-hashtable v0.1.2, gix-bitmap v0.2.2, gix-traverse v0.23.0, gix-index v0.13.0, gix-mailmap v0.10.0, gix-pack v0.31.0, gix-odb v0.41.0, gix-transport v0.26.0, gix-protocol v0.27.0, gix-revision v0.11.0, gix-refspec v0.8.0, gix-worktree v0.13.0, gix v0.38.0 ([`e6cc618`](https://github.com/GitoxideLabs/gitoxide/commit/e6cc6184a7a49dbc2503c1c1bdd3688ca5cec5fe))
  - Adjust manifests prior to release ([`addd789`](https://github.com/GitoxideLabs/gitoxide/commit/addd78958fdd1e54eb702854e96079539d01965a))
  - Prepare changelogs prior to release ([`94c99c7`](https://github.com/GitoxideLabs/gitoxide/commit/94c99c71520f33269cc8dbc26f82a74747cc7e16))
  - Prepare for git-tempfile release ([`56c005b`](https://github.com/GitoxideLabs/gitoxide/commit/56c005b13c44376f71e61781e73c0bf93416d0e4))
  - Make fmt ([`8ef1cb2`](https://github.com/GitoxideLabs/gitoxide/commit/8ef1cb293434c7b9e1fda4a6963368e0435920a9))

</details>

## 0.20.1 (2023-03-30)

### Documentation

- <csr-id-02c4659984fa6423bc76cc4980a143edaba8ace0/> fix minor typos
- <csr-id-cc48c35d0ecf35824910c5b6ecc62fe9b2aff1b5/> fix minor typos

### Bug Fixes

- <csr-id-d1bd513f27e17787eb223f7b0521f954c518153e/> $HOME detection on windows

## 0.20.0 (2023-03-26)

### Bug Fixes

- <csr-id-603776ecf487ef087d25774d74e49465177aa370/> binary config output parsing can now deal with quotes on windows.
  Previously we would return paths that contained quotes.
  Note that we don't properly unquote C-style strings
  (which this is: https://github.com/git/git/blob/d9d677b2d8cc5f70499db04e633ba7a400f64cbf/builtin/config.c#L197)
  thinking that the git-binary configuration paths are well-known and don't need the complete decoding.
  If so, this is already implemented in `gix_quote::ansi_c::undo()`.

### New Features (BREAKING)

- <csr-id-e55f4ee230ed3164df5145c7a2b212464bb9db99/> allow to ignore IO errors when reading configuration files.
  Sometimes, IO errors can occour consistently when reading from certain
  paths (on Windows, really), and it should be possible to not only see
  which path that is but also to ignore them entirely.
  
  Now IO errors contain the path of the failed configuration file.
  There is also a new option flag to ignore errors (off by default).

## 0.19.0 (2023-03-10)

A maintenance release without user-facing changes.

## 0.18.0 (2023-03-04)

A maintenance release without user-facing changes.

## 0.17.0 (2023-03-01)

A maintenance release without user-facing changes.

## 0.16.3 (2023-02-21)

A maintenance release to restore MSRV (1.64) support.

### Bug Fixes

- <csr-id-135d317065aae87af302beb6c26bb6ca8e30b6aa/> compatibility with `bstr` v1.3, use `*.as_bytes()` instead of `.as_ref()`.
  `as_ref()` relies on a known target type which isn't always present. However, once
  there is only one implementation, that's no problem, but when that changes compilation
  fails due to ambiguity.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 6 commits contributed to the release.
- 4 days passed between releases.
- 1 commit was understood as [conventional](https://www.conventionalcommits.org).
- 0 issues like '(#ID)' were seen in commit messages

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **Uncategorized**
  - Release gix-config v0.16.3, gix v0.37.1 ([`a3c283f`](https://github.com/GitoxideLabs/gitoxide/commit/a3c283ff0e3f21cedb3ba7cd464fdfa0f5133af0))
  - Prepare changelogs prior to release ([`362d659`](https://github.com/GitoxideLabs/gitoxide/commit/362d659f946ca1ff2cbf915766113a34a9df97b3))
  - Restore msrv compatibility by removing sole `if let ... else` ([`9160659`](https://github.com/GitoxideLabs/gitoxide/commit/91606597b714a6e9b3a2c071bdb08baeacd6056b))
  - Release gix-date v0.4.3, gix-hash v0.10.3, gix-features v0.26.5, gix-actor v0.17.2, gix-glob v0.5.5, gix-path v0.7.2, gix-quote v0.4.2, gix-attributes v0.8.3, gix-validate v0.7.3, gix-object v0.26.2, gix-ref v0.24.1, gix-config v0.16.2, gix-command v0.2.4, gix-url v0.13.3, gix-credentials v0.9.2, gix-discover v0.13.1, gix-index v0.12.4, gix-mailmap v0.9.3, gix-pack v0.30.3, gix-packetline v0.14.3, gix-transport v0.25.6, gix-protocol v0.26.4, gix-revision v0.10.4, gix-refspec v0.7.3, gix-worktree v0.12.3, gix v0.36.1 ([`9604783`](https://github.com/GitoxideLabs/gitoxide/commit/96047839a20a657a559376b0b14c65aeab96acbd))
  - Compatibility with `bstr` v1.3, use `*.as_bytes()` instead of `.as_ref()`. ([`135d317`](https://github.com/GitoxideLabs/gitoxide/commit/135d317065aae87af302beb6c26bb6ca8e30b6aa))
  - Release gix-glob v0.5.4 ([`c56d336`](https://github.com/GitoxideLabs/gitoxide/commit/c56d3365fde21120cf6101cf34f8b5669804977c))

</details>

## 0.16.2 (2023-02-20)

### Bug Fixes

- <csr-id-135d317065aae87af302beb6c26bb6ca8e30b6aa/> compatibility with `bstr` v1.3, use `*.as_bytes()` instead of `.as_ref()`.
  `as_ref()` relies on a known target type which isn't always present. However, once
  there is only one implementation, that's no problem, but when that changes compilation
  fails due to ambiguity.

## 0.16.1 (2023-02-17)

<csr-id-69ec5940d3f37eb4dace8f1ed7616b5988984d15/>
<csr-id-9cd99337333f5ef4b30e0ec9461fc087699576e6/>
<csr-id-0076dcf9b37f1d633bdad5573b40d34a9fbaba90/>
<csr-id-a8604a237782f8d60a185d4730db57bad81424a6/>
<csr-id-55c00d880535a1f8c37cb7d4405d39ff5a7654a0/>
<csr-id-32d5b3c695d868ba93755123a25b276bfbe55e0a/>
<csr-id-949622e461eb2116393ec6f4633ec0cb2e1695b5/>
<csr-id-bcacfc9bcf19a0339541b24e84de68d95291c62b/>
<csr-id-41f118d2aa560188fd3399d2390aa43794b0af75/>
<csr-id-f7f136dbe4f86e7dee1d54835c420ec07c96cd78/>

A maintenance release without user-facing changes.

### Bug Fixes (BREAKING)

- <csr-id-0c98ec8fc7d8cc3195472a04fde4a681f620725f/> subsections are identified as `&BStr` in entire API.
  Technically they can be any value (except for newlines and unescaped double quotes),
  and these values might be paths and everything that comes with it, like
  illformed UTF8. In order to be able to represent everything that
  git can represent, we don't enforce UTF8 anymore for subsection names.
  
  Note that section names and key names are required to be valid UTF8
  (and even alphanumeric ascii), which makes illformed UTF8 very unlikely
  there.
- <csr-id-a93a156655d640ae63ff7c35b0a1f5d67a5ca20f/> Simplify specifying keys when mutating config values.
- <csr-id-895ce40aabbe6d6af5b681a0d0942303fd6549a2/> `File::rename_section()` with validation of input arguments.
- <csr-id-4a01d983f54a7713dea523f6032cbf5bb2b9dde8/> improve normalization; assure no extra copies are made on query.
  We now return our own content, rather than the originals with their
  lifetimes, meaning we bind lifetimes of returned values to our own
  `File` instance. This allows them to be referenced more often, and
  smarter normalization assures we don't copy in the simple cases
  either.
  
  More tests were added as well.
  This is breaking as lifetime changes can cause distruptions, and
  `values?_as()` was removed as well as it's somewhat duplicate
  to higher-level APIs and it wasn't tested at all.
- <csr-id-c9933c0b0f51d21dc8244b2acc33d7dc8a33f6ce/> Remove `git-config` test utilities from `git-path`.

### New Features (BREAKING)

- <csr-id-2faad43d11283ff06381c51d2466307cfb8736ff/> transfer knowledge about configuration and its usage into the type system.
  That way it's possible to use configuration overrides, even though ultimately being strings,
  in a type-safe manner and leverage code-completion while at it.
  
  In that process, we also change `Repository::(committer|Author)()` to return
  `Option<Result<...>>` to be able to account for date parse errors.
- <csr-id-2b36d99eaf3ed24ce4cb736a3dd48440dc0c73b7/> `File::new_section()` and related now returns their `id` as well.
  That way it's possible to more easily interact with it later, for instance
  when one wants to delete it.
- <csr-id-3d8fa8fef9800b1576beab8a5bc39b821157a5ed/> upgrade edition to 2021 in most crates.
  MSRV for this is 1.56, and we are now at 1.60 so should be compatible.
  This isn't more than a patch release as it should break nobody
  who is adhering to the MSRV, but let's be careful and mark it
  breaking.
  
  Note that `git-features` and `git-pack` are still on edition 2018
  as they make use of a workaround to support (safe) mutable access
  to non-overlapping entries in a slice which doesn't work anymore
  in edition 2021.
- <csr-id-b6cd6ace412b0c0df4bacbe7ed7ef6608f27909c/> `file::SectionMut::push()` now supports values without key-value separator.
  These make a difference as those without `=` are considered boolean
  true.
  Currently pushing onto a section is the only way to write them.
- <csr-id-d003c0f139d61e3bd998a0283a9c7af25a60db02/> Support for `lossy` load mode.
  There is a lot of breaking changes as `file::from_paths::Options` now
  became `file::init::Options`, and the same goes for the error type.
- <csr-id-1ea26d80f392114349d25ebf88a7b260ee822aa1/> add `_filter()` versions to most access methods.
  That way it's possible to filter values by their origin.
  
  Note that the `remove_section()` methods now return the entire
  removed section, not just the body, which yields more information
  than before including section metadata.
- <csr-id-cfd974f46d2cbb99e7784a05f5e358fed0d4bcab/> section names are now validated.
- <csr-id-6ba2f8060768978ad7204e162fb2253ca8843879/> filtering supportort for `parse::Events`.
  That way it's possible to construct Files which are not destined to be
  written back as they only keep events necessary for value access,
  greatly reducing allocations.
- <csr-id-311d4b447daf8d4364670382a20901468748d34d/> change mostily internal uses of [u8] to BString/BStr
- <csr-id-edd226719cd04a480274cb7d983b6d5d8bfdbb13/> Path-interpolation makes `home-dir` configurable.
  That way the caller has full control over how the environment is used,
  which also allows more fine-grained control over which config files
  can be included.
- <csr-id-266d4379e9132fd7dd21e6c8fccb36e125069d6e/> Make `realpath()` easier to use by introducing `realpath_opt()`.
  That way there is consistency about how many symlinks to follow.

### Changed (BREAKING)

- <csr-id-27fb1ce27d2985eb1ee8bee5fffaf759902571fb/> Add `Kind::GitInstallation` for a way to obtain special git-installation configuration paths.
  Note that these are lazily cached as they call the `git` binary.
- <csr-id-99905bacace8aed42b16d43f0f04cae996cb971c/> upgrade `bstr` to `1.0.1`
- <csr-id-2b2357e9cc54539e0dbe7c0e22802f2b884160d8/> Add `File::set_raw_value()` to unconditionally set single values, and make the value itself easier to provide.
- <csr-id-17c83d55f8942788aac5eb1bea22a48daa045bf4/> add `File::resolve_includes()` and move its error type to `file::includes`.
- <csr-id-5221676e28f2b6cc1a7ef1bdd5654b880965f38c/> add `File::from_bytes_owned()` and remove `File::from_path_with_buf()`
- <csr-id-98d45c2f59863fdee033b38e757cec09593f6892/> remove `File::from_env_paths()`.
  It's replaced by its more comfortable `new_globals()`.
- <csr-id-230a523593afcfb8720db965ff56265aaceea772/> untangle `file::init::…` `Option` and `Error` types.
  This moves types to where they belong which is more specific instead
  of having a catch-all `Error` and `Options` type.
- <csr-id-3f3ff11a6ebe9775ee5ae7fc0ec18a94b5b46d61/> rename `parse::Comment::(comment_tag|comment)` to `::tag|text` and `parse::Section::section_header` to `::header`.
- <csr-id-6f4eea936d64fb9827277c160f989168e7b1dba2/> Associate `file::Metadata` with each `File`.
  This is the first step towards knowing more about the source of each
  value to filter them based on some properties.
  
  This breaks various methods handling the instantiation of configuration
  files as `file::Metadata` typically has to be provided by the caller
  now or be associated with each path to read configuration from.
- <csr-id-b672ed7667a334be3d45c59f4727f12797b340da/> rename `file::SectionBody` to `file::section::Body`.
- <csr-id-3bea26d7d2a9b5751c6c15e1fa9a924b67e0159e/> Remove `File::sections_by_name_with_header()` as `::sections_by_name()` now returns entire sections.
- <csr-id-41b3e622ee71943c285eadc518150fc7b6c92361/> create `resolve_includes` options to make space for more options when loading paths.
- <csr-id-cabc8ef0e31c954642525e7693009a7fe4b4c465/> rename `path::Options` into `path::Context`.
  It's not an option if it's required context to perform a certain
  operation.
- <csr-id-3de0cfd81523e4ba7cc362d8625f85ebf8fd9172/> All accessors in `File` are now using `impl AsRef<str>` where possible for added comfort.
- <csr-id-3d25fe6c7a52529488fab19c927d64a1bc75838f/> Much more comfortable API `file::*Mut` types thanks to `impl Into/AsRef`.
- <csr-id-393b392d515661e5c3e60629319fdab771c3d3f0/> Rename `Mutable*` into `$1Mut` for consistency.
- <csr-id-0a7391a6575f4035c51a46d34fa20c69e9d078e9/> conform APIs of `file::MutableValue` and `file::MutableMultiValue`.
  There are more renames and removals than worth mentioning here given the
  current adoption of the crate.
- <csr-id-83a0922f06081312b79908835dac2b7f4e849bb3/> rename `file::MutableSection::set_leading_space()` to `set_leading_whitespace()`.
  The corresponding getter was renamed as well to `leading_whitespace()`.
- <csr-id-219cf7ae0b35b3ac92f97974be52cd022698e01f/> Enforce `parse::section::Header::new()` by making its fields private.
- <csr-id-4f6cd8cf65c2d8698bffe327a19031c342b229a6/> Add `File::write_to()` and `File::to_bstring()`; remove some `TryFrom` impls.
  Now `File` can be serialized in a streaming fashion and without the
  possibility for UTF8 conversion issues.
  
  Note that `Display` is still imlpemented with the usual caveats.
- <csr-id-0e392f81e99c8c0ff29f41b9b86afd57cd99c245/> remove `Integer::to_bstring()` as well as some `TryFrom` impls.
  Note that it can still display itself like before via
  `std::fmt::Display`.
- <csr-id-b22732a2ab17213c4a1020859ec41f25ccabfbfc/> remove `Boolean::to_bstring()` along with a few `From` impls.
  These were superfluous and aren't useful in practice.
  Note that serialization is still implemented via `Display`.
- <csr-id-65c520c4de8187884f87059adf5cef9cbdcd90a2/> allocation free `File::sections_by_name()` and `File::sections_by_name_with_header()`.
- <csr-id-ac57c4479e7b6867e8b8e71f7cf76de759dc64a2/> `Path::interpolate()` now takes `path::interpolate::Options` instead of three parameters.
- <csr-id-0915051798dd782b40617a1aa16abd71f6db1175/> remove `String` type in favor of referring to the `File::string()` method.
  The wrapper had no effect whatsoever except for adding complexity.
- <csr-id-9cadc6f0cbaad0ac23f5469db2f040aecfbfb82c/> Simplify `Boolean` to be a wrapper around `bool`.
  Previously it tried hard not to degenerate information, making it a
  complicated type.
  
  However, in practice nobody cares about the exact makeup of the boolean,
  and there is no need to serialize a boolean faithfully either.
  
  Instead, those who want to set a value just set any value as a string,
  no need for type safety there, and we take care of escaping values
  properly on write.
- <csr-id-703922dd4e1e5b27835298217ff4eb8ef1dc57ce/> Use bitflags for `color::Attribute` instead of `Vec` of enums.
  This is less wasteful and sufficient for git, so it should be sufficient
  for us, especially since attributes are indeed a set and declaring
  one twice has no effect.
- <csr-id-3fc4ac04f46f869c6e3a94ce4bb8a5737aa0c524/> simplify `Color` API.
  For now we only parse and serialize for display, but more uses are
  enabled when needed and trivially.
- <csr-id-14149eea54e2e8a25ac0ccdb2f6efe624f6eaa22/> remove `parse::Events::from_path` and `File::at`
  The latter has been replaced with `File::from_path_with_buf(…)` and
  is a low-level way to load just a single config file, purposefully
  uncomfortable as it will not resolve includes.
  
  The initialization API will need some time to stabilize.
- <csr-id-73adceeae12270c0d470d4b7271c1fd6089d5c2d/> Slim down API surface of `parse::Events`.
  It's more of a 'dumb' structure now than before, merely present
  to facilitate typical parsing than something special on its own.
- <csr-id-2e47167e4a963743494b2df6b0c15800cb876dd0/> remove `File::new()` method in favor of `File::default()`.
- <csr-id-ea6765093b5475912ba1aa81d4440cbf5dd49fb6/> rename `parse::event::List` to `parse::Events`
- <csr-id-89f5fca843d999c5bea35fb3fe2a03dc3588f74e/> rename `parse::State` to `parse::event::List`
- <csr-id-3cdb0890b71e62cfa92b1ed1760c88cb547ec729/> move `value::*` into the crate root, except for `Error` and `normalize_*()`.
- <csr-id-748d921efd7469d5c19e40ddcb9099e2462e3bbc/> rename `value::parse::Error` to `value::Error`.
- <csr-id-7e8a22590297f2f4aab76b53be512353637fb651/> rename `value::TrueVariant` to `value::boolean::True`
- <csr-id-8bcaec0599cf085a73b344f4f53fc023f6e31430/> rename `IntegerSuffix` to `integer::Suffix`
- <csr-id-d085037ad9c067af7ce3ba3ab6e5d5ddb45b4057/> rename `value::Color(Attribute|Value)` to `value::color::Attribute` and `value::color::Name`.
- <csr-id-a0f6252343a62b0b55eef02888ac00c09100687a/> Turn `parse::ParseOrIoError` into `parse::state::from_path::Error`
- <csr-id-b6b31e9c8dd8b3dc4860431069bb1cf5eacd1702/> rename `parse::ParsedComment` into `parse::Comment`
- <csr-id-239cbfb450a8cddfc5bec1de21f3dc54fab914ce/> rename `parse::Section*` related types.
  These are now located in `section::*`.
- <csr-id-60af4c9ecb1b99f21df0e8facc33e5f6fc70c424/> rename `parse::Parser` to `parse::State`.
  Furthermore, make `State` the entry point for all parsing, removing
  all free-standing functions that returned a `State`.
- <csr-id-3724850e0411f1f76e52c6c767fd8cebe8aea0f6/> rename `parser` module to `parse`
- <csr-id-58b22152a0295998935abb43563e9096589ef53e/> rename `normalize_cow()` to `normalize()` and move all `normalize*` functions from `values` to the `value` module
- <csr-id-767bedccdae1f3e6faf853d59ecf884a06cc3827/> move `Path` from `values` to `value` module
- <csr-id-6033f3f93d2356399a661567353a83a044662699/> Move `Boolean` and `String` from `values` into `value` module
- <csr-id-d4444e18042891b0fe5b9c6e6813fed26df6c560/> move `values::Integer` into `value` module
- <csr-id-38f31174e8c117af675cdfbc21926133b821ec38/> move `Color` to own `value` module
- <csr-id-aa630ad6ec2c6306d3307d5c77e272cb24b00ddd/> remove `values::Bytes` - use `values::String` instead.
  Note that these values are always normalized and it's only possible
  to get a raw values using the `raw_value()` API.
- <csr-id-553f87225363903e6acdb3e7eaa8cc66a91110f1/> `File::len()` -> `File::num_values()`
  The same is true for `Section::len()` which now is
  `Section::num_values()`.
- <csr-id-c7fcb5e1db225aefc3eeab4f29f3fb85c670894a/> `GitConfig::from_paths(…, <option>)` is now owned.
  The type is `Copy`, so no need to pass it by reference.
- <csr-id-38dfdcf80f9b7368ccaa10f4b78b2129849848d0/> remove `values::*Error` in favor of `value::parse::Error`.
  This makes it easier to work with errors in practice, we are either
  interested in the value that failed to parse to try something else
  or want a nice user message.
  
  Having one decode error type facilitates that.
- <csr-id-a98a7a7af69482e9ef63f106184049049939459d/> switch from quickerror to thiserror.
  This allows for generic types for sources of errors and allows to
  workaround a limitation with associated type constraints in the MSRV
  of 1.54.
  
  Using thiserror makes this work and brings the crate more closely
  to the rest of the gitoxide crates (which now prefer thiserror over
  quickerror).
- <csr-id-a86b2541561674df5dbef4120d3e03483cb80117/> remove all `get_` prefixes from methods
  That way the API is more idiomatic and fits better into the
  existing `gitoxide` crates.
- <csr-id-f9aaac11f0734afbd791132369eb5601bfc7efe9/> use `lookup::Error` and `lookup::existing::Error`
  Use the newly introduced structured error to replace the 'catch-all'
  `GitConfigError` while getting closer to naming conventions in other
  `gitoxide` crates.

### Bug Fixes

- <csr-id-8836f5ada0078febf8aeb0e6b59d0fc4c588bc28/> `File::section(...)` could panic due to invlid expectation.
  This has been fixed to prevent panics.
- <csr-id-839f776454d7a8522c0f2887c90fc41b20576bd9/> `File::boolean()` now correctly handles implicit bools across sections.
  This means it will return the last implicit value as true, instead of
  ignoring it to fall back onto an explicit boolean value that might be
  false.
- <csr-id-7d92c61abc2c54f4a64c35b37bcd1843a8d1da9c/> `file::SectionMut::push()` now properly creates empty values.
  Previously, when calling `.push("key", None)`, the resulting internal
  state would be slighly wrong causing certain invariants and expectations
  to be unfulfilled even though it might have looked OK to most users.
  
  Now it will uphold the invariant for empty values, those without an
  `=` character.
- <csr-id-9c1e639979a9615fd8334ce0e3a809df137776f6/> greatly improve whitespace handling when removing values.
  Previously, newlines would remain past a value, and whitespace could
  remain before one.
  
  Now both are removed to simulate removing an actual line.
- <csr-id-e533993e8f861ba7a6600aab114ddfecc8a85ee2/> `File::remove_section()` was fixed to allow re-adding a similarly named section.
  We also add `File::remove_section_by_id()` to make it possible to remove
  specific sections.
- <csr-id-08c50a47fa901457194539c7db74ad47ab2f8b60/> Properly handle boolean values such that `a` is true but `a=` is false.
  This is even consistent when no booleans are used, such that `a` has no
  value as if it is not present, it's only available for booleans which
  must be specified.
- <csr-id-7c585162454c476fe93f032c8a2329cffd7c054f/> Keep track of a severe limitation and prepare tests for fixing it.
  This also changes behaviour, but merely removes a hack in `Boolean`
  which considered empty strings true, even though they are supposed to be
  false.
- <csr-id-6c1588fd1a2fa80fd866787cbf4bcc6e5b51abe6/> maintain insertion order of includes on per-section basis at least.
  Note that git inserts values right after the include directive,
  'splitting' the section, but we don't do that and insert new values
  after the section. Probably no issue in practice while keeping
  our implementation simple.
- <csr-id-f7bd2caceb87a179288030e0771da2e4ed6bd1e4/> maintain newline format depending on what's present or use platform default.
  Previously implicit newlines when adding new sections or keys to
  sections was always `\n` which isn't correct on windows.
  
  Now the newline style is detected and used according to what's present,
  or in the lack of content, defaults to what's correct for the platform.
- <csr-id-0d07ef1aa4a9e238c20249d4ae2ed19e6740308a/> validate incoming conifguration keys when interpreting envirnoment variables.
- <csr-id-6b901843cb18b3d31f8b0b84bb9ebbae279aff19/> `Boolean` can use numbers to indicate true or false, drops support for `one` and `zero`.
- <csr-id-94dde44e8dd1a0b8d4e11f2627a3f6b345a15989/> `file::MutableSection::remove()` now actually removes keys _and_ values.
- <csr-id-048b92531eb877a5a128e702504891bf1e31becf/> `file::MutableMultiValue` escapes input values and maintains key separator specific whitespace.
- <csr-id-f911707b455ba6f3800b85f667f91e4d56027b91/> value normalization (via `value::normalize()` handles escape sequences.
  The latter ones are `\n`, `\t` and `\b` which are the only supported
  ones in values of git-config files.
- <csr-id-44dfec07480cc2ac6fd01674b748cc03af51fed1/> stable sort order for `File::sections_by_name_with_header()`
- <csr-id-1ea919d5ff81ab7b01b8201386ef63c7e081b537/> count newlines (for error display) in multi-line values as well
- <csr-id-1e71e71c984289f0d7e0a39379ee6728918b7dc5/> auto-normalize string values to support quote removal in case of strings.
  Related to https://github.com/starship/starship/pull/3883 .
- <csr-id-36e2fc0aff4e6aaa35335da90108918882d4cd16/> Use `std::env::var_os()` to avoid potential decode errors
- <csr-id-469406dc0d9fece4a06230ef0d8018846202f0ad/> fix usage example in README.md

### New Features

<csr-id-61af06b905926849abce19677ff4b9ac05d625a3/>

- <csr-id-4b424ab73d20833deb0c674eeeeaaa8cc2358932/> add `File::write_to_filter()` to have a filter select the section to write.
  This way, one can selectively write sections to a file, based on the section's origin
  or other meta-data.
  
  For convenience sake, most mutating methods on `SectionMut` can now be chained as well.
- <csr-id-3fa86e1d01a75688cd8948a39ba415bcebfef02d/> add `File::set_meta()` to affect what metadata new sections receive.
  That way it's possible to better control the metadata associated with new sections,
  given that the config file metadata may not truly reflect its identity anymore since it
  can be a combination from many different files with various sources.
- <csr-id-5b9bffe8a5eec738e892224a7e18f98c8430d8a4/> `SectionMut::push_with_comment(key, comment)` to add a new variable with a comment.
  This is useful for providing more information about a value at hand, especially if it was
  added programmatically and then shows up in the configuration.
- <csr-id-e4bf8f0072e60a7a2df94690c8d0b13b1f3038bb/> Add the `Source::EnvOverride` to have a place for 'terminal' overrides.
  That way environment variables represented via git-configuration
  can be integrated into git configuration, making clearer what's
  going to happen even when looking at the configuration via
  `gix config`.
  
  The implementation has to be careful though about assureing there
  is no more specific configuration key, like `http.<URL>.proxy` that
  would override the one from the environment, which always has
  the final word.
- <csr-id-5fa95460db843f7dcfe68002b303b8b7649846dd/> comfort API like `string_by_key(key)` takes a key like `"remote.origin.url"`, add `section_by_key("remote.origin")` as well.
  That way it's the most comfortable way to query values and very
  similar to how git does it, too.
  
  Additionally, sections can be obtained by section key, both mutably and immutably for completeness.
- <csr-id-7d7bd02d4e0678565f58c5da83fd1ad88c60e911/> read worktree specific configuration of main worktrees.
  Supporting this is useful when interacting with worktrees that have been
  created with sparse worktree support, which moves some configuration
  values into those for the worktree at hand.
  
  Note that linked worktrees are not supported - for that use
  `git-repository` instead.
- <csr-id-aa5d66f60bd6c9ef404ebc120b613e0cf055b2c9/> add `parse::section::header::is_valid_subsection()` function.
  It can be useful to validate subsection names without having to
  construct an entire `Header` (which also includes a name).
- <csr-id-5df2a2a5a9addbda7dcc68b2f8f7f4a48d9720c6/> Add various methods to iterate sections along with their id, and mutate them.
  As section names are not unique, it was previously not possible to
  iterate sections and then mutate them as one wouldn't be able to refer
  to the exact section that was just traversed, after all, there can be
  many sections named `remote "origin"`.
  
  With the new methods it's possible to uniquely refer to each section
  for mutation and removal.
- <csr-id-9937d0e00df3a523484c7ae2850be2712a1a4c9a/> `File::set_raw_value_filter()` to set values only in sections passing a filter.
- <csr-id-17455c9d93ad38bfee2560f5a4e60324dee3b4e5/> `File::section_mut_or_create_new_filter()` to allow chosing which sections to add values to.
- <csr-id-5902f54b93101a6290fcf89f9f13fdbea3678e00/> `File::section_mut_or_create_new(…)` to obtain an existing or new section for mutation.
- <csr-id-b1c40b0364ef092cd52d03b34f491b254816b18d/> use docsrs feature in code to show what is feature-gated automatically on docs.rs
- <csr-id-517677147f1c17304c62cf97a1dd09f232ebf5db/> pass --cfg docsrs when compiling for https://docs.rs
- <csr-id-1bc96bf378d198b012efce9ec9e5b244a91f62bc/> following includes is now non-fatal by default
  Otherwise it would be relatively easy to fail gitoxide startup,
  and we want to be closer to the behaviour in git which ignores
  most of the errors.
- <csr-id-f9ce1b5411f1ac788f71060ecf785dda9dfd87bf/> `File::from_git_dir()` as comfortable way to instantiate most complete git configuration.
- <csr-id-14a68a6a78a09f8ae56e30e3b7501de66ef31fdc/> `File` now compares actual content, ignoring whitespace and comments.
- <csr-id-7dadfd82494d47e36d3f570988eaf3c6b628977f/> `File::new_environment_overrides()` to easily instantiate overrides from the environment.
- <csr-id-146eeb064822839bc46fd37a247a1b9a84f64e40/> `File::new_globals()` can instantiate non-local configuration with zero-configuration.
- <csr-id-e701e053fd05850973930be0cefe73e8f3604d40/> `Source::storage_location()` to know where files should be located.
- <csr-id-fff088485dd5067976cc93d525903b39aafea76a/> `file::ValueMut::(section|into_section_mut)()` to go from value to the owning section.
  This can be useful if the value was obtained using `raw_value_mut()`.
- <csr-id-f5f2d9b3fef98d9100d713f9291510fa4aa27867/> `Source::is_in_repository()` to find out if a source is in the repository.
- <csr-id-91e718f0e116052b64ca436d7c74cea79529e696/> `parse::key` to parse a `remote.origin.url`-like key to identify a value
- <csr-id-26147a7a61a695eda680808ee4aab44a890b2964/> Add `File::detect_newline_style()`, which does at it says.
- <csr-id-0ad1c9a5280cc172432b5258e0f79898721bac68/> `File::frontmatter()` and `File::sections_and_postmatter()`.
- <csr-id-fc7e311b423c5fffb8240d9d0f917ae7139a6133/> `parse::Event::to_bstr_lossy()` to get a glimpse at event content.
- <csr-id-09966a8ea4eaa3e0805e04188de86dd1bac9f388/> `File::append()` can append one file to another rather losslessly.
  The loss happens as we, maybe for the wrong reasons, automatically
  insert newlines where needed which can only be done while we still know
  the file boundaries.
- <csr-id-56ae5744e8957e617f3a0ebc4d725846b18d93f8/> `file::Section::meta()` to access a section's metadata.
- <csr-id-6f97bf0c3e7164855cf5aa53462dbc39c430e03f/> `File::sections()` to obtain an iterator over all sections, in order.
- <csr-id-5418bc70e67476f8778656f2d577f1f9aa65ffbe/> place spaces around `key = value` pairs, or whatever is used in the source configuration.
- <csr-id-8118644625dc25b616e5f33c85f5100d600766e4/> proper escaping of value bytes to allow round-tripping after mutation
- <csr-id-9f59356b4f6a1f5f7f35a62c9fbe4859bf8e8e5f/> whitespace in newly pushed keys is derived from first section value.
  That way, newly added key-value pairs look like they should assuming
  all keys have the same indentation as the first key in the section.
  
  If there is no key, then the default whitespace will be double-tabs
  like what's commmon in git.
- <csr-id-db1f34dfb855058ac08e97d4715876b5db712f61/> `File::from_str()` implementation, to support `let config: File = "[core]".parse()?`
- <csr-id-9157717c2fb143b5decbdf60d18cc2bd99dde775/> whitespace in mutable sections can be finely controlled, and is derived from existing sections
- <csr-id-ae3895c7882e0a543a44693faee5f760b49b54d7/> `parse::Header::new(…)` with sub-section name validation
- <csr-id-d087f12eec73626eb327eaacef8ebb3836b02381/> Add `parse::(Event|section::Header|Comment)::write_to(…)`.
  Now it's possible to serialize these types in a streaming fashion and
  without arbitrarily enforcing UTF-8 on it
- <csr-id-5a8f242ee98793e2467e7bc9806f8780b9d320ce/> `serde1` feature to add limited serde support
- <csr-id-4726bb524c1b0935d35770c907d40a0a16dbb8b5/> `GitConfig::integers()`
  Get multiple fully validated integer values, with their suffix
  interpreted and checked for overflow.
- <csr-id-ae22a4de486676f11469cec84be403903758b48b/> add `GitConfig::integer()`
  A way to quickly obtain a valid integer with suffixes resolved
  and overflow checked.
- <csr-id-bfc263797226d027e04daaf6426e57183773d7c3/> `GitConfig::strings()` for multi-value strings.
- <csr-id-7c75eac149c6ecb99c3dd7355d76d8d3e8b59cd0/> `GitConfig::path()` for direct access to paths.
  Very similar to `string()`, but as path, whose query can never fail.
- <csr-id-dc3dc3b41b5de3ec17429769747bf99bb2bdd03d/> support for `try_value()`, `boolean()` and `string()` access`.
  Support for a convenient way of knowing if a value does or doesn't exist
  via `try_value()`, which can only fail if the conversion fails.
  
  Lastly, `string()` is a special case which doesn't fail as there is
  no conversion, and `boolean()` allows to obtain a plain boolean value
  if it was a valid boolean representation.
- <csr-id-13554f8d21beb241e0fbdeb56b8414957cbee28a/> new hierarchical errors for value lookup
- <csr-id-031bd2f401199a05d6465c0260ceed3cc849c7ac/> add suppport for android
  Do not interpolate `~user/` on Android (Termux).
  There is no meaning of it. It is single user system.
- <csr-id-e4d6685064ad2b433f8acd3a74b320bf0169a994/> Add `git_config::values::Path` for a typesafe git path
  Add a `Path` type to the `git_config::values` which
  can be interpolated according to gits own path interpolation
  rules.
- <csr-id-e822f566dcff3f6c784c206dff2fbc5f82d543be/> implement a draft for subsection fetching
  - introduce method `sections_by_name_with_header` to allow iterating over tuples of
  section header and section body

### Documentation

- <csr-id-39ed9eda62b7718d5109135e5ad406fb1fe2978c/> fix typos

### Changed

- <csr-id-5ad296577d837b0699b4718fa2be3d0978c4e342/> `git-config` now uses `git-config-value`.
- <csr-id-b04a3465ed20d8f3088e5d3faf11e98e5595f219/> `GitConfig::from_paths(<paths>, …)` accepts more inputs
  `<paths>` is more flexible and is easier to use.

### Commit Statistics

<csr-read-only-do-not-edit/>

- 952 commits contributed to the release.
- 149 commits were understood as [conventional](https://www.conventionalcommits.org).
- 18 unique issues were worked on: [#198](https://github.com/GitoxideLabs/gitoxide/issues/198), [#213](https://github.com/GitoxideLabs/gitoxide/issues/213), [#241](https://github.com/GitoxideLabs/gitoxide/issues/241), [#254](https://github.com/GitoxideLabs/gitoxide/issues/254), [#266](https://github.com/GitoxideLabs/gitoxide/issues/266), [#298](https://github.com/GitoxideLabs/gitoxide/issues/298), [#301](https://github.com/GitoxideLabs/gitoxide/issues/301), [#319](https://github.com/GitoxideLabs/gitoxide/issues/319), [#331](https://github.com/GitoxideLabs/gitoxide/issues/331), [#386](https://github.com/GitoxideLabs/gitoxide/issues/386), [#404](https://github.com/GitoxideLabs/gitoxide/issues/404), [#436](https://github.com/GitoxideLabs/gitoxide/issues/436), [#450](https://github.com/GitoxideLabs/gitoxide/issues/450), [#470](https://github.com/GitoxideLabs/gitoxide/issues/470), [#482](https://github.com/GitoxideLabs/gitoxide/issues/482), [#691](https://github.com/GitoxideLabs/gitoxide/issues/691), [#737](https://github.com/GitoxideLabs/gitoxide/issues/737), [#XXX](https://github.com/GitoxideLabs/gitoxide/issues/XXX)

### Commit Details

<csr-read-only-do-not-edit/>

<details><summary>view details</summary>

- **[#198](https://github.com/GitoxideLabs/gitoxide/issues/198)**
  - Maintenance release note to avoid being fully generated ([`56ef363`](https://github.com/GitoxideLabs/gitoxide/commit/56ef363f0e7a8b9106765d96d0636e38b2bed550))
  - Changlog for git-config ([`abdfe58`](https://github.com/GitoxideLabs/gitoxide/commit/abdfe588030b0fbdd4d69a73c5739ef4a83e3616))
  - Use correct title for github release to match name of tag ([`90f39ad`](https://github.com/GitoxideLabs/gitoxide/commit/90f39ad693e0998bc3307bf553fccdc37c8dc0c8))
- **[#213](https://github.com/GitoxideLabs/gitoxide/issues/213)**
  - Refactor ([`e906d37`](https://github.com/GitoxideLabs/gitoxide/commit/e906d37e0b4e088b7973728db386a23ea7645fc9))
  - Remove environment variable after test passed ([`7a3ff29`](https://github.com/GitoxideLabs/gitoxide/commit/7a3ff293048dd6bebec492bd79b12d7889fee3a1))
- **[#241](https://github.com/GitoxideLabs/gitoxide/issues/241)**
  - Improve usability of the pack-cache environment variable ([`47d8162`](https://github.com/GitoxideLabs/gitoxide/commit/47d81629a0bfa2eccf75cbe081de55d80d0abd59))
- **[#254](https://github.com/GitoxideLabs/gitoxide/issues/254)**
  - Adjust changelogs prior to git-pack release ([`6776a3f`](https://github.com/GitoxideLabs/gitoxide/commit/6776a3ff9fa5a283da06c9ec5723d13023a0b267))
- **[#266](https://github.com/GitoxideLabs/gitoxide/issues/266)**
  - Upgrade dependencies ([`8adf0d8`](https://github.com/GitoxideLabs/gitoxide/commit/8adf0d80bbd5c4e81ccd0b5363dbce6609a6c90a))
- **[#298](https://github.com/GitoxideLabs/gitoxide/issues/298)**
  - Upgrade dependencies ([`b039d39`](https://github.com/GitoxideLabs/gitoxide/commit/b039d39613bb14d49670c4d8b586f76ffb420d03))
  - Prepare changelog prior to release ([`fc8f52d`](https://github.com/GitoxideLabs/gitoxide/commit/fc8f52d91c89fdc1130990e4392f151a30d1899c))
  - Support for simple BString powered string values ([`2381c5d`](https://github.com/GitoxideLabs/gitoxide/commit/2381c5d3b91e3a071c887d9e1e166625977d5830))
  - Minor refactor ([`2f0234c`](https://github.com/GitoxideLabs/gitoxide/commit/2f0234c05d1a3e1e3b96dff9680189c67cb6c9ff))
- **[#301](https://github.com/GitoxideLabs/gitoxide/issues/301)**
  - Update changelogs prior to release ([`84cb256`](https://github.com/GitoxideLabs/gitoxide/commit/84cb25614a5fcddff297c1713eba4efbb6ff1596))
  - Finished refactoring ([`4163c7f`](https://github.com/GitoxideLabs/gitoxide/commit/4163c7fe0a98b77998fa263458d06bdeb435996d))
  - Refactor ([`a359cfd`](https://github.com/GitoxideLabs/gitoxide/commit/a359cfd86ffae9feab11b45e3167fe28f22dbac8))
  - `GitConfig::from_paths(…, <option>)` is now owned. ([`c7fcb5e`](https://github.com/GitoxideLabs/gitoxide/commit/c7fcb5e1db225aefc3eeab4f29f3fb85c670894a))
  - Use `std::env::var_os()` to avoid potential decode errors ([`36e2fc0`](https://github.com/GitoxideLabs/gitoxide/commit/36e2fc0aff4e6aaa35335da90108918882d4cd16))
  - `GitConfig::from_paths(<paths>, …)` accepts more inputs ([`b04a346`](https://github.com/GitoxideLabs/gitoxide/commit/b04a3465ed20d8f3088e5d3faf11e98e5595f219))
  - Refactor unconditional include tests and stabilize them ([`72a5a02`](https://github.com/GitoxideLabs/gitoxide/commit/72a5a027dd8120b27909efea339dfc7919a865be))
  - `GitConfig::integers()` ([`4726bb5`](https://github.com/GitoxideLabs/gitoxide/commit/4726bb524c1b0935d35770c907d40a0a16dbb8b5))
  - Add `GitConfig::integer()` ([`ae22a4d`](https://github.com/GitoxideLabs/gitoxide/commit/ae22a4de486676f11469cec84be403903758b48b))
  - Refactor ([`c139479`](https://github.com/GitoxideLabs/gitoxide/commit/c13947977205828dcda177686362e25867fdfe44))
  - Refactor ([`4408f17`](https://github.com/GitoxideLabs/gitoxide/commit/4408f17736052c899a9c98af41485d7dde9a297f))
  - `GitConfig::strings()` for multi-value strings. ([`bfc2637`](https://github.com/GitoxideLabs/gitoxide/commit/bfc263797226d027e04daaf6426e57183773d7c3))
  - Refactor ([`7ea17e1`](https://github.com/GitoxideLabs/gitoxide/commit/7ea17e1e16346239032844b8f4be9e9c22c6be8e))
  - Initial refactoring ([`43a34a5`](https://github.com/GitoxideLabs/gitoxide/commit/43a34a5bdae53fbb53d3ae095f03c9456115a013))
  - Some notes about of 'path' will soon have to be amended with more safety ([`97e53f6`](https://github.com/GitoxideLabs/gitoxide/commit/97e53f63df2c0262f23af3d7d997f148d23474be))
  - `GitConfig::path()` for direct access to paths. ([`7c75eac`](https://github.com/GitoxideLabs/gitoxide/commit/7c75eac149c6ecb99c3dd7355d76d8d3e8b59cd0))
  - Remove `values::*Error` in favor of `value::parse::Error`. ([`38dfdcf`](https://github.com/GitoxideLabs/gitoxide/commit/38dfdcf80f9b7368ccaa10f4b78b2129849848d0))
  - A sketch of what can be a general value decode error ([`4612fca`](https://github.com/GitoxideLabs/gitoxide/commit/4612fca79446c6f92f0e6a4163bc895fc346b30d))
  - Remove IntegerSuffix error which wasn't ever used ([`732c0fa`](https://github.com/GitoxideLabs/gitoxide/commit/732c0fa6e1832efcc0de4adc894e820b3bd27b8f))
  - Support for `try_value()`, `boolean()` and `string()` access`. ([`dc3dc3b`](https://github.com/GitoxideLabs/gitoxide/commit/dc3dc3b41b5de3ec17429769747bf99bb2bdd03d))
  - Fix build warnings ([`4496b5a`](https://github.com/GitoxideLabs/gitoxide/commit/4496b5a26abaf91fd4844e0494aaa1b4cce73628))
  - Switch from quickerror to thiserror. ([`a98a7a7`](https://github.com/GitoxideLabs/gitoxide/commit/a98a7a7af69482e9ef63f106184049049939459d))
  - Remove all #[inline] attributes ([`8aef1d3`](https://github.com/GitoxideLabs/gitoxide/commit/8aef1d313dc9d3ac0004e790b6f91ad0c7ac99b0))
  - Remove all `get_` prefixes from methods ([`a86b254`](https://github.com/GitoxideLabs/gitoxide/commit/a86b2541561674df5dbef4120d3e03483cb80117))
  - Use `lookup::Error` and `lookup::existing::Error` ([`f9aaac1`](https://github.com/GitoxideLabs/gitoxide/commit/f9aaac11f0734afbd791132369eb5601bfc7efe9))
  - New hierarchical errors for value lookup ([`13554f8`](https://github.com/GitoxideLabs/gitoxide/commit/13554f8d21beb241e0fbdeb56b8414957cbee28a))
  - Adapt to changes in git-path ([`cc2d810`](https://github.com/GitoxideLabs/gitoxide/commit/cc2d81012d107da7a61bf4de5b28342dea5083b7))
  - Adapt to all changes in git-path with bstr support ([`f158648`](https://github.com/GitoxideLabs/gitoxide/commit/f158648aef8ad94d86550ceb2eeb20efb3df7596))
  - Use `git-path` crate instead of `git_features::path` ([`47e607d`](https://github.com/GitoxideLabs/gitoxide/commit/47e607dc256a43a3411406c645eb7ff04239dd3a))
  - Make fmt ([`5fc5459`](https://github.com/GitoxideLabs/gitoxide/commit/5fc5459b17b623726f99846c432a70106464e970))
  - Make fmt ([`50ff7aa`](https://github.com/GitoxideLabs/gitoxide/commit/50ff7aa7fa86e5e2a94fb15aab86470532ac3f51))
- **[#319](https://github.com/GitoxideLabs/gitoxide/issues/319)**
  - Update changelog prior to release ([`858ec8c`](https://github.com/GitoxideLabs/gitoxide/commit/858ec8cc25f18c435465baee762def3013743f0b))
  - Adjust docs ([`38c201c`](https://github.com/GitoxideLabs/gitoxide/commit/38c201c505ce2ea4257cdd0255713154745a330c))
  - An example to illustrate the problem ([`c47e8f8`](https://github.com/GitoxideLabs/gitoxide/commit/c47e8f8ee8ea79f8f654f6c28e54e0b0b1fff1b6))
- **[#331](https://github.com/GitoxideLabs/gitoxide/issues/331)**
  - Final documentation review + adjustments prior to release candidate ([`06b86e0`](https://github.com/GitoxideLabs/gitoxide/commit/06b86e05dd9a712d26456b43c8da0a11870f08df))
  - Refactor ([`4dc6594`](https://github.com/GitoxideLabs/gitoxide/commit/4dc6594686478d9d6cd09e2ba02048624c3577e7))
  - Exclude particular assertion which fails on the linux CI. ([`5e0f889`](https://github.com/GitoxideLabs/gitoxide/commit/5e0f889c1edb862d698a2d344a61f12ab3b6ade7))
  - First sketch of using configuration and environment variables for author/committer ([`330d0a1`](https://github.com/GitoxideLabs/gitoxide/commit/330d0a19d54aabac868b76ef6281fffdbdcde53c))
  - Remove `Permissions` as there is no need for that here. ([`1954ef0`](https://github.com/GitoxideLabs/gitoxide/commit/1954ef096a58aedb9f568a01e439d5a5cb46c40d))
  - Following includes is now non-fatal by default ([`1bc96bf`](https://github.com/GitoxideLabs/gitoxide/commit/1bc96bf378d198b012efce9ec9e5b244a91f62bc))
  - Allow to skip non-existing input paths without error ([`989603e`](https://github.com/GitoxideLabs/gitoxide/commit/989603efcdf0064e2bb7d48100391cabc810204d))
  - `File::from_git_dir()` as comfortable way to instantiate most complete git configuration. ([`f9ce1b5`](https://github.com/GitoxideLabs/gitoxide/commit/f9ce1b5411f1ac788f71060ecf785dda9dfd87bf))
  - Add a way to load multiple configuration files without allocating a read buffer ([`acb4520`](https://github.com/GitoxideLabs/gitoxide/commit/acb4520a88ab083640c80a7f23a56a2ca3cda335))
  - Refactor ([`ec21e95`](https://github.com/GitoxideLabs/gitoxide/commit/ec21e95f4d9ffac771410947923f27187e88321a))
  - Move `Env` test utility into `git-testtools` ([`bd3f4d0`](https://github.com/GitoxideLabs/gitoxide/commit/bd3f4d014dd7df7a1e25defa8eea7253eec1560a))
  - Refactor ([`b073e29`](https://github.com/GitoxideLabs/gitoxide/commit/b073e2930bed60ccedadd1709cfaa8889e02ffe3))
  - Another failing tests that can't be fixed without a refactor ([`e4d8fd7`](https://github.com/GitoxideLabs/gitoxide/commit/e4d8fd72f1f648a29e56e487827f2328bfc08d03))
  - An attempt to hack newline handling into place for windows newlines ([`dac1463`](https://github.com/GitoxideLabs/gitoxide/commit/dac146343a0fbe96b6c0990f4fd4e976e0359a7e))
  - Serialize lossily-read configuration files correctly anyway. ([`cfda0c3`](https://github.com/GitoxideLabs/gitoxide/commit/cfda0c335d759cae0b23cef51f7b85a5f4b11e82))
  - Multi-path include test ([`3d89a46`](https://github.com/GitoxideLabs/gitoxide/commit/3d89a46bf88b1fb5b4aa5da9fd12c7e310be3f9d))
  - Refactor ([`8a7fb15`](https://github.com/GitoxideLabs/gitoxide/commit/8a7fb15f78ce16d5caedd7656e8aa98e72f248a6))
  - Fix windows tests ([`fbcf40e`](https://github.com/GitoxideLabs/gitoxide/commit/fbcf40e16b8fc1ff97dbed2bc22b64bd44a8b99d))
  - Finally proper whitespace handling in all the right places for perfect roundtripping to/from string ([`97e5ede`](https://github.com/GitoxideLabs/gitoxide/commit/97e5ededb0390c1b4f296a35903433de9c519821))
  - Serializations maintains some invariants about whitespace where possible. ([`ee10dd5`](https://github.com/GitoxideLabs/gitoxide/commit/ee10dd5a8ae0dabfee21c1ce146e92c3c9635e8a))
  - Refactor ([`9c248ee`](https://github.com/GitoxideLabs/gitoxide/commit/9c248eeb015495f910f48ce5df3c8fcce905dba7))
  - `File` now compares actual content, ignoring whitespace and comments. ([`14a68a6`](https://github.com/GitoxideLabs/gitoxide/commit/14a68a6a78a09f8ae56e30e3b7501de66ef31fdc))
  - Maintain insertion order of includes on per-section basis at least. ([`6c1588f`](https://github.com/GitoxideLabs/gitoxide/commit/6c1588fd1a2fa80fd866787cbf4bcc6e5b51abe6))
  - Allow insertion of sections while preserving order ([`f5580a3`](https://github.com/GitoxideLabs/gitoxide/commit/f5580a3635289d96e662aab00e60d801c4e34e1c))
  - A test showing that include ordering isn't correct compared to the including config. ([`4e47df5`](https://github.com/GitoxideLabs/gitoxide/commit/4e47df5332810f6e46ab682a68e870220ba3a6fb))
  - Add `File::resolve_includes()` and move its error type to `file::includes`. ([`17c83d5`](https://github.com/GitoxideLabs/gitoxide/commit/17c83d55f8942788aac5eb1bea22a48daa045bf4))
  - Add `File::from_bytes_owned()` and remove `File::from_path_with_buf()` ([`5221676`](https://github.com/GitoxideLabs/gitoxide/commit/5221676e28f2b6cc1a7ef1bdd5654b880965f38c))
  - Make it necessary to deal with the possibility of no-input in `from_paths_metadata()` . ([`612645f`](https://github.com/GitoxideLabs/gitoxide/commit/612645f74ffc49229ccd783361b4d455e2284ac0))
  - Don't fail on empty input on the comfort level ([`61ecaca`](https://github.com/GitoxideLabs/gitoxide/commit/61ecaca43fb871eaff5cf94a8e7f9cc9413a5a77))
  - `File::new_environment_overrides()` to easily instantiate overrides from the environment. ([`7dadfd8`](https://github.com/GitoxideLabs/gitoxide/commit/7dadfd82494d47e36d3f570988eaf3c6b628977f))
  - Prepare for supporting comfortable version of environment overrides ([`45c964a`](https://github.com/GitoxideLabs/gitoxide/commit/45c964a3f581dc7d3090bbbe26f188d553783fb3))
  - Remove `File::from_env_paths()`. ([`98d45c2`](https://github.com/GitoxideLabs/gitoxide/commit/98d45c2f59863fdee033b38e757cec09593f6892))
  - `File::new_globals()` can instantiate non-local configuration with zero-configuration. ([`146eeb0`](https://github.com/GitoxideLabs/gitoxide/commit/146eeb064822839bc46fd37a247a1b9a84f64e40))
  - Classify `Source` in accordance for what git actually does. ([`97374e4`](https://github.com/GitoxideLabs/gitoxide/commit/97374e4d867e82d7be04da2eaa6ef553e0d9a7ff))
  - `Source::storage_location()` to know where files should be located. ([`e701e05`](https://github.com/GitoxideLabs/gitoxide/commit/e701e053fd05850973930be0cefe73e8f3604d40))
  - `file::ValueMut::(section|into_section_mut)()` to go from value to the owning section. ([`fff0884`](https://github.com/GitoxideLabs/gitoxide/commit/fff088485dd5067976cc93d525903b39aafea76a))
  - `Source::is_in_repository()` to find out if a source is in the repository. ([`f5f2d9b`](https://github.com/GitoxideLabs/gitoxide/commit/f5f2d9b3fef98d9100d713f9291510fa4aa27867))
  - `parse::key` to parse a `remote.origin.url`-like key to identify a value ([`91e718f`](https://github.com/GitoxideLabs/gitoxide/commit/91e718f0e116052b64ca436d7c74cea79529e696))
  - Maintain newline format depending on what's present or use platform default. ([`f7bd2ca`](https://github.com/GitoxideLabs/gitoxide/commit/f7bd2caceb87a179288030e0771da2e4ed6bd1e4))
  - Prepare for passing through newline ([`3c06f88`](https://github.com/GitoxideLabs/gitoxide/commit/3c06f8889854860b731735a8ce2bf532366003ef))
  - Add `File::detect_newline_style()`, which does at it says. ([`26147a7`](https://github.com/GitoxideLabs/gitoxide/commit/26147a7a61a695eda680808ee4aab44a890b2964))
  - Fix docs ([`78e85d9`](https://github.com/GitoxideLabs/gitoxide/commit/78e85d9786a541aa43ad7266e85dc1da5e71a412))
  - A test for lossy File parsing ([`5e8127b`](https://github.com/GitoxideLabs/gitoxide/commit/5e8127b395bd564129b20a1db2d59d39307a2857))
  - 'lossy' is now inherited by includes processing ([`88c6b18`](https://github.com/GitoxideLabs/gitoxide/commit/88c6b185b2e51858b140e4378a5b5730b5cb4075))
  - Untangle `file::init::…` `Option` and `Error` types. ([`230a523`](https://github.com/GitoxideLabs/gitoxide/commit/230a523593afcfb8720db965ff56265aaceea772))
  - Support for `lossy` load mode. ([`d003c0f`](https://github.com/GitoxideLabs/gitoxide/commit/d003c0f139d61e3bd998a0283a9c7af25a60db02))
  - :Events::from_bytes()` with `filter` support. ([`32d5b3c`](https://github.com/GitoxideLabs/gitoxide/commit/32d5b3c695d868ba93755123a25b276bfbe55e0a))
  - Try to fix attributes, once more ([`a50a396`](https://github.com/GitoxideLabs/gitoxide/commit/a50a3964dbf01982b5a2c9a8ccd469332b6f9ca1))
  - `File::frontmatter()` and `File::sections_and_postmatter()`. ([`0ad1c9a`](https://github.com/GitoxideLabs/gitoxide/commit/0ad1c9a5280cc172432b5258e0f79898721bac68))
  - Add `_filter()` versions to most access methods. ([`1ea26d8`](https://github.com/GitoxideLabs/gitoxide/commit/1ea26d80f392114349d25ebf88a7b260ee822aa1))
  - Even better handling of newlines ([`50c1753`](https://github.com/GitoxideLabs/gitoxide/commit/50c1753c6389f29279d278fbab1afbd9ded34a76))
  - Refactor ([`df94c67`](https://github.com/GitoxideLabs/gitoxide/commit/df94c6737ba642fff40623f406df0764d5bd3c43))
  - Rename `parse::Comment::(comment_tag|comment)` to `::tag|text` and `parse::Section::section_header` to `::header`. ([`3f3ff11`](https://github.com/GitoxideLabs/gitoxide/commit/3f3ff11a6ebe9775ee5ae7fc0ec18a94b5b46d61))
  - `parse::Event::to_bstr_lossy()` to get a glimpse at event content. ([`fc7e311`](https://github.com/GitoxideLabs/gitoxide/commit/fc7e311b423c5fffb8240d9d0f917ae7139a6133))
  - Finally fix newline behaviour ([`c70e135`](https://github.com/GitoxideLabs/gitoxide/commit/c70e135ecbbce8c696a6ab542ae20f5b5981dfdf))
  - Be smarter about which newline style to use by guessing it based onprior events ([`25ed92e`](https://github.com/GitoxideLabs/gitoxide/commit/25ed92e66bf4345f852e7e84741079c61ae896c8))
  - `File::append()` can append one file to another rather losslessly. ([`09966a8`](https://github.com/GitoxideLabs/gitoxide/commit/09966a8ea4eaa3e0805e04188de86dd1bac9f388))
  - A test to validate frontmatter isn't currently handled correctly when appending ([`4665e87`](https://github.com/GitoxideLabs/gitoxide/commit/4665e876df4ac6ab9135c10ee69b5408b89b5313))
  - `file::Section::meta()` to access a section's metadata. ([`56ae574`](https://github.com/GitoxideLabs/gitoxide/commit/56ae5744e8957e617f3a0ebc4d725846b18d93f8))
  - Refactor ([`d60025e`](https://github.com/GitoxideLabs/gitoxide/commit/d60025e317d2b5f34f3569f321845bbb557ba2e7))
  - `File::sections()` to obtain an iterator over all sections, in order. ([`6f97bf0`](https://github.com/GitoxideLabs/gitoxide/commit/6f97bf0c3e7164855cf5aa53462dbc39c430e03f))
  - Associate `file::Metadata` with each `File`. ([`6f4eea9`](https://github.com/GitoxideLabs/gitoxide/commit/6f4eea936d64fb9827277c160f989168e7b1dba2))
  - Rename `file::SectionBody` to `file::section::Body`. ([`b672ed7`](https://github.com/GitoxideLabs/gitoxide/commit/b672ed7667a334be3d45c59f4727f12797b340da))
  - Remove `File::sections_by_name_with_header()` as `::sections_by_name()` now returns entire sections. ([`3bea26d`](https://github.com/GitoxideLabs/gitoxide/commit/3bea26d7d2a9b5751c6c15e1fa9a924b67e0159e))
  - A way to more easily set interpolation even without following includes. ([`9aa5acd`](https://github.com/GitoxideLabs/gitoxide/commit/9aa5acdec12a0721543c6bcc39ffe6bd734f9a69))
  - Create `resolve_includes` options to make space for more options when loading paths. ([`41b3e62`](https://github.com/GitoxideLabs/gitoxide/commit/41b3e622ee71943c285eadc518150fc7b6c92361))
  - Rename `path::Options` into `path::Context`. ([`cabc8ef`](https://github.com/GitoxideLabs/gitoxide/commit/cabc8ef0e31c954642525e7693009a7fe4b4c465))
  - Try to fix attributes, once more ([`207e483`](https://github.com/GitoxideLabs/gitoxide/commit/207e483620b29efb029c6ee742c0bb48d54be020))
  - Validate incoming conifguration keys when interpreting envirnoment variables. ([`0d07ef1`](https://github.com/GitoxideLabs/gitoxide/commit/0d07ef1aa4a9e238c20249d4ae2ed19e6740308a))
  - Try to fix filter settings, but it doesn't seem to work ([`9750b7a`](https://github.com/GitoxideLabs/gitoxide/commit/9750b7a1f01d6f0690221c6091b16c51784df0a3))
  - Sketch new section and metadata ([`9cb9acb`](https://github.com/GitoxideLabs/gitoxide/commit/9cb9acb7b7ebada4d6bb3eef199337912ceeaa36))
  - Add `Source` type to allow knowing where a particular value is from. ([`c92d5c6`](https://github.com/GitoxideLabs/gitoxide/commit/c92d5c6a223e377c10c2ca6b822e7eeb9070e12c))
  - `Boolean` can use numbers to indicate true or false, drops support for `one` and `zero`. ([`6b90184`](https://github.com/GitoxideLabs/gitoxide/commit/6b901843cb18b3d31f8b0b84bb9ebbae279aff19))
  - All accessors in `File` are now using `impl AsRef<str>` where possible for added comfort. ([`3de0cfd`](https://github.com/GitoxideLabs/gitoxide/commit/3de0cfd81523e4ba7cc362d8625f85ebf8fd9172))
  - Much more comfortable API `file::*Mut` types thanks to `impl Into/AsRef`. ([`3d25fe6`](https://github.com/GitoxideLabs/gitoxide/commit/3d25fe6c7a52529488fab19c927d64a1bc75838f))
  - Rename `Mutable*` into `$1Mut` for consistency. ([`393b392`](https://github.com/GitoxideLabs/gitoxide/commit/393b392d515661e5c3e60629319fdab771c3d3f0))
  - `file::MutableSection::remove()` now actually removes keys _and_ values. ([`94dde44`](https://github.com/GitoxideLabs/gitoxide/commit/94dde44e8dd1a0b8d4e11f2627a3f6b345a15989))
  - Many more tests for MutableSection ([`ac843cb`](https://github.com/GitoxideLabs/gitoxide/commit/ac843cbef4a6322be706b978e6691bc36c5e458f))
  - Refactor ([`701266e`](https://github.com/GitoxideLabs/gitoxide/commit/701266e6e52456c0c1938732c260be19ec8029c9))
  - Conform APIs of `file::MutableValue` and `file::MutableMultiValue`. ([`0a7391a`](https://github.com/GitoxideLabs/gitoxide/commit/0a7391a6575f4035c51a46d34fa20c69e9d078e9))
  - `file::MutableMultiValue` escapes input values and maintains key separator specific whitespace. ([`048b925`](https://github.com/GitoxideLabs/gitoxide/commit/048b92531eb877a5a128e702504891bf1e31becf))
  - Place spaces around `key = value` pairs, or whatever is used in the source configuration. ([`5418bc7`](https://github.com/GitoxideLabs/gitoxide/commit/5418bc70e67476f8778656f2d577f1f9aa65ffbe))
  - Avoid extra copies when setting values and escaping them ([`a7eff01`](https://github.com/GitoxideLabs/gitoxide/commit/a7eff0166f200a403d4dba320280f20a70e9afc7))
  - Refactor ([`15cd1d2`](https://github.com/GitoxideLabs/gitoxide/commit/15cd1d2ba447ff27819f6cf398d31e96ff11b213))
  - More empty-value tests ([`511985a`](https://github.com/GitoxideLabs/gitoxide/commit/511985a8084f2a00e0550e5f2a85c93779385a1b))
  - Default space is just a single tab, not two ones ([`7e03b83`](https://github.com/GitoxideLabs/gitoxide/commit/7e03b835bd6f0f5b3f00dbc63e7960ce6364eaef))
  - Proper escaping of value bytes to allow round-tripping after mutation ([`8118644`](https://github.com/GitoxideLabs/gitoxide/commit/8118644625dc25b616e5f33c85f5100d600766e4))
  - Refactor ([`afa736a`](https://github.com/GitoxideLabs/gitoxide/commit/afa736aba385bd52e7f11fd89538aea99787ac9d))
  - A few tests for `MutableValue` showing that it's too buggy right now ([`5e6f9d9`](https://github.com/GitoxideLabs/gitoxide/commit/5e6f9d909db41926e829e464abc53ef05fbf620b))
  - Rename `file::MutableSection::set_leading_space()` to `set_leading_whitespace()`. ([`83a0922`](https://github.com/GitoxideLabs/gitoxide/commit/83a0922f06081312b79908835dac2b7f4e849bb3))
  - Whitespace in newly pushed keys is derived from first section value. ([`9f59356`](https://github.com/GitoxideLabs/gitoxide/commit/9f59356b4f6a1f5f7f35a62c9fbe4859bf8e8e5f))
  - `File::from_str()` implementation, to support `let config: File = "[core]".parse()?` ([`db1f34d`](https://github.com/GitoxideLabs/gitoxide/commit/db1f34dfb855058ac08e97d4715876b5db712f61))
  - Whitespace in mutable sections can be finely controlled, and is derived from existing sections ([`9157717`](https://github.com/GitoxideLabs/gitoxide/commit/9157717c2fb143b5decbdf60d18cc2bd99dde775))
  - Refactor ([`c88eea8`](https://github.com/GitoxideLabs/gitoxide/commit/c88eea87d7ece807ca5b1753b47ce89d3ad6a502))
  - Refactor ([`a0d6caa`](https://github.com/GitoxideLabs/gitoxide/commit/a0d6caa243aa293386d4ad164e1604f0e71c2cf3))
  - Auto-compute whitespace for sections, even though it probably needs to be better than that ([`ee9ac95`](https://github.com/GitoxideLabs/gitoxide/commit/ee9ac953180886cc483e1125b7f4e172af92c3ce))
  - Validation for Keys and header names ([`59ec7f7`](https://github.com/GitoxideLabs/gitoxide/commit/59ec7f7bf019d269573f8cc69f6d34b9458b1f1a))
  - Simplify specifying keys when mutating config values. ([`a93a156`](https://github.com/GitoxideLabs/gitoxide/commit/a93a156655d640ae63ff7c35b0a1f5d67a5ca20f))
  - `File::rename_section()` with validation of input arguments. ([`895ce40`](https://github.com/GitoxideLabs/gitoxide/commit/895ce40aabbe6d6af5b681a0d0942303fd6549a2))
  - Re-add newlines after multi-line values ([`9a2f597`](https://github.com/GitoxideLabs/gitoxide/commit/9a2f59742cf94643c5b9967b76042bcc7a4e1a71))
  - More header escaping tests ([`12cf005`](https://github.com/GitoxideLabs/gitoxide/commit/12cf0052d92ee5bee1926f50c879526b5903c175))
  - Enforce `parse::section::Header::new()` by making its fields private. ([`219cf7a`](https://github.com/GitoxideLabs/gitoxide/commit/219cf7ae0b35b3ac92f97974be52cd022698e01f))
  - `parse::Header::new(…)` with sub-section name validation ([`ae3895c`](https://github.com/GitoxideLabs/gitoxide/commit/ae3895c7882e0a543a44693faee5f760b49b54d7))
  - Section names are now validated. ([`cfd974f`](https://github.com/GitoxideLabs/gitoxide/commit/cfd974f46d2cbb99e7784a05f5e358fed0d4bcab))
  - Prepare for validation of `parse::section::Header` ([`00592f6`](https://github.com/GitoxideLabs/gitoxide/commit/00592f6b80abe15a32a890ddc2b1fbf6701798d8))
  - Basic escaping of subsection names during serialization ([`00d1a9b`](https://github.com/GitoxideLabs/gitoxide/commit/00d1a9b741845b49d8691262bef6e5c21876567e))
  - Refactor ([`9fac8e0`](https://github.com/GitoxideLabs/gitoxide/commit/9fac8e0066c9b1845d9e06fb30b61ca9e9d64555))
  - New roundtrip test on file level ([`78bb93c`](https://github.com/GitoxideLabs/gitoxide/commit/78bb93cf35b6a990bac64bbfc56144799ad36243))
  - Add `File::write_to()` and `File::to_bstring()`; remove some `TryFrom` impls. ([`4f6cd8c`](https://github.com/GitoxideLabs/gitoxide/commit/4f6cd8cf65c2d8698bffe327a19031c342b229a6))
  - Remove `Integer::to_bstring()` as well as some `TryFrom` impls. ([`0e392f8`](https://github.com/GitoxideLabs/gitoxide/commit/0e392f81e99c8c0ff29f41b9b86afd57cd99c245))
  - Remove `Boolean::to_bstring()` along with a few `From` impls. ([`b22732a`](https://github.com/GitoxideLabs/gitoxide/commit/b22732a2ab17213c4a1020859ec41f25ccabfbfc))
  - Add `parse::(Event|section::Header|Comment)::write_to(…)`. ([`d087f12`](https://github.com/GitoxideLabs/gitoxide/commit/d087f12eec73626eb327eaacef8ebb3836b02381))
  - Fix tests on windows ([`3d7fc18`](https://github.com/GitoxideLabs/gitoxide/commit/3d7fc188914337074775863acc1d6c15f47e913c))
  - Value normalization (via `value::normalize()` handles escape sequences. ([`f911707`](https://github.com/GitoxideLabs/gitoxide/commit/f911707b455ba6f3800b85f667f91e4d56027b91))
  - Refactor normalization and more tests ([`cf3bf4a`](https://github.com/GitoxideLabs/gitoxide/commit/cf3bf4a3bde6cdf20c63ffee1a5ae55a1f4e1742))
  - More escape characters for normalization ([`b92bd58`](https://github.com/GitoxideLabs/gitoxide/commit/b92bd580de45cb58cd2b3c4af430273e96139c79))
  - Review docs of `file::mutating` ([`2d5703e`](https://github.com/GitoxideLabs/gitoxide/commit/2d5703e5909946e4327e0372097273facaeca759))
  - Stable sort order for `File::sections_by_name_with_header()` ([`44dfec0`](https://github.com/GitoxideLabs/gitoxide/commit/44dfec07480cc2ac6fd01674b748cc03af51fed1))
  - Review `file::raw` module ([`6acf4a4`](https://github.com/GitoxideLabs/gitoxide/commit/6acf4a43fd63c1c5e24b2e21702dc79827e3d11e))
  - Don't over-normalize in comfort layer - all values are normalized now ([`b979a3b`](https://github.com/GitoxideLabs/gitoxide/commit/b979a3b318faada23a6cf073953b13f7828398af))
  - Docs for comfort level File API ([`eafc6ce`](https://github.com/GitoxideLabs/gitoxide/commit/eafc6ce14a9f3d3dbc585e34e465609385f07f69))
  - Review and refactor 'File::value' module ([`7aa8a0b`](https://github.com/GitoxideLabs/gitoxide/commit/7aa8a0b66f3508336e8c20a1a0d2b481e7b9bde8))
  - Allocation free `File::sections_by_name()` and `File::sections_by_name_with_header()`. ([`65c520c`](https://github.com/GitoxideLabs/gitoxide/commit/65c520c4de8187884f87059adf5cef9cbdcd90a2))
  - Refactor ([`2abffd6`](https://github.com/GitoxideLabs/gitoxide/commit/2abffd6f2224edd98f806b5dbd4fc0e1c60019c5))
  - Refactor ([`539c2f6`](https://github.com/GitoxideLabs/gitoxide/commit/539c2f67bede1247478ce75429690c2904915a89))
  - Refactor ([`f1668e9`](https://github.com/GitoxideLabs/gitoxide/commit/f1668e9d9e94f166fa05164612eab9ee26357d12))
  - Refactor ([`2599680`](https://github.com/GitoxideLabs/gitoxide/commit/2599680f7479e18612b4379efbe918139dde2345))
  - Refactor ([`879fad5`](https://github.com/GitoxideLabs/gitoxide/commit/879fad5afdcd90e248934e9c3b973d7bd438d1f9))
  - Fix docs ([`b2b82da`](https://github.com/GitoxideLabs/gitoxide/commit/b2b82da6c6d3c71b249c9ff2055cd98a58f1d988))
  - Once again zero-allocation for SectionBodyIter ([`ba69124`](https://github.com/GitoxideLabs/gitoxide/commit/ba691243778b3eb89452fd1277c50dfe83d0075f))
  - Refactor ([`33efef6`](https://github.com/GitoxideLabs/gitoxide/commit/33efef6de375e399fe33a02e7b6dace1a679ac7e))
  - Docs and refactor ([`700d6aa`](https://github.com/GitoxideLabs/gitoxide/commit/700d6aa34f2604ee72e619afb15c1bb6ce1697f2))
  - `Path::interpolate()` now takes `path::interpolate::Options` instead of three parameters. ([`ac57c44`](https://github.com/GitoxideLabs/gitoxide/commit/ac57c4479e7b6867e8b8e71f7cf76de759dc64a2))
  - Refactor `from_env` ([`c8693f9`](https://github.com/GitoxideLabs/gitoxide/commit/c8693f9058765671804c93ead1eea1175a94f87c))
  - Make fmt ([`a7d7751`](https://github.com/GitoxideLabs/gitoxide/commit/a7d7751822a1a8ac89930031707af57ad95d9cbd))
  - More doc adjustments ([`95fc20a`](https://github.com/GitoxideLabs/gitoxide/commit/95fc20a377aeb914d6b527c1d1b8e75d8c42c608))
  - Review docs of 'parse' module; refactor ([`a361c7f`](https://github.com/GitoxideLabs/gitoxide/commit/a361c7ff290cdae071a12351330013ad0043b517))
  - Refactor ([`8e84fda`](https://github.com/GitoxideLabs/gitoxide/commit/8e84fdadfc49ba61f258286acb0a707bfb2a396b))
  - `File::raw_multi_value()` to `File::raw_values()` ([`9cd9933`](https://github.com/GitoxideLabs/gitoxide/commit/9cd99337333f5ef4b30e0ec9461fc087699576e6))
  - `File::raw_multi_value_mut()` to `File::raw_values_mut()` ([`0076dcf`](https://github.com/GitoxideLabs/gitoxide/commit/0076dcf9b37f1d633bdad5573b40d34a9fbaba90))
  - `File::multi_value()` to `File::values()`. ([`a8604a2`](https://github.com/GitoxideLabs/gitoxide/commit/a8604a237782f8d60a185d4730db57bad81424a6))
  - Remove `String` type in favor of referring to the `File::string()` method. ([`0915051`](https://github.com/GitoxideLabs/gitoxide/commit/0915051798dd782b40617a1aa16abd71f6db1175))
  - Fix docs ([`8fa7600`](https://github.com/GitoxideLabs/gitoxide/commit/8fa7600847da6946784466213cea4c32ff9f7f92))
  - Refactor ([`b78e3fa`](https://github.com/GitoxideLabs/gitoxide/commit/b78e3fa792fad4f3e3f9d5c668afccd75bc551e0))
  - Change! Add `home_for_user` in `Path::interpolate(…)`. ([`f9e0ef3`](https://github.com/GitoxideLabs/gitoxide/commit/f9e0ef38e97fbc1e123d310dc696270d496438b6))
  - Simplify `Boolean` to be a wrapper around `bool`. ([`9cadc6f`](https://github.com/GitoxideLabs/gitoxide/commit/9cadc6f0cbaad0ac23f5469db2f040aecfbfb82c))
  - Use bitflags for `color::Attribute` instead of `Vec` of enums. ([`703922d`](https://github.com/GitoxideLabs/gitoxide/commit/703922dd4e1e5b27835298217ff4eb8ef1dc57ce))
  - A bitflag version of color attributes ([`23ec673`](https://github.com/GitoxideLabs/gitoxide/commit/23ec673baaf666fc38fda2f3b1ace9a8cf6816b8))
  - Refactor ([`4f21d1e`](https://github.com/GitoxideLabs/gitoxide/commit/4f21d1ed145bfd0d56d31be73fade25b104bab53))
  - Simplify `Color` API. ([`3fc4ac0`](https://github.com/GitoxideLabs/gitoxide/commit/3fc4ac04f46f869c6e3a94ce4bb8a5737aa0c524))
  - Deduplicate ([`c1b9cd4`](https://github.com/GitoxideLabs/gitoxide/commit/c1b9cd443ec103a01daee8b8226a53f560d62498))
  - First tests for colors specifically; fix space between tokens ([`e2bd055`](https://github.com/GitoxideLabs/gitoxide/commit/e2bd0557d9ab68a02216c252ab20aaec2e4efd4e))
  - Count newlines (for error display) in multi-line values as well ([`1ea919d`](https://github.com/GitoxideLabs/gitoxide/commit/1ea919d5ff81ab7b01b8201386ef63c7e081b537))
  - Zero-copy for section names ([`25b9760`](https://github.com/GitoxideLabs/gitoxide/commit/25b9760f9a6a79c6e28393f032150e37d5ae831e))
  - Prepare for copy-on-write subsections ([`7474997`](https://github.com/GitoxideLabs/gitoxide/commit/7474997216df2616a034fb9adc0938590f3ab7ed))
  - Another normalization case ([`637fe8f`](https://github.com/GitoxideLabs/gitoxide/commit/637fe8fca2ce36e07ad671a4454da512b709045c))
  - Allow backspaces in value parser ([`199e546`](https://github.com/GitoxideLabs/gitoxide/commit/199e5461cb85b11ce0b9a0e727fab40a49b78456))
  - Another failing test pointing at issues with normalization/escaping in parser ([`3c29321`](https://github.com/GitoxideLabs/gitoxide/commit/3c2932167aa45a89974be79123932bc964fe3ea9))
  - Found failing test with complex multi-line value ([`117401d`](https://github.com/GitoxideLabs/gitoxide/commit/117401ddb9dea1d78b867ddbafe57c2b37ec10f4))
  - Review `git-config::File` docs and rename some internal symbols ([`5a8b111`](https://github.com/GitoxideLabs/gitoxide/commit/5a8b111b9a3bba2c01d7d5e32fc58fd8a64b81ad))
  - More correctness for sub-section parsing ([`910af94`](https://github.com/GitoxideLabs/gitoxide/commit/910af94fe11bc6e1c270c5512af9124f8a2e0049))
  - Reduce top-level docs ([`cdfb13f`](https://github.com/GitoxideLabs/gitoxide/commit/cdfb13f5984c92c8e7f234e7751b66930291b461))
  - Refactor; remove unnecessary docs ([`c95e0b9`](https://github.com/GitoxideLabs/gitoxide/commit/c95e0b9331282e029ef6188880d11a892ed1b4bf))
  - Assure no important docs are missed ([`f5026fb`](https://github.com/GitoxideLabs/gitoxide/commit/f5026fb3b64bccf26bc8d5a74dbc5e89b98d9959))
  - Filtering supportort for `parse::Events`. ([`6ba2f80`](https://github.com/GitoxideLabs/gitoxide/commit/6ba2f8060768978ad7204e162fb2253ca8843879))
  - Deduplicate events instantiation ([`ead757c`](https://github.com/GitoxideLabs/gitoxide/commit/ead757c2a4b737d2f617cf23c370e2ca5c46b08b))
  - Unclutter lifetime declarations ([`e571fdb`](https://github.com/GitoxideLabs/gitoxide/commit/e571fdb4630ff373ece02efcd963724c05978ede))
  - Remove redundant documentation about errors ([`183c7ae`](https://github.com/GitoxideLabs/gitoxide/commit/183c7ae0d5f44bb468954a7ad18cc02a01d717bc))
  - Adjust to changes in `git-config` ([`c52cb95`](https://github.com/GitoxideLabs/gitoxide/commit/c52cb958f85b533e791ec6b38166a9d819f12dd4))
  - Remove `parse::Events::from_path` and `File::at` ([`14149ee`](https://github.com/GitoxideLabs/gitoxide/commit/14149eea54e2e8a25ac0ccdb2f6efe624f6eaa22))
  - Try to strike a balance between allocations and memory footprint ([`52bd1e7`](https://github.com/GitoxideLabs/gitoxide/commit/52bd1e7455d2b09811ea0ac5140c3693d3c1e1f7))
  - Allocation-free parsing as callback is passed through ([`ed00e22`](https://github.com/GitoxideLabs/gitoxide/commit/ed00e22cbdfea1d69d1d4c2b829effc26b493185))
  - Foundation for allocation free (and smallvec free) parsing ([`307c1af`](https://github.com/GitoxideLabs/gitoxide/commit/307c1afebfba952a4931a69796686b8a998c4cd9))
  - Slim down API surface of `parse::Events`. ([`73adcee`](https://github.com/GitoxideLabs/gitoxide/commit/73adceeae12270c0d470d4b7271c1fd6089d5c2d))
  - Remove `File::new()` method in favor of `File::default()`. ([`2e47167`](https://github.com/GitoxideLabs/gitoxide/commit/2e47167e4a963743494b2df6b0c15800cb876dd0))
  - A greatly simplified Events->File conversion ([`c5c4398`](https://github.com/GitoxideLabs/gitoxide/commit/c5c4398a56d4300c83c5be2ba66664bd11f49d5e))
  - Fix docs ([`5022be3`](https://github.com/GitoxideLabs/gitoxide/commit/5022be3bb7fa54c97e5110f74aaded9e2f1b6ca5))
  - About 30% faster parsing due to doing no less allocations for section events ([`050d0f0`](https://github.com/GitoxideLabs/gitoxide/commit/050d0f0dee9a64597855e85417460f6e84672b02))
  - Allocation-free fuzzing, with optimized footprints ([`2e149b9`](https://github.com/GitoxideLabs/gitoxide/commit/2e149b982ec57689c161924dd1d0b22c4fcb681f))
  - Allocation-free sections ([`d3a0c53`](https://github.com/GitoxideLabs/gitoxide/commit/d3a0c53864ccc9f8d2851d06f0154b9e8f9bcda7))
  - Allocation-free frontmatter ([`6c3f326`](https://github.com/GitoxideLabs/gitoxide/commit/6c3f3264911042e88afa0819414eb543a3626d11))
  - Remove last duplicate of top-level parse function ([`cd7a21f`](https://github.com/GitoxideLabs/gitoxide/commit/cd7a21f8381385833f5353925dc57c05c07e718d))
  - Workaround lack of GAT! ([`4fb327c`](https://github.com/GitoxideLabs/gitoxide/commit/4fb327c247f1c0260cb3a3443d81063b71e87fe4))
  - Remove duplication of top-level parser ([`0f5c99b`](https://github.com/GitoxideLabs/gitoxide/commit/0f5c99bffdb61e4665e83472275c5c8b0383650b))
  - A minimally invasive sketch of a parse Delegate ([`5958ffb`](https://github.com/GitoxideLabs/gitoxide/commit/5958ffbfec7724c1a47be8db210df03cf54c9374))
  - Fix docs ([`2186456`](https://github.com/GitoxideLabs/gitoxide/commit/218645618429258e48cb0fdb2bbfba3daa32ee2d))
  - Fix fuzz crash in parser ([`86e1a76`](https://github.com/GitoxideLabs/gitoxide/commit/86e1a76484be50f83d06d6c8a176107f8cb3dea6))
  - Rename `parse::event::List` to `parse::Events` ([`ea67650`](https://github.com/GitoxideLabs/gitoxide/commit/ea6765093b5475912ba1aa81d4440cbf5dd49fb6))
  - Rename `parse::State` to `parse::event::List` ([`89f5fca`](https://github.com/GitoxideLabs/gitoxide/commit/89f5fca843d999c5bea35fb3fe2a03dc3588f74e))
  - Update fuzz instructions and make it work ([`19300d5`](https://github.com/GitoxideLabs/gitoxide/commit/19300d5f37c201aba921a6bff9760996fec2108e))
  - Improve normalization; assure no extra copies are made on query. ([`4a01d98`](https://github.com/GitoxideLabs/gitoxide/commit/4a01d983f54a7713dea523f6032cbf5bb2b9dde8))
  - Refactor; assure `normalize` doesn't copy unnecessarily ([`ce069ca`](https://github.com/GitoxideLabs/gitoxide/commit/ce069ca0b6b44cd734f4d8b4525916d1ddb0de0b))
  - Normalize values in all the right places ([`91ba2dd`](https://github.com/GitoxideLabs/gitoxide/commit/91ba2ddcd3de63aa22dc6e863b26ce1893a36995))
  - Avoid unnecessary clones ([`e684488`](https://github.com/GitoxideLabs/gitoxide/commit/e68448831a94574ee3ca2fa36788f603c91d57a0))
  - Adapt to changes in `git-config` ([`363a826`](https://github.com/GitoxideLabs/gitoxide/commit/363a826144ad59518b5c1a3dbbc82d04e4fc062d))
  - Move `value::*` into the crate root, except for `Error` and `normalize_*()`. ([`3cdb089`](https://github.com/GitoxideLabs/gitoxide/commit/3cdb0890b71e62cfa92b1ed1760c88cb547ec729))
  - Rename `value::parse::Error` to `value::Error`. ([`748d921`](https://github.com/GitoxideLabs/gitoxide/commit/748d921efd7469d5c19e40ddcb9099e2462e3bbc))
  - Rename `value::TrueVariant` to `value::boolean::True` ([`7e8a225`](https://github.com/GitoxideLabs/gitoxide/commit/7e8a22590297f2f4aab76b53be512353637fb651))
  - Rename `IntegerSuffix` to `integer::Suffix` ([`8bcaec0`](https://github.com/GitoxideLabs/gitoxide/commit/8bcaec0599cf085a73b344f4f53fc023f6e31430))
  - Rename `value::Color(Attribute|Value)` to `value::color::Attribute` and `value::color::Name`. ([`d085037`](https://github.com/GitoxideLabs/gitoxide/commit/d085037ad9c067af7ce3ba3ab6e5d5ddb45b4057))
  - Refactor ([`a0f7f44`](https://github.com/GitoxideLabs/gitoxide/commit/a0f7f44c4fca20d3c9b95a3fafe65cef84c760e7))
  - Refactor ([`0845c84`](https://github.com/GitoxideLabs/gitoxide/commit/0845c84b6f694d97519d5f86a97bca49739df8bf))
  - Keep str in value API ([`ef5b48c`](https://github.com/GitoxideLabs/gitoxide/commit/ef5b48c71e0e78fa602699a2f8ca8563c10455c4))
  - Keep BStr even though str could be used. ([`aeca6cc`](https://github.com/GitoxideLabs/gitoxide/commit/aeca6cce7b4cfe67b18cd80abb600f1271ad6057))
  - Turn `parse::ParseOrIoError` into `parse::state::from_path::Error` ([`a0f6252`](https://github.com/GitoxideLabs/gitoxide/commit/a0f6252343a62b0b55eef02888ac00c09100687a))
  - Rename `parse::ParsedComment` into `parse::Comment` ([`b6b31e9`](https://github.com/GitoxideLabs/gitoxide/commit/b6b31e9c8dd8b3dc4860431069bb1cf5eacd1702))
  - Allocation-free hashing for section keys and names ([`44d0061`](https://github.com/GitoxideLabs/gitoxide/commit/44d00611178a4e2f6a080574c41355a50b79b181))
  - Allocation-free case-inequality tests for section keys and names ([`94608db`](https://github.com/GitoxideLabs/gitoxide/commit/94608db648cd717af43a97785ea842bc75361b7e))
  - Rename `parse::Section*` related types. ([`239cbfb`](https://github.com/GitoxideLabs/gitoxide/commit/239cbfb450a8cddfc5bec1de21f3dc54fab914ce))
  - Adjustments required due to changed in `git-config` ([`41bfd3b`](https://github.com/GitoxideLabs/gitoxide/commit/41bfd3b4122e37370d268608b60cb00a671a8879))
  - Rename `parse::Parser` to `parse::State`. ([`60af4c9`](https://github.com/GitoxideLabs/gitoxide/commit/60af4c9ecb1b99f21df0e8facc33e5f6fc70c424))
  - Rename `parser` module to `parse` ([`3724850`](https://github.com/GitoxideLabs/gitoxide/commit/3724850e0411f1f76e52c6c767fd8cebe8aea0f6))
  - Fix docs ([`b05aed1`](https://github.com/GitoxideLabs/gitoxide/commit/b05aed1cfc15a2e29d7796bad4c9a6d4019f4353))
  - Refactor ([`8bd9cd6`](https://github.com/GitoxideLabs/gitoxide/commit/8bd9cd695d608d05859d8bff4033883e71ce7caa))
  - Refactor ([`90dd2ce`](https://github.com/GitoxideLabs/gitoxide/commit/90dd2cec8ea88980365bfd08a16614d145e87095))
  - Fix docs ([`0d1be2b`](https://github.com/GitoxideLabs/gitoxide/commit/0d1be2b893574f2a9d4ba35ac4f2b3da710d4b03))
  - Rename `normalize_cow()` to `normalize()` and move all `normalize*` functions from `values` to the `value` module ([`58b2215`](https://github.com/GitoxideLabs/gitoxide/commit/58b22152a0295998935abb43563e9096589ef53e))
  - Documentation for feature flags ([`26e4a9c`](https://github.com/GitoxideLabs/gitoxide/commit/26e4a9c83af7550eab1acaf0256099774be97965))
  - `serde1` feature to add limited serde support ([`5a8f242`](https://github.com/GitoxideLabs/gitoxide/commit/5a8f242ee98793e2467e7bc9806f8780b9d320ce))
  - Remove unused serde feature ([`66a8237`](https://github.com/GitoxideLabs/gitoxide/commit/66a8237ff284c2cf7f80cc909c7b613b599e1358))
  - Move `Path` from `values` to `value` module ([`767bedc`](https://github.com/GitoxideLabs/gitoxide/commit/767bedccdae1f3e6faf853d59ecf884a06cc3827))
  - Move `Boolean` and `String` from `values` into `value` module ([`6033f3f`](https://github.com/GitoxideLabs/gitoxide/commit/6033f3f93d2356399a661567353a83a044662699))
  - Move `values::Integer` into `value` module ([`d4444e1`](https://github.com/GitoxideLabs/gitoxide/commit/d4444e18042891b0fe5b9c6e6813fed26df6c560))
  - Move `Color` to own `value` module ([`38f3117`](https://github.com/GitoxideLabs/gitoxide/commit/38f31174e8c117af675cdfbc21926133b821ec38))
  - Make symlink tests so that they test real-path conversion ([`d4fbf2e`](https://github.com/GitoxideLabs/gitoxide/commit/d4fbf2ea71ee1f285c195dd00bfa4e21bf429922))
  - Adjustments due to breaking changes in `git_path` ([`4420ae9`](https://github.com/GitoxideLabs/gitoxide/commit/4420ae932d5b20a9662a6d36353a27111b5cd672))
  - A test to validate relative includepaths aren't valid for includeIf ([`7d27dd5`](https://github.com/GitoxideLabs/gitoxide/commit/7d27dd5e3558a22865e0c9159d269577431097f3))
  - Reuse the initialized environment for a little speed ([`6001613`](https://github.com/GitoxideLabs/gitoxide/commit/600161324edc370707613841ce9228320c700bf6))
  - Also test against git baseline ([`adcddb0`](https://github.com/GitoxideLabs/gitoxide/commit/adcddb0056c14302f0133de251fa07e877b6f509))
  - Refactor ([`0229e25`](https://github.com/GitoxideLabs/gitoxide/commit/0229e2583ed7beccaf59dc0c82893c5b67c285dd))
  - Prevent race when calling `git` around `GIT_CONFIG_*` env vars ([`53efbf5`](https://github.com/GitoxideLabs/gitoxide/commit/53efbf54364c373426a7790c28c74c787670877a))
  - Remove duplicate gitdir tests that don't have a baseline ([`5c71394`](https://github.com/GitoxideLabs/gitoxide/commit/5c713946b1f35675bacb27bd5392addf25010942))
  - Remove unmotivated forward-slash conversion ([`3af09e5`](https://github.com/GitoxideLabs/gitoxide/commit/3af09e5800648df87cdaf22191dd4d1dc4b278a3))
  - Improved slash/backslash handling on windows ([`a3b7828`](https://github.com/GitoxideLabs/gitoxide/commit/a3b7828e8bf9d90775f10b0d996fc7ad82f92466))
  - Fix build warnings on windows ([`9d48b2f`](https://github.com/GitoxideLabs/gitoxide/commit/9d48b2f51777de37cc996ad54261f2d20f417901))
  - Fix windows test ([`a922f0a`](https://github.com/GitoxideLabs/gitoxide/commit/a922f0a817d290ef4a539bbf99238a4f96d443f9))
  - Refactor ([`d76aee2`](https://github.com/GitoxideLabs/gitoxide/commit/d76aee22498cb980ab0b53295a2e51af04a8cb7c))
  - Conforming subsection parsing handling backslashes like git ([`6366148`](https://github.com/GitoxideLabs/gitoxide/commit/6366148f538ee03314dd866e083157de810d4ad4))
  - Only copy pattern if required ([`b3a752a`](https://github.com/GitoxideLabs/gitoxide/commit/b3a752a0a873cf9d685e1893c8d35255d7f7323a))
  - Refactor ([`92fe564`](https://github.com/GitoxideLabs/gitoxide/commit/92fe56486c349a4b08bcefa3e3355c591e281afb))
  - Remove untested error case in integger parsing ([`2b21a35`](https://github.com/GitoxideLabs/gitoxide/commit/2b21a35e1ba31caea227515ddebc7608cdcca245))
  - Validate underflow as well ([`83eda34`](https://github.com/GitoxideLabs/gitoxide/commit/83eda3443a1b64ff7bc672fbfe16e3a69def1c6d))
  - Case-insensitive integer suffix handling ([`9034bd4`](https://github.com/GitoxideLabs/gitoxide/commit/9034bd45bba0aa7c6c5691c2e592c389949dd5d6))
  - Refactor tests ([`f943d2a`](https://github.com/GitoxideLabs/gitoxide/commit/f943d2aeb0773752adbb68d731305586ab2ce686))
  - Update changelog prior to release ([`1d07934`](https://github.com/GitoxideLabs/gitoxide/commit/1d079346e789b0acc9a4bdf7577b21c1c37b6106))
  - Minor refactor of tests ([`ebe551f`](https://github.com/GitoxideLabs/gitoxide/commit/ebe551fc16a98d4101799b0d657b42f445f5b16e))
  - Refactor ([`845fe37`](https://github.com/GitoxideLabs/gitoxide/commit/845fe373bf25de497f01209f4bed5132cc8eae65))
  - Refactor include path recursion logic ([`2862a07`](https://github.com/GitoxideLabs/gitoxide/commit/2862a0718e3bc03e4edda60f1b359dd6068e8d1d))
  - Ignore subsections when resolving include.path keys ([`baa300f`](https://github.com/GitoxideLabs/gitoxide/commit/baa300f844eadf8db6ca5503a0b426235d4ee6fb))
  - Assure `from_env()` include paths only use paths of the correct key ([`0d84ce8`](https://github.com/GitoxideLabs/gitoxide/commit/0d84ce8b229bcbbaa7ee1b3682bd3f374e803dff))
  - Remove unnecessary doc comments; remove unused field in Options ([`e94ded4`](https://github.com/GitoxideLabs/gitoxide/commit/e94ded49d8913bd74aff556ee745e83c5dffc3ac))
  - Add TODO to not forget reworking the 'fs' module ([`0b032e4`](https://github.com/GitoxideLabs/gitoxide/commit/0b032e44c1c124c80039e48cdf539e2bda68607c))
  - Use the same BOM bytes as in git-attributes ([`7204755`](https://github.com/GitoxideLabs/gitoxide/commit/7204755a4e800dfc58cc667f4e751359badf548b))
  - Refactor ([`85be984`](https://github.com/GitoxideLabs/gitoxide/commit/85be98437be80d8f79fbfbc032972e4395f19ef0))
  - Add from_paths::Options::default(); minor refactor ([`bcd038c`](https://github.com/GitoxideLabs/gitoxide/commit/bcd038cccc197cca9012db268dd7502d05c88369))
  - Implement include.path support ([`a392988`](https://github.com/GitoxideLabs/gitoxide/commit/a3929880e1639eba448aec15333dfaf08ac2dd28))
  - Fix docs ([`3e7ef3e`](https://github.com/GitoxideLabs/gitoxide/commit/3e7ef3e6bb5915126da5486ef627e4edf6a727ff))
  - More descriptive test names ([`049b243`](https://github.com/GitoxideLabs/gitoxide/commit/049b2434dfbc97fa5734d852ebc8d07b18265e8a))
  - Turn PathError into path::interpolate::Error; refactor ([`27085e0`](https://github.com/GitoxideLabs/gitoxide/commit/27085e0e7a1d5067cbc5a8083953446bc6926c5d))
  - Work with std::path::* during interpolation ([`f0ff687`](https://github.com/GitoxideLabs/gitoxide/commit/f0ff6879d0453be2fa2700f5a2432c3a5c830c31))
  - Fix build ([`f6d9693`](https://github.com/GitoxideLabs/gitoxide/commit/f6d969370b8ef05b3b29983dcd9f6fa11d6225f2))
  - Make `Path::interpolate()` more useful by returning an actual `PathBuf` ([`86aa7b3`](https://github.com/GitoxideLabs/gitoxide/commit/86aa7b3a98f933d9eff377fc426f37a22bf473be))
  - Don't interpolate on Path creation due to missing context ([`a071ce8`](https://github.com/GitoxideLabs/gitoxide/commit/a071ce8f49cd70802776effbd25777a4e65d036c))
  - Add AsRef and Deref for values::Path; additional assertions ([`0666a35`](https://github.com/GitoxideLabs/gitoxide/commit/0666a358b3b7aadda504979e543cc2058b478bfe))
  - Add `git_config::values::Path` for a typesafe git path ([`e4d6685`](https://github.com/GitoxideLabs/gitoxide/commit/e4d6685064ad2b433f8acd3a74b320bf0169a994))
- **[#386](https://github.com/GitoxideLabs/gitoxide/issues/386)**
  - Sketch `Permissions` for git-config ([`8443330`](https://github.com/GitoxideLabs/gitoxide/commit/8443330b051c109742fe55928e2afd36fc0172fd))
- **[#404](https://github.com/GitoxideLabs/gitoxide/issues/404)**
  - Add test to clarify underscores in sections headers aren't allowed ([`47079d4`](https://github.com/GitoxideLabs/gitoxide/commit/47079d470e44b1adf515ae4df2bed945b7e91108))
- **[#436](https://github.com/GitoxideLabs/gitoxide/issues/436)**
  - Remove outdated examples ([`cb9529e`](https://github.com/GitoxideLabs/gitoxide/commit/cb9529e18b222b9fd9f8c1bb0dba8038a6ea1d4b))
- **[#450](https://github.com/GitoxideLabs/gitoxide/issues/450)**
  - `File::boolean()` now correctly handles implicit bools across sections. ([`839f776`](https://github.com/GitoxideLabs/gitoxide/commit/839f776454d7a8522c0f2887c90fc41b20576bd9))
  - Be sure to globally order section ids when traversed by name. ([`21a5229`](https://github.com/GitoxideLabs/gitoxide/commit/21a522902257efb82eeea277d31e0b5ca67d6ef4))
  - `file::SectionMut::push()` now properly creates empty values. ([`7d92c61`](https://github.com/GitoxideLabs/gitoxide/commit/7d92c61abc2c54f4a64c35b37bcd1843a8d1da9c))
  - Refactor ([`041ede9`](https://github.com/GitoxideLabs/gitoxide/commit/041ede9fe1581a733ea47033ba58265c2ef88bcd))
  - Adapt to changes in `git-ref` ([`d40beb3`](https://github.com/GitoxideLabs/gitoxide/commit/d40beb3b5744139b56ed68de4caa62a242df2d3a))
  - Add `Kind::GitInstallation` for a way to obtain special git-installation configuration paths. ([`27fb1ce`](https://github.com/GitoxideLabs/gitoxide/commit/27fb1ce27d2985eb1ee8bee5fffaf759902571fb))
  - Upgrade `bstr` to `1.0.1` ([`99905ba`](https://github.com/GitoxideLabs/gitoxide/commit/99905bacace8aed42b16d43f0f04cae996cb971c))
  - `git-config` now uses `git-config-value`. ([`5ad2965`](https://github.com/GitoxideLabs/gitoxide/commit/5ad296577d837b0699b4718fa2be3d0978c4e342))
  - Port tests over as well ([`9b28df2`](https://github.com/GitoxideLabs/gitoxide/commit/9b28df22b858b6f1c9ca9b07a5a1c0cc300b50f0))
  - Properly handle boolean values such that `a` is true but `a=` is false. ([`08c50a4`](https://github.com/GitoxideLabs/gitoxide/commit/08c50a47fa901457194539c7db74ad47ab2f8b60))
  - Fix config tests on windows ([`7a871c2`](https://github.com/GitoxideLabs/gitoxide/commit/7a871c2a5691ae973804ff66af9608070733b366))
  - Keep track of a severe limitation and prepare tests for fixing it. ([`7c58516`](https://github.com/GitoxideLabs/gitoxide/commit/7c585162454c476fe93f032c8a2329cffd7c054f))
  - `file::SectionMut::push()` now supports values without key-value separator. ([`b6cd6ac`](https://github.com/GitoxideLabs/gitoxide/commit/b6cd6ace412b0c0df4bacbe7ed7ef6608f27909c))
  - Refactor ([`5415449`](https://github.com/GitoxideLabs/gitoxide/commit/541544953c52ff3df8c8e21f6aca366840faca3e))
  - `File::set_raw_value_filter()` to set values only in sections passing a filter. ([`9937d0e`](https://github.com/GitoxideLabs/gitoxide/commit/9937d0e00df3a523484c7ae2850be2712a1a4c9a))
  - `File::section_mut_or_create_new_filter()` to allow chosing which sections to add values to. ([`17455c9`](https://github.com/GitoxideLabs/gitoxide/commit/17455c9d93ad38bfee2560f5a4e60324dee3b4e5))
  - Add `File::set_raw_value()` to unconditionally set single values, and make the value itself easier to provide. ([`2b2357e`](https://github.com/GitoxideLabs/gitoxide/commit/2b2357e9cc54539e0dbe7c0e22802f2b884160d8))
  - `File::section_mut_or_create_new(…)` to obtain an existing or new section for mutation. ([`5902f54`](https://github.com/GitoxideLabs/gitoxide/commit/5902f54b93101a6290fcf89f9f13fdbea3678e00))
  - `File::set_raw_[multi_]value()` to `::set_existing_raw_[multi_]value`. ([`69ec594`](https://github.com/GitoxideLabs/gitoxide/commit/69ec5940d3f37eb4dace8f1ed7616b5988984d15))
- **[#470](https://github.com/GitoxideLabs/gitoxide/issues/470)**
  - Update changelogs prior to release ([`caa7a1b`](https://github.com/GitoxideLabs/gitoxide/commit/caa7a1bdef74d7d3166a7e38127a59f5ab3cfbdd))
- **[#482](https://github.com/GitoxideLabs/gitoxide/issues/482)**
  - Refactor ([`1ee9918`](https://github.com/GitoxideLabs/gitoxide/commit/1ee991847a5adeaaeb6e80ae626c28b0ba89e0af))
- **[#691](https://github.com/GitoxideLabs/gitoxide/issues/691)**
  - Set `rust-version` to 1.64 ([`55066ce`](https://github.com/GitoxideLabs/gitoxide/commit/55066ce5fd71209abb5d84da2998b903504584bb))
- **[#737](https://github.com/GitoxideLabs/gitoxide/issues/737)**
  - Add `File::write_to_filter()` to have a filter select the section to write. ([`4b424ab`](https://github.com/GitoxideLabs/gitoxide/commit/4b424ab73d20833deb0c674eeeeaaa8cc2358932))
  - Add `File::set_meta()` to affect what metadata new sections receive. ([`3fa86e1`](https://github.com/GitoxideLabs/gitoxide/commit/3fa86e1d01a75688cd8948a39ba415bcebfef02d))
  - `File::section(...)` could panic due to invlid expectation. ([`8836f5a`](https://github.com/GitoxideLabs/gitoxide/commit/8836f5ada0078febf8aeb0e6b59d0fc4c588bc28))
- **[#XXX](https://github.com/GitoxideLabs/gitoxide/issues/XXX)**
  - Prepare changelogs prior to release ([`8c0bca3`](https://github.com/GitoxideLabs/gitoxide/commit/8c0bca37ff9fbaadbe55561fb2b0d649980c95b1))
- **Uncategorized**
  - Release gix-config v0.16.1, gix-command v0.2.3, gix-prompt v0.3.2, gix-url v0.13.2, gix-credentials v0.9.1, gix-diff v0.26.1, gix-discover v0.13.0, gix-hashtable v0.1.1, gix-bitmap v0.2.1, gix-traverse v0.22.1, gix-index v0.12.3, gix-mailmap v0.9.2, gix-chunk v0.4.1, gix-pack v0.30.2, gix-odb v0.40.2, gix-packetline v0.14.2, gix-transport v0.25.4, gix-protocol v0.26.3, gix-revision v0.10.3, gix-refspec v0.7.2, gix-worktree v0.12.2, gix v0.36.0 ([`41d57b9`](https://github.com/GitoxideLabs/gitoxide/commit/41d57b98964094fc1528adb09f69ca824229bf25))
  - Release gix-attributes v0.8.2, gix-config-value v0.10.1, gix-tempfile v3.0.2, gix-lock v3.0.2, gix-validate v0.7.2, gix-object v0.26.1, gix-ref v0.24.0, gix-sec v0.6.2, gix-config v0.16.1, gix-command v0.2.3, gix-prompt v0.3.2, gix-url v0.13.2, gix-credentials v0.9.1, gix-diff v0.26.1, gix-discover v0.13.0, gix-hashtable v0.1.1, gix-bitmap v0.2.1, gix-traverse v0.22.1, gix-index v0.12.3, gix-mailmap v0.9.2, gix-chunk v0.4.1, gix-pack v0.30.2, gix-odb v0.40.2, gix-packetline v0.14.2, gix-transport v0.25.4, gix-protocol v0.26.3, gix-revision v0.10.3, gix-refspec v0.7.2, gix-worktree v0.12.2, gix v0.36.0 ([`e313112`](https://github.com/GitoxideLabs/gitoxide/commit/e31311257bd138b52042dea5fc40c3abab7f269b))
  - Release gix-features v0.26.4, gix-actor v0.17.1, gix-glob v0.5.3, gix-path v0.7.1, gix-quote v0.4.1, gix-attributes v0.8.2, gix-config-value v0.10.1, gix-tempfile v3.0.2, gix-lock v3.0.2, gix-validate v0.7.2, gix-object v0.26.1, gix-ref v0.24.0, gix-sec v0.6.2, gix-config v0.16.1, gix-command v0.2.3, gix-prompt v0.3.2, gix-url v0.13.2, gix-credentials v0.9.1, gix-diff v0.26.1, gix-discover v0.13.0, gix-hashtable v0.1.1, gix-bitmap v0.2.1, gix-traverse v0.22.1, gix-index v0.12.3, gix-mailmap v0.9.2, gix-chunk v0.4.1, gix-pack v0.30.2, gix-odb v0.40.2, gix-packetline v0.14.2, gix-transport v0.25.4, gix-protocol v0.26.3, gix-revision v0.10.3, gix-refspec v0.7.2, gix-worktree v0.12.2, gix v0.36.0 ([`6efd0d3`](https://github.com/GitoxideLabs/gitoxide/commit/6efd0d31fbeca31ab7319aa2ac97bb31dc4ce055))
  - Release gix-date v0.4.2, gix-hash v0.10.2, gix-features v0.26.4, gix-actor v0.17.1, gix-glob v0.5.3, gix-path v0.7.1, gix-quote v0.4.1, gix-attributes v0.8.2, gix-config-value v0.10.1, gix-tempfile v3.0.2, gix-lock v3.0.2, gix-validate v0.7.2, gix-object v0.26.1, gix-ref v0.24.0, gix-sec v0.6.2, gix-config v0.16.1, gix-command v0.2.3, gix-prompt v0.3.2, gix-url v0.13.2, gix-credentials v0.9.1, gix-diff v0.26.1, gix-discover v0.13.0, gix-hashtable v0.1.1, gix-bitmap v0.2.1, gix-traverse v0.22.1, gix-index v0.12.3, gix-mailmap v0.9.2, gix-chunk v0.4.1, gix-pack v0.30.2, gix-odb v0.40.2, gix-packetline v0.14.2, gix-transport v0.25.4, gix-protocol v0.26.3, gix-revision v0.10.3, gix-refspec v0.7.2, gix-worktree v0.12.2, gix v0.36.0 ([`6ccc88a`](https://github.com/GitoxideLabs/gitoxide/commit/6ccc88a8e4a56973b1a358cf72dc012ee3c75d56))
  - Merge branch 'rename-crates' into inform-about-gix-rename ([`c9275b9`](https://github.com/GitoxideLabs/gitoxide/commit/c9275b99ea43949306d93775d9d78c98fb86cfb1))
  - Rename `git-testtools` to `gix-testtools` ([`b65c33d`](https://github.com/GitoxideLabs/gitoxide/commit/b65c33d256cfed65d11adeff41132e3e58754089))
  - Adjust to renaming of `git-pack` to `gix-pack` ([`1ee81ad`](https://github.com/GitoxideLabs/gitoxide/commit/1ee81ad310285ee4aa118118a2be3810dbace574))
  - Adjust to renaming of `git-odb` to `gix-odb` ([`476e2ad`](https://github.com/GitoxideLabs/gitoxide/commit/476e2ad1a64e9e3f0d7c8651d5bcbee36cd78241))
  - Adjust to renaming of `git-index` to `gix-index` ([`86db5e0`](https://github.com/GitoxideLabs/gitoxide/commit/86db5e09fc58ce66b252dc13b8d7e2c48e4d5062))
  - Adjust to renaming of `git-diff` to `gix-diff` ([`49a163e`](https://github.com/GitoxideLabs/gitoxide/commit/49a163ec8b18f0e5fcd05a315de16d5d8be7650e))
  - Adjust to renaming of `git-commitgraph` to `gix-commitgraph` ([`f1dd0a3`](https://github.com/GitoxideLabs/gitoxide/commit/f1dd0a3366e31259af029da73228e8af2f414244))
  - Adjust to renaming of `git-mailmap` to `gix-mailmap` ([`2e28c56`](https://github.com/GitoxideLabs/gitoxide/commit/2e28c56bb9f70de6f97439818118d3a25859698f))
  - Adjust to renaming of `git-discover` to `gix-discover` ([`53adfe1`](https://github.com/GitoxideLabs/gitoxide/commit/53adfe1c34e9ea3b27067a97b5e7ac80b351c441))
  - Adjust to renaming of `git-lfs` to `gix-lfs` ([`b9225c8`](https://github.com/GitoxideLabs/gitoxide/commit/b9225c830daf1388484ee7e05f727990fdeff43c))
  - Adjust to renaming of `git-chunk` to `gix-chunk` ([`59194e3`](https://github.com/GitoxideLabs/gitoxide/commit/59194e3a07853eae0624ebc4907478d1de4f7599))
  - Adjust to renaming of `git-bitmap` to `gix-bitmap` ([`75f2a07`](https://github.com/GitoxideLabs/gitoxide/commit/75f2a079b17489f62bc43e1f1d932307375c4f9d))
  - Adjust to renaming for `git-protocol` to `gix-protocol` ([`823795a`](https://github.com/GitoxideLabs/gitoxide/commit/823795addea3810243cab7936cd8ec0137cbc224))
  - Adjust to renaming of `git-refspec` to `gix-refspec` ([`c958802`](https://github.com/GitoxideLabs/gitoxide/commit/c9588020561577736faa065e7e5b5bb486ca8fe1))
  - Adjust to renaming of `git-revision` to `gix-revision` ([`ee0ee84`](https://github.com/GitoxideLabs/gitoxide/commit/ee0ee84607c2ffe11ee75f27a31903db68afed02))
  - Adjust to renaming of `git-transport` to `gix-transport` ([`b2ccf71`](https://github.com/GitoxideLabs/gitoxide/commit/b2ccf716dc4425bb96651d4d58806a3cc2da219e))
  - Adjust to renaming of `git-credentials` to `gix-credentials` ([`6b18abc`](https://github.com/GitoxideLabs/gitoxide/commit/6b18abcf2856f02ab938d535a65e51ac282bf94a))
  - Adjust to renaming of `git-prompt` to `gix-prompt` ([`6a4654e`](https://github.com/GitoxideLabs/gitoxide/commit/6a4654e0d10ab773dd219cb4b731c0fc1471c36d))
  - Adjust to renaming of `git-command` to `gix-command` ([`d26b8e0`](https://github.com/GitoxideLabs/gitoxide/commit/d26b8e046496894ae06b0bbfdba77196976cd975))
  - Adjust to renaming of `git-packetline` to `gix-packetline` ([`5cbd22c`](https://github.com/GitoxideLabs/gitoxide/commit/5cbd22cf42efb760058561c6c3bbcd4dab8c8be1))
  - Adjust to renaming of `git-worktree` to `gix-worktree` ([`73a1282`](https://github.com/GitoxideLabs/gitoxide/commit/73a12821b3d9b66ec1714d07dd27eb7a73e3a544))
  - Adjust to renamining of `git-hashtable` to `gix-hashtable` ([`26a0c98`](https://github.com/GitoxideLabs/gitoxide/commit/26a0c98d0a389b03e3dc7bfc758b37155e285244))
  - Adjust to renamining of `git-worktree` to `gix-worktree` ([`108bb1a`](https://github.com/GitoxideLabs/gitoxide/commit/108bb1a634f4828853fb590e9fc125f79441dd38))
  - Adjust to renaming of `git-url` to `gix-url` ([`b50817a`](https://github.com/GitoxideLabs/gitoxide/commit/b50817aadb143e19f61f64e19b19ec1107d980c6))
  - Adjust to renaming of `git-date` to `gix-date` ([`9a79ff2`](https://github.com/GitoxideLabs/gitoxide/commit/9a79ff2d5cc74c1efad9f41e21095ae498cce00b))
  - Adjust to renamining of `git-attributes` to `gix-attributes` ([`4a8b3b8`](https://github.com/GitoxideLabs/gitoxide/commit/4a8b3b812ac26f2a2aee8ce8ca81591273383c84))
  - Adjust to renaminig of `git-quote` to `gix-quote` ([`648025b`](https://github.com/GitoxideLabs/gitoxide/commit/648025b7ca94411fdd0d90c53e5faede5fde6c8d))
  - Adjust to renaming of `git-config` to `gix-config` ([`3a861c8`](https://github.com/GitoxideLabs/gitoxide/commit/3a861c8f049f6502d3bcbdac752659aa1aeda46a))
  - Rename `git-config` to `gix-config` ([`dd6d63e`](https://github.com/GitoxideLabs/gitoxide/commit/dd6d63e1decb91836b489c94c19b0283b50a05de))
  - Adjust to renaming of `git-ref` to `gix-ref` ([`1f5f695`](https://github.com/GitoxideLabs/gitoxide/commit/1f5f695407b034377d94b172465ff573562b3fc3))
  - Adjust to renaming of `git-lock` to `gix-lock` ([`2028e78`](https://github.com/GitoxideLabs/gitoxide/commit/2028e7884ae1821edeec81612f501e88e4722b17))
  - Adjust to renaming of `git-tempfile` to `gix-tempfile` ([`b6cc3eb`](https://github.com/GitoxideLabs/gitoxide/commit/b6cc3ebb5137084a6327af16a7d9364d8f092cc9))
  - Adjust to renaming of `git-object` to `gix-object` ([`fc86a1e`](https://github.com/GitoxideLabs/gitoxide/commit/fc86a1e710ad7bf076c25cc6f028ddcf1a5a4311))
  - Adjust to renaming of `git-actor` to `gix-actor` ([`4dc9b44`](https://github.com/GitoxideLabs/gitoxide/commit/4dc9b44dc52f2486ffa2040585c6897c1bf55df4))
  - Adjust to renaming of `git-validate` to `gix-validate` ([`5e40ad0`](https://github.com/GitoxideLabs/gitoxide/commit/5e40ad078af3d08cbc2ca81ce755c0ed8a065b4f))
  - Adjust to renaming of `git-hash` to `gix-hash` ([`4a9d025`](https://github.com/GitoxideLabs/gitoxide/commit/4a9d0257110c3efa61d08c8457c4545b200226d1))
  - Adjust to renaming of `git-features` to `gix-features` ([`e2dd68a`](https://github.com/GitoxideLabs/gitoxide/commit/e2dd68a417aad229e194ff20dbbfd77668096ec6))
  - Adjust to renaming of `git-glob` to `gix-glob` ([`35b2a3a`](https://github.com/GitoxideLabs/gitoxide/commit/35b2a3acbc8f2a03f151bc0a3863163844e0ca86))
  - Adjust to renaming of `git-sec` to `gix-sec` ([`eabbb92`](https://github.com/GitoxideLabs/gitoxide/commit/eabbb923bd5a32fc80fa80f96cfdc2ab7bb2ed17))
  - Adapt to renaming of `git-path` to `gix-path` ([`d3bbcfc`](https://github.com/GitoxideLabs/gitoxide/commit/d3bbcfccad80fc44ea8e7bf819f23adaca06ba2d))
  - Adjust to rename of `git-config-value` to `gix-config-value` ([`622b3e1`](https://github.com/GitoxideLabs/gitoxide/commit/622b3e1d0bffa0f8db73697960f9712024fac430))
  - Release git-features v0.26.4 ([`109f434`](https://github.com/GitoxideLabs/gitoxide/commit/109f434e66559a791d541f86876ded8df10766f1))
  - Release git-features v0.26.3 ([`1ecfb7f`](https://github.com/GitoxideLabs/gitoxide/commit/1ecfb7f8bfb24432690d8f31367488f2e59a642a))
  - Release git-config v0.16.1, git-revision v0.10.3, gix v0.35.0 ([`74390ba`](https://github.com/GitoxideLabs/gitoxide/commit/74390baf9d177a1abe3c7c35f1d9bc67faba1e97))
  - Prepare changelogs prior to release ([`446f866`](https://github.com/GitoxideLabs/gitoxide/commit/446f866d146e255ab8302b89f87bf28f2c5f3733))
  - Merge branch 'rename-crates' ([`6461c3d`](https://github.com/GitoxideLabs/gitoxide/commit/6461c3da4d6daee857606d94294c3f87fc36965a))
  - Rename `git-repository` to `gix` ([`7bed2a9`](https://github.com/GitoxideLabs/gitoxide/commit/7bed2a96604397fa990f427b1a970ddeb6f09f1c))
  - Release git-date v0.4.2, git-hash v0.10.2, git-features v0.26.2, git-actor v0.17.1, git-glob v0.5.3, git-path v0.7.1, git-quote v0.4.1, git-attributes v0.8.2, git-config-value v0.10.1, git-tempfile v3.0.2, git-lock v3.0.2, git-validate v0.7.2, git-object v0.26.1, git-ref v0.24.0, git-sec v0.6.2, git-config v0.16.0, git-command v0.2.3, git-prompt v0.3.2, git-url v0.13.2, git-credentials v0.9.1, git-diff v0.26.1, git-discover v0.13.0, git-hashtable v0.1.1, git-bitmap v0.2.1, git-traverse v0.22.1, git-index v0.12.3, git-mailmap v0.9.2, git-chunk v0.4.1, git-pack v0.30.2, git-odb v0.40.2, git-packetline v0.14.2, git-transport v0.25.4, git-protocol v0.26.3, git-revision v0.10.2, git-refspec v0.7.2, git-worktree v0.12.2, git-repository v0.34.0, safety bump 3 crates ([`c196d20`](https://github.com/GitoxideLabs/gitoxide/commit/c196d206d57a310b1ce974a1cf0e7e6d6db5c4d6))
  - Prepare changelogs prior to release ([`7c846d2`](https://github.com/GitoxideLabs/gitoxide/commit/7c846d2102dc767366771925212712ef8cc9bf07))
  - Merge branch 'Lioness100/main' ([`1e544e8`](https://github.com/GitoxideLabs/gitoxide/commit/1e544e82455bf9ecb5e3c2146280eaf7ecd81f16))
  - Fix typos ([`39ed9ed`](https://github.com/GitoxideLabs/gitoxide/commit/39ed9eda62b7718d5109135e5ad406fb1fe2978c))
  - Upgrade serial-test to 1.0 ([`9ab3e25`](https://github.com/GitoxideLabs/gitoxide/commit/9ab3e25e4c1ff6d504a79521cfa9453a7e7e7465))
  - Thanks clippy ([`bac57dd`](https://github.com/GitoxideLabs/gitoxide/commit/bac57dd05ea2d5a4ee45ef9350fa3f2e19474bc0))
  - Merge branch 'adjustments-for-cargo' ([`7bba270`](https://github.com/GitoxideLabs/gitoxide/commit/7bba2709488b7eb999b8136dbab03af977241678))
  - Transfer knowledge about configuration and its usage into the type system. ([`2faad43`](https://github.com/GitoxideLabs/gitoxide/commit/2faad43d11283ff06381c51d2466307cfb8736ff))
  - Break cyclical dev dependencies ([`1fea18f`](https://github.com/GitoxideLabs/gitoxide/commit/1fea18f5f8b4189a23dc4fa3f041a672f6fbcfb3))
  - Release git-date v0.4.1, git-features v0.26.1, git-glob v0.5.2, git-attributes v0.8.1, git-tempfile v3.0.1, git-ref v0.23.1, git-sec v0.6.1, git-config v0.15.1, git-prompt v0.3.1, git-url v0.13.1, git-discover v0.12.1, git-index v0.12.2, git-mailmap v0.9.1, git-pack v0.30.1, git-odb v0.40.1, git-transport v0.25.3, git-protocol v0.26.2, git-revision v0.10.1, git-refspec v0.7.1, git-worktree v0.12.1, git-repository v0.33.0 ([`5b5b380`](https://github.com/GitoxideLabs/gitoxide/commit/5b5b3809faa71c658db38b40dfc410224d08a367))
  - Prepare changelogs prior to release ([`93bef97`](https://github.com/GitoxideLabs/gitoxide/commit/93bef97b3c0c75d4bf7119fdd787516e1efc77bf))
  - Merge branch 'patch-1' ([`b93f0c4`](https://github.com/GitoxideLabs/gitoxide/commit/b93f0c49fc677b6c19aea332cbfc1445ce475375))
  - Fix underflow ([`4fc214a`](https://github.com/GitoxideLabs/gitoxide/commit/4fc214a02f8b83f5f5bcefcead0a1ee22c4f8088))
  - Thanks clippy ([`b34c9fe`](https://github.com/GitoxideLabs/gitoxide/commit/b34c9fe58223862712eacc1cb7353e497a4b9778))
  - Thanks clippy ([`9e04685`](https://github.com/GitoxideLabs/gitoxide/commit/9e04685dd3f109bfb27663f9dc7c04102e660bf2))
  - Uprgade serial_test to 0.10 ([`8623b5a`](https://github.com/GitoxideLabs/gitoxide/commit/8623b5a36f3e82cd694f7772798e36656cbfcd0a))
  - Release git-ref v0.23.0, git-config v0.15.0, git-command v0.2.2, git-diff v0.26.0, git-discover v0.12.0, git-mailmap v0.9.0, git-pack v0.30.0, git-odb v0.40.0, git-transport v0.25.2, git-protocol v0.26.1, git-revision v0.10.0, git-refspec v0.7.0, git-worktree v0.12.0, git-repository v0.32.0 ([`ffb5b6a`](https://github.com/GitoxideLabs/gitoxide/commit/ffb5b6a21cb415315db6fd5294940c7c6deb4538))
  - Prepare changelogs prior to release ([`4381a03`](https://github.com/GitoxideLabs/gitoxide/commit/4381a03a34c305f31713cce234c2afbf8ac60f01))
  - Merge branch 'signature-resolution' ([`0f7edc1`](https://github.com/GitoxideLabs/gitoxide/commit/0f7edc1ec87774917c8683dfea2c4989d0762648))
  - Adapt to changes in `git-repository` ([`d9b7df9`](https://github.com/GitoxideLabs/gitoxide/commit/d9b7df937ef7196068c3e163536f2aa35a38495b))
  - Release git-date v0.4.0, git-actor v0.17.0, git-object v0.26.0, git-traverse v0.22.0, git-index v0.12.0, safety bump 15 crates ([`0e3d0a5`](https://github.com/GitoxideLabs/gitoxide/commit/0e3d0a56d7e6a60c6578138f2690b4fa54a2072d))
  - Release git-features v0.26.0, git-actor v0.16.0, git-attributes v0.8.0, git-object v0.25.0, git-ref v0.22.0, git-config v0.14.0, git-command v0.2.1, git-url v0.13.0, git-credentials v0.9.0, git-diff v0.25.0, git-discover v0.11.0, git-traverse v0.21.0, git-index v0.11.0, git-mailmap v0.8.0, git-pack v0.29.0, git-odb v0.39.0, git-transport v0.25.0, git-protocol v0.26.0, git-revision v0.9.0, git-refspec v0.6.0, git-worktree v0.11.0, git-repository v0.31.0, safety bump 24 crates ([`5ac9fbe`](https://github.com/GitoxideLabs/gitoxide/commit/5ac9fbe265a5b61c533a2a6b3abfed2bdf7f89ad))
  - Prepare changelogs prior to release ([`30d8ca1`](https://github.com/GitoxideLabs/gitoxide/commit/30d8ca19284049dcfbb0de2698cafae1d1a16b0c))
  - Release git-date v0.3.1, git-features v0.25.0, git-actor v0.15.0, git-glob v0.5.1, git-path v0.7.0, git-attributes v0.7.0, git-config-value v0.10.0, git-lock v3.0.1, git-validate v0.7.1, git-object v0.24.0, git-ref v0.21.0, git-sec v0.6.0, git-config v0.13.0, git-prompt v0.3.0, git-url v0.12.0, git-credentials v0.8.0, git-diff v0.24.0, git-discover v0.10.0, git-traverse v0.20.0, git-index v0.10.0, git-mailmap v0.7.0, git-pack v0.28.0, git-odb v0.38.0, git-packetline v0.14.1, git-transport v0.24.0, git-protocol v0.25.0, git-revision v0.8.0, git-refspec v0.5.0, git-worktree v0.10.0, git-repository v0.30.0, safety bump 26 crates ([`e6b9906`](https://github.com/GitoxideLabs/gitoxide/commit/e6b9906c486b11057936da16ed6e0ec450a0fb83))
  - Prepare chnagelogs prior to git-repository release ([`7114bbb`](https://github.com/GitoxideLabs/gitoxide/commit/7114bbb6732aa8571d4ab74f28ed3e26e9fbe4d0))
  - Merge branch 'main' into read-split-index ([`c57bdde`](https://github.com/GitoxideLabs/gitoxide/commit/c57bdde6de37eca9672ea715962bbd02aa3eb055))
  - Merge branch 'adjustments-for-cargo' ([`083909b`](https://github.com/GitoxideLabs/gitoxide/commit/083909bc7eb902eeee2002034fdb6ed88280dc5c))
  - Adjust to changes in `git-testtools` ([`4eb842c`](https://github.com/GitoxideLabs/gitoxide/commit/4eb842c7150b980e1c2637217e1f9657a671cea7))
  - Make fmt ([`747008d`](https://github.com/GitoxideLabs/gitoxide/commit/747008d9d370844574dda94e5bec1648c4deb57e))
  - Merge branch 'main' into http-config ([`6b9632e`](https://github.com/GitoxideLabs/gitoxide/commit/6b9632e16c416841ffff1b767ee7a6c89b421220))
  - `File::new_section()` and related now returns their `id` as well. ([`2b36d99`](https://github.com/GitoxideLabs/gitoxide/commit/2b36d99eaf3ed24ce4cb736a3dd48440dc0c73b7))
  - `SectionMut::push_with_comment(key, comment)` to add a new variable with a comment. ([`5b9bffe`](https://github.com/GitoxideLabs/gitoxide/commit/5b9bffe8a5eec738e892224a7e18f98c8430d8a4))
  - Release git-features v0.24.1, git-actor v0.14.1, git-index v0.9.1 ([`7893502`](https://github.com/GitoxideLabs/gitoxide/commit/789350208efc9d5fc6f9bc4f113f77f9cb445156))
  - Add the `Source::EnvOverride` to have a place for 'terminal' overrides. ([`e4bf8f0`](https://github.com/GitoxideLabs/gitoxide/commit/e4bf8f0072e60a7a2df94690c8d0b13b1f3038bb))
  - Thanks clippy ([`10f4f21`](https://github.com/GitoxideLabs/gitoxide/commit/10f4f2149830734cc551ea96a3d087f07d43fe29))
  - Comfort API like `string_by_key(key)` takes a key like `"remote.origin.url"`, add `section_by_key("remote.origin")` as well. ([`5fa9546`](https://github.com/GitoxideLabs/gitoxide/commit/5fa95460db843f7dcfe68002b303b8b7649846dd))
  - Subsections are identified as `&BStr` in entire API. ([`0c98ec8`](https://github.com/GitoxideLabs/gitoxide/commit/0c98ec8fc7d8cc3195472a04fde4a681f620725f))
  - Merge branch 'main' into http-config ([`bcd9654`](https://github.com/GitoxideLabs/gitoxide/commit/bcd9654e56169799eb706646da6ee1f4ef2021a9))
  - Release git-hash v0.10.0, git-features v0.24.0, git-date v0.3.0, git-actor v0.14.0, git-glob v0.5.0, git-path v0.6.0, git-quote v0.4.0, git-attributes v0.6.0, git-config-value v0.9.0, git-tempfile v3.0.0, git-lock v3.0.0, git-validate v0.7.0, git-object v0.23.0, git-ref v0.20.0, git-sec v0.5.0, git-config v0.12.0, git-command v0.2.0, git-prompt v0.2.0, git-url v0.11.0, git-credentials v0.7.0, git-diff v0.23.0, git-discover v0.9.0, git-bitmap v0.2.0, git-traverse v0.19.0, git-index v0.9.0, git-mailmap v0.6.0, git-chunk v0.4.0, git-pack v0.27.0, git-odb v0.37.0, git-packetline v0.14.0, git-transport v0.23.0, git-protocol v0.24.0, git-revision v0.7.0, git-refspec v0.4.0, git-worktree v0.9.0, git-repository v0.29.0, git-commitgraph v0.11.0, gitoxide-core v0.21.0, gitoxide v0.19.0, safety bump 28 crates ([`b2c301e`](https://github.com/GitoxideLabs/gitoxide/commit/b2c301ef131ffe1871314e19f387cf10a8d2ac16))
  - Prepare changelogs prior to release ([`e4648f8`](https://github.com/GitoxideLabs/gitoxide/commit/e4648f827c97e9d13636d1bbdc83dd63436e6e5c))
  - Merge branch 'version2021' ([`0e4462d`](https://github.com/GitoxideLabs/gitoxide/commit/0e4462df7a5166fe85c23a779462cdca8ee013e8))
  - Read worktree specific configuration of main worktrees. ([`7d7bd02`](https://github.com/GitoxideLabs/gitoxide/commit/7d7bd02d4e0678565f58c5da83fd1ad88c60e911))
  - Refactor ([`747b9e9`](https://github.com/GitoxideLabs/gitoxide/commit/747b9e9ee6c467c85a6fd4246ad0fea216176cbc))
  - Upgrade edition to 2021 in most crates. ([`3d8fa8f`](https://github.com/GitoxideLabs/gitoxide/commit/3d8fa8fef9800b1576beab8a5bc39b821157a5ed))
  - Release git-glob v0.4.2, git-config-value v0.8.2, git-lock v2.2.0, git-ref v0.19.0, git-config v0.11.0, git-discover v0.8.0, git-index v0.8.0, git-transport v0.22.0, git-protocol v0.23.0, git-worktree v0.8.0, git-repository v0.28.0, gitoxide-core v0.20.0, gitoxide v0.18.0, safety bump 9 crates ([`0c253b1`](https://github.com/GitoxideLabs/gitoxide/commit/0c253b15143dcedfe4c66d64ab1ea6e097030651))
  - Prepare changelogs prior to release ([`fe5721f`](https://github.com/GitoxideLabs/gitoxide/commit/fe5721f888c64c79fe9a734a9e33b94a282f8d97))
  - Order matters ([`166f349`](https://github.com/GitoxideLabs/gitoxide/commit/166f349b387c219431e5ef0410d9b1402e58dc09))
  - Update docs ([`aab6a33`](https://github.com/GitoxideLabs/gitoxide/commit/aab6a3359fea2858e54d38073b8714d61be2c699))
  - Naive approach to loading worktree configs… ([`9d8cb1f`](https://github.com/GitoxideLabs/gitoxide/commit/9d8cb1f5689cabe5535888b439437581261d9c3b))
  - Release git-features v0.23.1, git-glob v0.4.1, git-config-value v0.8.1, git-tempfile v2.0.6, git-object v0.22.1, git-ref v0.18.0, git-sec v0.4.2, git-config v0.10.0, git-prompt v0.1.1, git-url v0.10.1, git-credentials v0.6.1, git-diff v0.21.0, git-discover v0.7.0, git-index v0.7.0, git-pack v0.25.0, git-odb v0.35.0, git-transport v0.21.1, git-protocol v0.22.0, git-refspec v0.3.1, git-worktree v0.7.0, git-repository v0.26.0, git-commitgraph v0.10.0, gitoxide-core v0.19.0, gitoxide v0.17.0, safety bump 9 crates ([`d071583`](https://github.com/GitoxideLabs/gitoxide/commit/d071583c5576fdf5f7717765ffed5681792aa81f))
  - Prepare changelogs prior to release ([`423af90`](https://github.com/GitoxideLabs/gitoxide/commit/423af90c8202d62dc1ea4a76a0df6421d1f0aa06))
  - Merge branch 'main' into write-sparse-index (upgrade to Rust 1.65) ([`5406630`](https://github.com/GitoxideLabs/gitoxide/commit/5406630466145990b5adbdadb59151036993060d))
  - Thanks clippy ([`04cfa63`](https://github.com/GitoxideLabs/gitoxide/commit/04cfa635a65ae34ad6d22391f2febd2ca7eabca9))
  - Adjust memory-size expectations to deal with Rust 1.65 and below ([`a93c470`](https://github.com/GitoxideLabs/gitoxide/commit/a93c4703699ea61a646c82b861c9345715a6c057))
  - Merge branch 'main' into write-sparse-index ([`c4e6849`](https://github.com/GitoxideLabs/gitoxide/commit/c4e68496c368611ebe17c6693d06c8147c28c717))
  - Make fmt ([`ea2136b`](https://github.com/GitoxideLabs/gitoxide/commit/ea2136b065979cecb3a1fdbf7b20ed7514128d9a))
  - Merge branch 'gix-clone' ([`def53b3`](https://github.com/GitoxideLabs/gitoxide/commit/def53b36c3dec26fa78939ab0584fe4ff930909c))
  - Thanks clippy ([`d2f56df`](https://github.com/GitoxideLabs/gitoxide/commit/d2f56df5405f6c27ebf7d51f33381f2c548433fb))
  - Release git-hash v0.9.11, git-features v0.23.0, git-actor v0.13.0, git-attributes v0.5.0, git-object v0.22.0, git-ref v0.17.0, git-sec v0.4.1, git-config v0.9.0, git-url v0.10.0, git-credentials v0.6.0, git-diff v0.20.0, git-discover v0.6.0, git-traverse v0.18.0, git-index v0.6.0, git-mailmap v0.5.0, git-pack v0.24.0, git-odb v0.34.0, git-packetline v0.13.1, git-transport v0.21.0, git-protocol v0.21.0, git-revision v0.6.0, git-refspec v0.3.0, git-worktree v0.6.0, git-repository v0.25.0, safety bump 24 crates ([`104d922`](https://github.com/GitoxideLabs/gitoxide/commit/104d922add61ab21c534c24ce8ed37cddf3e275a))
  - Prepare changelogs for release ([`d232567`](https://github.com/GitoxideLabs/gitoxide/commit/d23256701a95284857dc8d1cb37c7c94cada973c))
  - Merge branch 'fix-smart-release' ([`aa80b60`](https://github.com/GitoxideLabs/gitoxide/commit/aa80b606e5570f327660cca42ea81581a6e9d5e3))
  - Make fmt ([`7b9c065`](https://github.com/GitoxideLabs/gitoxide/commit/7b9c06547b75929e3e5bf4240f43c7e9bc7d54e0))
  - Merge branch 'clone' ([`507dc7e`](https://github.com/GitoxideLabs/gitoxide/commit/507dc7e706cb3c9d89d048b3aff5df239a9b6788))
  - Add `parse::section::header::is_valid_subsection()` function. ([`aa5d66f`](https://github.com/GitoxideLabs/gitoxide/commit/aa5d66f60bd6c9ef404ebc120b613e0cf055b2c9))
  - Greatly improve whitespace handling when removing values. ([`9c1e639`](https://github.com/GitoxideLabs/gitoxide/commit/9c1e639979a9615fd8334ce0e3a809df137776f6))
  - Add various methods to iterate sections along with their id, and mutate them. ([`5df2a2a`](https://github.com/GitoxideLabs/gitoxide/commit/5df2a2a5a9addbda7dcc68b2f8f7f4a48d9720c6))
  - `File::remove_section()` was fixed to allow re-adding a similarly named section. ([`e533993`](https://github.com/GitoxideLabs/gitoxide/commit/e533993e8f861ba7a6600aab114ddfecc8a85ee2))
  - Improve clarity docs related to mutating sections ([`769e897`](https://github.com/GitoxideLabs/gitoxide/commit/769e89790d8c4146263c84d4d5c9dff7d5018919))
  - Merge branch 'main' into new-http-impl ([`702a161`](https://github.com/GitoxideLabs/gitoxide/commit/702a161ef11fc959611bf44b70e9ffe04561c7ad))
  - Merge branch 'fetch-pack' ([`3c49400`](https://github.com/GitoxideLabs/gitoxide/commit/3c49400809c7c2120f4ce704c19a0421545b5acd))
  - Merge branch 'fix-git-features' ([`82fd251`](https://github.com/GitoxideLabs/gitoxide/commit/82fd251ac80d07bc9da8a4d36e517aa35580d188))
  - Merge branch 'diff' ([`25a7726`](https://github.com/GitoxideLabs/gitoxide/commit/25a7726377fbe400ea3c4927d04e9dec99802b7b))
  - Release git-hash v0.9.10, git-features v0.22.5, git-date v0.2.0, git-actor v0.12.0, git-glob v0.4.0, git-path v0.5.0, git-quote v0.3.0, git-attributes v0.4.0, git-config-value v0.8.0, git-tempfile v2.0.5, git-validate v0.6.0, git-object v0.21.0, git-ref v0.16.0, git-sec v0.4.0, git-config v0.8.0, git-discover v0.5.0, git-traverse v0.17.0, git-index v0.5.0, git-worktree v0.5.0, git-testtools v0.9.0, git-command v0.1.0, git-prompt v0.1.0, git-url v0.9.0, git-credentials v0.5.0, git-diff v0.19.0, git-mailmap v0.4.0, git-chunk v0.3.2, git-pack v0.23.0, git-odb v0.33.0, git-packetline v0.13.0, git-transport v0.20.0, git-protocol v0.20.0, git-revision v0.5.0, git-refspec v0.2.0, git-repository v0.24.0, git-commitgraph v0.9.0, gitoxide-core v0.18.0, gitoxide v0.16.0, safety bump 28 crates ([`29a043b`](https://github.com/GitoxideLabs/gitoxide/commit/29a043be6808a3e9199a9b26bd076fe843afe4f4))
  - Make fmt ([`429cccc`](https://github.com/GitoxideLabs/gitoxide/commit/429cccc5831c25a7205a12dc7a0443ac48616e2c))
  - Merge branch 'filter-refs' ([`3773b92`](https://github.com/GitoxideLabs/gitoxide/commit/3773b92b8372c9a40a74d281149ca65b057a7da9))
  - Merge branch 'filter-refs' ([`fd14489`](https://github.com/GitoxideLabs/gitoxide/commit/fd14489f729172d615d0fa1e8dbd605e9eacf69d))
  - Release git-features v0.22.6 ([`c9eda72`](https://github.com/GitoxideLabs/gitoxide/commit/c9eda729d8f8bc266c7516c613d38acfb83a4743))
  - Upgrade all dependencies, except for `windows` ([`2968181`](https://github.com/GitoxideLabs/gitoxide/commit/29681819ffe53d3926d631dc482f71d6200cb549))
  - Make fmt ([`535e967`](https://github.com/GitoxideLabs/gitoxide/commit/535e967666c6da657ff1b7eff7c64ab27cafb182))
  - Merge branch 'filter-refs-by-spec' ([`5c05198`](https://github.com/GitoxideLabs/gitoxide/commit/5c051986bd89590a9287d85d84c713d83dfab83a))
  - Merge branch 'main' into filter-refs-by-spec ([`9aa1d3d`](https://github.com/GitoxideLabs/gitoxide/commit/9aa1d3dc46d4b1c76af257f573aff3aeef2d3fa8))
  - Release git-features v0.22.4, git-url v0.8.0, safety bump 4 crates ([`1d4600a`](https://github.com/GitoxideLabs/gitoxide/commit/1d4600ae51475c2e225f96c16c41e2c4a2b3f2aa))
  - Merge branch 'main' into index-from-tree ([`bc64b96`](https://github.com/GitoxideLabs/gitoxide/commit/bc64b96a2ec781c72d1d4daad38aa7fb8b74f99b))
  - Release git-path v0.4.2, git-config-value v0.7.0 ([`c48fb31`](https://github.com/GitoxideLabs/gitoxide/commit/c48fb3107d29f9a06868b0c6de40567063a656d1))
  - Merge branch 'main' into filter-refs-by-spec ([`cef0b51`](https://github.com/GitoxideLabs/gitoxide/commit/cef0b51ade2a3301fa09ede7a425aa1fe3527e78))
  - Release git-object v0.20.3, git-ref v0.15.4, git-config v0.7.1, git-diff v0.18.0, git-traverse v0.16.3, git-pack v0.22.0, git-odb v0.32.0, git-url v0.7.3, git-transport v0.19.3, git-protocol v0.19.1, git-refspec v0.1.1, git-repository v0.23.0, safety bump 6 crates ([`85a3bed`](https://github.com/GitoxideLabs/gitoxide/commit/85a3bedd68d2e5f36592a2f691c977dc55298279))
  - Release git-attributes v0.3.3, git-ref v0.15.3, git-index v0.4.3, git-worktree v0.4.3, git-testtools v0.8.0 ([`baad4ce`](https://github.com/GitoxideLabs/gitoxide/commit/baad4ce51fe0e8c0c1de1b08148d8303878ca37b))
  - Release git-features v0.22.3, git-revision v0.4.4 ([`c2660e2`](https://github.com/GitoxideLabs/gitoxide/commit/c2660e2503323531ba02519eaa51124ee22fec51))
  - Merge branch 'main' into filter-refs-by-spec ([`cfa1440`](https://github.com/GitoxideLabs/gitoxide/commit/cfa144031dbcac2707ab0cec012bc35e78f9c475))
  - Release git-date v0.0.5, git-hash v0.9.8, git-features v0.22.2, git-actor v0.11.3, git-glob v0.3.2, git-quote v0.2.1, git-attributes v0.3.2, git-tempfile v2.0.4, git-lock v2.1.1, git-validate v0.5.5, git-object v0.20.2, git-ref v0.15.2, git-sec v0.3.1, git-config v0.7.0, git-credentials v0.4.0, git-diff v0.17.2, git-discover v0.4.1, git-bitmap v0.1.2, git-index v0.4.2, git-mailmap v0.3.2, git-chunk v0.3.1, git-traverse v0.16.2, git-pack v0.21.2, git-odb v0.31.2, git-packetline v0.12.7, git-url v0.7.2, git-transport v0.19.2, git-protocol v0.19.0, git-revision v0.4.2, git-refspec v0.1.0, git-worktree v0.4.2, git-repository v0.22.0, safety bump 4 crates ([`4974eca`](https://github.com/GitoxideLabs/gitoxide/commit/4974eca96d525d1ee4f8cad79bb713af7a18bf9d))
  - Release git-path v0.4.1 ([`5e82346`](https://github.com/GitoxideLabs/gitoxide/commit/5e823462b3deb904f5d6154a7bf114cef1988224))
  - Merge branch 'remote-ls-refs' ([`39d585d`](https://github.com/GitoxideLabs/gitoxide/commit/39d585d9f9ac6f3ecf51359c8e37f0a50e21ed45))
  - Thanks clippy ([`2770431`](https://github.com/GitoxideLabs/gitoxide/commit/2770431f8742d6249574f53f06ec0026f9d241d6))
  - Merge branch 'main' into remote-ls-refs ([`e2ee3de`](https://github.com/GitoxideLabs/gitoxide/commit/e2ee3ded97e5c449933712883535b30d151c7c78))
  - Merge branch 'docsrs-show-features' ([`31c2351`](https://github.com/GitoxideLabs/gitoxide/commit/31c235140cad212d16a56195763fbddd971d87ce))
  - Use docsrs feature in code to show what is feature-gated automatically on docs.rs ([`b1c40b0`](https://github.com/GitoxideLabs/gitoxide/commit/b1c40b0364ef092cd52d03b34f491b254816b18d))
  - Uniformize deny attributes ([`f7f136d`](https://github.com/GitoxideLabs/gitoxide/commit/f7f136dbe4f86e7dee1d54835c420ec07c96cd78))
  - Pass --cfg docsrs when compiling for https://docs.rs ([`5176771`](https://github.com/GitoxideLabs/gitoxide/commit/517677147f1c17304c62cf97a1dd09f232ebf5db))
  - Merge branch 'main' into remote-ls-refs ([`bd5f3e8`](https://github.com/GitoxideLabs/gitoxide/commit/bd5f3e8db7e0bb4abfb7b0f79f585ab82c3a14ab))
  - Release git-date v0.0.3, git-actor v0.11.1, git-attributes v0.3.1, git-tempfile v2.0.3, git-object v0.20.1, git-ref v0.15.1, git-config v0.6.1, git-diff v0.17.1, git-discover v0.4.0, git-bitmap v0.1.1, git-index v0.4.1, git-mailmap v0.3.1, git-traverse v0.16.1, git-pack v0.21.1, git-odb v0.31.1, git-packetline v0.12.6, git-url v0.7.1, git-transport v0.19.1, git-protocol v0.18.1, git-revision v0.4.0, git-worktree v0.4.1, git-repository v0.21.0, safety bump 5 crates ([`c96473d`](https://github.com/GitoxideLabs/gitoxide/commit/c96473dce21c3464aacbc0a62d520c1a33172611))
  - Prepare changelogs prior to reelase ([`c06ae1c`](https://github.com/GitoxideLabs/gitoxide/commit/c06ae1c606b6af9c2a12021103d99c2810750d60))
  - Merge branch 'submodule-open' ([`8f5f3ab`](https://github.com/GitoxideLabs/gitoxide/commit/8f5f3ab588cf0165d50a82365119ad5804745017))
  - Release git-hash v0.9.7, git-features v0.22.1 ([`232784a`](https://github.com/GitoxideLabs/gitoxide/commit/232784a59ded3e8016e4257c7e146ad385cdd64a))
  - Merge branch 'main' into write-index-v2 ([`a938986`](https://github.com/GitoxideLabs/gitoxide/commit/a938986877302c197d1aed087594c5605416fe5f))
  - Merge branch 'main' into remote-ls-refs ([`de61c4d`](https://github.com/GitoxideLabs/gitoxide/commit/de61c4db7855d6925d66961f62ae3d12cc4acf78))
  - Thanks clippy ([`4bd747c`](https://github.com/GitoxideLabs/gitoxide/commit/4bd747cb3e126fe5b1d540270cfbd731cffd42ef))
  - Merge pull request #2 from SidneyDouw/main ([`ce885ad`](https://github.com/GitoxideLabs/gitoxide/commit/ce885ad4c3324c09c83751c32e014f246c748766))
  - Merge branch 'Byron:main' into main ([`9b9ea02`](https://github.com/GitoxideLabs/gitoxide/commit/9b9ea0275f8ff5862f24cf5a4ca53bb1cd610709))
  - Merge branch 'main' into rev-parse-delegate ([`6da8250`](https://github.com/GitoxideLabs/gitoxide/commit/6da82507588d3bc849217c11d9a1d398b67f2ed6))
  - Commit strange changes to be able to do anything. ([`237b21d`](https://github.com/GitoxideLabs/gitoxide/commit/237b21da8465200dcb8b5f7dc324a97bf653a23d))
  - Merge branch 'main' into pathspec ([`7b61506`](https://github.com/GitoxideLabs/gitoxide/commit/7b615060712565f515515e35a3e8346278ad770c))
  - Commit strange crlf-file that makes everything impossible ([`1dd9f9a`](https://github.com/GitoxideLabs/gitoxide/commit/1dd9f9a9320813fe5b40578ee4826a1da575c05c))
  - Make fmt ([`47724c0`](https://github.com/GitoxideLabs/gitoxide/commit/47724c0edb382c036a3fc99884becfd2b0740d4b))
  - Merge branch 'kianmeng-fix-typos' ([`4e7b343`](https://github.com/GitoxideLabs/gitoxide/commit/4e7b34349c0a01ad8686bbb4eb987e9338259d9c))
  - Fix typos ([`e9fcb70`](https://github.com/GitoxideLabs/gitoxide/commit/e9fcb70e429edb2974afa3f58d181f3ef14c3da3))
  - Release git-config v0.6.0, git-credentials v0.3.0, git-diff v0.17.0, git-discover v0.3.0, git-index v0.4.0, git-mailmap v0.3.0, git-traverse v0.16.0, git-pack v0.21.0, git-odb v0.31.0, git-url v0.7.0, git-transport v0.19.0, git-protocol v0.18.0, git-revision v0.3.0, git-worktree v0.4.0, git-repository v0.20.0, git-commitgraph v0.8.0, gitoxide-core v0.15.0, gitoxide v0.13.0 ([`aa639d8`](https://github.com/GitoxideLabs/gitoxide/commit/aa639d8c43f3098cc4a5b50614c5ae94a8156928))
  - Release git-hash v0.9.6, git-features v0.22.0, git-date v0.0.2, git-actor v0.11.0, git-glob v0.3.1, git-path v0.4.0, git-attributes v0.3.0, git-tempfile v2.0.2, git-object v0.20.0, git-ref v0.15.0, git-sec v0.3.0, git-config v0.6.0, git-credentials v0.3.0, git-diff v0.17.0, git-discover v0.3.0, git-index v0.4.0, git-mailmap v0.3.0, git-traverse v0.16.0, git-pack v0.21.0, git-odb v0.31.0, git-url v0.7.0, git-transport v0.19.0, git-protocol v0.18.0, git-revision v0.3.0, git-worktree v0.4.0, git-repository v0.20.0, git-commitgraph v0.8.0, gitoxide-core v0.15.0, gitoxide v0.13.0, safety bump 22 crates ([`4737b1e`](https://github.com/GitoxideLabs/gitoxide/commit/4737b1eea1d4c9a8d5a69fb63ecac5aa5d378ae5))
  - Prepare changelog prior to release ([`3c50625`](https://github.com/GitoxideLabs/gitoxide/commit/3c50625fa51350ec885b0f38ec9e92f9444df0f9))
  - Merge branch 'config-cascade' ([`f144eaf`](https://github.com/GitoxideLabs/gitoxide/commit/f144eaf5863ae5cac63103f0db51c35fcf03a948))
  - Thanks clippy ([`fddc720`](https://github.com/GitoxideLabs/gitoxide/commit/fddc7206476423a6964d61acd060305572ecd02b))
  - Thanks fuzzy ([`15a379a`](https://github.com/GitoxideLabs/gitoxide/commit/15a379a85d59d83f3a0512b9e9fbff1774c9f561))
  - Thanks clippy ([`15fee74`](https://github.com/GitoxideLabs/gitoxide/commit/15fee74fdfb5fc84349ac103cd5727332f3d2230))
  - Thanks clippy ([`0b05be8`](https://github.com/GitoxideLabs/gitoxide/commit/0b05be850d629124f027af993e316b9018912337))
  - Merge branch 'config-sec-access' ([`b420eba`](https://github.com/GitoxideLabs/gitoxide/commit/b420eba520ecc31fb2d07c939fa64f1a7be5737e))
  - Merge branch 'config-reduce-events' ([`fd046f4`](https://github.com/GitoxideLabs/gitoxide/commit/fd046f463a9200d0d8f1a5c3e5f452792f015bd5))
  - Thanks clippy ([`693e304`](https://github.com/GitoxideLabs/gitoxide/commit/693e304a2c38130ed936d5e4544faaa858665872))
  - Fix git-config/tests/.gitattributes ([`a741766`](https://github.com/GitoxideLabs/gitoxide/commit/a7417664ca1e41936f9de8cf066e13aeaf9b0d75))
  - Merge branch 'config-metadata' ([`453e9bc`](https://github.com/GitoxideLabs/gitoxide/commit/453e9bca8f4af12e49222c7e3a46d6222580c7b2))
  - Forced checkin to fix strange crlf issue ([`5d0a5c0`](https://github.com/GitoxideLabs/gitoxide/commit/5d0a5c0712fbd8fcc00aff54563c83281afc9476))
  - Thanks clippy ([`e5ba0f5`](https://github.com/GitoxideLabs/gitoxide/commit/e5ba0f532bf9bfee46d2dab24e6a6503df4d239d))
  - Thanks clippy ([`00bfbca`](https://github.com/GitoxideLabs/gitoxide/commit/00bfbca21e2361008c2e81b54424a9c6f09e76e9))
  - Thanks clippy ([`09e2374`](https://github.com/GitoxideLabs/gitoxide/commit/09e23743035b9d4463f438378aed54677c03311f))
  - Thanks clippy ([`e842633`](https://github.com/GitoxideLabs/gitoxide/commit/e84263362fe0631935379a0b4e8d8b1fcf6ac81b))
  - Merge pull request #1 from Byron/main ([`085e76b`](https://github.com/GitoxideLabs/gitoxide/commit/085e76b121291ed9bd324139105d2bd4117bedf8))
  - Merge branch 'config-comfort' ([`84b98d9`](https://github.com/GitoxideLabs/gitoxide/commit/84b98d94177ceaf931aaa521e44eca0fa484d2d3))
  - Thanks clippy ([`3ca8027`](https://github.com/GitoxideLabs/gitoxide/commit/3ca8027e07a835e84a704688778cfb82c956643b))
  - Make fmt ([`aa9fdb0`](https://github.com/GitoxideLabs/gitoxide/commit/aa9fdb0febfb29f906eb81e4378f07ef01b03e05))
  - Merge branch 'config-output' ([`20e188f`](https://github.com/GitoxideLabs/gitoxide/commit/20e188ff3b06ac7e866956ea5216b00dcffd1307))
  - Thanks clippy ([`c9a2390`](https://github.com/GitoxideLabs/gitoxide/commit/c9a239095511ae95fb5efbbc9207293641b623f7))
  - Thanks clippy ([`badd00c`](https://github.com/GitoxideLabs/gitoxide/commit/badd00c402b59994614e653b28bb3e6c5b70d9d1))
  - Make fmt ([`0700b09`](https://github.com/GitoxideLabs/gitoxide/commit/0700b09d6828849fa2470df89af1f75a67bfb27d))
  - Thanks clippy ([`b246f0a`](https://github.com/GitoxideLabs/gitoxide/commit/b246f0ade5aa42413cc387470b35df357b1136bc))
  - Thanks clippy ([`08441de`](https://github.com/GitoxideLabs/gitoxide/commit/08441def5d1738bbf13b68979f2d1ff7ff3b4153))
  - Thanks clippy ([`8b29dda`](https://github.com/GitoxideLabs/gitoxide/commit/8b29ddaa627048b9ca130b52221709a575f50d3a))
  - Thanks clippy ([`cff6e01`](https://github.com/GitoxideLabs/gitoxide/commit/cff6e018a8f0c3b6c78425f99a204d29d72a65aa))
  - Thanks clippy ([`f7be3b0`](https://github.com/GitoxideLabs/gitoxide/commit/f7be3b0f79bf19faf5a3b68032f764c0b7a12d7e))
  - Thanks clippy ([`7a2a31e`](https://github.com/GitoxideLabs/gitoxide/commit/7a2a31e5758a2be8434f22cd9401ac00539f2bd9))
  - Allow backslashes in subsections ([`6f4f325`](https://github.com/GitoxideLabs/gitoxide/commit/6f4f325a42656800c8c76c8eae075508c31657be))
  - Fix build after changes to `git-url` and `git-config` ([`1f02420`](https://github.com/GitoxideLabs/gitoxide/commit/1f0242034071ce317743df75cc685e7428b604b0))
  - Thanks clippy ([`9b6a67b`](https://github.com/GitoxideLabs/gitoxide/commit/9b6a67bf369fcf51c6a3289784c3ef8ab366bee7))
  - Remove `values::Bytes` - use `values::String` instead. ([`aa630ad`](https://github.com/GitoxideLabs/gitoxide/commit/aa630ad6ec2c6306d3307d5c77e272cb24b00ddd))
  - Change mostily internal uses of [u8] to BString/BStr ([`311d4b4`](https://github.com/GitoxideLabs/gitoxide/commit/311d4b447daf8d4364670382a20901468748d34d))
  - Definitely don't unconditionally convert to forward slashes ([`146eb0c`](https://github.com/GitoxideLabs/gitoxide/commit/146eb0c831ce0a96e215b1ec6499a86bbf5902c9))
  - Avoid panics and provide errors instead of just not matching ([`a0f842c`](https://github.com/GitoxideLabs/gitoxide/commit/a0f842c7f449a6a7aedc2742f7fc4f74a12fdd17))
  - Merge branch 'main' into pathspec ([`f4fe879`](https://github.com/GitoxideLabs/gitoxide/commit/f4fe879ab3161fdb135354939b85408197d8a953))
  - Try to fix git-config tests on windows even harder ([`16778d4`](https://github.com/GitoxideLabs/gitoxide/commit/16778d478d6941ab86571de0bd99aaab816ffe67))
  - Merge branch 'main' into pathspec ([`89ea12b`](https://github.com/GitoxideLabs/gitoxide/commit/89ea12b558bcc056b892193ee8fb44b8664b5da4))
  - Try once more to get failing tests under control on windows ([`c26c2e9`](https://github.com/GitoxideLabs/gitoxide/commit/c26c2e962aa6a93c0e06b900dc719f9cd92f6137))
  - Thanks clippy ([`27b2dde`](https://github.com/GitoxideLabs/gitoxide/commit/27b2dde9a299aca112347f988fa21d797f64552b))
  - Fix test with brute force; take some notes for later ([`2eda529`](https://github.com/GitoxideLabs/gitoxide/commit/2eda5296ad9ee58756d564225e98e64a800f46d7))
  - Merge branch 'main' into cont_include_if ([`daa71c3`](https://github.com/GitoxideLabs/gitoxide/commit/daa71c3b753c6d76a3d652c29237906b3e28728f))
  - Take GitEnv by ref. ([`937d7ee`](https://github.com/GitoxideLabs/gitoxide/commit/937d7eea84e92467fcc8a6a72c78fe6c060dd95d))
  - Merge branch 'normalize-values' ([`4e8cc7a`](https://github.com/GitoxideLabs/gitoxide/commit/4e8cc7a5b447656c744cd84e6521e620d0479acb))
  - Remove leftover debug printing ([`7d1cf34`](https://github.com/GitoxideLabs/gitoxide/commit/7d1cf34e4535721db97f566734f68014ebc7c3e8))
  - Auto-normalize string values to support quote removal in case of strings. ([`1e71e71`](https://github.com/GitoxideLabs/gitoxide/commit/1e71e71c984289f0d7e0a39379ee6728918b7dc5))
  - Refactor ([`02fba2c`](https://github.com/GitoxideLabs/gitoxide/commit/02fba2c124f3665112102469d41d476b6cf48dcd))
  - Refactor ([`1d6ba9b`](https://github.com/GitoxideLabs/gitoxide/commit/1d6ba9bd719ad01ce22573cabd8022ddb675c5fc))
  - Avoid unwrap() more as the test code matures ([`c2d7e80`](https://github.com/GitoxideLabs/gitoxide/commit/c2d7e800abe022f5a2663176f0f6b3ac90eacf0e))
  - Refactor ([`b5c0b30`](https://github.com/GitoxideLabs/gitoxide/commit/b5c0b3011d2c0e63c933be42753aea65b88ca569))
  - Make '..' related tests work ([`5f11318`](https://github.com/GitoxideLabs/gitoxide/commit/5f11318dc55b8dd8da016a4053cc4ad34b13fa97))
  - Find a few cases that aren't according to spec by failing (and ignored) tests ([`f0e6ea9`](https://github.com/GitoxideLabs/gitoxide/commit/f0e6ea9086ebfa134044568114bb578120eb5da9))
  - Refactor ([`62e5396`](https://github.com/GitoxideLabs/gitoxide/commit/62e5396ac9221f13437c87f06715c98989981785))
  - Generally avoid using `target_os = "windows"` in favor of `cfg(windows)` and negations ([`91d5402`](https://github.com/GitoxideLabs/gitoxide/commit/91d54026a61c2aae5e3e1341d271acf16478cd83))
  - Invoke git only when necessary ([`556c7cf`](https://github.com/GitoxideLabs/gitoxide/commit/556c7cff5f813e885598b4bd858c6c22cedf688b))
  - Also use git_path::realpath() in other places that used canonicalize before ([`08af648`](https://github.com/GitoxideLabs/gitoxide/commit/08af648923c226a0330f0025784c42914d4fea7f))
  - Our own git_path::realpath doesn't have the questionmark? issue on windows ([`cfe196b`](https://github.com/GitoxideLabs/gitoxide/commit/cfe196b23051e639cb1332f88f1ec917608fbbe1))
  - Fix windows tests ([`47f10fe`](https://github.com/GitoxideLabs/gitoxide/commit/47f10feb2b143b9b429237cf6a4a7424c2b9ab13))
  - More debugging for windows failures ([`e0a72e6`](https://github.com/GitoxideLabs/gitoxide/commit/e0a72e65e4bbe76755aea1a905d69d74d01f543a))
  - No need for serial anymore ([`34bb715`](https://github.com/GitoxideLabs/gitoxide/commit/34bb7152ca5992fc35be5f51016565a568916e7c))
  - Make a note to be sure we use the home-dir correctly in git-repository; avoid `dirs` crate ([`0e8cf19`](https://github.com/GitoxideLabs/gitoxide/commit/0e8cf19d7f742f9400afa4863d302ba18a452adc))
  - Finally all tests work without the need for dirs::home_dir() ([`180ce99`](https://github.com/GitoxideLabs/gitoxide/commit/180ce99a016c17641990eb41b6bbe3b2407ab271))
  - Refactor ([`00ba5d8`](https://github.com/GitoxideLabs/gitoxide/commit/00ba5d8a53aae1c4adbb379c076651756e1af68d))
  - Refactor ([`0eb7ced`](https://github.com/GitoxideLabs/gitoxide/commit/0eb7ced6ec49fe6303659bdcab29952c5cea41bd))
  - Path-interpolation makes `home-dir` configurable. ([`edd2267`](https://github.com/GitoxideLabs/gitoxide/commit/edd226719cd04a480274cb7d983b6d5d8bfdbb13))
  - Refactor ([`aab9865`](https://github.com/GitoxideLabs/gitoxide/commit/aab98656ee5c4abf65f79d403c1f0cb36fd0ee88))
  - Change last test to new simplified symlink  setup ([`a40e3c9`](https://github.com/GitoxideLabs/gitoxide/commit/a40e3c999baf203c92d0e5e53ee61c0032e32e51))
  - Refactor ([`67677b0`](https://github.com/GitoxideLabs/gitoxide/commit/67677b0edfa1faa0c011a225d41d78dbde3c5f15))
  - Assure the IDE doesn't confuse a module with a test ([`7be0b05`](https://github.com/GitoxideLabs/gitoxide/commit/7be0b05ff3a5bbea9d9712e4d13ee08cf9979861))
  - Refactor ([`1203a14`](https://github.com/GitoxideLabs/gitoxide/commit/1203a14eba79d335137c96d4ee573739df30b067))
  - Refactor ([`a721efe`](https://github.com/GitoxideLabs/gitoxide/commit/a721efecd36984064b4b31c715bbe011df2538ad))
  - Refactor ([`2c8c6e5`](https://github.com/GitoxideLabs/gitoxide/commit/2c8c6e53fd4681289c9fa2308735c779ed4eace5))
  - Refactor ([`eb0ace1`](https://github.com/GitoxideLabs/gitoxide/commit/eb0ace14a92899002749d6dbd99dac3a35d73c25))
  - Refactor ([`8f8f873`](https://github.com/GitoxideLabs/gitoxide/commit/8f8f873ae711eb5ae62f192f6731653f2bb7ff4b))
  - Merge branch 'main' into cont_include_if ([`41ea8ba`](https://github.com/GitoxideLabs/gitoxide/commit/41ea8ba78e74f5c988148367386a1f4f304cb951))
  - Release git-path v0.3.0, safety bump 14 crates ([`400c9be`](https://github.com/GitoxideLabs/gitoxide/commit/400c9bec49e4ec5351dc9357b246e7677a63ea35))
  - Remove `git-config` test utilities from `git-path`. ([`c9933c0`](https://github.com/GitoxideLabs/gitoxide/commit/c9933c0b0f51d21dc8244b2acc33d7dc8a33f6ce))
  - Add repo_dir to EnvOverwrite. ([`ed5c442`](https://github.com/GitoxideLabs/gitoxide/commit/ed5c442cc4f0c546834f2e0e9dc553a221b6985d))
  - Use EnvOverwrite struct. ([`f2e124f`](https://github.com/GitoxideLabs/gitoxide/commit/f2e124f60f8f9a0d517fddb029d795fa91bcda5a))
  - Tempdir lives long enough for sure. ([`a41002f`](https://github.com/GitoxideLabs/gitoxide/commit/a41002fe4004485fac429d904bc4e8b6842eaf3c))
  - Disable symlink tests on windows. ([`8de6b3d`](https://github.com/GitoxideLabs/gitoxide/commit/8de6b3d42c89c741195e4add273a2d1e7b48fad9))
  - Release git-date v0.0.1, git-hash v0.9.5, git-features v0.21.1, git-actor v0.10.1, git-path v0.2.0, git-attributes v0.2.0, git-ref v0.14.0, git-sec v0.2.0, git-config v0.5.0, git-credentials v0.2.0, git-discover v0.2.0, git-pack v0.20.0, git-odb v0.30.0, git-url v0.6.0, git-transport v0.18.0, git-protocol v0.17.0, git-revision v0.2.1, git-worktree v0.3.0, git-repository v0.19.0, safety bump 13 crates ([`a417177`](https://github.com/GitoxideLabs/gitoxide/commit/a41717712578f590f04a33d27adaa63171f25267))
  - Update changelogs prior to release ([`bb424f5`](https://github.com/GitoxideLabs/gitoxide/commit/bb424f51068b8a8e762696890a55ab48900ab980))
  - Make fmt ([`cd4f727`](https://github.com/GitoxideLabs/gitoxide/commit/cd4f7279678678fa6f2e55d4e7681a2075f1d6cf))
  - Temp ignore symlink tests. ([`ec40b94`](https://github.com/GitoxideLabs/gitoxide/commit/ec40b94bffda14b7b991dd57cd36d893f1f6962b))
  - Fmt. ([`82ea726`](https://github.com/GitoxideLabs/gitoxide/commit/82ea7261cfb75a01992489aa7631e2e6d807be06))
  - Use `dirs::home_dir()` ([`5767a50`](https://github.com/GitoxideLabs/gitoxide/commit/5767a505f2f2cc3515eb604e39da673fa2e09454))
  - Try fix windows home. ([`393758e`](https://github.com/GitoxideLabs/gitoxide/commit/393758e14a1b5ff14301f153807fe45623d9f973))
  - Add more tests. ([`db1204d`](https://github.com/GitoxideLabs/gitoxide/commit/db1204d74b16ff7e905fb5b2d91d9ecb109bca07))
  - Add debug output. ([`52db5e8`](https://github.com/GitoxideLabs/gitoxide/commit/52db5e8894c5033ec3d58894a7cf17b4f29e03f4))
  - Tests like git: https://github.com/git/git/blob/master/t/t1305-config-include.sh ([`c3a0454`](https://github.com/GitoxideLabs/gitoxide/commit/c3a04548b08b6972ea0999b0030017d1a6002de2))
  - Start extracting gitdir tests cont. ([`22e5cbe`](https://github.com/GitoxideLabs/gitoxide/commit/22e5cbece0206da6cf8890a831fd82847526396a))
  - Remove `pwd` crate dependency in favor of using libc directly ([`4adfa11`](https://github.com/GitoxideLabs/gitoxide/commit/4adfa11d70cf78bed541fa59707e8a5082dda245))
  - Drop non-existent config paths before parsing ([`475d6fa`](https://github.com/GitoxideLabs/gitoxide/commit/475d6fab2467ad0499db7df2d4c99f74e43682fc))
  - Start extracting gitdir tests. ([`5aaf7ba`](https://github.com/GitoxideLabs/gitoxide/commit/5aaf7ba93857f1e5570f64f4a9539cd3d547b81d))
  - Thanks clippy ([`cfa577f`](https://github.com/GitoxideLabs/gitoxide/commit/cfa577f84c45c7fbed27e6d59ef361f9ac5c2614))
  - Refactor ([`da23958`](https://github.com/GitoxideLabs/gitoxide/commit/da239580fca76011f91a45ae502af88c67d429a4))
  - Finalize onbranch tests; remove mixed ones in favor of specific cases ([`26680c4`](https://github.com/GitoxideLabs/gitoxide/commit/26680c48951a82d5119f54c57b4e7045d2c20649))
  - Refactor ([`11c417f`](https://github.com/GitoxideLabs/gitoxide/commit/11c417fdc03331db2c4a778bc3e8038ffd0aff89))
  - More tests for branch matching prior to making tests clearer ([`31e6db8`](https://github.com/GitoxideLabs/gitoxide/commit/31e6db8cdc959549a6c2754692d2471103ada64f))
  - Basic test-setup for more specialized tests ([`b4374d2`](https://github.com/GitoxideLabs/gitoxide/commit/b4374d21882eca637ddbb80cdde1dac7bc68560e))
  - Refactor ([`04da720`](https://github.com/GitoxideLabs/gitoxide/commit/04da7207a7e44175dc96e4ea850274b2cc5a6d84))
  - Fix including .. path. ([`8891fea`](https://github.com/GitoxideLabs/gitoxide/commit/8891feac0341960a6339ee86c671fc80c3133b4e))
  - Fix case-insensitive. ([`ca05802`](https://github.com/GitoxideLabs/gitoxide/commit/ca058024e1e19818261fea39099c893d666928dc))
  - Fix \\ test. ([`ab555b5`](https://github.com/GitoxideLabs/gitoxide/commit/ab555b557f4bd68b491a552a14cd4549c6a625bc))
  - Fix tests on windows ([`bb3b4f0`](https://github.com/GitoxideLabs/gitoxide/commit/bb3b4f013c862a4c017c65075919e1df59cc1986))
  - Refactor ([`e1ba36f`](https://github.com/GitoxideLabs/gitoxide/commit/e1ba36fab772417d9b60bf89cc49b45fbb7252f9))
  - Merge branch 'main' into svetli-n-cont_include_if ([`315c87e`](https://github.com/GitoxideLabs/gitoxide/commit/315c87e18c6cac0fafa7b4e59fdd3c076a58a45a))
  - Refactor ([`e47fb41`](https://github.com/GitoxideLabs/gitoxide/commit/e47fb412a136d087c79710e7490d3e1c97d1f955))
  - Refactor ([`56eadc8`](https://github.com/GitoxideLabs/gitoxide/commit/56eadc8b565b2f8a272080bc8814d6665b3f1205))
  - Refactor ([`0ccd8ae`](https://github.com/GitoxideLabs/gitoxide/commit/0ccd8ae0ab01cdb5ae33dd79f486edfcee2b176a))
  - Try fix windows test. ([`e2e94db`](https://github.com/GitoxideLabs/gitoxide/commit/e2e94db2cee237168d5c56db5c5e94a8b4317991))
  - Refactor include sequence test. ([`b4e657e`](https://github.com/GitoxideLabs/gitoxide/commit/b4e657ed02cf062b1c2cb1f6c15abdf5d777c177))
  - Extract include_paths. ([`c078671`](https://github.com/GitoxideLabs/gitoxide/commit/c0786717c4979810002365a68d31abbf21d90f2d))
  - Make `realpath()` easier to use by introducing `realpath_opt()`. ([`266d437`](https://github.com/GitoxideLabs/gitoxide/commit/266d4379e9132fd7dd21e6c8fccb36e125069d6e))
  - Adjust test structure to mirror the new code structure. ([`984b58e`](https://github.com/GitoxideLabs/gitoxide/commit/984b58ee1dac58fe0dfd0b80f990ca37d323cad7))
  - Refact. ([`d5d81bc`](https://github.com/GitoxideLabs/gitoxide/commit/d5d81bc16116b4c58f628e0e5c66d5d0a59b7816))
  - Read include and incideIf sections in correct order. ([`a4a7ebd`](https://github.com/GitoxideLabs/gitoxide/commit/a4a7ebdb6fcb5f6183917719d6c93f54eea72e85))
  - Refact. ([`a342e53`](https://github.com/GitoxideLabs/gitoxide/commit/a342e53dac58cea1787a94eaa1a9d24fb1389df2))
  - Merge branch 'main' into SidneyDouw-pathspec ([`a22b1d8`](https://github.com/GitoxideLabs/gitoxide/commit/a22b1d88a21311d44509018729c3ef1936cf052a))
  - Release git-path v0.1.2, git-sec v0.1.1, git-config v0.4.0, git-discover v0.1.1, git-pack v0.19.1, git-repository v0.18.0, cargo-smart-release v0.10.0, safety bump 2 crates ([`ceb6dff`](https://github.com/GitoxideLabs/gitoxide/commit/ceb6dff13362a2b4318a551893217c1d11643b9f))
  - Fix benchmark compilation ([`53adcfe`](https://github.com/GitoxideLabs/gitoxide/commit/53adcfea1942e9dd32a7d84d02a83c9a08408fad))
  - Merge branch 'svetli-n-git_includeif' ([`cf24fbe`](https://github.com/GitoxideLabs/gitoxide/commit/cf24fbe4b62d67b06138243d470dcc1805ebd55b))
  - Bring init functions back to `File` type ([`f1f69d8`](https://github.com/GitoxideLabs/gitoxide/commit/f1f69d8f983e2505990e7ee21cbd7f64ac7ba766))
  - Disallow Rust 2018 idioms ([`81aca45`](https://github.com/GitoxideLabs/gitoxide/commit/81aca458f4b7f6768e14da5719ada772f419f1b5))
  - Fix most of docs ([`1fe053f`](https://github.com/GitoxideLabs/gitoxide/commit/1fe053f60fa4843e7da6a6328fc293b4bcd25277))
  - Thanks clippy ([`409a95b`](https://github.com/GitoxideLabs/gitoxide/commit/409a95b6505db8568bfea24bc62c92640a5c3cbf))
  - Dissolve git_config module in favor of `file` module ([`2d4a19b`](https://github.com/GitoxideLabs/gitoxide/commit/2d4a19b0c72c4aab79cd3b18430710909ba1af5f))
  - Refactor ([`6cc5c20`](https://github.com/GitoxideLabs/gitoxide/commit/6cc5c20aba825a5a712b33740ea2c7f44387f3f9))
  - Refactor ([`3471f95`](https://github.com/GitoxideLabs/gitoxide/commit/3471f95b5e490d22bb42b6c4204446c52812e4fc))
  - `File::len()` -> `File::num_values()` ([`553f872`](https://github.com/GitoxideLabs/gitoxide/commit/553f87225363903e6acdb3e7eaa8cc66a91110f1))
  - Refactor ([`2626e0c`](https://github.com/GitoxideLabs/gitoxide/commit/2626e0ca58947eb846128507ffb254e9ebd91ee1))
  - Refactor ([`07e0f5e`](https://github.com/GitoxideLabs/gitoxide/commit/07e0f5e91b3c41614b9182cf9716120fe41ddf40))
  - Split git_config into modules. ([`a85d864`](https://github.com/GitoxideLabs/gitoxide/commit/a85d8643cbfbfc4bd4d4c1fb17ae3672b8b36931))
  - Fix linux test. ([`e0d063e`](https://github.com/GitoxideLabs/gitoxide/commit/e0d063ebdfa8effabd53c6a51818617abe4a0b4e))
  - Fix test. ([`ed5de9e`](https://github.com/GitoxideLabs/gitoxide/commit/ed5de9e8d2e225313ef8e60003797c5466d81273))
  - Temp ignore test. ([`9b70eca`](https://github.com/GitoxideLabs/gitoxide/commit/9b70eca08aaa36e3f803da1685ac85bab40f0b03))
  - Tryfix windows test. Includes module. ([`b02d147`](https://github.com/GitoxideLabs/gitoxide/commit/b02d147468f902597d4022c1fce3424213cb9eb8))
  - Tryfix windows test. ([`4098278`](https://github.com/GitoxideLabs/gitoxide/commit/40982788f88267f0885513fffb112467e2f3b370))
  - Tryfix windows test. ([`17a296f`](https://github.com/GitoxideLabs/gitoxide/commit/17a296ffc5af08c6c0455b3028d275b9ebe7c18c))
  - Tryfix windows test. ([`a29657a`](https://github.com/GitoxideLabs/gitoxide/commit/a29657a8118300f11db4e0783800eeadf838532c))
  - Fix merge. ([`07bc9a8`](https://github.com/GitoxideLabs/gitoxide/commit/07bc9a869d501b78c060e4ed18d4003c287560a8))
  - Merge branch 'main' into git_includeif ([`598c853`](https://github.com/GitoxideLabs/gitoxide/commit/598c853087fcf8f77299aa5b9803bcec705c0cd0))
  - Tryfix windows test. ([`300ecbc`](https://github.com/GitoxideLabs/gitoxide/commit/300ecbc75fbf8d94d7e21a35e12b93f0a954515d))
  - Release git-hash v0.9.4, git-features v0.21.0, git-actor v0.10.0, git-glob v0.3.0, git-path v0.1.1, git-attributes v0.1.0, git-sec v0.1.0, git-config v0.3.0, git-credentials v0.1.0, git-validate v0.5.4, git-object v0.19.0, git-diff v0.16.0, git-lock v2.1.0, git-ref v0.13.0, git-discover v0.1.0, git-index v0.3.0, git-mailmap v0.2.0, git-traverse v0.15.0, git-pack v0.19.0, git-odb v0.29.0, git-packetline v0.12.5, git-url v0.5.0, git-transport v0.17.0, git-protocol v0.16.0, git-revision v0.2.0, git-worktree v0.2.0, git-repository v0.17.0, safety bump 20 crates ([`654cf39`](https://github.com/GitoxideLabs/gitoxide/commit/654cf39c92d5aa4c8d542a6cadf13d4acef6a78e))
  - Temp ignore test ([`6f35866`](https://github.com/GitoxideLabs/gitoxide/commit/6f35866725f52eee368042a4293ac74a82752331))
  - Update lifetime ([`fd24e2c`](https://github.com/GitoxideLabs/gitoxide/commit/fd24e2cc1c10ef5c65a5b923ad30806e91427117))
  - Add includeIf test with symlink. ([`5d74404`](https://github.com/GitoxideLabs/gitoxide/commit/5d744049286632f3141ec07fa3f128093480d1c0))
  - Refactor condition match. ([`15ac22a`](https://github.com/GitoxideLabs/gitoxide/commit/15ac22a9b28577d2c4175bc752eb7099a3b128fa))
  - Fix realpath tests. ([`0426f4d`](https://github.com/GitoxideLabs/gitoxide/commit/0426f4deb5d73fd88529530f9a6d01ba55eeadc4))
  - Thanks clippy ([`da13aff`](https://github.com/GitoxideLabs/gitoxide/commit/da13affabe34c3d691b18a70ce61eb00319668c5))
  - Merge branch 'main' into git_includeif ([`05eb340`](https://github.com/GitoxideLabs/gitoxide/commit/05eb34023933918c51c03cf2afd774db89cc5a33))
  - Merge branch 'main' into msrv-for-windows ([`7cb1972`](https://github.com/GitoxideLabs/gitoxide/commit/7cb19729133325bdfacedf44cdc0500cbcf36684))
  - Vec -> Option in tests ([`538de54`](https://github.com/GitoxideLabs/gitoxide/commit/538de54aab0ab0352fbff95e0334c89c415627e9))
  - Tests use `options_with_git_dir()`. ([`9abbac1`](https://github.com/GitoxideLabs/gitoxide/commit/9abbac1b1a1e7af7c5219f84a9edc1594deda55a))
  - Thanks clippy ([`60da03c`](https://github.com/GitoxideLabs/gitoxide/commit/60da03c3edc38d14601ac2dfbeb3b3045958f860))
  - Thanks clippy ([`4d0e29c`](https://github.com/GitoxideLabs/gitoxide/commit/4d0e29c25fd53421487a624b90072c8553509d45))
  - Merge branch 'git_includeif' of https://github.com/svetli-n/gitoxide into svetli-n-git_includeif ([`0e01da7`](https://github.com/GitoxideLabs/gitoxide/commit/0e01da74dffedaa46190db6a7b60a2aaff190d81))
  - Merge branch 'worktree-stack' ([`98da8ba`](https://github.com/GitoxideLabs/gitoxide/commit/98da8ba52cef8ec27f705fcbc84773e5bacc4e10))
  - Thanks clippy ([`5bf6b52`](https://github.com/GitoxideLabs/gitoxide/commit/5bf6b52cd51bef19079e87230e5ac463f8f881c0))
  - Thanks clippy ([`53f27e0`](https://github.com/GitoxideLabs/gitoxide/commit/53f27e04dd186c32eaa8c03615a58a10938cab8d))
  - Thanks clippy ([`1e2b239`](https://github.com/GitoxideLabs/gitoxide/commit/1e2b239abee7e8889fe2060c79c00f2e506023e1))
  - Onbranch uses wildmatch ([`8382df2`](https://github.com/GitoxideLabs/gitoxide/commit/8382df2a7cb9cb12113085b9310560f63c51447f))
  - Gitdir/i support. ([`5dd3f92`](https://github.com/GitoxideLabs/gitoxide/commit/5dd3f92964cd530f435f2dfb81a10fb236dd5334))
  - Fail fast include condition if it's raw value contains backslash. ([`2c78e48`](https://github.com/GitoxideLabs/gitoxide/commit/2c78e4866e10141b23980aa2db6405644ad92f34))
  - Replace \\ in pattern after expanding relative paths. ([`a955449`](https://github.com/GitoxideLabs/gitoxide/commit/a9554497f81b2e2ecdd2ea7a14c347b1f136a688))
  - Replace \\ in pattern after interpolation. ([`d774485`](https://github.com/GitoxideLabs/gitoxide/commit/d77448510bd276db83802bd7b183a757d6a48db3))
  - Handle relative path patterns. Update tests. ([`546ec2c`](https://github.com/GitoxideLabs/gitoxide/commit/546ec2c30fd6d1ed1eea1f1497251513940e82ac))
  - Use `std::path::MAIN_SEPARATOR` when adding ** globbing. ([`b85e706`](https://github.com/GitoxideLabs/gitoxide/commit/b85e7066fe86d822b6912101c7eb499998d2c4cd))
  - Use `std::path::MAIN_SEPARATOR` when adding ** globbing. ([`cc42edf`](https://github.com/GitoxideLabs/gitoxide/commit/cc42edf1e5c11ad25fe3ffc9dbc170868748cf66))
  - Use `git-glob` for pattern matching. ([`6066701`](https://github.com/GitoxideLabs/gitoxide/commit/6066701f1c852b61203aa46399bd7731834c79bf))
  - Refact. ([`35f955a`](https://github.com/GitoxideLabs/gitoxide/commit/35f955a3cd881359b573f4abd92239e18701aa34))
  - Fix out of order whne reading includeIf sections. ([`e6ef931`](https://github.com/GitoxideLabs/gitoxide/commit/e6ef931567888e2794d17f2e0fa598a04ac1ef49))
  - Fix out of order whne reading includeIf sections. ([`293e86e`](https://github.com/GitoxideLabs/gitoxide/commit/293e86ec96864fcdf5f42ba0d5b4d3892574e7ec))
  - Test WIP. ([`7a59791`](https://github.com/GitoxideLabs/gitoxide/commit/7a59791181c21927340137340b17cd9715755722))
  - PR feedback. ([`fd2b085`](https://github.com/GitoxideLabs/gitoxide/commit/fd2b085a856ea4665976e5f662a4fad3d7cb5090))
  - Use new git-ref API. ([`32c5729`](https://github.com/GitoxideLabs/gitoxide/commit/32c5729c5a42ade2e881de5d5575e670b5808f33))
  - IncludeIf condition and gitdir tests. ([`892b77a`](https://github.com/GitoxideLabs/gitoxide/commit/892b77a8ae09c61391cb637051ea4576b66cf450))
  - Nop includeIf. ([`5d86a02`](https://github.com/GitoxideLabs/gitoxide/commit/5d86a02dd7617488285b6d0bd43d13ebfa3fb67a))
  - Get values for a section across all subsections. ([`aff2777`](https://github.com/GitoxideLabs/gitoxide/commit/aff2777baaffa08d1d8ad2e1da34f47e0fe01f7f))
  - Merge branch 'worktree-stack' ([`39046e9`](https://github.com/GitoxideLabs/gitoxide/commit/39046e98098da7d490757477986479126a45b3e5))
  - Merge branch 'main' into repo-status ([`9679d6b`](https://github.com/GitoxideLabs/gitoxide/commit/9679d6b0e68c28438e22cb65c554d0b31dfaf159))
  - Merge branch 'git-sec' ([`cd723b5`](https://github.com/GitoxideLabs/gitoxide/commit/cd723b5ae11148e7e9fd07daf28bc04455d5c46f))
  - Merge branch 'main' into repo-status ([`4086335`](https://github.com/GitoxideLabs/gitoxide/commit/40863353a739ec971b49410fbc2ba048b2762732))
  - Add suppport for android ([`031bd2f`](https://github.com/GitoxideLabs/gitoxide/commit/031bd2f401199a05d6465c0260ceed3cc849c7ac))
  - Merge branch 'worktree-stack' ([`e90d3fd`](https://github.com/GitoxideLabs/gitoxide/commit/e90d3fd0a9764511e6280596f21d3a0494ed7021))
  - Thanks clippy ([`273895a`](https://github.com/GitoxideLabs/gitoxide/commit/273895a06ddfff33c6197799d7e63e8382b4b5e3))
  - Update doc comment. ([`322f825`](https://github.com/GitoxideLabs/gitoxide/commit/322f82529c1b5fb22406a1392217af5d53dcdac4))
  - Handle overflow. ([`61c5285`](https://github.com/GitoxideLabs/gitoxide/commit/61c52853e61a4cbb356cc607f970e150c827d679))
  - Add doc comment. ([`001862a`](https://github.com/GitoxideLabs/gitoxide/commit/001862abde9cbb717c83fdf49a6ddf89a4db16e2))
  - Canonicalize ´git_config::values::Integer` values as simple decimal numbers. ([`03f360a`](https://github.com/GitoxideLabs/gitoxide/commit/03f360a19d365f614e71948df7e8b0c62d13cff4))
  - Refactor values tests. ([`ee4ad7e`](https://github.com/GitoxideLabs/gitoxide/commit/ee4ad7eadd6675959c9759bb43a08159e3e0daa9))
  - Merge branch 'mzr-fix_empty_values' ([`09c8628`](https://github.com/GitoxideLabs/gitoxide/commit/09c8628d68ab82d234921b5c6cf80cda4d21802e))
  - Do not treat empty values in sections like multi-line values ([`8b9432c`](https://github.com/GitoxideLabs/gitoxide/commit/8b9432c22186a290fd05b6272490dad2bccb7f63))
  - Release git-config v0.2.1, git-diff v0.15.0, git-traverse v0.14.0, git-pack v0.18.0, git-odb v0.28.0, git-ref v0.12.1, git-revision v0.1.0, git-repository v0.16.0, gitoxide-core v0.14.0, gitoxide v0.12.0, safety bump 6 crates ([`b612021`](https://github.com/GitoxideLabs/gitoxide/commit/b612021683ba709b693bd48aef3e2e3c2f5b9ead))
  - Thanks clippy ([`7887d8b`](https://github.com/GitoxideLabs/gitoxide/commit/7887d8b5bedc49890bd73beb058a9828aa734729))
  - Release git-config v0.2.0 ([`ddfe833`](https://github.com/GitoxideLabs/gitoxide/commit/ddfe833c13a9fd46aa96283bc3bb372e3f7d82ce))
  - Release git-features v0.20.0, git-config v0.2.0 ([`a6460db`](https://github.com/GitoxideLabs/gitoxide/commit/a6460db80ba3c49ea37c712465c7cbdefa5c32b6))
  - Release git-hash v0.9.3, git-features v0.20.0, git-config v0.2.0, safety bump 12 crates ([`f0cbb24`](https://github.com/GitoxideLabs/gitoxide/commit/f0cbb24b2e3d8f028be0e773f9da530da2656257))
  - Derive PartialEq, Eq and Debug on ResolvedGitConfig ([`b2a88a5`](https://github.com/GitoxideLabs/gitoxide/commit/b2a88a5af259ec07c51d873cac172bb60d7575aa))
  - Merge branch 'svetli-n-refactor_git_config_tests' ([`babaa9f`](https://github.com/GitoxideLabs/gitoxide/commit/babaa9f5725ab8cdf14e0c7e002c2e1de09de103))
  - Refactor git_config tests. ([`714ef5c`](https://github.com/GitoxideLabs/gitoxide/commit/714ef5c2cdea2af4026dba91119845ff68298d8d))
  - Make fmt ([`7cf3545`](https://github.com/GitoxideLabs/gitoxide/commit/7cf354509b545f7e7c99e159b5989ddfbe86273d))
  - Merge branch 'main' into mailmap ([`b2df941`](https://github.com/GitoxideLabs/gitoxide/commit/b2df941feaf5ae9fa170fa49270189f3527f2eab))
  - Thanks clippy ([`a87844a`](https://github.com/GitoxideLabs/gitoxide/commit/a87844ab8b03357a52bea6a36002c8f1f1c3a5bb))
  - Revert "Move tests out of git_config." ([`3cbe072`](https://github.com/GitoxideLabs/gitoxide/commit/3cbe072b024848c0133b6800dc84e68f58eee621))
  - Move tests out of git_config. ([`7fd8369`](https://github.com/GitoxideLabs/gitoxide/commit/7fd83692411d8c5d392875c877f3f25985123f00))
  - Relative include path from env is error. ([`e303466`](https://github.com/GitoxideLabs/gitoxide/commit/e303466857484eab5110a11d90f482f32943f74a))
  - Refactor and add skip bom when reading config. ([`2d5768d`](https://github.com/GitoxideLabs/gitoxide/commit/2d5768dc9b40e0b830e0cc5aefb77f5e030bb8f8))
  - Replace `GitConfigFromEnvError` with `from_env::Error`. ([`e1f8b52`](https://github.com/GitoxideLabs/gitoxide/commit/e1f8b527067cb3dcc74a33c238ba4edfafa95789))
  - Add path include to `from_env`. Follow duplicate include paths until max include depth is exceeded. ([`2295dc5`](https://github.com/GitoxideLabs/gitoxide/commit/2295dc5c8fbbd6e27292dfd7a489ad0567421155))
  - Return error when max allowed nested includes depth is passed. ([`9692694`](https://github.com/GitoxideLabs/gitoxide/commit/969269475d76a3bad323a9cc6e5b9d0f436ddc37))
  - Remove `git_config::values::Value`; use `Bytes` in its place. ([`55c00d8`](https://github.com/GitoxideLabs/gitoxide/commit/55c00d880535a1f8c37cb7d4405d39ff5a7654a0))
  - Merge branch 'svetli-n-path_value' ([`e8383ca`](https://github.com/GitoxideLabs/gitoxide/commit/e8383caf6db211beb57d70019fe4ad13ce9066ee))
  - Minor fixes ([`c72ca00`](https://github.com/GitoxideLabs/gitoxide/commit/c72ca0098e4daa153186789143a192ed38e9656c))
  - Make fmt; fix build ([`ae4f122`](https://github.com/GitoxideLabs/gitoxide/commit/ae4f122d191f1e4ee63bd11971fd61dfdd60bc8f))
  - Use context in PathError. ([`3b55f25`](https://github.com/GitoxideLabs/gitoxide/commit/3b55f257a7ff1b89eea6616d61dfd51d409c797b))
  - Small refactoring and documentation. ([`fefb01b`](https://github.com/GitoxideLabs/gitoxide/commit/fefb01b84f954700b19e010282c4b413de8e03d2))
  - Release git-config v0.1.11 ([`a605b67`](https://github.com/GitoxideLabs/gitoxide/commit/a605b67294773628590220600f5017c63911f620))
  - Fix usage example in README.md ([`469406d`](https://github.com/GitoxideLabs/gitoxide/commit/469406dc0d9fece4a06230ef0d8018846202f0ad))
  - Merge branch 'sassman-config-subsection-iter' ([`e348b2b`](https://github.com/GitoxideLabs/gitoxide/commit/e348b2bc1c6dd33009709dee366d01c9dde38d1f))
  - Implement a draft for subsection fetching ([`e822f56`](https://github.com/GitoxideLabs/gitoxide/commit/e822f566dcff3f6c784c206dff2fbc5f82d543be))
  - Release git-actor v0.8.0, git-config v0.1.10, git-object v0.17.0, git-diff v0.13.0, git-tempfile v1.0.4, git-chunk v0.3.0, git-traverse v0.12.0, git-pack v0.16.0, git-odb v0.26.0, git-packetline v0.12.3, git-url v0.3.5, git-transport v0.15.0, git-protocol v0.14.0, git-ref v0.11.0, git-repository v0.14.0, cargo-smart-release v0.8.0 ([`8f57c29`](https://github.com/GitoxideLabs/gitoxide/commit/8f57c297d7d6ed68cf51415ea7ede4bf9263326e))
  - Release git-features v0.19.1, git-actor v0.8.0, git-config v0.1.10, git-object v0.17.0, git-diff v0.13.0, git-tempfile v1.0.4, git-chunk v0.3.0, git-traverse v0.12.0, git-pack v0.16.0, git-odb v0.26.0, git-packetline v0.12.3, git-url v0.3.5, git-transport v0.15.0, git-protocol v0.14.0, git-ref v0.11.0, git-repository v0.14.0, cargo-smart-release v0.8.0 ([`d78aab7`](https://github.com/GitoxideLabs/gitoxide/commit/d78aab7b9c4b431d437ac70a0ef96263acb64e46))
  - Release git-hash v0.9.1, git-features v0.19.1, git-actor v0.8.0, git-config v0.1.10, git-object v0.17.0, git-diff v0.13.0, git-tempfile v1.0.4, git-chunk v0.3.0, git-traverse v0.12.0, git-pack v0.16.0, git-odb v0.26.0, git-packetline v0.12.3, git-url v0.3.5, git-transport v0.15.0, git-protocol v0.14.0, git-ref v0.11.0, git-repository v0.14.0, cargo-smart-release v0.8.0, safety bump 4 crates ([`373cbc8`](https://github.com/GitoxideLabs/gitoxide/commit/373cbc877f7ad60dac682e57c52a7b90f108ebe3))
  - Prepar changelogs for cargo-smart-release release ([`8900d69`](https://github.com/GitoxideLabs/gitoxide/commit/8900d699226eb0995be70d66249827ce348261df))
  - Compatibility with Rust <1.53 ([`61af06b`](https://github.com/GitoxideLabs/gitoxide/commit/61af06b905926849abce19677ff4b9ac05d625a3))
  - Thanks clippy ([`7dd2313`](https://github.com/GitoxideLabs/gitoxide/commit/7dd2313d980fe7c058319ae66d313b3097e3ae5f))
  - Release git-actor v0.7.0, git-config v0.1.9, git-object v0.16.0, git-diff v0.12.0, git-traverse v0.11.0, git-pack v0.15.0, git-odb v0.25.0, git-packetline v0.12.2, git-transport v0.14.0, git-protocol v0.13.0, git-ref v0.10.0, git-repository v0.13.0, cargo-smart-release v0.7.0 ([`d3f9227`](https://github.com/GitoxideLabs/gitoxide/commit/d3f922781a81e8fbb81aa47afdbe9afeb06d666b))
  - Release git-features v0.18.0, git-actor v0.7.0, git-config v0.1.9, git-object v0.16.0, git-diff v0.12.0, git-traverse v0.11.0, git-pack v0.15.0, git-odb v0.25.0, git-packetline v0.12.2, git-transport v0.14.0, git-protocol v0.13.0, git-ref v0.10.0, git-repository v0.13.0, cargo-smart-release v0.7.0, safety bump 12 crates ([`acd3737`](https://github.com/GitoxideLabs/gitoxide/commit/acd37371dcd92ebac3d1f039224d02f2b4e9fa0b))
  - Adjust changelogs prior to release ([`ec38950`](https://github.com/GitoxideLabs/gitoxide/commit/ec3895005d141abe79764eaff7c0f04153e38d73))
  - Fix build warnings related to pin-project lite ([`126aeec`](https://github.com/GitoxideLabs/gitoxide/commit/126aeec1f4cb358c7d24fec4fb0a92e7ff9319e8))
  - Thanks clippy ([`db1bb99`](https://github.com/GitoxideLabs/gitoxide/commit/db1bb99101a9248b464b0df9f526067b8f2a184e))
  - Add `GitConfig::from_env_paths` with git-like sequence resolution ([`aec51a2`](https://github.com/GitoxideLabs/gitoxide/commit/aec51a2240c548a0737e61aeaebc2997945af197))
  - Release git-config v0.1.8, git-object v0.15.1, git-diff v0.11.1, git-traverse v0.10.1, git-pack v0.14.0, git-odb v0.24.0, git-packetline v0.12.1, git-transport v0.13.1, git-protocol v0.12.1, git-ref v0.9.1, git-repository v0.12.0, cargo-smart-release v0.6.0 ([`f606fa9`](https://github.com/GitoxideLabs/gitoxide/commit/f606fa9a0ca338534252df8921cd5e9d3875bf94))
  - Better changelog descriptions. ([`f69b2d6`](https://github.com/GitoxideLabs/gitoxide/commit/f69b2d627099639bc144fd94fde678d84a10d6f7))
  - Adjusting changelogs prior to release of git-config v0.1.8, git-object v0.15.1, git-diff v0.11.1, git-traverse v0.10.1, git-pack v0.14.0, git-odb v0.24.0, git-packetline v0.12.1, git-transport v0.13.1, git-protocol v0.12.1, git-ref v0.9.1, git-repository v0.12.0, cargo-smart-release v0.6.0, safety bump 5 crates ([`39b40c8`](https://github.com/GitoxideLabs/gitoxide/commit/39b40c8c3691029cc146b893fa0d8d25d56d0819))
  - Remove stale clippy allow ([`8441e92`](https://github.com/GitoxideLabs/gitoxide/commit/8441e9217def0c77cfb69a75d98644ec6a9b46d9))
  - Note, not zero-copy nor alloc ([`75879b0`](https://github.com/GitoxideLabs/gitoxide/commit/75879b0997afe87af96ccdff44b2c1a696aa223e))
  - Comment ([`4b00d68`](https://github.com/GitoxideLabs/gitoxide/commit/4b00d6898bd21a7bd924b39c0ddb90f7c36e014b))
  - Lint ([`e700284`](https://github.com/GitoxideLabs/gitoxide/commit/e7002844fbab0d415b9656395450402f2de7539b))
  - Format ([`960dcdc`](https://github.com/GitoxideLabs/gitoxide/commit/960dcdc6752685e19b97e56f3fae9bc45a9ced4c))
  - Add multi value test ([`f3bcefb`](https://github.com/GitoxideLabs/gitoxide/commit/f3bcefbd83d5c6f78a710b031c93342658b4a3a1))
  - Assert error kind ([`763266d`](https://github.com/GitoxideLabs/gitoxide/commit/763266d24746247dc333916761561a12a210a767))
  - Assert io error ([`03541c5`](https://github.com/GitoxideLabs/gitoxide/commit/03541c579027dc4b00745f573bb41c043cea087a))
  - Not mutable ([`0cfe8a4`](https://github.com/GitoxideLabs/gitoxide/commit/0cfe8a40c7087fa744cd0b51878c7369f89a3801))
  - Rename test ([`bfcad07`](https://github.com/GitoxideLabs/gitoxide/commit/bfcad07650398e83bb27201b25e61342ad20a03e))
  - Assert invalid paths ([`be4a4ea`](https://github.com/GitoxideLabs/gitoxide/commit/be4a4ea2735060aee59f23cc742b6d97a324cb79))
  - Assert config len ([`bbce210`](https://github.com/GitoxideLabs/gitoxide/commit/bbce210326311ef1d10b12d19c35b39a7606412b))
  - Remove debug print ([`cdf88e6`](https://github.com/GitoxideLabs/gitoxide/commit/cdf88e6f8a1dab3c7dbd24314232908ae4a7b8ad))
  - First pass ([`a424d5a`](https://github.com/GitoxideLabs/gitoxide/commit/a424d5adff97adf421aa9b1a3da9c39148c12144))
  - Release git-hash v0.7.0, git-features v0.16.5, git-actor v0.5.3, git-config v0.1.7, git-validate v0.5.3, git-object v0.14.1, git-diff v0.10.0, git-tempfile v1.0.3, git-lock v1.0.1, git-traverse v0.9.0, git-pack v0.12.0, git-odb v0.22.0, git-packetline v0.11.0, git-url v0.3.4, git-transport v0.12.0, git-protocol v0.11.0, git-ref v0.8.0, git-repository v0.10.0, cargo-smart-release v0.4.0 ([`59ffbd9`](https://github.com/GitoxideLabs/gitoxide/commit/59ffbd9f15583c8248b7f48b3f55ec6faffe7cfe))
  - Remove after ([`cb72bef`](https://github.com/GitoxideLabs/gitoxide/commit/cb72befbe08590f29489bde1b85c1582d729e0c4))
  - Mark tests as serial ([`0456142`](https://github.com/GitoxideLabs/gitoxide/commit/0456142c2ee79c39fd738b5e0ef5a258e56d524f))
  - Add a test for multiple sections ([`0ad6438`](https://github.com/GitoxideLabs/gitoxide/commit/0ad6438b0c19ef6cd7db469cb3f45f3f820665fd))
  - Format ([`d743ef8`](https://github.com/GitoxideLabs/gitoxide/commit/d743ef8a4fb08511100650b7cbd027491ecb54de))
  - Add a test for a single key value pair ([`a64d312`](https://github.com/GitoxideLabs/gitoxide/commit/a64d312313ae9f268747e400ba78cd6254d91426))
  - Add a test case for GIT_CONFIG_COUNT parse error ([`a864812`](https://github.com/GitoxideLabs/gitoxide/commit/a86481207c592eef9abf3b382fe658370657d296))
  - Add test case for GIT_CONFIG_COUNT=0 ([`c33b498`](https://github.com/GitoxideLabs/gitoxide/commit/c33b498cac29f04d260e361622a4ee86c035a9c1))
  - Release git-config v0.1.6 ([`b1b6fe0`](https://github.com/GitoxideLabs/gitoxide/commit/b1b6fe0af52d0ec133cd9ec9ffd5a173ba14a5d2))
  - [repository #185] rustfmt ([`dfbb015`](https://github.com/GitoxideLabs/gitoxide/commit/dfbb015a89db47c79015135870013ecc384c4aea))
  - [config #185] refactor ([`509c938`](https://github.com/GitoxideLabs/gitoxide/commit/509c938dd061060141756ee791cdcb6017934fe2))
  - [config #185] Count lines correctly on windows… ([`57203ce`](https://github.com/GitoxideLabs/gitoxide/commit/57203ce5d5e3c481b69c3ca173e4b00f11aaf7d7))
  - [config #185] add test for handling windows formatted files… ([`2a2a89f`](https://github.com/GitoxideLabs/gitoxide/commit/2a2a89f68cc45e27a1cf0d33fc644ebabc762302))
  - [config #185] flyby refactor ([`9b9ffa3`](https://github.com/GitoxideLabs/gitoxide/commit/9b9ffa3c1d5ccbea22aa38b740daa8a349494395))
  - Release git-config v0.1.5 ([`150ed76`](https://github.com/GitoxideLabs/gitoxide/commit/150ed760c8b357e5c40ec0bd8d0cd849b39c34c0))
  - [various #184] configure docs.rs build features ([`cc50249`](https://github.com/GitoxideLabs/gitoxide/commit/cc502492c512293e93e95610ca80a71896076ded))
  - [object #177] fix docs ([`2fd23ed`](https://github.com/GitoxideLabs/gitoxide/commit/2fd23ed9ad556b8e46cf650e23f0c6726e304708))
  - [actor #173] rename immutable::Signature to SignatureRef! ([`96461ac`](https://github.com/GitoxideLabs/gitoxide/commit/96461ace776d6b351b313d4f2697f2d95b9e196e))
  - Merge branch 'Byron:main' into main ([`dc58eca`](https://github.com/GitoxideLabs/gitoxide/commit/dc58eca510e5a067acdeaad4b595a34b4598a0cd))
  - Upgrade to nom-7 ([`f0aa3e1`](https://github.com/GitoxideLabs/gitoxide/commit/f0aa3e1b5b407b2afd187c9cb622676fcddaf706))
  - [smart-release #162] format everything ([`8ff83e5`](https://github.com/GitoxideLabs/gitoxide/commit/8ff83e5c511ae29979348789bd6e7a2f72b16f1c))
  - Release git-config v0.1.4 ([`535ff79`](https://github.com/GitoxideLabs/gitoxide/commit/535ff79d6d28d3f08572f4353a8db4da2b658473))
  - [git-config] Resolved config construction ([`1ab44c0`](https://github.com/GitoxideLabs/gitoxide/commit/1ab44c06b30b745711bda3711b5ce92dfae306be))
  - [config] Allow certain warnings during development, fix docs ([`1a2f408`](https://github.com/GitoxideLabs/gitoxide/commit/1a2f408d045b48925062646bf014d419bd753086))
  - Don't enable resolved module yet ([`0bd05b2`](https://github.com/GitoxideLabs/gitoxide/commit/0bd05b22c86b366bdd01be747ffd5207434ece0d))
  - Disable all git-config lints ([`05687b4`](https://github.com/GitoxideLabs/gitoxide/commit/05687b471cb1cbaa8785ec09177c949773dac05a))
  - Disable lint ([`b4302cd`](https://github.com/GitoxideLabs/gitoxide/commit/b4302cd257e6c76cd85c3af5f28457a1ed91f098))
  - Rustfmt git-config for consistency ([`b559dd0`](https://github.com/GitoxideLabs/gitoxide/commit/b559dd0eda1b210eb996b3e9518d6264e614035f))
  - Add todos ([`dbcd79a`](https://github.com/GitoxideLabs/gitoxide/commit/dbcd79a0b9776ad2e9f5ca0ff2ed965d3d52c104))
  - Fix contains_key ([`50f9122`](https://github.com/GitoxideLabs/gitoxide/commit/50f91225b903c8d45a7f3c4a3754b03bc80ccc45))
  - Add IntoIterator for SectionBody ([`d37b17c`](https://github.com/GitoxideLabs/gitoxide/commit/d37b17c55d35b76cd831e51f18c3b0942bc53724))
  - Document GitConfigFromEnvError ([`eb44cf6`](https://github.com/GitoxideLabs/gitoxide/commit/eb44cf675cb49a313220377b05f0eded422f7e09))
  - More git-config docs ([`f05a669`](https://github.com/GitoxideLabs/gitoxide/commit/f05a66905c12844515860d0d5e5e113e05df54cb))
  - Release git-config v0.1.3 ([`319a4ae`](https://github.com/GitoxideLabs/gitoxide/commit/319a4ae2b71f4e847757aa46f1d9fcc4b4ee12ca))
  - [config] pacify clippy ([`ad41ba6`](https://github.com/GitoxideLabs/gitoxide/commit/ad41ba6c96da28d704163a455c3185aec7050db5))
  - Fix bench path ([`70f9403`](https://github.com/GitoxideLabs/gitoxide/commit/70f94032ca7fcad5eaa9cd0064720d72569f9c17))
  - Fix bench path ([`bf0004e`](https://github.com/GitoxideLabs/gitoxide/commit/bf0004e05ede404921073755aadd8ab8f75273c9))
  - Bump git-config to 0.1.2 ([`9c275dc`](https://github.com/GitoxideLabs/gitoxide/commit/9c275dc6f1a07ebd6c4cc8ae0edae382bd13c0cf))
  - Use newtyped Index and Size ([`15ae2d7`](https://github.com/GitoxideLabs/gitoxide/commit/15ae2d76bb1b4bd64d3ee50021a359a777e95538))
  - Re-export everything in git-config::file::mod ([`392c131`](https://github.com/GitoxideLabs/gitoxide/commit/392c13175892ecf6e543ee6a1fd47c62a38f09cb))
  - Fix rustdoc links ([`042eaf4`](https://github.com/GitoxideLabs/gitoxide/commit/042eaf4b4625ed47b417a9012556ef6fc69aa2d6))
  - Use AsRef<Path> when opening from path ([`515d256`](https://github.com/GitoxideLabs/gitoxide/commit/515d2564e430da77c092ceb9414a3b3e7071c158))
  - Add GitConfig::from_env ([`17e30a1`](https://github.com/GitoxideLabs/gitoxide/commit/17e30a1ede39326cda6c64989ab37d979c9c4a29))
  - Add GitConfig::from_path ([`27df3d1`](https://github.com/GitoxideLabs/gitoxide/commit/27df3d1d5de1e7660beaf599e4931c3cf7c1f99a))
  - Add is_empty and len to GitConfig ([`aa86594`](https://github.com/GitoxideLabs/gitoxide/commit/aa865942559ee48d7998adb211a6a8f4e0760375))
  - Split file.rs into module ([`da40593`](https://github.com/GitoxideLabs/gitoxide/commit/da40593b3e4d35dcdf8003123cefc0e367367734))
  - Clippy on tests and thanks clippy ([`a77a71c`](https://github.com/GitoxideLabs/gitoxide/commit/a77a71cf02d328a2a964388928d6b2a235a0aa85))
  - Thanks clippy ([`e1964e4`](https://github.com/GitoxideLabs/gitoxide/commit/e1964e43979b3e32a5d4bfbe377a842d2c0b10ea))
  - Merge branch 'parser-into-iter-without-alloc' ([`a799ca8`](https://github.com/GitoxideLabs/gitoxide/commit/a799ca8d6c2e51303512160ddef7477e176ab01b))
  - Implement Parser::into_iter without extra allocation ([`aa79924`](https://github.com/GitoxideLabs/gitoxide/commit/aa79924b36c0d717cc65d7471fedd27eb41e83a5))
  - Clippy cleanup; fix CI build ([`3e943f2`](https://github.com/GitoxideLabs/gitoxide/commit/3e943f2afd5f0cfe7294a21cca8e0344c7dd0216))
  - Thanks clippy ([`6200ed9`](https://github.com/GitoxideLabs/gitoxide/commit/6200ed9ac5609c74de4254ab663c19cfe3591402))
  - [git-config] Annotate more functions with inline ([`2006acb`](https://github.com/GitoxideLabs/gitoxide/commit/2006acb381a3a9e807575991a8eeab1ea010af60))
  - (cargo-release) version 0.1.1 ([`e583f70`](https://github.com/GitoxideLabs/gitoxide/commit/e583f70947803b5b6885a4eb22cd515263177b5b))
  - Thanks clippy ([`17258cc`](https://github.com/GitoxideLabs/gitoxide/commit/17258cc58767caa6e71227898decd160ad0cdf13))
  - TODO's about 'Iterator::reduce()' are probably not applicable ([`ac1a433`](https://github.com/GitoxideLabs/gitoxide/commit/ac1a4333612c7ef238b84d15a194d4bc4685cd3a))
  - Thank cargo-doc ([`ca96be1`](https://github.com/GitoxideLabs/gitoxide/commit/ca96be1654a175606a4af6032b2ace4875334231))
  - [git-config] Finish cleaning up 1.51 clippy lints ([`aec7240`](https://github.com/GitoxideLabs/gitoxide/commit/aec7240036750c98796b8ef4075758f6b825d293))
  - [git-config] Fix various 1.51 clippy lints; inline ([`d899df0`](https://github.com/GitoxideLabs/gitoxide/commit/d899df0d9feec1f38b60be73af80113958dfa7d1))
  - [git-config] Fix must_use lints ([`71aff75`](https://github.com/GitoxideLabs/gitoxide/commit/71aff75d02329caf78c61d3c1dd8ab3c33b8597d))
  - Slim down git-config with cargo-diet ([`1c555e0`](https://github.com/GitoxideLabs/gitoxide/commit/1c555e04d395eadb6b22639afd41c0892d48fa0d))
  - [git-config] add parse test from git remote ([`63bee9c`](https://github.com/GitoxideLabs/gitoxide/commit/63bee9c3217689df5fbe36d79857db7cdd349d84))
  - [git-config] Add sections_by_name ([`1f7a533`](https://github.com/GitoxideLabs/gitoxide/commit/1f7a53357d0f1f2f8164b59e8b276ae61fff552f))
  - [git-config] Add to_owned for parser::Error ([`e316c8c`](https://github.com/GitoxideLabs/gitoxide/commit/e316c8c7a8864daf2ade0ec8fdf42aa20694805f))
  - [git-config] Add coercion into owned variants ([`6387aea`](https://github.com/GitoxideLabs/gitoxide/commit/6387aeaefccb2c80f9a276f3a8978be28f23bdfb))
  - Include benches in crate to allow publishing to work ([`949622e`](https://github.com/GitoxideLabs/gitoxide/commit/949622e461eb2116393ec6f4633ec0cb2e1695b5))
  - Remove clippy-cargo lint until there are no warnings ([`bcacfc9`](https://github.com/GitoxideLabs/gitoxide/commit/bcacfc9bcf19a0339541b24e84de68d95291c62b))
  - Remove redundant lines from git-ignore file ([`41f118d`](https://github.com/GitoxideLabs/gitoxide/commit/41f118d2aa560188fd3399d2390aa43794b0af75))
  - Fix format ([`1655b56`](https://github.com/GitoxideLabs/gitoxide/commit/1655b56b34618d28f67b1ef08b41c598eaf3530e))
  - Remove release-profile ([`3d62449`](https://github.com/GitoxideLabs/gitoxide/commit/3d62449feed68cef213df31268dfbb9fc54f2d62))
  - Rename_section ([`4975fff`](https://github.com/GitoxideLabs/gitoxide/commit/4975fff3edc67a39bd0046870ac8c572c09d0f78))
  - Return key iterator ([`adfa460`](https://github.com/GitoxideLabs/gitoxide/commit/adfa460f8ae0cdbbe8a3b91e0d0c55e46bb9b9ce))
  - Add push_section ([`81271e2`](https://github.com/GitoxideLabs/gitoxide/commit/81271e24bcf9fc9f7241bbd70d11e0cbbab789a1))
  - More work on sections ([`84e959d`](https://github.com/GitoxideLabs/gitoxide/commit/84e959da3a19abb451be82d290fa8329ee1df015))
  - Remove offset newtype ([`41da7ed`](https://github.com/GitoxideLabs/gitoxide/commit/41da7edc1b8661e2e3f53b4b061f7e52c9604a06))
  - Remove section for owned section type ([`11cf526`](https://github.com/GitoxideLabs/gitoxide/commit/11cf526769998915e542a93d01023f67b3329fa6))
  - More functionality to mutablesection ([`b0cf849`](https://github.com/GitoxideLabs/gitoxide/commit/b0cf849f32fb6b0e612efa12f279a6e0bb40d49d))
  - Optimize section pushing ([`f409931`](https://github.com/GitoxideLabs/gitoxide/commit/f4099310dfad85c087bae45a9af2a441569c58fa))
  - Section API ([`0aad0f1`](https://github.com/GitoxideLabs/gitoxide/commit/0aad0f12ed82caa784abde36a9dd4fe2f0cc83bf))
  - Section stuct ([`21b4fe1`](https://github.com/GitoxideLabs/gitoxide/commit/21b4fe11001fa4f09718bc5cacc140a0a97e8ab3))
  - Fix example ([`357a761`](https://github.com/GitoxideLabs/gitoxide/commit/357a76137c8c309b6c16809af32641d1f52a1222))
  - Update readme ([`c2fa869`](https://github.com/GitoxideLabs/gitoxide/commit/c2fa869ffb37180f67c37f2c229b7b26390d6957))
  - Fix macro comment gen ([`a19c17f`](https://github.com/GitoxideLabs/gitoxide/commit/a19c17f6d64bd87ec42ec975a9b4a8e641288816))
  - Implement case insensitivity for names ([`c39ff33`](https://github.com/GitoxideLabs/gitoxide/commit/c39ff332415a7c546af14bf925c9cc5c60b36622))
  - Test MutableMultiValue ([`8cfe67d`](https://github.com/GitoxideLabs/gitoxide/commit/8cfe67df4f322d7ebfee9f5c7de206cacf08f5ed))
  - More tests, fix mutablevalue ([`377532c`](https://github.com/GitoxideLabs/gitoxide/commit/377532c4b6a3bf2ac8cc3ca7c3c661cfc954a16c))
  - Fix lints ([`bb7a544`](https://github.com/GitoxideLabs/gitoxide/commit/bb7a5445272e8abd825751212762a76e7876e9d1))
  - Enable requiring docs ([`68320ca`](https://github.com/GitoxideLabs/gitoxide/commit/68320ca5ba2d3665bc64580ff9ab12d86b719e56))
  - Clippy fix ([`e7bad2e`](https://github.com/GitoxideLabs/gitoxide/commit/e7bad2eb2633b60f1bf12b7f53dcda1f431172d4))
  - Docs ([`a1f833c`](https://github.com/GitoxideLabs/gitoxide/commit/a1f833ccc7c07b37b5285c109aefaabf9a97f202))
  - Add into bytes for gitconfig ([`9b54a5b`](https://github.com/GitoxideLabs/gitoxide/commit/9b54a5b9df699f2508cf47411293f74252a02473))
  - Docs ([`4d7da4e`](https://github.com/GitoxideLabs/gitoxide/commit/4d7da4e9ef60a90360e51d5425580d9b309db151))
  - Mutableevent interface ([`014776f`](https://github.com/GitoxideLabs/gitoxide/commit/014776f8be482d2d61ef532d1cea84e26a42d893))
  - Remove serde code for now ([`fc4ee85`](https://github.com/GitoxideLabs/gitoxide/commit/fc4ee8585372c023b47c0f28d0c746ff9f8eac5b))
  - Disable serde ([`7c01808`](https://github.com/GitoxideLabs/gitoxide/commit/7c01808c4fdfee35e339c2d939ef6b013b430f38))
  - Multablemultivalue ([`faa1b93`](https://github.com/GitoxideLabs/gitoxide/commit/faa1b9368b8dbcfbef10a3bbb027bdef81a377a0))
  - Better test formatting ([`635e5c1`](https://github.com/GitoxideLabs/gitoxide/commit/635e5c15e39b24767e793e6ab4f230b8913a0760))
  - Add get_multi_value ([`79eeca1`](https://github.com/GitoxideLabs/gitoxide/commit/79eeca128a3b146e2900cc90f34877cef4fa6e52))
  - Check all sections for lookup before failing ([`01b617d`](https://github.com/GitoxideLabs/gitoxide/commit/01b617d74f10eab8f87e1032aebeeb6f56a2ae10))
  - Misc improvements ([`87057c9`](https://github.com/GitoxideLabs/gitoxide/commit/87057c9f03516d6659cb2cc54f330ba4072d6563))
  - Benchmarks ([`b0ff69e`](https://github.com/GitoxideLabs/gitoxide/commit/b0ff69e9f5260c30ecfd2879b3346437b38cec83))
  - Crate level docs ([`a909bcf`](https://github.com/GitoxideLabs/gitoxide/commit/a909bcf90fa7ad3995fa15f00417257f66ccb6d0))
  - Integration tests for value extraction ([`d45af63`](https://github.com/GitoxideLabs/gitoxide/commit/d45af630ab25cfc3fc9b4b10c5038132f23b5c95))
  - Fix drain ([`4f425a7`](https://github.com/GitoxideLabs/gitoxide/commit/4f425a72cad6b0159e3747ce6a42c4d4343b8e61))
  - Use memrchr ([`ccadf89`](https://github.com/GitoxideLabs/gitoxide/commit/ccadf89aa13051c55debd6aa7c709b138bab6167))
  - Use drain instead ([`6e5b67b`](https://github.com/GitoxideLabs/gitoxide/commit/6e5b67b0d5dec90f22cf05b1597201c8a8b9ab80))
  - Use mutablevalue for mut entries ([`13fdda5`](https://github.com/GitoxideLabs/gitoxide/commit/13fdda5e01cb494f5992be0bb82464392016d4ed))
  - Normalize get_raw_value ([`5952cab`](https://github.com/GitoxideLabs/gitoxide/commit/5952cab59c3aab7f35683f959737a5c8bef29fb1))
  - Fix get_raw_value, fix returning refs to cows ([`ba982b9`](https://github.com/GitoxideLabs/gitoxide/commit/ba982b971aa97eaa17d58d7b00f20923171d89eb))
  - Cleanup docs ([`e0a8b8d`](https://github.com/GitoxideLabs/gitoxide/commit/e0a8b8d808cbed2d7ca902304e6819bfba8f6715))
  - Add tests and docs ([`7caf012`](https://github.com/GitoxideLabs/gitoxide/commit/7caf012b05c6819f5a897918fc50eb61d76517de))
  - Rename config mod to file ([`a965ebc`](https://github.com/GitoxideLabs/gitoxide/commit/a965ebcfc08c71255389c62fe43ff479960e7921))
  - Pendantic clippy lints ([`18c9dff`](https://github.com/GitoxideLabs/gitoxide/commit/18c9dff7c0bde99d4c1d4a7263f86fd4a656d1c0))
  - Remove unnecessarily lifetimes ([`7d0e6b4`](https://github.com/GitoxideLabs/gitoxide/commit/7d0e6b4fe1cb8e3d752cd5b42fa9167b552d6320))
  - Use str in most cases ([`9fc8993`](https://github.com/GitoxideLabs/gitoxide/commit/9fc8993a54950e88aa05b0fe85962ee124a86891))
  - Fully comment values ([`8e32d56`](https://github.com/GitoxideLabs/gitoxide/commit/8e32d5609d81087e17a5dcd15dbe7ed22594aa50))
  - More normalize docs ([`9767b5b`](https://github.com/GitoxideLabs/gitoxide/commit/9767b5be5a4d45c44e2aba6c2164c800e17ec437))
  - Collaspe if block ([`1cf1f3b`](https://github.com/GitoxideLabs/gitoxide/commit/1cf1f3be284afb1b0ed3d8f06439a5effc553be0))
  - Better doc ([`ec63ce6`](https://github.com/GitoxideLabs/gitoxide/commit/ec63ce633578af6adf6239d76f5802aaa842941c))
  - Implement unquoting in normalize ([`7e8ae93`](https://github.com/GitoxideLabs/gitoxide/commit/7e8ae932f888707fe7466e93ef6c8289749d04d2))
  - Add normalize ([`6c245dc`](https://github.com/GitoxideLabs/gitoxide/commit/6c245dc654bfd7bc6b82226abd900ba2e8a312cd))
  - Dedup multivar docs ([`236d37b`](https://github.com/GitoxideLabs/gitoxide/commit/236d37b608b8a912fc005c956c87d251172fff0f))
  - Add todo ([`bc63005`](https://github.com/GitoxideLabs/gitoxide/commit/bc630057c6f138647f2f8a2d93f8a09e4f4494c3))
  - Implement get_value for GitConfig ([`ca7c1dc`](https://github.com/GitoxideLabs/gitoxide/commit/ca7c1dca5539bf71e524ba0ee4b40c60bd80f0ad))
  - Use traits instead of from_str ([`ce9b7bf`](https://github.com/GitoxideLabs/gitoxide/commit/ce9b7bfbb9abe5e74dbef1d3c637876e7d996e52))
  - Use traits instead of shadowing from_str ([`a4ce9b0`](https://github.com/GitoxideLabs/gitoxide/commit/a4ce9b04012060ab06dabd6658f3e518f994831b))
  - Remove falsevariant ([`e10a4a2`](https://github.com/GitoxideLabs/gitoxide/commit/e10a4a298371b6641e6184fa8d61bebe8c783923))
  - More tests ([`24a2dfd`](https://github.com/GitoxideLabs/gitoxide/commit/24a2dfd2d7dd0c1b28b62b7dbebeb539e086016e))
  - Remove unreachable variants ([`93b85e3`](https://github.com/GitoxideLabs/gitoxide/commit/93b85e38ff46f0f8fdaabcf2c7210bb9e0421254))
  - Use mut vec reference ([`8b68fdb`](https://github.com/GitoxideLabs/gitoxide/commit/8b68fdb2aeac6dd7211f31333489012647e65f55))
  - Don't use mutex ([`4027daf`](https://github.com/GitoxideLabs/gitoxide/commit/4027daf93bb931d9b839057b88afcfa849a4ed8c))
  - Documented parsererror ([`0c226ad`](https://github.com/GitoxideLabs/gitoxide/commit/0c226ad112f7ff70dee20669419ba8f7eae3f0c7))
  - Clippy fixes ([`8618c22`](https://github.com/GitoxideLabs/gitoxide/commit/8618c2233abada5fb101258cffc8c046b155134b))
  - Don't use stack for error handling ([`819a1d3`](https://github.com/GitoxideLabs/gitoxide/commit/819a1d3a0bf47c95dc469c7bbf80b3452ef9918d))
  - Very rough error handling ([`45d5250`](https://github.com/GitoxideLabs/gitoxide/commit/45d52502fb91635f3db3d4b09f69f5d7b2a29e09))
  - Add error trait impl for ParserError ([`d173b4b`](https://github.com/GitoxideLabs/gitoxide/commit/d173b4bcc855365640d8931460d0bed748264817))
  - Basic error reporting ([`f293334`](https://github.com/GitoxideLabs/gitoxide/commit/f293334d984755053b532706134df88a5c57a43f))
  - Move fully_sumed to test_util ([`41245eb`](https://github.com/GitoxideLabs/gitoxide/commit/41245ebd74a0ee40bbc91a2e2f9bca670da02b16))
  - Don't immediately drop fuzzer values ([`568d360`](https://github.com/GitoxideLabs/gitoxide/commit/568d36084f2c4f94a4757588ca17078ce523a6ac))
  - Add more fields to cargo.toml ([`89791fd`](https://github.com/GitoxideLabs/gitoxide/commit/89791fd0f3bba9d22418302fe862896a6ccacdc4))
  - Add basic fuzzer ([`cf41bb3`](https://github.com/GitoxideLabs/gitoxide/commit/cf41bb300fe8213a7b4b02329cd987fd55d2ac9c))
  - Add from_bytes variants for parser ([`954f433`](https://github.com/GitoxideLabs/gitoxide/commit/954f4338e7496208b1e8b13a105eec9f5c07ba76))
  - Exclude fuzz folder from cargo ([`afe4ac7`](https://github.com/GitoxideLabs/gitoxide/commit/afe4ac754f0843d8350504200a2a833bf158c335))
  - Add tests for boolean ([`0353033`](https://github.com/GitoxideLabs/gitoxide/commit/03530334a956e4337d3e92d2bb1a2be5c0278014))
  - Use lto and single codegen unit for release ([`53077bd`](https://github.com/GitoxideLabs/gitoxide/commit/53077bda06aeed84b3985f941e7f4660b5e0d5e8))
  - Select nom features ([`79dc19f`](https://github.com/GitoxideLabs/gitoxide/commit/79dc19f7a7517f0953a1b14b180e54cfe110bab8))
  - Make serde optional, clippy lints ([`5defc4a`](https://github.com/GitoxideLabs/gitoxide/commit/5defc4a64a9ee37910c2caa9f23253adead1ab6f))
  - Add ColorValue tests ([`5b7cc13`](https://github.com/GitoxideLabs/gitoxide/commit/5b7cc13e62aff1014369aa7a8d64dc9eaad1f0cd))
  - Add tests for ColorAttribute ([`0cc9cd6`](https://github.com/GitoxideLabs/gitoxide/commit/0cc9cd6bd1d383bbca97610f6a1a67119a90ab56))
  - Fix docs ([`b0fc08b`](https://github.com/GitoxideLabs/gitoxide/commit/b0fc08b940dbca8d6b78f29f5d4e391c8b535121))
  - Use BStr instead ([`ec2602c`](https://github.com/GitoxideLabs/gitoxide/commit/ec2602cfce2867ed341a1bff5e26ca82785a4434))
  - Add key-value delimination event ([`df0da82`](https://github.com/GitoxideLabs/gitoxide/commit/df0da822d23708cc488027c0830895f0274ad9ce))
  - Gitconfig writing to string ([`b59a51a`](https://github.com/GitoxideLabs/gitoxide/commit/b59a51af3896ba510c30db1044a11472df7d3998))
  - Document multivar behavior better ([`e43518e`](https://github.com/GitoxideLabs/gitoxide/commit/e43518ebdadd739bd4edc90cd4ef279000b4f94e))
  - Use Cow instead of strs ([`ff8ee4a`](https://github.com/GitoxideLabs/gitoxide/commit/ff8ee4a0352ad7fb8a2c93c0e09f5b3b2c15d3a9))
  - Implement get_mut for gitconfig ([`1d8e58b`](https://github.com/GitoxideLabs/gitoxide/commit/1d8e58b6008c36141ba38fd37bfbbbdb458b35ef))
  - Remove meme comment ([`897450c`](https://github.com/GitoxideLabs/gitoxide/commit/897450c2e7d89388072d806d4646e1bbac4df422))
  - Test get_raw_values ([`0ea6210`](https://github.com/GitoxideLabs/gitoxide/commit/0ea62105abd84b3b73996f8809772b6856fab6fa))
  - Finish raw value queries for gitconfig ([`4b7f218`](https://github.com/GitoxideLabs/gitoxide/commit/4b7f21875ee12a86c56c2942f2981a79993a3a2a))
  - Handle empty git-config file for parser ([`a516885`](https://github.com/GitoxideLabs/gitoxide/commit/a5168857071db604f3b2e7191ed749bcdb0354af))
  - Fully document parser ([`f66e0be`](https://github.com/GitoxideLabs/gitoxide/commit/f66e0bedff4c7ba9d455bd7e4d24d299b21fb109))
  - Completely refactor config ([`b820d6c`](https://github.com/GitoxideLabs/gitoxide/commit/b820d6c987263251575844547298e69ddb52d8c4))
  - Booleans now retain original value ([`8ea467e`](https://github.com/GitoxideLabs/gitoxide/commit/8ea467e01e7e231827041ada0c531f7a3e66715f))
  - Parser is now perfect ([`3f708ec`](https://github.com/GitoxideLabs/gitoxide/commit/3f708ecadee910aebc007fdba1aae004e3344104))
  - More work on parser ([`2691756`](https://github.com/GitoxideLabs/gitoxide/commit/26917564cf007949ee7f71ee48e10be1efb6f6a0))
  - More work ([`eb07890`](https://github.com/GitoxideLabs/gitoxide/commit/eb07890347fda7c24721ea91fca5a2eaa519d5b3))
  - Complete initial parser ([`d721625`](https://github.com/GitoxideLabs/gitoxide/commit/d72162555cc677c4ff143d01f338fc4508a7b11e))
  - Deny rust-2018-idioms ([`a4d2a4b`](https://github.com/GitoxideLabs/gitoxide/commit/a4d2a4b248f0f22ffd6c8c567d780a152831347a))
  - Add remaining docs for all types in 'git-config' crate ([`b7790b4`](https://github.com/GitoxideLabs/gitoxide/commit/b7790b4ce3884daaff198890f4a8fb36c38f2230))
  - More planning for config parser implementation ([`9676db9`](https://github.com/GitoxideLabs/gitoxide/commit/9676db9f58b5776986cfd7185a0ade93f89cb080))
  - Add missing '.' at end of doc comments ([`7136854`](https://github.com/GitoxideLabs/gitoxide/commit/71368544f97369a4d371d43513607c4805bd0fd0))
  - Signal the compiler that configuration edits must be used ([`14b17e4`](https://github.com/GitoxideLabs/gitoxide/commit/14b17e4d202fae2eeabfe46552a1c0b17e30ac9c))
  - Better docs for git-config; name method for Entry ([`5ab4bdb`](https://github.com/GitoxideLabs/gitoxide/commit/5ab4bdbc3f1760bcb667d9a1b26eb069084581eb))
  - Refactor; more comments ([`8d933cb`](https://github.com/GitoxideLabs/gitoxide/commit/8d933cbd08977ad0dc70ed18b37e7e06ab24c4fb))
  - Time-constrained write-down of some high-level concepts of git-config structures ([`157fa2a`](https://github.com/GitoxideLabs/gitoxide/commit/157fa2a31e0382ee2c8524ff7862873787f5f648))
  - Cargo clippy Rust 1.48 ([`475a68c`](https://github.com/GitoxideLabs/gitoxide/commit/475a68ce33b895de911939c51afa159df534f7b8))
  - A path towards making config Files editable ([`bc008c3`](https://github.com/GitoxideLabs/gitoxide/commit/bc008c32a16849a212eced783aa14727765004c3))
  - Additional setters for more fluid edits ([`5a54dae`](https://github.com/GitoxideLabs/gitoxide/commit/5a54dae6470c5dcf48bf96c16c5bbe2a8951be6a))
  - Sketch out editing lossless of Files ([`8f00063`](https://github.com/GitoxideLabs/gitoxide/commit/8f00063bc9b6a63ffe44e58945be55acca40a714))
  - Skip comments as well ([`32cc684`](https://github.com/GitoxideLabs/gitoxide/commit/32cc6849444c16a3d2917c6de62e47597c9979da))
  - Stop entry iteration when next section is encountered ([`83a1b83`](https://github.com/GitoxideLabs/gitoxide/commit/83a1b83a1f7a0ff22850efc7b5b460f0c1ed8230))
  - Sketch of iteration over sections and entries ([`acb8947`](https://github.com/GitoxideLabs/gitoxide/commit/acb894762b38f77d21e6d70936727cf0daeaff6f))
  - Sketch out section and entries access ([`06679d9`](https://github.com/GitoxideLabs/gitoxide/commit/06679d9b69575183231ddb22edd89ab29357632d))
  - Refactor ([`b5fa727`](https://github.com/GitoxideLabs/gitoxide/commit/b5fa727403a78e5f9238dd36d8b071eec425d731))
  - Turn off 'unused' warnings for experimental git-config crate ([`0b52eb0`](https://github.com/GitoxideLabs/gitoxide/commit/0b52eb0e75a268c5c7b6475677fd20acace3435b))
  - Revert "remove git-config from workspace while it's so fresh…" ([`99214f4`](https://github.com/GitoxideLabs/gitoxide/commit/99214f4c1097fa8da8f14f1279caf00db78fa822))
  - Remove git-config from workspace while it's so fresh… ([`84e0d19`](https://github.com/GitoxideLabs/gitoxide/commit/84e0d19ab2285916cb6a6b941ec2206aef485d56))
  - Plan how to deal with whitespace and comments to be lossless ([`eb5a534`](https://github.com/GitoxideLabs/gitoxide/commit/eb5a534340396429d7c2c95e71b0a23457d954f4))
  - Refactor ([`3846bab`](https://github.com/GitoxideLabs/gitoxide/commit/3846bab8c7ae53e5528388522bf4571260ec4ae6))
  - Very first sketch of types for read-only git config ([`e2a39c9`](https://github.com/GitoxideLabs/gitoxide/commit/e2a39c96a96b3ec9de519c685fe9caddeb89342c))
  - Stub for git-config crate ([`3539531`](https://github.com/GitoxideLabs/gitoxide/commit/3539531adb06e8f59609f0a83e8ed94d0864c0a1))

</details>

## 0.16.0 (2023-02-09)

### Documentation

- <csr-id-39ed9eda62b7718d5109135e5ad406fb1fe2978c/> fix typos

### New Features (BREAKING)

- <csr-id-2faad43d11283ff06381c51d2466307cfb8736ff/> transfer knowledge about configuration and its usage into the type system.
  That way it's possible to use configuration overrides, even though ultimately being strings,
  in a type-safe manner and leverage code-completion while at it.
  
  In that process, we also change `Repository::(committer|Author)()` to return
  `Option<Result<...>>` to be able to account for date parse errors.

## 0.15.1 (2023-01-10)

A maintenance release without user-facing changes.

## 0.15.0 (2023-01-09)

A maintenance release without user-facing changes.

## 0.14.0 (2022-12-30)

A maintenance release without user-facing changes.

## 0.13.0 (2022-12-19)

### New Features

- <csr-id-5b9bffe8a5eec738e892224a7e18f98c8430d8a4/> `SectionMut::push_with_comment(key, comment)` to add a new variable with a comment.
  This is useful for providing more information about a value at hand, especially if it was
  added programmatically and then shows up in the configuration.
- <csr-id-e4bf8f0072e60a7a2df94690c8d0b13b1f3038bb/> Add the `Source::EnvOverride` to have a place for 'terminal' overrides.
  That way environment variables represented via git-configuration
  can be integrated into git configuration, making clearer what's
  going to happen even when looking at the configuration via
  `gix config`.
  
  The implementation has to be careful though about assuring there
  is no more specific configuration key, like `http.<URL>.proxy` that
  would override the one from the environment, which always has
  the final word.
- <csr-id-5fa95460db843f7dcfe68002b303b8b7649846dd/> comfort API like `string_by_key(key)` takes a key like `"remote.origin.url"`, add `section_by_key("remote.origin")` as well.
  That way it's the most comfortable way to query values and very
  similar to how git does it, too.
  
  Additionally, sections can be obtained by section key, both mutably and immutably for completeness.

### New Features (BREAKING)

- <csr-id-2b36d99eaf3ed24ce4cb736a3dd48440dc0c73b7/> `File::new_section()` and related now returns their `id` as well.
  That way it's possible to more easily interact with it later, for instance
  when one wants to delete it.

### Bug Fixes (BREAKING)

- <csr-id-0c98ec8fc7d8cc3195472a04fde4a681f620725f/> subsections are identified as `&BStr` in entire API.
  Technically they can be any value (except for newlines and unescaped double quotes),
  and these values might be paths and everything that comes with it, like
  illformed UTF8. In order to be able to represent everything that
  git can represent, we don't enforce UTF8 anymore for subsection names.
  
  Note that section names and key names are required to be valid UTF8
  (and even alphanumeric ascii), which makes illformed UTF8 very unlikely
  there.

## 0.12.0 (2022-11-21)

### New Features

- <csr-id-7d7bd02d4e0678565f58c5da83fd1ad88c60e911/> read worktree specific configuration of main worktrees.
  Supporting this is useful when interacting with worktrees that have been
  created with sparse worktree support, which moves some configuration
  values into those for the worktree at hand.
  
  Note that linked worktrees are not supported - for that use
  `gix` instead.

### New Features (BREAKING)

- <csr-id-3d8fa8fef9800b1576beab8a5bc39b821157a5ed/> upgrade edition to 2021 in most crates.
  MSRV for this is 1.56, and we are now at 1.60 so should be compatible.
  This isn't more than a patch release as it should break nobody
  who is adhering to the MSRV, but let's be careful and mark it
  breaking.
  
  Note that `gix-features` and `gix-pack` are still on edition 2018
  as they make use of a workaround to support (safe) mutable access
  to non-overlapping entries in a slice which doesn't work anymore
  in edition 2021.

## 0.11.0 (2022-11-17)

A maintenance release without user-facing changes.

## 0.10.0 (2022-11-06)

### Bug Fixes

- <csr-id-839f776454d7a8522c0f2887c90fc41b20576bd9/> `File::boolean()` now correctly handles implicit bools across sections.
  This means it will return the last implicit value as true, instead of
  ignoring it to fall back onto an explicit boolean value that might be
  false.
- <csr-id-7d92c61abc2c54f4a64c35b37bcd1843a8d1da9c/> `file::SectionMut::push()` now properly creates empty values.
  Previously, when calling `.push("key", None)`, the resulting internal
  state would be slightly wrong causing certain invariants and expectations
  to be unfulfilled even though it might have looked OK to most users.
  
  Now it will uphold the invariant for empty values, those without an
  `=` character.

## 0.9.0 (2022-10-10)

### New Features

- <csr-id-aa5d66f60bd6c9ef404ebc120b613e0cf055b2c9/> add `parse::section::header::is_valid_subsection()` function.
  It can be useful to validate subsection names without having to
  construct an entire `Header` (which also includes a name).
- <csr-id-5df2a2a5a9addbda7dcc68b2f8f7f4a48d9720c6/> Add various methods to iterate sections along with their id, and mutate them.
  As section names are not unique, it was previously not possible to
  iterate sections and then mutate them as one wouldn't be able to refer
  to the exact section that was just traversed, after all, there can be
  many sections named `remote "origin"`.
  
  With the new methods it's possible to uniquely refer to each section
  for mutation and removal.

### Bug Fixes

- <csr-id-9c1e639979a9615fd8334ce0e3a809df137776f6/> greatly improve whitespace handling when removing values.
  Previously, newlines would remain past a value, and whitespace could
  remain before one.
  
  Now both are removed to simulate removing an actual line.
- <csr-id-e533993e8f861ba7a6600aab114ddfecc8a85ee2/> `File::remove_section()` was fixed to allow re-adding a similarly named section.
  We also add `File::remove_section_by_id()` to make it possible to remove
  specific sections.

## 0.8.0 (2022-09-20)

### Changed

- <csr-id-5ad296577d837b0699b4718fa2be3d0978c4e342/> `gix-config` now uses `gix-config-value`.

### Changed (BREAKING)

- <csr-id-27fb1ce27d2985eb1ee8bee5fffaf759902571fb/> Add `Kind::GitInstallation` for a way to obtain special git-installation configuration paths.
  Note that these are lazily cached as they call the `git` binary.
- <csr-id-99905bacace8aed42b16d43f0f04cae996cb971c/> upgrade `bstr` to `1.0.1`

## 0.7.1 (2022-08-28)

Maintenance release without user-facing changes.

## 0.7.0 (2022-08-24)

<csr-id-f7f136dbe4f86e7dee1d54835c420ec07c96cd78/>
<csr-id-69ec5940d3f37eb4dace8f1ed7616b5988984d15/>

### Chore

- <csr-id-f7f136dbe4f86e7dee1d54835c420ec07c96cd78/> uniformize deny attributes

### New Features

- <csr-id-9937d0e00df3a523484c7ae2850be2712a1a4c9a/> `File::set_raw_value_filter()` to set values only in sections passing a filter.
- <csr-id-17455c9d93ad38bfee2560f5a4e60324dee3b4e5/> `File::section_mut_or_create_new_filter()` to allow choosing which sections to add values to.
- <csr-id-5902f54b93101a6290fcf89f9f13fdbea3678e00/> `File::section_mut_or_create_new(…)` to obtain an existing or new section for mutation.
- <csr-id-b1c40b0364ef092cd52d03b34f491b254816b18d/> use docsrs feature in code to show what is feature-gated automatically on docs.rs
- <csr-id-517677147f1c17304c62cf97a1dd09f232ebf5db/> pass --cfg docsrs when compiling for https://docs.rs

### Bug Fixes

- <csr-id-08c50a47fa901457194539c7db74ad47ab2f8b60/> Properly handle boolean values such that `a` is true but `a=` is false.
  This is even consistent when no booleans are used, such that `a` has no
  value as if it is not present, it's only available for booleans which
  must be specified.
- <csr-id-7c585162454c476fe93f032c8a2329cffd7c054f/> Keep track of a severe limitation and prepare tests for fixing it.
  This also changes behaviour, but merely removes a hack in `Boolean`
  which considered empty strings true, even though they are supposed to be
  false.

### Changed (BREAKING)

- <csr-id-2b2357e9cc54539e0dbe7c0e22802f2b884160d8/> Add `File::set_raw_value()` to unconditionally set single values, and make the value itself easier to provide.

### New Features (BREAKING)

- <csr-id-b6cd6ace412b0c0df4bacbe7ed7ef6608f27909c/> `file::SectionMut::push()` now supports values without key-value separator.
  These make a difference as those without `=` are considered boolean
  true.
  Currently pushing onto a section is the only way to write them.

### Other (BREAKING)

- <csr-id-69ec5940d3f37eb4dace8f1ed7616b5988984d15/> `File::set_raw_[multi_]value()` to `::set_existing_raw_[multi_]value`.
  This makes clear that the method will fail if the value doesn't yet
  exist.

## 0.6.1 (2022-08-17)

A maintenance release without user facing changes.

## 0.6.0 (2022-07-22)

<csr-id-32d5b3c695d868ba93755123a25b276bfbe55e0a/>
<csr-id-9cd99337333f5ef4b30e0ec9461fc087699576e6/>
<csr-id-0076dcf9b37f1d633bdad5573b40d34a9fbaba90/>
<csr-id-a8604a237782f8d60a185d4730db57bad81424a6/>

### New Features

- <csr-id-1bc96bf378d198b012efce9ec9e5b244a91f62bc/> following includes is now non-fatal by default
  Otherwise it would be relatively easy to fail gitoxide startup,
  and we want to be closer to the behaviour in git which ignores
  most of the errors.
- <csr-id-f9ce1b5411f1ac788f71060ecf785dda9dfd87bf/> `File::from_git_dir()` as comfortable way to instantiate most complete git configuration.
- <csr-id-14a68a6a78a09f8ae56e30e3b7501de66ef31fdc/> `File` now compares actual content, ignoring whitespace and comments.
- <csr-id-7dadfd82494d47e36d3f570988eaf3c6b628977f/> `File::new_environment_overrides()` to easily instantiate overrides from the environment.
- <csr-id-146eeb064822839bc46fd37a247a1b9a84f64e40/> `File::new_globals()` can instantiate non-local configuration with zero-configuration.
- <csr-id-e701e053fd05850973930be0cefe73e8f3604d40/> `Source::storage_location()` to know where files should be located.
- <csr-id-fff088485dd5067976cc93d525903b39aafea76a/> `file::ValueMut::(section|into_section_mut)()` to go from value to the owning section.
  This can be useful if the value was obtained using `raw_value_mut()`.
- <csr-id-f5f2d9b3fef98d9100d713f9291510fa4aa27867/> `Source::is_in_repository()` to find out if a source is in the repository.
- <csr-id-91e718f0e116052b64ca436d7c74cea79529e696/> `parse::key` to parse a `remote.origin.url`-like key to identify a value
- <csr-id-26147a7a61a695eda680808ee4aab44a890b2964/> Add `File::detect_newline_style()`, which does at it says.
- <csr-id-0ad1c9a5280cc172432b5258e0f79898721bac68/> `File::frontmatter()` and `File::sections_and_postmatter()`.
- <csr-id-fc7e311b423c5fffb8240d9d0f917ae7139a6133/> `parse::Event::to_bstr_lossy()` to get a glimpse at event content.
- <csr-id-09966a8ea4eaa3e0805e04188de86dd1bac9f388/> `File::append()` can append one file to another rather losslessly.
  The loss happens as we, maybe for the wrong reasons, automatically
  insert newlines where needed which can only be done while we still know
  the file boundaries.
- <csr-id-56ae5744e8957e617f3a0ebc4d725846b18d93f8/> `file::Section::meta()` to access a section's metadata.
- <csr-id-6f97bf0c3e7164855cf5aa53462dbc39c430e03f/> `File::sections()` to obtain an iterator over all sections, in order.
- <csr-id-5418bc70e67476f8778656f2d577f1f9aa65ffbe/> place spaces around `key = value` pairs, or whatever is used in the source configuration.
- <csr-id-8118644625dc25b616e5f33c85f5100d600766e4/> proper escaping of value bytes to allow round-tripping after mutation
- <csr-id-9f59356b4f6a1f5f7f35a62c9fbe4859bf8e8e5f/> whitespace in newly pushed keys is derived from first section value.
  That way, newly added key-value pairs look like they should assuming
  all keys have the same indentation as the first key in the section.
  
  If there is no key, then the default whitespace will be double-tabs
  like what's common in git.
- <csr-id-db1f34dfb855058ac08e97d4715876b5db712f61/> `File::from_str()` implementation, to support `let config: File = "[core]".parse()?`
- <csr-id-9157717c2fb143b5decbdf60d18cc2bd99dde775/> whitespace in mutable sections can be finely controlled, and is derived from existing sections
- <csr-id-ae3895c7882e0a543a44693faee5f760b49b54d7/> `parse::Header::new(…)` with sub-section name validation
- <csr-id-d087f12eec73626eb327eaacef8ebb3836b02381/> Add `parse::(Event|section::Header|Comment)::write_to(…)`.
  Now it's possible to serialize these types in a streaming fashion and
  without arbitrarily enforcing UTF-8 on it
- <csr-id-5a8f242ee98793e2467e7bc9806f8780b9d320ce/> `serde1` feature to add limited serde support

### Bug Fixes

- <csr-id-6c1588fd1a2fa80fd866787cbf4bcc6e5b51abe6/> maintain insertion order of includes on per-section basis at least.
  Note that git inserts values right after the include directive,
  'splitting' the section, but we don't do that and insert new values
  after the section. Probably no issue in practice while keeping
  our implementation simple.
- <csr-id-f7bd2caceb87a179288030e0771da2e4ed6bd1e4/> maintain newline format depending on what's present or use platform default.
  Previously implicit newlines when adding new sections or keys to
  sections was always `\n` which isn't correct on windows.
  
  Now the newline style is detected and used according to what's present,
  or in the lack of content, defaults to what's correct for the platform.
- <csr-id-0d07ef1aa4a9e238c20249d4ae2ed19e6740308a/> validate incoming configuration keys when interpreting environment variables.
- <csr-id-6b901843cb18b3d31f8b0b84bb9ebbae279aff19/> `Boolean` can use numbers to indicate true or false, drops support for `one` and `zero`.
- <csr-id-94dde44e8dd1a0b8d4e11f2627a3f6b345a15989/> `file::MutableSection::remove()` now actually removes keys _and_ values.
- <csr-id-048b92531eb877a5a128e702504891bf1e31becf/> `file::MutableMultiValue` escapes input values and maintains key separator specific whitespace.
- <csr-id-f911707b455ba6f3800b85f667f91e4d56027b91/> value normalization (via `value::normalize()` handles escape sequences.
  The latter ones are `\n`, `\t` and `\b` which are the only supported
  ones in values of gix-config files.
- <csr-id-44dfec07480cc2ac6fd01674b748cc03af51fed1/> stable sort order for `File::sections_by_name_with_header()`
- <csr-id-1ea919d5ff81ab7b01b8201386ef63c7e081b537/> count newlines (for error display) in multi-line values as well
- <csr-id-1e71e71c984289f0d7e0a39379ee6728918b7dc5/> auto-normalize string values to support quote removal in case of strings.
  Related to https://github.com/starship/starship/pull/3883 .

### Other

- <csr-id-32d5b3c695d868ba93755123a25b276bfbe55e0a/> :Events::from_bytes()` with `filter` support.

### Changed (BREAKING)

- <csr-id-17c83d55f8942788aac5eb1bea22a48daa045bf4/> add `File::resolve_includes()` and move its error type to `file::includes`.
- <csr-id-5221676e28f2b6cc1a7ef1bdd5654b880965f38c/> add `File::from_bytes_owned()` and remove `File::from_path_with_buf()`
- <csr-id-98d45c2f59863fdee033b38e757cec09593f6892/> remove `File::from_env_paths()`.
  It's replaced by its more comfortable `new_globals()`.
- <csr-id-230a523593afcfb8720db965ff56265aaceea772/> untangle `file::init::…` `Option` and `Error` types.
  This moves types to where they belong which is more specific instead
  of having a catch-all `Error` and `Options` type.
- <csr-id-3f3ff11a6ebe9775ee5ae7fc0ec18a94b5b46d61/> rename `parse::Comment::(comment_tag|comment)` to `::tag|text` and `parse::Section::section_header` to `::header`.
- <csr-id-6f4eea936d64fb9827277c160f989168e7b1dba2/> Associate `file::Metadata` with each `File`.
  This is the first step towards knowing more about the source of each
  value to filter them based on some properties.
  
  This breaks various methods handling the instantiation of configuration
  files as `file::Metadata` typically has to be provided by the caller
  now or be associated with each path to read configuration from.
- <csr-id-b672ed7667a334be3d45c59f4727f12797b340da/> rename `file::SectionBody` to `file::section::Body`.
- <csr-id-3bea26d7d2a9b5751c6c15e1fa9a924b67e0159e/> Remove `File::sections_by_name_with_header()` as `::sections_by_name()` now returns entire sections.
- <csr-id-41b3e622ee71943c285eadc518150fc7b6c92361/> create `resolve_includes` options to make space for more options when loading paths.
- <csr-id-cabc8ef0e31c954642525e7693009a7fe4b4c465/> rename `path::Options` into `path::Context`.
  It's not an option if it's required context to perform a certain
  operation.
- <csr-id-3de0cfd81523e4ba7cc362d8625f85ebf8fd9172/> All accessors in `File` are now using `impl AsRef<str>` where possible for added comfort.
- <csr-id-3d25fe6c7a52529488fab19c927d64a1bc75838f/> Much more comfortable API `file::*Mut` types thanks to `impl Into/AsRef`.
- <csr-id-393b392d515661e5c3e60629319fdab771c3d3f0/> Rename `Mutable*` into `$1Mut` for consistency.
- <csr-id-0a7391a6575f4035c51a46d34fa20c69e9d078e9/> conform APIs of `file::MutableValue` and `file::MutableMultiValue`.
  There are more renames and removals than worth mentioning here given the
  current adoption of the crate.
- <csr-id-83a0922f06081312b79908835dac2b7f4e849bb3/> rename `file::MutableSection::set_leading_space()` to `set_leading_whitespace()`.
  The corresponding getter was renamed as well to `leading_whitespace()`.
- <csr-id-219cf7ae0b35b3ac92f97974be52cd022698e01f/> Enforce `parse::section::Header::new()` by making its fields private.
- <csr-id-4f6cd8cf65c2d8698bffe327a19031c342b229a6/> Add `File::write_to()` and `File::to_bstring()`; remove some `TryFrom` impls.
  Now `File` can be serialized in a streaming fashion and without the
  possibility for UTF8 conversion issues.
  
  Note that `Display` is still implemented with the usual caveats.
- <csr-id-0e392f81e99c8c0ff29f41b9b86afd57cd99c245/> remove `Integer::to_bstring()` as well as some `TryFrom` impls.
  Note that it can still display itself like before via
  `std::fmt::Display`.
- <csr-id-b22732a2ab17213c4a1020859ec41f25ccabfbfc/> remove `Boolean::to_bstring()` along with a few `From` impls.
  These were superfluous and aren't useful in practice.
  Note that serialization is still implemented via `Display`.
- <csr-id-65c520c4de8187884f87059adf5cef9cbdcd90a2/> allocation free `File::sections_by_name()` and `File::sections_by_name_with_header()`.
- <csr-id-ac57c4479e7b6867e8b8e71f7cf76de759dc64a2/> `Path::interpolate()` now takes `path::interpolate::Options` instead of three parameters.
- <csr-id-0915051798dd782b40617a1aa16abd71f6db1175/> remove `String` type in favor of referring to the `File::string()` method.
  The wrapper had no effect whatsoever except for adding complexity.
- <csr-id-9cadc6f0cbaad0ac23f5469db2f040aecfbfb82c/> Simplify `Boolean` to be a wrapper around `bool`.
  Previously it tried hard not to degenerate information, making it a
  complicated type.
  
  However, in practice nobody cares about the exact makeup of the boolean,
  and there is no need to serialize a boolean faithfully either.
  
  Instead, those who want to set a value just set any value as a string,
  no need for type safety there, and we take care of escaping values
  properly on write.
- <csr-id-703922dd4e1e5b27835298217ff4eb8ef1dc57ce/> Use bitflags for `color::Attribute` instead of `Vec` of enums.
  This is less wasteful and sufficient for git, so it should be sufficient
  for us, especially since attributes are indeed a set and declaring
  one twice has no effect.
- <csr-id-3fc4ac04f46f869c6e3a94ce4bb8a5737aa0c524/> simplify `Color` API.
  For now we only parse and serialize for display, but more uses are
  enabled when needed and trivially.
- <csr-id-14149eea54e2e8a25ac0ccdb2f6efe624f6eaa22/> remove `parse::Events::from_path` and `File::at`
  The latter has been replaced with `File::from_path_with_buf(…)` and
  is a low-level way to load just a single config file, purposefully
  uncomfortable as it will not resolve includes.
  
  The initialization API will need some time to stabilize.
- <csr-id-73adceeae12270c0d470d4b7271c1fd6089d5c2d/> Slim down API surface of `parse::Events`.
  It's more of a 'dumb' structure now than before, merely present
  to facilitate typical parsing than something special on its own.
- <csr-id-2e47167e4a963743494b2df6b0c15800cb876dd0/> remove `File::new()` method in favor of `File::default()`.
- <csr-id-ea6765093b5475912ba1aa81d4440cbf5dd49fb6/> rename `parse::event::List` to `parse::Events`
- <csr-id-89f5fca843d999c5bea35fb3fe2a03dc3588f74e/> rename `parse::State` to `parse::event::List`
- <csr-id-3cdb0890b71e62cfa92b1ed1760c88cb547ec729/> move `value::*` into the crate root, except for `Error` and `normalize_*()`.
- <csr-id-748d921efd7469d5c19e40ddcb9099e2462e3bbc/> rename `value::parse::Error` to `value::Error`.
- <csr-id-7e8a22590297f2f4aab76b53be512353637fb651/> rename `value::TrueVariant` to `value::boolean::True`
- <csr-id-8bcaec0599cf085a73b344f4f53fc023f6e31430/> rename `IntegerSuffix` to `integer::Suffix`
- <csr-id-d085037ad9c067af7ce3ba3ab6e5d5ddb45b4057/> rename `value::Color(Attribute|Value)` to `value::color::Attribute` and `value::color::Name`.
- <csr-id-a0f6252343a62b0b55eef02888ac00c09100687a/> Turn `parse::ParseOrIoError` into `parse::state::from_path::Error`
- <csr-id-b6b31e9c8dd8b3dc4860431069bb1cf5eacd1702/> rename `parse::ParsedComment` into `parse::Comment`
- <csr-id-239cbfb450a8cddfc5bec1de21f3dc54fab914ce/> rename `parse::Section*` related types.
  These are now located in `section::*`.
- <csr-id-60af4c9ecb1b99f21df0e8facc33e5f6fc70c424/> rename `parse::Parser` to `parse::State`.
  Furthermore, make `State` the entry point for all parsing, removing
  all free-standing functions that returned a `State`.
- <csr-id-3724850e0411f1f76e52c6c767fd8cebe8aea0f6/> rename `parser` module to `parse`
- <csr-id-58b22152a0295998935abb43563e9096589ef53e/> rename `normalize_cow()` to `normalize()` and move all `normalize*` functions from `values` to the `value` module
- <csr-id-767bedccdae1f3e6faf853d59ecf884a06cc3827/> move `Path` from `values` to `value` module
- <csr-id-6033f3f93d2356399a661567353a83a044662699/> Move `Boolean` and `String` from `values` into `value` module
- <csr-id-d4444e18042891b0fe5b9c6e6813fed26df6c560/> move `values::Integer` into `value` module
- <csr-id-38f31174e8c117af675cdfbc21926133b821ec38/> move `Color` to own `value` module
- <csr-id-aa630ad6ec2c6306d3307d5c77e272cb24b00ddd/> remove `values::Bytes` - use `values::String` instead.
  Note that these values are always normalized and it's only possible
  to get a raw values using the `raw_value()` API.

### New Features (BREAKING)

- <csr-id-d003c0f139d61e3bd998a0283a9c7af25a60db02/> Support for `lossy` load mode.
  There is a lot of breaking changes as `file::from_paths::Options` now
  became `file::init::Options`, and the same goes for the error type.
- <csr-id-1ea26d80f392114349d25ebf88a7b260ee822aa1/> add `_filter()` versions to most access methods.
  That way it's possible to filter values by their origin.
  
  Note that the `remove_section()` methods now return the entire
  removed section, not just the body, which yields more information
  than before including section metadata.
- <csr-id-cfd974f46d2cbb99e7784a05f5e358fed0d4bcab/> section names are now validated.
- <csr-id-6ba2f8060768978ad7204e162fb2253ca8843879/> filtering support for `parse::Events`.
  That way it's possible to construct Files which are not destined to be
  written back as they only keep events necessary for value access,
  greatly reducing allocations.
- <csr-id-311d4b447daf8d4364670382a20901468748d34d/> change mostly internal uses of [u8] to BString/BStr
- <csr-id-edd226719cd04a480274cb7d983b6d5d8bfdbb13/> Path-interpolation makes `home-dir` configurable.
  That way the caller has full control over how the environment is used,
  which also allows more fine-grained control over which config files
  can be included.

### Bug Fixes (BREAKING)

- <csr-id-a93a156655d640ae63ff7c35b0a1f5d67a5ca20f/> Simplify specifying keys when mutating config values.
- <csr-id-895ce40aabbe6d6af5b681a0d0942303fd6549a2/> `File::rename_section()` with validation of input arguments.
- <csr-id-4a01d983f54a7713dea523f6032cbf5bb2b9dde8/> improve normalization; assure no extra copies are made on query.
  We now return our own content, rather than the originals with their
  lifetimes, meaning we bind lifetimes of returned values to our own
  `File` instance. This allows them to be referenced more often, and
  smarter normalization assures we don't copy in the simple cases
  either.
  
  More tests were added as well.
  This is breaking as lifetime changes can cause disruptions, and
  `values?_as()` was removed as well as it's somewhat duplicate
  to higher-level APIs and it wasn't tested at all.
- <csr-id-c9933c0b0f51d21dc8244b2acc33d7dc8a33f6ce/> Remove `gix-config` test utilities from `gix-path`.

### Other (BREAKING)

- <csr-id-9cd99337333f5ef4b30e0ec9461fc087699576e6/> `File::raw_multi_value()` to `File::raw_values()`
- <csr-id-0076dcf9b37f1d633bdad5573b40d34a9fbaba90/> `File::raw_multi_value_mut()` to `File::raw_values_mut()`
- <csr-id-a8604a237782f8d60a185d4730db57bad81424a6/> `File::multi_value()` to `File::values()`.
  The latter is better in line with `string()/strings()`

## 0.5.0 (2022-06-13)

### New Features (BREAKING)

- <csr-id-266d4379e9132fd7dd21e6c8fccb36e125069d6e/> Make `realpath()` easier to use by introducing `realpath_opt()`.
  That way there is consistency about how many symlinks to follow.

## 0.4.0 (2022-05-21)

### Changed (BREAKING)

- <csr-id-553f87225363903e6acdb3e7eaa8cc66a91110f1/> `File::len()` -> `File::num_values()`
  The same is true for `Section::len()` which now is
  `Section::num_values()`.

## 0.3.0 (2022-05-18)

### Bug Fixes

- <csr-id-36e2fc0aff4e6aaa35335da90108918882d4cd16/> Use `std::env::var_os()` to avoid potential decode errors

### Changed

- <csr-id-b04a3465ed20d8f3088e5d3faf11e98e5595f219/> `GitConfig::from_paths(<paths>, …)` accepts more inputs
  `<paths>` is more flexible and is easier to use.

### New Features

- <csr-id-7c75eac149c6ecb99c3dd7355d76d8d3e8b59cd0/> `GitConfig::path()` for direct access to paths.
  Very similar to `string()`, but as path, whose query can never fail.
- <csr-id-031bd2f401199a05d6465c0260ceed3cc849c7ac/> add support for android
  Do not interpolate `~user/` on Android (Termux).
  There is no meaning of it. It is single user system.
- <csr-id-dc3dc3b41b5de3ec17429769747bf99bb2bdd03d/> support for `try_value()`, `boolean()` and `string()` access`.
  Support for a convenient way of knowing if a value does or doesn't exist
  via `try_value()`, which can only fail if the conversion fails.
  
  Lastly, `string()` is a special case which doesn't fail as there is
  no conversion, and `boolean()` allows to obtain a plain boolean value
  if it was a valid boolean representation.
- <csr-id-13554f8d21beb241e0fbdeb56b8414957cbee28a/> new hierarchical errors for value lookup
- <csr-id-4726bb524c1b0935d35770c907d40a0a16dbb8b5/> `GitConfig::integers()`
  Get multiple fully validated integer values, with their suffix
  interpreted and checked for overflow.
- <csr-id-ae22a4de486676f11469cec84be403903758b48b/> add `GitConfig::integer()`
  A way to quickly obtain a valid integer with suffixes resolved
  and overflow checked.
- <csr-id-bfc263797226d027e04daaf6426e57183773d7c3/> `GitConfig::strings()` for multi-value strings.

### Changed (BREAKING)

- <csr-id-38dfdcf80f9b7368ccaa10f4b78b2129849848d0/> remove `values::*Error` in favor of `value::parse::Error`.
  This makes it easier to work with errors in practice, we are either
  interested in the value that failed to parse to try something else
  or want a nice user message.
  
  Having one decode error type facilitates that.
- <csr-id-a98a7a7af69482e9ef63f106184049049939459d/> switch from quickerror to thiserror.
  This allows for generic types for sources of errors and allows to
  workaround a limitation with associated type constraints in the MSRV
  of 1.54.
  
  Using thiserror makes this work and brings the crate more closely
  to the rest of the gitoxide crates (which now prefer thiserror over
  quickerror).
- <csr-id-a86b2541561674df5dbef4120d3e03483cb80117/> remove all `get_` prefixes from methods
  That way the API is more idiomatic and fits better into the
  existing `gitoxide` crates.
- <csr-id-f9aaac11f0734afbd791132369eb5601bfc7efe9/> use `lookup::Error` and `lookup::existing::Error`
  Use the newly introduced structured error to replace the 'catch-all'
  `GitConfigError` while getting closer to naming conventions in other
  `gitoxide` crates.
- <csr-id-c7fcb5e1db225aefc3eeab4f29f3fb85c670894a/> `GitConfig::from_paths(…, <option>)` is now owned.
  The type is `Copy`, so no need to pass it by reference.

## 0.2.1 (2022-04-05)

### Features

- New `values::String` data type which makes it easier to obtain string values to work with as
  binary string.

## 0.2.0 (2022-04-02)

<csr-id-55c00d880535a1f8c37cb7d4405d39ff5a7654a0/>

### New Features

- <csr-id-e4d6685064ad2b433f8acd3a74b320bf0169a994/> Add `gix_config::values::Path` for a typesafe git path
  Add a `Path` type to the `gix_config::values` which
  can be interpolated according to gits own path interpolation
  rules.
- <csr-id-61af06b905926849abce19677ff4b9ac05d625a3/> compatibility with Rust <1.53
- Respect `include.path` when reading configuration files
- Support for path interpolation

### Refactor

- <csr-id-55c00d880535a1f8c37cb7d4405d39ff5a7654a0/> remove `gix_config::values::Value`; use `Bytes` in its place.

## 0.1.11 (2022-01-31)

### New Features

- <csr-id-e822f566dcff3f6c784c206dff2fbc5f82d543be/> subsection iteration.
  
  introduce method `sections_by_name_with_header` to allow iterating over tuples of
  section header and section body.

### Bug Fixes

- <csr-id-469406dc0d9fece4a06230ef0d8018846202f0ad/> fix usage example in README.md

## 0.1.10 (2022-01-23)

### New Features

- <csr-id-61af06b905926849abce19677ff4b9ac05d625a3/> compatibility with Rust <1.53

## 0.1.9 (2021-11-29)

A maintenance release.

## 0.1.8 (2021-11-16)

A maintenance release triggered by changes to gix-pack and changelog rewrites.

## v0.1.7 (2021-10-15)

This is a maintenance release without functional changes.

## v0.1.6 (2021-09-07)

## v0.1.5 (2021-08-29)

- maintenance release

## v0.1.4 (2021-08-17)

## v0.1.3 (2021-08-15)

## v0.1.2 (2021-08-06)

### Added

- Added the following methods to `GitConfig`:
    - `is_empty`
    - `len`
    - `from_env`
    - `open`
    - `len`
    - `from_env`
    - `open`
    - `len`
    - `from_env`
    - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
  - `len`
  - `from_env`
  - `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`
- `len`
- `from_env`
- `open`

### Changed

- `parse_from_path` now accepts a `AsRef<Path>` instead of a `&Path`.
- `parse_from_path` now returns an `ParserOrIoError<'static>` instead, from
  `ParserFromIoError`

<csr-unknown>
<csr-unknown>
<csr-unknown>
<csr-unknown>
<csr-unknown>
<csr-unknown>
<csr-unknown>
<csr-unknown>
<csr-unknown>
lenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopen<csr-unknown>
lenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopen<csr-unknown>
lenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopen<csr-unknown>
lenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopen<csr-unknown>
lenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopen<csr-unknown>
lenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopen<csr-unknown>
lenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopen<csr-unknown>
lenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopen<csr-unknown>
lenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopen<csr-unknown>
lenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopen<csr-unknown>
lenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopen<csr-unknown>
lenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopen<csr-unknown>
lenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopen<csr-unknown>
lenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopen<csr-unknown>
lenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopen<csr-unknown>
lenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopen<csr-unknown>
lenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopen<csr-unknown>
lenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopenlenfrom_envopen<csr-unknown/>
<csr-unknown/>
<csr-unknown/>
<csr-unknown/>
<csr-unknown/>
<csr-unknown/>
<csr-unknown/>
<csr-unknown/>
<csr-unknown/>
<csr-unknown/>
<csr-unknown/>
<csr-unknown/>
<csr-unknown/>
<csr-unknown/>
<csr-unknown/>
<csr-unknown/>
<csr-unknown/>
<csr-unknown/>
<csr-unknown/>
<csr-unknown/>
<csr-unknown/>
<csr-unknown/>
<csr-unknown/>
<csr-unknown/>
<csr-unknown/>
<csr-unknown/>

## v0.1.1 (2021-05-09)

## v0.1.0 (2021-03-12)

<csr-id-949622e461eb2116393ec6f4633ec0cb2e1695b5/>
<csr-id-bcacfc9bcf19a0339541b24e84de68d95291c62b/>
<csr-id-41f118d2aa560188fd3399d2390aa43794b0af75/>

### Other

- <csr-id-949622e461eb2116393ec6f4633ec0cb2e1695b5/> Include benches in crate to allow publishing to work
- <csr-id-bcacfc9bcf19a0339541b24e84de68d95291c62b/> remove clippy-cargo lint until there are no warnings
  Please feel free to re-add once all other git-* crates have been
  adjusted. It's interesting to see how a crate lint spills into the
  workspace.
  
  Personally I am surprised that the keywords value is supposed
  to repeat the crate name as it seems redundant.
- <csr-id-41f118d2aa560188fd3399d2390aa43794b0af75/> remove redundant lines from git-ignore file

## v0.0.0 (2020-10-05)
