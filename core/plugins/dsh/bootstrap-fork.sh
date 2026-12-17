#!/usr/bin/env bash
# Create, build and register the harness fork this node serves.
#
#   bootstrap-fork.sh [layout] [build] [register]    no argument runs layout and build
#
#   layout    create the project: `master` (upstream mirror, no worktree), `dev` and
#             `release` (cut from $DSH_BASE_REF)
#   build     install the pinned toolchain, then install and build one worktree
#   register  point dsh's `node-bin` at the pinned node
#
# No deploy runs this: cloning 109 MB and building the fork are not things a deploy may do behind
# your back. The dsh service reports the harness unbuilt until the fork is built.
#
# Environment:
#   DSH_BASE_REF     the tag `layout` cuts from (default dsh-v0.1.1-rc.2)
#   DSH_BUILD_SCOPE  the worktree `build` builds, a scope under projects/deepseek-harness
#                    (default release)
#   DSH_BUILD_DIR    an absolute worktree path, instead of DSH_BUILD_SCOPE
#   DSH_TOOLCHAIN    where the pinned node and pnpm live (default ~/.cache/dsh-toolchain)
#   DSH_STATE_DIR    where `register` writes node-bin (default $AWM_DIR/services/dsh)
#   AWM_WORKSPACE    the workspace holding projects/, when this script is not inside one
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"

# Pinned: the node the fork runs on. Hashes are the nodejs.org release's own SHASUMS256.txt entries.
NODE_VERSION="24.19.0"
NODE_SHA256_x64="14b342e71204f811bde6153be8e04b62aef63c236fef92b55f9c83154b409647"
NODE_SHA256_arm64="01443c1e1a29e531ccad5a46fefa6df490d2189c49f7955904aecdbb0fe86fdc"

# The workspace holding `projects/`, not the git toplevel: run from a scope
# worktree the two differ, and only this one has a `projects/` to create in.
workspace_root() {
    [ -n "${AWM_WORKSPACE:-}" ] && { printf '%s\n' "$AWM_WORKSPACE"; return; }
    local d="$1"
    while [ "$d" != "/" ]; do
        if [ -d "$d/projects" ] && [ -f "$d/AGENTS.md" ]; then
            printf '%s\n' "$d"
            return
        fi
        d="$(dirname "$d")"
    done
    echo "error: no workspace root above $1 — set AWM_WORKSPACE." >&2
    return 1
}
WS="$(workspace_root "$HERE")"

PROJECT="deepseek-harness"
UPSTREAM_URL="https://github.com/deepseek-ai/${PROJECT}"
BASE_REF="${DSH_BASE_REF:-dsh-v0.1.1-rc.2}"
BARE="$WS/projects/$PROJECT/.bare"
TOOLCHAIN="${DSH_TOOLCHAIN:-$HOME/.cache/dsh-toolchain}"

layout() {
    if [ -d "$BARE" ]; then
        echo "Project '$PROJECT' exists at $BARE."
    else
        echo "Forking $UPSTREAM_URL …"
        awm scope create --project "$PROJECT" --new-project --fork-url "$UPSTREAM_URL"
    fi

    git -C "$BARE" fetch --tags --quiet origin
    git -C "$BARE" fetch --tags --quiet upstream || true

    if ! git -C "$BARE" rev-parse --verify --quiet "$BASE_REF" >/dev/null; then
        echo "error: base ref '$BASE_REF' not found in $BARE" >&2
        echo "  available: $(git -C "$BARE" tag --sort=-creatordate | head -4 | tr '\n' ' ')" >&2
        exit 1
    fi
    local base_sha scope
    base_sha="$(git -C "$BARE" rev-parse "$BASE_REF")"

    for scope in dev release; do
        if [ -d "$WS/projects/$PROJECT/$scope" ]; then
            echo "Scope '$scope' exists."
        else
            echo "Creating scope '$scope' at $BASE_REF …"
            awm scope create --project "$PROJECT" --scope "$scope" \
                --branch-name "$scope" --from-branch "$BASE_REF"
        fi
    done

    # `scope create --new-project` scaffolds a worktree on the default branch. Retire it: a
    # branch we never author in has no use for one, and it would drift.
    #
    # CAUTION: `scope delete` deletes the branch as well as the worktree, and git
    # will not stop it from taking the branch the bare repo's HEAD points at. The
    # symref is left dangling, `_detect_default_branch` then reads a ref that does
    # not resolve, and the next `worktree add` dies with `Not a valid object name:
    # 'HEAD'`. Restoring both afterwards is what the rest of this block is for.
    local default_branch default_sha
    default_branch="$(git -C "$BARE" symbolic-ref --short HEAD 2>/dev/null || echo master)"
    if [ -d "$WS/projects/$PROJECT/$default_branch" ]; then
        default_sha="$(git -C "$BARE" rev-parse "$default_branch")"
        echo "Retiring the scaffolded '$default_branch' worktree …"
        awm scope delete --project "$PROJECT" --scope "$default_branch" --force
        git -C "$BARE" rev-parse --verify --quiet "$default_branch" >/dev/null \
            || git -C "$BARE" branch "$default_branch" "$default_sha"
        git -C "$BARE" symbolic-ref HEAD "refs/heads/$default_branch"
    fi

    # Fail loudly rather than leave a half-shaped project: every later step assumes
    # this exact layout.
    test -n "$(git -C "$BARE" rev-parse --verify --quiet "$default_branch")"
    test "$(git -C "$BARE" symbolic-ref HEAD)" = "refs/heads/$default_branch"
    test ! -d "$WS/projects/$PROJECT/$default_branch"
    for scope in dev release; do
        test -e "$WS/projects/$PROJECT/$scope/.git"
        test "$(git -C "$WS/projects/$PROJECT/$scope" rev-parse "$scope")" = "$base_sha" \
            || echo "note: $scope has moved past $BASE_REF, which is expected once it carries commits."
    done
    echo "Project:  $WS/projects/$PROJECT"
    git -C "$BARE" branch -v
}

NODE_DIR="$TOOLCHAIN/node-v$NODE_VERSION"

install_node() {
    if [ "$("$NODE_DIR/bin/node" --version 2>/dev/null)" = "v$NODE_VERSION" ]; then
        return
    fi
    local arch want url tmp
    case "$(uname -m)" in
        x86_64) arch=x64 want="$NODE_SHA256_x64" ;;
        aarch64 | arm64) arch=arm64 want="$NODE_SHA256_arm64" ;;
        *) echo "error: no pinned node for $(uname -m)" >&2; return 1 ;;
    esac
    url="https://nodejs.org/dist/v$NODE_VERSION/node-v$NODE_VERSION-linux-$arch.tar.xz"
    tmp="$(mktemp -d "$TOOLCHAIN.XXXXXX")"
    echo "Fetching node $NODE_VERSION …"
    curl -fsSL "$url" -o "$tmp/node.tar.xz"
    echo "$want  $tmp/node.tar.xz" | sha256sum --check --quiet
    tar -xJf "$tmp/node.tar.xz" -C "$tmp"
    rm -rf "$NODE_DIR"
    mv "$tmp/node-v$NODE_VERSION-linux-$arch" "$NODE_DIR"
    rm -rf "$tmp"
}

# The pnpm the fork's package.json names: pnpm refuses or switches on any other.
install_pnpm() {
    local version prefix
    version="$(sed -n 's/.*"packageManager": *"pnpm@\([0-9.]*\)".*/\1/p' "$1/package.json")"
    [ -n "$version" ] || { echo "error: $1/package.json names no pnpm in packageManager." >&2; return 1; }
    prefix="$TOOLCHAIN/pnpm-$version"
    if [ ! -x "$prefix/node_modules/.bin/pnpm" ]; then
        echo "Installing pnpm $version …"
        mkdir -p "$prefix"
        PATH="$NODE_DIR/bin:$PATH" npm install --silent --no-audit --no-fund --prefix "$prefix" "pnpm@$version"
    fi
    PNPM_BIN="$prefix/node_modules/.bin"
}

build() {
    local dir="${DSH_BUILD_DIR:-$WS/projects/$PROJECT/${DSH_BUILD_SCOPE:-release}}"
    [ -e "$dir/.git" ] || { echo "error: $dir is not a worktree." >&2; return 1; }
    mkdir -p "$TOOLCHAIN"
    install_node
    install_pnpm "$dir"
    export PATH="$NODE_DIR/bin:$PNPM_BIN:$PATH"
    cd "$dir"
    echo "Building $dir at $(git rev-parse --short HEAD) with node $(node --version), pnpm $(pnpm --version) …"
    # CI=true makes the fork's postinstall skip its git-hook setup, which refuses a bare-repo
    # worktree and which a build node has no use for. `pnpm run` repeats that postinstall when it
    # finds the install out of date, so the variable covers the build too.
    export CI=true
    pnpm install --frozen-lockfile
    pnpm run build

    # The stamp dsh's `source.built_current` compares with the checkout: the head, whether the
    # tree was dirty, and the lockfile the install used. It sits in the git dir, which never
    # travels with the tree.
    local stamp dirty
    stamp="$(git rev-parse --absolute-git-dir)/awm/dsh-build-stamp"
    dirty=0
    [ -z "$(git status --porcelain)" ] || dirty=1
    mkdir -p "$(dirname "$stamp")"
    echo "head=$(git rev-parse HEAD) dirty=$dirty lock=$(sha256sum pnpm-lock.yaml | cut -d' ' -f1)" >"$stamp"
    echo "Built. Stamp: $(cat "$stamp")"
}

register() {
    install_node
    local state="${DSH_STATE_DIR:-${AWM_DIR:?set AWM_DIR or DSH_STATE_DIR}/services/dsh}"
    mkdir -p "$state"
    echo "$NODE_DIR/bin" >"$state/node-bin"
    echo "Registered $NODE_DIR/bin in $state/node-bin."
}

[ $# -gt 0 ] || set -- layout build
for step in "$@"; do
    case "$step" in
        layout | build | register) "$step" ;;
        *) echo "usage: $0 [layout] [build] [register]" >&2; exit 2 ;;
    esac
done
