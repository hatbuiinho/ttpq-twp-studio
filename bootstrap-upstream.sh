#!/bin/sh
set -eu

cd "$(dirname "$0")"

checkout_upstream() {
    directory=$1
    url=$2
    revision=$3

    if [ -e "$directory" ] || [ -L "$directory" ]; then
        if [ -e "$directory/.git" ] &&
            [ "$(git -C "$directory" rev-parse HEAD)" = "$revision" ]; then
            printf '%s is at %s\n' "$directory" "$revision"
            return
        fi

        printf >&2 '%s already exists. Expected a Git checkout at %s.\n' "$directory" "$revision"
        return 1
    fi

    git clone --no-checkout "$url" "$directory"
    git -C "$directory" checkout --detach "$revision"
}

checkout_upstream upstream https://github.com/storytold/designcraft.git 2031c067ee960a37fe4be591520506165d0ce23f
if ! git -C upstream apply --reverse --check "$PWD/upstream-studio.patch" >/dev/null 2>&1; then
    git -C upstream apply "$PWD/upstream-studio.patch"
fi
if ! git -C upstream apply --reverse --check "$PWD/upstream-craft-runtime.patch" >/dev/null 2>&1; then
    git -C upstream apply "$PWD/upstream-craft-runtime.patch"
fi
if ! git -C upstream apply --reverse --check "$PWD/upstream-native-menu.patch" >/dev/null 2>&1; then
    git -C upstream apply "$PWD/upstream-native-menu.patch"
fi
checkout_upstream photocraft-upstream https://github.com/storytold/photocraft.git 25d9a58c068bbb9594c2d9cda7e066101e1ef653
if ! git -C photocraft-upstream apply --reverse --check "$PWD/photocraft-image-task-controls.patch" >/dev/null 2>&1; then
    git -C photocraft-upstream apply "$PWD/photocraft-image-task-controls.patch"
fi
