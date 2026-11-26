#!/usr/bin/env bash

# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Copyright (c) 2018-2023 Andre Richter <andre.o.richter@gmail.com>

# Update the second tutorial's documentation with its diff from the first tutorial.
DOC_FILE="$2/README.md"
if [ -f "$2/TIMER_CALLBACKS.md" ]; then
    DOC_FILE="$2/TIMER_CALLBACKS.md"
fi
if [ ! -f "$DOC_FILE" ]; then
    echo "Missing tutorial documentation: $DOC_FILE" >&2
    exit 1
fi

DIFF=$(
    diff -uNr \
     -x README.md \
     -x TIMER_CALLBACKS.md \
     -x README.CN.md \
     -x README.ES.md \
     -x kernel8.img \
     -x Cargo.lock \
     -x target \
     $1 $2 \
    | sed -r "s/[12][90][127][0-9]-[0-9][0-9]-[0-9][0-9] .*//g" \
    | sed -r "s/[[:space:]]*$//g" \
    | sed -r "s/%/modulo/g" \
        | sed -r "s/diff -uNr -x README.md -x TIMER_CALLBACKS.md -x README.CN.md -x README.ES.md -x kernel8.img -x Cargo.lock -x target/\ndiff -uNr/g"
     )

HEADER="## Diff to previous"
ORIGINAL=$(
    sed -rn "/$HEADER/q;p" "$DOC_FILE"
    )

echo "$ORIGINAL" > "$DOC_FILE"
printf "\n$HEADER\n" >> "$DOC_FILE"
printf "\`\`\`diff\n" >> "$DOC_FILE"
echo "$DIFF" >> "$DOC_FILE"
printf "\n\`\`\`\n" >> "$DOC_FILE"
