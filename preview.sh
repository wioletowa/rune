#!/bin/sh
# Install a per-user D-Bus override without modifying the system Sushi package.
set -eu
dir=${XDG_DATA_HOME:-"$HOME/.local/share"}/dbus-1/services
file=$dir/org.gnome.NautilusPreviewer.service
marker='# Managed by RUNE preview.sh'
if [ -L "$file" ] || { [ -e "$file" ] && ! grep -Fxq "$marker" "$file"; }; then
    echo "Refusing to overwrite $file" >&2
    exit 1
fi
case ${1:-} in
    enable)
        cd "$(dirname "$0")"
        cargo build --release --locked
        binary="$(pwd -P)/target/release/rune"
        test -x "$binary"
        mkdir -p "$dir"
        escaped=$(printf '%s' "$binary" | sed 's/["\\]/\\&/g; s/\\/\\\\/g')
        printf '%s\n' '[D-BUS Service]' "$marker" 'Name=org.gnome.NautilusPreviewer' "Exec=\"$escaped\" --preview" > "$file"
        ;;
    disable) rm -f -- "$file" ;;
    *) echo "Usage: $0 enable|disable" >&2; exit 2 ;;
esac
