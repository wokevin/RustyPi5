#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0

"""Convert a TinyLlama tokenizer.json into a checked, sorted BPE merge sidecar."""

import argparse
import json
from pathlib import Path
import struct


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tokenizer", type=Path)
    parser.add_argument("output", type=Path, help="new sidecar file; never overwritten")
    args = parser.parse_args()
    model = json.loads(args.tokenizer.read_text(encoding="utf-8"))["model"]
    if model["type"] != "BPE":
        raise ValueError("Expected a BPE tokenizer")
    vocabulary = model["vocab"]
    if not isinstance(vocabulary, dict) or set(vocabulary.values()) != set(range(len(vocabulary))):
        raise ValueError("Vocabulary token IDs must be unique and contiguous")
    tokens = [None] * len(vocabulary)
    for token, index in vocabulary.items():
        tokens[index] = token.encode("utf-8")
    records = []
    for rank, merge in enumerate(model["merges"]):
        pieces = merge.split(" ") if isinstance(merge, str) else merge
        if len(pieces) != 2 or any(piece not in vocabulary for piece in pieces):
            raise ValueError(f"Invalid merge at rank {rank}")
        records.append((vocabulary[pieces[0]], vocabulary[pieces[1]], rank))
    records.sort()
    if not records or any(left[:2] == right[:2] for left, right in zip(records, records[1:])):
        raise ValueError("Empty or duplicate BPE merge table")
    with args.output.open("xb") as output:
        output.write(b"RPI5BPE1")
        output.write(struct.pack("<I", len(tokens)))
        for token in tokens:
            output.write(struct.pack("<I", len(token)))
            output.write(token)
        output.write(struct.pack("<I", len(records)))
        for record in records:
            output.write(struct.pack("<III", *record))
    print(f"Wrote {len(tokens)} vocabulary entries and {len(records)} merges to {args.output}")


if __name__ == "__main__":
    main()
