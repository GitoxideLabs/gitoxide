#!/usr/bin/env bash
set -eu -o pipefail

# Include section and key names ignore case, but the gitdir condition prefix does not.
mkdir .git
printf '%s\n' '[test]' 'marker = found' >included
printf '%s\n' '[INCLUDE]' 'PATH = included' >include.config
printf '%s\n' '[INCLUDEIF "gitdir:.git"]' 'PATH = included' >gitdir.config
printf '%s\n' '[INCLUDEIF "GITDIR:.git"]' 'PATH = included' >uppercase-gitdir.config
