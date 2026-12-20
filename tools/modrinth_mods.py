#!/usr/bin/env python3
"""Tries Fabric mods from Modrinth for the PS4 port's list
(crates/horizon-game/src/mod_store/modrinth.json).

    tools/modrinth_mods.py --resources .local/horizon-client/26.3 trek formations+formations-nether

Each mod's newest Fabric file for the game's version is downloaded and converted, then opened in a
new world without a window. Some of its blocks are placed, and some of its structures built and
searched for. A mod belongs on the list when the game starts and what the mod is for is there:
"not built" is fine for a structure that is found, and the other way round. `a+b` tries mods
together. `--pack` tries the files as data packs of a new world instead (`"pack": true` in the
list), for mods that change the game's own biomes and dimensions: converted, those lose the changes.
Build first:

    cargo build --profile fast -p horizon-ps4-app -p horizon-port-pack-cli -p horizon-ctl
"""

import argparse
import hashlib
import json
import os
import re
import subprocess
import sys
import tempfile
import time
import urllib.parse
import urllib.request
import zipfile
from pathlib import Path

GAME = "26.3"
API = "https://api.modrinth.com/v2"
AGENT = {"User-Agent": "horizon-on-ps4/0.1"}
DIMENSIONS = ("overworld", "the_nether", "the_end")


def fetch(url):
    with urllib.request.urlopen(urllib.request.Request(url, headers=AGENT), timeout=60) as r:
        return r.read()


def convert(slug, bin, work):
    """Downloads and converts a mod: its list entry, its check and the converted folder."""
    query = urllib.parse.urlencode({"loaders": '["fabric"]', "game_versions": f'["{GAME}"]'})
    versions = json.loads(fetch(f"{API}/project/{slug}/version?{query}"))
    if not versions:
        raise RuntimeError(f"no Fabric version for {GAME}")
    version = versions[0]
    file = next((f for f in version["files"] if f["primary"]), version["files"][0])
    data = fetch(file["url"])
    if hashlib.sha512(data).hexdigest() != file["hashes"]["sha512"]:
        raise RuntimeError("the download is damaged")
    out = work / slug
    out.mkdir()
    jar = out / "mod.jar"
    jar.write_bytes(data)
    subprocess.run([bin / "horizon-port-pack", "check", jar, out], check=True, capture_output=True)
    entry = {"project": version["project_id"], "slug": slug, "version": version["id"]}
    return entry, json.loads((out / "check.json").read_text()), out / "carry"


def some(items, count):
    """`count` of `items`, evenly spread."""
    return items[:: max(1, -(-len(items) // count))][:count]


def try_mods(slugs, bin, resources, work, pack):
    game = work / "game"
    (game / "horizon-mods").mkdir(parents=True)
    enabled = []
    for slug in slugs:
        entry, check, carry = convert(slug, bin, work)
        print(" ", json.dumps(entry))
        print(f"    {check['verdict']}: {check['summary']}  needs {check['depends']}")
        if pack:
            (game / "new-world-datapacks").mkdir(exist_ok=True)
            (work / slug / "mod.jar").rename(game / "new-world-datapacks" / f"{slug}.zip")
            continue
        if not carry.exists():
            return False
        mod_id = re.search(r'^id = "(.*)"', (carry / "horizon-mod.toml").read_text(), re.M)[1]
        carry.rename(game / "horizon-mods" / mod_id)
        enabled.append(f"mod.{mod_id}:true\n")
    (game / "horizon-mods.txt").write_text("".join(enabled))

    env = dict(os.environ, HORIZON_HOME=str(game), HORIZON_NO_AUDIO="1", HORIZON_LAUNCHER_NO_SELF_UPDATE="1")
    for name in ("HORIZON_LAUNCHER_HOME", "XDG_DATA_HOME", "XDG_CONFIG_HOME"):
        (work / name).mkdir()
        env[name] = str(work / name)

    def ctl(*args, timeout=60):
        command = [bin / "horizon-ctl", "--socket", work / "c", "--timeout", str(timeout), *args]
        done = subprocess.run(command, env=env, cwd=game, capture_output=True, text=True)
        try:
            return done.returncode == 0, json.loads(done.stdout)
        except ValueError:
            return False, {"error": (done.stdout + done.stderr)[-300:]}

    def say(command):
        _, answer = ctl("command", command)
        return (answer.get("chat") or [answer.get("error", "no answer")])[0]

    def settle(dimension):
        end = time.monotonic() + 90
        while time.monotonic() < end:
            ok, state = ctl("status")
            busy = not ok or state["terrain_loading"] or any(state["streaming"].values())
            if not busy and state["dimension"] == f"minecraft:{dimension}":
                return
            time.sleep(0.5)

    started = time.monotonic()
    ok, answer = ctl(
        "launch", "--game", bin / "horizon-ps4-app", "--world", "w", "--seed", "1234", "--creative",
        "--wait", "--offscreen", "--resources", resources, "--game-dir", game, timeout=240,
    )
    try:
        if not ok:
            print("    THE GAME DIDN'T START:", answer)
            return False
        print(f"    started in {time.monotonic() - started:.0f} s")
        mods = game / "horizon-mods"
        blocks = sorted(mods.glob("*/assets/*/blockstates/*.json"))
        for path in some(blocks, 8):
            block = f"{path.parts[-3]}:{path.stem}"
            print(f"    {block}: {say(f'setblock ~2 ~ ~ {block}')}")
        files = [path.relative_to(mods).as_posix().split("/", 1)[1] for path in mods.glob("*/data/**/*.json")]
        for path in (game / "new-world-datapacks").glob("*.zip"):
            files += zipfile.ZipFile(path).namelist()

        def named(kind):
            parts = (re.fullmatch(rf"data/([^/]+)/worldgen/{kind}/(.+)\.json", file) for file in files)
            return sorted({f"{part[1]}:{part[2]}" for part in parts if part and part[1] != "minecraft"})

        left = dict.fromkeys(some(named("structure"), 12), "")
        biomes = some(named("biome"), 10)
        for dimension in DIMENSIONS:
            if not left and not biomes:
                break
            say(f"execute in minecraft:{dimension} run tp @s 0 90 0")
            settle(dimension)
            for name in list(biomes):
                if "nearest" in say(f"locate biome {name}"):
                    print(f"    biome {name}: found in {dimension}")
                    biomes.remove(name)
            for name in list(left):
                built = "Generated" in say(f"place structure {name} ~24 ~ ~24")
                found = "nearest" in say(f"locate structure {name}")
                left[name] += f" {'built' if built else 'not built'}, {'found' if found else 'not found'} in {dimension};"
                if found:
                    print(f"    {name}:{left.pop(name)}")
        for name, how in left.items():
            print(f"    {name}:{how}")
        for name in biomes:
            print(f"    biome {name}: not found")
        return True
    finally:
        ctl("quit")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("mods", nargs="+", help="Modrinth slugs, joined by + to try together")
    parser.add_argument("--pack", action="store_true", help="as data packs of a new world")
    parser.add_argument("--resources", type=Path, required=True, help="the prepared game files")
    parser.add_argument("--bin", type=Path, default=Path("target/fast"), help="where the programs were built")
    args = parser.parse_args()
    good = True
    for mods in args.mods:
        print(mods)
        with tempfile.TemporaryDirectory(prefix="hz-mr-") as work:
            try:
                good &= try_mods(mods.split("+"), args.bin.resolve(), args.resources.resolve(), Path(work), args.pack)
            except (OSError, RuntimeError, subprocess.CalledProcessError) as e:
                print("   ", e)
                good = False
    sys.exit(0 if good else 1)


if __name__ == "__main__":
    main()
