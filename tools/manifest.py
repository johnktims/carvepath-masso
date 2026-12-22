#!/usr/bin/env python3
"""Carvepath's manifest as SolidCraft reads it.

packaging/plugin/plugin.json writes each field shared by several forms once, under the top-level
`$defs`, and the forms point to it with `{"$ref": "#/$defs/<name>"}`. Keys beside a `$ref` replace
the definition's own (a form's own default, say); they can't remove one. SolidCraft inlines the
refs when it loads the manifest, after checking the 128 KiB limit (64 KiB before 0.59.0) on the
file as written, so sharing fields is what keeps the manifest under that limit.

`expanded()` inlines them the same way, for the tools that read the forms. Run as a script, it
prints the expanded manifest."""
import copy, json, os, sys

ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..")
MANIFEST = os.path.join(ROOT, "packaging", "plugin", "plugin.json")
PREFIX = "#/$defs/"


def resolve(value, defs, depth=0):
    """`value` with every `$ref` into `defs` inlined."""
    if depth > 16:
        raise ValueError("$ref nested too deep")
    if isinstance(value, list):
        return [resolve(v, defs, depth) for v in value]
    if not isinstance(value, dict):
        return value
    out = {k: resolve(v, defs, depth) for k, v in value.items() if k != "$ref"}
    ref = value.get("$ref")
    if ref is None:
        return out
    if not ref.startswith(PREFIX) or ref[len(PREFIX):] not in defs:
        raise ValueError(f"unknown $ref {ref}")
    base = resolve(copy.deepcopy(defs[ref[len(PREFIX):]]), defs, depth + 1)
    base.update(out)
    return base


def expanded(m=None):
    """The manifest with its entries' `$ref`s inlined and its `$defs` dropped."""
    m = copy.deepcopy(m if m is not None else json.load(open(MANIFEST)))
    shared = m.pop("$defs", {})
    for e in m["runtime"]["entries"]:
        schema = e.get("input_schema")
        if isinstance(schema, dict):
            defs = {**shared, **schema.pop("$defs", {})}
            e["input_schema"] = resolve(schema, defs)
    return m


def check(m=None):
    """Problems with the manifest: too many entries, refs that don't resolve, unused `$defs`."""
    m = m if m is not None else json.load(open(MANIFEST))
    try:
        expanded(m)
    except ValueError as err:
        return [str(err)]
    entries = m.get("runtime", {}).get("entries", [])
    if len(entries) > 32:
        return [f"runtime.entries has {len(entries)} entries: SolidCraft takes at most 32"]
    used = set()

    def walk(value):
        if isinstance(value, dict):
            ref = value.get("$ref")
            if isinstance(ref, str) and ref.startswith(PREFIX):
                used.add(ref[len(PREFIX):])
            for v in value.values():
                walk(v)
        elif isinstance(value, list):
            for v in value:
                walk(v)

    walk(entries)
    walk(m.get("$defs", {}))
    return [f"$defs.{name} is not used by any form" for name in m.get("$defs", {}) if name not in used]


if __name__ == "__main__":
    if sys.argv[1:2] == ["--check"]:
        path = sys.argv[2] if len(sys.argv) > 2 else os.path.relpath(MANIFEST)
        problems = check(json.load(open(path)))
        for p in problems:
            print(f"{path}: {p}", file=sys.stderr)
        sys.exit(1 if problems else 0)
    json.dump(expanded(json.load(open(sys.argv[1])) if len(sys.argv) > 1 else None), sys.stdout, indent=2, ensure_ascii=False)
    print()
