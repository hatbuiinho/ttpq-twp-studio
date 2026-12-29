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

checkout_upstream upstream https://github.com/storytold/designcraft.git 3b2419b30c129d085b81b241bb7c705d389f1c55
if ! git -C upstream apply --reverse --check "$PWD/upstream-studio.patch" >/dev/null 2>&1; then
    git -C upstream apply "$PWD/upstream-studio.patch"
fi
if ! git -C upstream apply --reverse --check "$PWD/upstream-craft-runtime.patch" >/dev/null 2>&1; then
    git -C upstream apply "$PWD/upstream-craft-runtime.patch"
fi
if ! git -C upstream apply --reverse --check "$PWD/upstream-native-menu.patch" >/dev/null 2>&1; then
    git -C upstream apply "$PWD/upstream-native-menu.patch"
fi
checkout_upstream photocraft-upstream https://github.com/storytold/photocraft.git ce1b4ec6683c161b9686fd20ccd735539a729eaa
if ! git -C photocraft-upstream apply --reverse --check "$PWD/photocraft-image-task-controls.patch" >/dev/null 2>&1; then
    git -C photocraft-upstream apply "$PWD/photocraft-image-task-controls.patch"
fi
