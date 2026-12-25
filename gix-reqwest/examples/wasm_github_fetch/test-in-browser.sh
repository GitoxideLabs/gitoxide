#!/usr/bin/env bash
#
# Test that this example really works when its page is opened in a browser.
#
# This is checked in headless Chrome for each way of running the example:
#
# - `npm run serve`, as the readme recommends.
# - `npm run build`, with nothing but the resulting `dist` directory served.
#
# In both cases, opening `/` must load the page, its JavaScript, and its
# WebAssembly, which must use `gix-reqwest` to fetch a commit from the GitHub
# API and hand it back to be logged to the browser console. The test passes
# only when that commit's details appear there. How the page is generated
# doesn't matter.
#
# The GitHub API is replaced by a local stub, because its rate limits would
# make this unreliable. So this can't tell if the real API changes.
#
# This runs code from the example's npm packages with your full access, as
# running the example itself does. So `just qa` leaves it out, and only the
# `gix-reqwest` workflow runs it automatically.
#
# This needs `curl`, `openssl`, Node.js, Chrome, `wasm-pack`, and Rust with the
# `wasm32-unknown-unknown` target. Without `wasm-pack`, the example's webpack
# plugin would install the latest version from npm. To use locked dependencies,
# first copy the workspace's `Cargo.lock` here and run `npm ci --ignore-scripts`.
#
# Set `CHROME` to the browser's path if it is not available as `google-chrome`.
# Ports 8080, 8081 and 8443 must be free.

set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")"

chrome=${CHROME:-google-chrome}
command -v -- "$chrome" >/dev/null || {
    echo "error: '$chrome' not found; set CHROME to the path of Chrome" >&2
    exit 1
}
# Another server on one of these could be tested by mistake, such as a dev
# server for this example that was left running.
for port in 8080 8081 8443; do
    if (: <>"/dev/tcp/localhost/$port") 2>/dev/null; then
        echo "error: port $port is already in use" >&2
        exit 1
    fi
done
tmp=$(mktemp -d)

# Give each background job its own process group, so `cleanup` can stop all it
# started. Stopping only `npm` can leave the dev server running.
set -m
cleanup() {
    local status=$? pid
    for pid in $(jobs -p); do
        kill -KILL -- "-$pid" 2>/dev/null || true
    done
    wait 2>/dev/null || true
    ((status == 0)) || tail -n +1 -- "$tmp"/*.log >&2
    # This can fail if Chrome was still writing to its profile. That must not
    # affect the result of the test.
    rm -rf -- "$tmp" 2>/dev/null || true
}
trap cleanup EXIT

# Answer the example's API request with a commit that doesn't really exist, so
# seeing it in the console shows that it was fetched from here.
openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj /CN=api.github.com \
    -keyout "$tmp/key.pem" -out "$tmp/cert.pem" 2>/dev/null
node - "$tmp" >"$tmp/stub.log" 2>&1 <<'EOF' &
const { readFileSync } = require('fs');
const dir = process.argv[2];
const options = { key: readFileSync(`${dir}/key.pem`), cert: readFileSync(`${dir}/cert.pem`) };
const person = { name: 'Stub Author', email: 'stub@example.com' };
const branch = { name: 'stub-branch', commit: { sha: 'stub-sha', commit: { author: person, committer: person } } };
require('https').createServer(options, (request, response) => {
    console.log(request.method, request.url);
    const found = request.method === 'GET' &&
        request.url === '/repos/rustwasm/wasm-bindgen/branches/master';
    response.writeHead(found ? 200 : 404, { 'Access-Control-Allow-Origin': '*' });
    response.end(JSON.stringify(found ? branch : {}));
}).listen(8443, '127.0.0.1');
EOF

# Open the URL `$2` in Chrome and wait for the stub's commit to be logged.
# `$1` names the check in messages and log files.
expect_page_logs_commit() {
    local name=$1 url=$2 log=$tmp/$1-chrome.log
    # A proxy would keep requests from reaching the stub, and maybe these servers.
    curl --noproxy '*' --silent --fail --output /dev/null \
        --retry 60 --retry-delay 1 --retry-connrefused \
        --max-time 60 --retry-max-time 60 "$url" ||
        { echo "$name: FAILED: could not load $url" >&2; return 1; }
    "$chrome" --headless --no-first-run --no-proxy-server --user-data-dir="$tmp/$name-profile" \
        --enable-logging=stderr --ignore-certificate-errors \
        --host-resolver-rules='MAP api.github.com:443 127.0.0.1:8443' \
        "$url" >"$log" 2>&1 &
    for _ in {1..60}; do
        if grep -q 'CONSOLE.*stub-sha.*Stub Author.*stub@example\.com' "$log"; then
            echo "$name: ok: the page logged the commit its WebAssembly fetched"
            return
        fi
        sleep 0.5
    done
    echo "$name: FAILED: the page did not log the commit its WebAssembly should fetch" >&2
    return 1
}

# Start each check without earlier output, which could hide missing files.
rm -rf dist pkg
npm run build
# Serve only what is listed in `dist`, so no request can reach other files.
node - >"$tmp/dist-server.log" 2>&1 <<'EOF' &
const { readdirSync, readFileSync } = require('fs');
const types = { html: 'text/html', js: 'text/javascript', wasm: 'application/wasm' };
require('http').createServer((request, response) => {
    console.log(request.method, request.url);
    const file = request.url.split('?')[0].slice(1) || 'index.html';
    const found = readdirSync('dist', { recursive: true }).includes(file);
    response.writeHead(found ? 200 : 404, { 'Content-Type': types[file.split('.').pop()] ?? 'text/plain' });
    response.end(found ? readFileSync(`dist/${file}`) : '');
}).listen(8081, '127.0.0.1');
EOF
expect_page_logs_commit build http://127.0.0.1:8081/

rm -rf dist pkg
npm run serve -- --host localhost --port 8080 >"$tmp/serve.log" 2>&1 &
expect_page_logs_commit serve http://localhost:8080/
