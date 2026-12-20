#!/usr/bin/env python3
"""Tries shader packs from Modrinth for the PS4 port's list
(crates/horizon-game/src/mod_store/shaders.json).

    tools/modrinth_shaders.py --resources .local/horizon-client/26.3 --shots shots miniature-shader mellow

Each pack's newest file for the game's version is picked in a new world without a window, by day and
by night. A pack belongs on the list when the game's log has no complaint that matters and the
pictures look right: look at them. Build first:

    cargo build --profile fast -p horizon-ps4-app -p horizon-ctl
"""

import argparse
import json
import os
import re
import subprocess
import tempfile
import time
import urllib.parse
from pathlib import Path

from modrinth_mods import API, GAME, fetch


def try_pack(slug, bin, resources, work, shots):
    query = urllib.parse.urlencode({"game_versions": f'["{GAME}"]'})
    versions = json.loads(fetch(f"{API}/project/{slug}/version?{query}"))
    versions = [v for v in versions if {"iris", "optifine"} & set(v["loaders"])]
    if not versions:
        print("    no version for this game")
        return
    version = versions[0]
    file = next((f for f in version["files"] if f["primary"]), version["files"][0])
    print(" ", json.dumps({"project": version["project_id"], "slug": slug, "version": version["id"]}))
    game = work / "game"
    (game / "shaderpacks").mkdir(parents=True)
    (game / "shaderpacks" / "pack.zip").write_bytes(fetch(file["url"]))
    (game / "horizon-graphics.txt").write_text("preset:balanced\npickedShaderPack:pack.zip\n")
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

    log = game / "logs" / "latest.log"
    lines = lambda: [l for l in log.read_text(errors="replace").splitlines() if "shader pack" in l]
    ok, answer = ctl(
        "launch", "--game", bin / "horizon-ps4-app", "--world", "w", "--seed", "1234", "--creative",
        "--wait", "--offscreen", "--resources", resources, "--game-dir", game, timeout=240,
    )
    try:
        if not ok:
            print("    THE GAME DIDN'T START:", answer)
            return
        started = time.monotonic()
        while time.monotonic() - started < 150 and not any(re.search(r" programs \(.* in \d+ ms|turned off|refused", l) for l in lines()):
            time.sleep(0.5)
        print(f"    waited {time.monotonic() - started:.0f} s for its programs")
        for when in ("noon", "midnight"):
            ctl("command", f"time set {when}")
            time.sleep(4)
            ok, shot = ctl("screenshot", shots / f"{slug}-{when}.png")
            if not ok:
                print("    no picture:", shot)
        ok, status = ctl("status")
        print("    fps", status.get("fps"), "still running" if ok else status)
    finally:
        ctl("quit")
        for line in lines():
            print("   ", line[line.find("]: ") + 3 :][:240])


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--resources", type=Path, required=True)
    parser.add_argument("--bin", type=Path, default=Path("target/fast"))
    parser.add_argument("--shots", type=Path, required=True)
    parser.add_argument("packs", nargs="+")
    args = parser.parse_args()
    args.shots.mkdir(parents=True, exist_ok=True)
    for slug in args.packs:
        print(slug, flush=True)
        with tempfile.TemporaryDirectory(prefix="hzs", ignore_cleanup_errors=True) as work:
            try:
                try_pack(slug, args.bin.resolve(), args.resources.resolve(), Path(work), args.shots.resolve())
            except (OSError, ValueError, RuntimeError) as e:
                print("    failed:", e)


if __name__ == "__main__":
    main()
