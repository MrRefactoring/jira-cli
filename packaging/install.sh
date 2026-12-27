#!/bin/sh
set -eu

source_dir=${1:-target/release}
destination=${JIRA_BIN_DIR:-"$HOME/.local/bin"}
for name in jira jrs; do
    if [ ! -x "$source_dir/$name" ]; then
        echo "Missing executable $source_dir/$name" >&2
        exit 1
    fi
    if [ -e "$destination/$name" ] || [ -L "$destination/$name" ]; then
        echo "Refusing to overwrite $destination/$name" >&2
        exit 1
    fi
done
mkdir -p "$destination"
for name in jira jrs; do
    install -m 755 "$source_dir/$name" "$destination/$name"
done
if [ "${JIRA_NO_COMPLETION:-}" != 1 ]; then
    "$destination/jira" completion install --automatic --no-input >/dev/null ||
        echo "Run jira completion install to finish shell setup." >&2
fi
printf 'Installed jira and jrs in %s\n' "$destination"
