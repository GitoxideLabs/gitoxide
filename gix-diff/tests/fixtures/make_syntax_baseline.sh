#!/usr/bin/env bash
# Dollar signs in Bash, Perl and PHP samples are literal source text.
# shellcheck disable=SC2016
set -eu -o pipefail

# Keep the inputs here so editing a sample invalidates the fixture cache.
# The caller includes Git's major.minor version in the cache key as well.
git init -q
git config core.autocrlf false
mkdir before after porcelain

# A heading, a lookalike to skip, then the old and new text. Blank lines keep
# both candidates outside -U1 context and successive edits in separate hunks.
# Change only parts of tokens, leaving punctuation and nearby words in place:
# Git's highlights then reveal which bytes the word regex grouped together.
sample () {
    printf '%s\n' "$2" "$3" '' "$4" '' >>"before/$1"
    printf '%s\n' "$2" "$3" '' "$5" '' >>"after/$1"
}

sample ada '  FuNcTiOn Area return Float is' '  package Keys IS NEW Map (Id);' \
    'N := -16#FF# ** 2;' 'N := -16#FE# * 2;'
sample bash '  run () echo ready' '  function_call arg' \
    'pack --dry-run && echo ${dir:-tmp}' 'pack --dry-list && echo ${dir:=tmp}'
sample bibtex '  @article{sky:2025, title = {Sky},' '  author = {John Doe},' \
    'year={2025}, note="a-b"' 'year={2026}, note="a-c"'
sample cpp '::net::Socket open() {' 'retry: // jump target' \
    'p->*slot <=> 0xffUL;' 'p->slot <= 0xfeUL;'
sample csharp '  public T Read<T>()' '  return Decode(data)' \
    'bits >>= 0b10; x = a::b;' 'bits >= 0b11; x = a.b;'
sample css '.Card:hover {' 'color: red;' \
    'margin-top:-2px; color:#abc;' 'margin-left:-3px; color:#abd;'
sample dts '  &uart2 {' '  status = "okay";' \
    'vendor,pin-map = <3 << 2>;' 'vendor,pin-mode = <3 >> 2>;'
sample elixir '  defmacro wrap(x) do' '  default = nil' \
    '@flags |> ready?(:ok)' '@flags |> ready!(:error)'
sample fortran '  Pure Function Area(r)' '  module procedure combine' \
    'ok = a .AnD. b .eq. 1.0_dp' 'ok = a .Or. b .eq. 1.5_dp'
sample fountain 'eXt. PIER - DAWN' '..not a scene' \
    'A BLUE-GREEN CAR.' 'A BLUE-GREY CAR!'
sample golang '  type Reader interface { // methods' '  type Count int' \
    'mask &^= 1; send(xs...)' 'mask &= 1; send(ys...)'
sample html '  <H3 id="net">Ports</H3>' '  <h7>Not a heading</h7>' \
    '<a href="a/b">text</a>' '<a href="a/c">link</a>'
sample ini '  [remote "origin"] ; mirror' '  [unfinished' \
    'path=a/b ; old value' 'path=a/c ; new value'
sample java '  public int read(byte[] data) {' '  return parse(data)' \
    'bits >>>= 2; mask = 0xffL;' 'bits >>= 2; mask = 0xfeL;'
sample kotlin '  suspend fun drain() {' '  val funName = null' \
    'x?.id ?: 0xF_Fu' 'x.id ?: 0xF_Eu'
sample markdown '   ## Release notes   ' '    ## Code block' \
    '**sum**=a+b <tag>' '**total**=a-b <tag>'
sample matlab '  function y = scale(x)' '  functional = true;' \
    'y = x.^2 ~= z;' 'y = x^2 == z;'
sample matlab '%% Calibration' '% comment' \
    'a = x.*y;' 'a = x./y;'
sample objc '  - (void)reset:(id)sender {' '  return read(fd)' \
    'node->next != nil;' 'node.next == nil;'
sample pascal '  TPoint = record' '  X: Integer;' \
    'ok := a <> b;' 'ok := a <= b;'
sample perl 'sub ship (@) {' 'sub wait_for_it; # forward declaration' \
    'my @ids = (7..12); $x //= 1;' 'my @ids = (7...12); $x ||= 1;'
sample perl 'BEGIN {' '  use strict;' \
    'if (-r $file) {' 'if (-w $file) {'
sample php '  final class Cart {' '  const TAX = 1;' \
    'Cart::ID === $item->id;' 'Cart::ID == $item->key;'
sample python '  async def fetch(x):' '  @decorator' \
    'x **= 2 // 3' 'x *= 2 / 3'
sample r '  plot.xy <- function(x)' '  other <- identity' \
    'a.b <- f(x) + 2' 'a.c <- f(y) + 2'
sample ruby '  def empty?' '  defined?(@item)' \
    '@@key =~ /x/' '@@keys !~ /x/'
sample rust '  pub(crate) async fn read() {' '  fn declared();' \
    'let r = lo..=m::MAX + 1_000usize;' 'let r = lo..m::MAX + 1_001usize;'
sample rust '  impl<T> From<T> for Wrapper<T> {' '  type Item = T;' \
    'A => x <<= 2,' 'A => x <= 2,'
sample scheme '    (define-syntax bind' '    (display x)' \
    '(|two words| (f x))' '(|two names| (g x))'
sample swift '  @MainActor public func show() {' '  let functionName = ""' \
    'i..<end ?? 0b101' 'i...end ?? 0b100'
sample tex '\subsection*{Proof}' '\label{sec:proof}' \
    '\emph{café}\%' '\textbf{café}\&'

# Stage all old files at once. Porcelain includes the same hunk headers as
# ordinary patches, as well as one prefixed line per run of changed words.
for path in before/*; do
    printf 'work/%s diff=%s\n' "${path##*/}" "${path##*/}" >>.gitattributes
done
cp -R before work
git add work
cp after/* work/
for path in work/*; do
    git diff -U1 --word-diff=porcelain -- "$path" >"porcelain/${path##*/}"
done
