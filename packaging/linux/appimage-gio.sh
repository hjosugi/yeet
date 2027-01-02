# Appended to the linuxdeploy GTK plugin, which supplies the GIO library
# directory and the AppRun hook. GLib's launcher is a program, so copying
# libgio and its shared libraries alone misses it.
: "${APPDIR:?}" "${HOOKFILE:?}" "${gio_libdir:?}"
gio_prefix="$(get_pkgconf_variable prefix gio-2.0 /usr)"
for dir in "$gio_libdir/glib-2.0" "$gio_prefix/libexec" "$gio_libdir" "$gio_prefix/lib"; do
    if [[ -f "$dir/gio-launch-desktop" && -x "$dir/gio-launch-desktop" ]]; then
        install -Dm755 "$dir/gio-launch-desktop" "$APPDIR/usr/libexec/gio-launch-desktop"
        break
    fi
done
if [[ ! -x "$APPDIR/usr/libexec/gio-launch-desktop" ]]; then
    echo "Cannot package the AppImage without gio-launch-desktop from GLib" >&2
    exit 1
fi

# If the build host's launcher path is absent, GIO searches PATH. Keep
# this directory private to the AppImage and resolve it at launch time.
cat >> "$HOOKFILE" <<'EOF'
export PATH="$APPDIR/usr/libexec${PATH:+:$PATH}"
EOF
