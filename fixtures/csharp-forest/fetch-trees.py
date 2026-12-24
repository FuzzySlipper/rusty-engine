#!/usr/bin/env python3
"""Fetches the film-quality trees' sources from Poly Haven (CC0) into a folder outside the repository.

    python3 fixtures/csharp-forest/fetch-trees.py FOLDER [asset ...]

About 1 GB for all three. Files already there at their size are kept.
"""
import json
import pathlib
import sys
import urllib.request

ASSETS = ["fir_tree_01", "jacaranda_tree", "tree_small_02"]
RESOLUTION = "4k"
API = "https://api.polyhaven.com/files/"


def get(url):
    return urllib.request.urlopen(urllib.request.Request(url, headers={"User-Agent": "fetch-trees"}), timeout=600)


def main():
    root = pathlib.Path(sys.argv[1])
    for asset in sys.argv[2:] or ASSETS:
        listed = json.load(get(API + asset))
        entry = listed["gltf"][RESOLUTION]["gltf"]
        files = {f"{asset}.gltf": entry, **entry["include"]}
        # The glTF's colour textures are JPEGs: how the leaves are cut out comes as a map of its own.
        for kind in listed:
            if kind.endswith("_alpha"):
                files[f"textures/{asset}_{kind}.png"] = listed[kind][RESOLUTION]["png"]
        for name, file in files.items():
            path = (root / asset / name).resolve()
            if not path.is_relative_to((root / asset).resolve()):
                raise SystemExit(f"{asset} names a file outside its folder: {name}")
            if path.exists() and path.stat().st_size == file["size"]:
                continue
            path.parent.mkdir(parents=True, exist_ok=True)
            with get(file["url"]) as source, open(path, "wb") as target:
                while block := source.read(1 << 20):
                    target.write(block)
            print(path, file["size"], flush=True)


main()
