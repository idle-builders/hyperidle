#!/bin/bash
# Build a local test runtime. Release signing and notarization happen separately.
set -euo pipefail
[[ $# == 1 && $1 == /* && $1 != */ && $1 != */. && $1 != */.. && $1 != */./* && $1 != */../* && ! -e $1 && ! -L $1 ]] || {
    echo "Expected an unused absolute destination path" >&2
    exit 1
}
dest=$1
version=18.6
archive="postgresql-$version.tar.bz2"
digest=555610c24d53e4316da5b7d3fc25c279d96856d5e0e23ee308c328c5fa881d9f
export PATH=/usr/bin:/bin:/usr/sbin:/sbin MACOSX_DEPLOYMENT_TARGET=14.0
unset CDPATH CC CXX CFLAGS CPPFLAGS CXXFLAGS LDFLAGS LIBS \
    CPATH C_INCLUDE_PATH CPLUS_INCLUDE_PATH LIBRARY_PATH \
    PKG_CONFIG PKG_CONFIG_PATH PKG_CONFIG_LIBDIR CONFIG_SITE \
    DYLD_LIBRARY_PATH DYLD_FALLBACK_LIBRARY_PATH DYLD_FRAMEWORK_PATH MAKEFLAGS
scratch=$(mktemp -d /tmp/hyperidle-postgres.XXXXXXXX)
trap 'rm -rf "$scratch"' EXIT
cd "$scratch"
curl -fsSL --proto '=https' --tlsv1.2 --retry 3 -o "$archive" "https://ftp.postgresql.org/pub/source/v$version/$archive"
echo "$digest  $archive" | shasum -a 256 --check
tar -xjf "$archive"
cd "postgresql-$version"
prefix=$scratch/install
./configure --prefix="$prefix" --without-icu --without-readline --without-zlib
make -j"$(sysctl -n hw.ncpu)"
make install

runtime="$scratch/PostgreSQL runtime"
mkdir -p "$runtime/bin" "$runtime/lib"
cp COPYRIGHT "$runtime/"
[[ -s $runtime/COPYRIGHT ]]
cp -R "$prefix/share" "$runtime/"
pq=libpq.5.dylib
# Include server modules and the client library. Exclude replication and ECPG clients, and the
# conversions between character sets: the databases and everything that reads them use UTF-8.
for module in "$prefix"/lib/*.dylib; do
    case ${module##*/} in
        "$pq") ;;
        lib*|*_and_*|euc2004_sjis2004.dylib) continue ;;
    esac
    cp "$module" "$runtime/lib/"
done
old_pq=$(otool -D "$prefix/lib/$pq" | sed -n '2p')
[[ -n $old_pq ]]
install_name_tool -id "@rpath/$pq" "$runtime/lib/$pq"
codesign --force --sign - "$runtime/lib/$pq"
tools=(postgres initdb pg_ctl pg_dump pg_restore)
for name in "${tools[@]}"; do
    tool=$runtime/bin/$name
    cp "$prefix/bin/$name" "$tool"
    tool_deps=$(otool -L "$tool")
    if grep -Fq -- "$old_pq" <<< "$tool_deps"; then
        install_name_tool -change "$old_pq" "@executable_path/../lib/$pq" "$tool"
        codesign --force --sign - "$tool"
    fi
done
deps=$(otool -L "$runtime"/bin/* "$runtime"/lib/*.dylib)
dep_lines=$(grep -E '^[[:space:]]+' <<< "$deps")
if grep -Ev '^[[:space:]]+(/usr/lib/|/System/Library/|@executable_path/\.\./lib/|@rpath/)' <<< "$dep_lines"; then
    echo "Found a non-relocatable dependency" >&2
    exit 1
fi
load_cmds=$(otool -l "$runtime"/bin/* "$runtime"/lib/*.dylib)
rpaths=$(awk '/cmd LC_RPATH/{p=3} p>0{if ($1=="path") {sub(/^[[:space:]]*path[[:space:]]+/, ""); sub(/[[:space:]]+\(offset [0-9]+\)$/, ""); print} p--}' <<< "$load_cmds")
if [[ -n $rpaths ]] && grep -Ev '^(@executable_path|@loader_path)/' <<< "$rpaths"; then
    echo "Found a non-relocatable rpath" >&2
    exit 1
fi
rm -rf "$prefix"
for name in "${tools[@]}"; do
    "$runtime/bin/$name" --version >/dev/null
done
[[ ! -e $dest && ! -L $dest ]] || {
    echo "Destination appeared during build: $dest" >&2
    exit 1
}
mkdir -p "$(dirname "$dest")"
mv "$runtime" "$dest"
