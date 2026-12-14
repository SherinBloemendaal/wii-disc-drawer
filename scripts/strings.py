#!/usr/bin/env python3
"""Keeps the app's String Catalog in step with the code.

  scripts/strings.py keys            prints every L("...") key in Sources/WiiDiscDrawer as JSON
  scripts/strings.py missing         prints the keys that have no Dutch yet, as a JSON array
  scripts/strings.py build [nl.json] writes Sources/WiiDiscDrawer/Resources/Localizable.xcstrings
                                     from the keys, the Dutch already in it and a {key: Dutch}
                                     file for new or changed ones; fails when a key has no
                                     translation. Keys no longer in the code are dropped.

Interpolations in a key become %@, the way String(localized:) looks them up: the app formats
every value to a string before it goes into a text.
"""
import json
import pathlib
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
SOURCES = ROOT / "Sources" / "WiiDiscDrawer"
CATALOG = SOURCES / "Resources" / "Localizable.xcstrings"


def skip_string(text, i):
    """i is just after an opening quote; returns the index after the closing quote."""
    while text[i] != '"':
        if text[i] == "\\":
            if text[i + 1] == "(":
                i = skip_interpolation(text, i + 2)
                continue
            i += 2
            continue
        i += 1
    return i + 1


def skip_interpolation(text, i):
    """i is just after \\( ; returns the index after the matching )."""
    depth = 1
    while depth:
        c = text[i]
        if c == '"':
            i = skip_string(text, i + 1)
            continue
        if c == "(":
            depth += 1
        elif c == ")":
            depth -= 1
        i += 1
    return i


def read_key(text, i):
    """i is just after L(" ; returns (key, index after the closing quote)."""
    key = []
    while text[i] != '"':
        if text[i] == "\\":
            nxt = text[i + 1]
            if nxt == "(":
                i = skip_interpolation(text, i + 2)
                key.append("%@")
                continue
            key.append({"n": "\n", "t": "\t", '"': '"', "\\": "\\"}.get(nxt, nxt))
            i += 2
            continue
        key.append(text[i])
        i += 1
    return "".join(key), i + 1


def keys():
    found = set()
    for path in sorted(SOURCES.glob("*.swift")):
        text = path.read_text()
        start = 0
        while (i := text.find('L("', start)) != -1:
            if i > 0 and (text[i - 1].isalnum() or text[i - 1] == "_"):
                start = i + 3
                continue
            key, start = read_key(text, i + 3)
            found.add(key)
    return sorted(found)


def existing():
    if not CATALOG.exists():
        return {}
    strings = json.loads(CATALOG.read_text())["strings"]
    return {
        key: entry["localizations"]["nl"]["stringUnit"]["value"]
        for key, entry in strings.items()
        if "nl" in entry.get("localizations", {})
    }


def build(translations_file):
    nl = existing()
    if translations_file:
        nl.update(json.loads(pathlib.Path(translations_file).read_text()))
    missing = [k for k in keys() if k not in nl]
    if missing:
        sys.exit("no Dutch for:\n" + "\n".join(missing))
    strings = {}
    for key in keys():
        if nl[key].count("%@") != key.count("%@"):
            sys.exit(f"placeholders differ: {key!r} -> {nl[key]!r}")
        strings[key] = {
            "localizations": {
                "en": {"stringUnit": {"state": "translated", "value": key}},
                "nl": {"stringUnit": {"state": "translated", "value": nl[key]}},
            }
        }
    catalog = {"sourceLanguage": "en", "strings": strings, "version": "1.0"}
    CATALOG.write_text(json.dumps(catalog, ensure_ascii=False, indent=2, sort_keys=True) + "\n")
    print(f"wrote {CATALOG.relative_to(ROOT)} with {len(strings)} strings")


if __name__ == "__main__":
    if sys.argv[1:2] == ["keys"]:
        print(json.dumps(keys(), ensure_ascii=False, indent=2))
    elif sys.argv[1:2] == ["missing"]:
        known = existing()
        print(json.dumps([k for k in keys() if k not in known], ensure_ascii=False, indent=2))
    elif sys.argv[1:2] == ["build"] and len(sys.argv) in (2, 3):
        build(sys.argv[2] if len(sys.argv) == 3 else None)
    else:
        sys.exit(__doc__)
