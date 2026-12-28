#!/bin/bash
# Pushes the server image of a release: built once for each processor, then joined under the
# version, and under `latest` for a stable release. Run from the repository root.
#
# Usage: GITHUB_TOKEN=… tools/release/image.sh build v<version> amd64|arm64
#        GITHUB_TOKEN=… PRERELEASE=true|false tools/release/image.sh join v<version>
set -euo pipefail
step=${1:?Pass build or join}
tag=${2:?Pass the release tag}
version=${tag#v}
image=ghcr.io/idle-builders/hyperidle-server
echo "${GITHUB_TOKEN:?}" | docker login ghcr.io -u "${GITHUB_ACTOR:?}" --password-stdin

case $step in
    build)
        built=$image:$version-${3:?Pass amd64 or arm64}
        docker build -f Dockerfile.deploy -t "$built" \
            --label org.opencontainers.image.source=https://github.com/idle-builders/hyperidle .
        docker push "$built"
        ;;
    join)
        tags=(-t "$image:$version")
        [[ $version == *-* || ${PRERELEASE:?} == true ]] || tags+=(-t "$image:latest")
        docker buildx imagetools create "${tags[@]}" "$image:$version-amd64" "$image:$version-arm64"
        ;;
    *)
        echo "Error: pass build or join" >&2
        exit 1
        ;;
esac
