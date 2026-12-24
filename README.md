<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="ps4/branding/wordmark-dark.svg">
    <img src="ps4/branding/wordmark-light.svg" alt="Horizon on PS4" width="480">
  </picture>
</p>

<p align="center">
  <b>An unofficial port of <a href="https://github.com/horizon-rust/horizon">Horizon</a> to jailbroken PlayStation 4 consoles.</b><br>
  Horizon is Minecraft: Java Edition 26.3 rewritten in Rust. This project makes it run natively on the PS4.
</p>

> [!WARNING]
> **Early development.** It is playable on the one console it is tested on, a PS4 Pro. There is nothing to download yet.

## Status

Tested on a PS4 Pro with firmware 13.52 and GoldHEN. No other console or firmware has been tried.

| Part | State |
|---|---|
| Menus, worlds, walking, breaking blocks, inventory | Works |
| Graphics (Vulkan, through Mesa RADV) | Works, with a workaround for a graphics chip hang |
| Speed | 60 pictures a second on the Balanced preset in the worlds tried so far. Ultra lags |
| DualShock 4 | Works |
| Sound | Works |
| Getting the game files on the console | Works in a test |
| Code mods (WebAssembly) | Work: tried with Not Enough Tooltips, through an interpreter. The first start after installing one takes longer |
| Microsoft account sign-in on the console | Works (Mojang approved the app on 2026-12-22) |
| Quick loading after the first start | Works: about 10 seconds |
| The PS4's own on-screen keyboard | Works, tried in chat |
| Home screen | Works |
| Shader packs | Can be downloaded in the launcher: 13 that looked right on a PC. Downloading works on a console; playing with one is not yet tried |
| Downloading Horizon's mods | Works for mods without code; code mods go into `horizon-mods` by hand for now |
| Content from Fabric mods | Works for the two tried on a console, Terralith and Towns and Towers. 100 in a test on a PC, see [Mods](#mods) |

## What you will need

- A **jailbroken PS4** that can run homebrew. This project doesn't jailbreak consoles and doesn't help with it.
- **Your own copy of Minecraft: Java Edition.** This project contains no Minecraft files, and never will.

## Your account and the game files

On the first start, the console shows a short code to type on a phone or a PC, on Microsoft's own page. The app never
sees your password. It then checks that the account owns Minecraft: Java Edition, and only then downloads the game's
files from Mojang's servers to your console. Your sign-in is kept on the console, in `/data/horizon`, where other
homebrew and anyone with access to its files could read it. It is sent only to Microsoft, Xbox Live and Minecraft's own
services. Servers you join see your player name and ID, not your sign-in. This project has no server of its own, but
Horizon's extras, such as [cosmetics](docs/cosmetics.md), can send player IDs to Horizon's service.

## Mods

The home screen's Mods page lists Horizon's own mods and downloads them. The list is signed by Horizon, and each
file is checked against it. Only mods without code of their own are offered, such as new blocks, items and
structures: the others have to be built on a computer, or haven't been tried on a PS4 yet.

Horizon does not run Java, so Fabric mods will not run as they are. It can convert what a mod carries as data, such
as world generation, blocks, items, recipes and textures. The Mods page does that for Fabric mods from
[Modrinth](https://modrinth.com): your console downloads the author's own file and converts it, or uses it as a data
pack for new worlds when it reshapes the game's own landscapes. This project doesn't hand out anyone's mod. Performance mods, libraries and mods made mostly of code can't work this way.

Because some converted mods stop the game from starting, the page only offers
[those that were tried](crates/horizon-game/src/mod_store/modrinth.json) in a world on a PC, in exactly that version:
100 for now, mostly structures and landscapes. `tools/modrinth_mods.py` tries more.

The same page has shader packs from Modrinth, again only [those that were tried](crates/horizon-game/src/mod_store/shaders.json)
on a PC (`tools/modrinth_shaders.py`). They go into `shaderpacks`; pick one in the game under Options, Video Settings,
Shaders, Shader Packs.

Horizon mods made of code (`.hmod` files with a `mod.wasm`) aren't offered for download. Copied into `horizon-mods`,
they should run through an interpreter, as they did on a PC. No console has tried that yet, and a mod has to be built
for the version of Horizon this port is based on.

## Building

You need Linux on x86-64 with `clang`, `lld` and `ar`. The build expects these in `.ps4-sdk/`, which git ignores:

| Folder | Contents |
|---|---|
| `.ps4-sdk/orbis-sdk-v1/` | The `orbis-sdk-v1` bundle from [orbis-ports](https://github.com/orbis-ports): the OpenOrbis toolchain, orbis-compat and Mesa |
| `.ps4-sdk/rustup/`, `.ps4-sdk/cargo/` | A nightly Rust toolchain with the `rust-src` component |
| `.ps4-sdk/lib/libps4-vkloader.a` | The Vulkan loader library |
| `.ps4-sdk/openssl11/lib/` | `libssl.so.1.1` and `libcrypto.so.1.1`, for packaging only |
| `.ps4-sdk/modules/` | OpenOrbis v0.5.4's stub modules from its `samples/piglet`: `sce_module/libc.prx`, `sce_module/libSceFios2.prx` and `sce_sys/about/right.sprx`. The SDK says packages need them. For mods made of code, also `horizon-wasm-std.wasm`, which `cargo horizon-mod wasm-std` makes |

There is no setup script for this folder yet. With it in place:

```sh
ps4/build.sh --hello   # a notification and nothing else, to test packaging
ps4/build.sh --smoke   # the small toolchain test
ps4/build.sh           # the game
JOBS=2 ps4/build.sh    # fewer compilers at once, for a PC that lags or runs out of memory
```

Add `--pkg` to make an installable package as well. The results go to `.local/ps4-out/`.

For a package that can download the game files, put the facts archive (see
[preparing without Java](docs/prepare-without-java.md)) at `.local/horizon-facts-26.3.zip`. Packages sign in
through this project's own Azure app, which Mojang approved. A fork of this project sets
`HORIZON_PS4_MSA_CLIENT_ID` to its own app's ID; Horizon's ID is [not for ports](docs/forking.md).

Try the hello app and then the smoke test on a console first. The smoke test checks files, threads, memory and
graphics one by one, shows each step on the screen, and writes it to `/data/horizon/logs/smoke.txt`.

On the console, the game keeps its worlds, settings and resources in `/data/horizon`.

## Where things are

| Path | What it is |
|---|---|
| [`crates/horizon-ps4`](crates/horizon-ps4) | Controller, sound, sign-in, downloads and start-up settings for the PS4 |
| [`crates/horizon-ps4-app`](crates/horizon-ps4-app) | The program itself, and the signed list of mods |
| [`ps4/shim`](ps4/shim) | The C layer between Rust and the console's system libraries |
| [`ps4/build.sh`](ps4/build.sh), [`ps4/orbis-cc.sh`](ps4/orbis-cc.sh), [`ps4/orbis-ld.sh`](ps4/orbis-ld.sh) | Build, C compiler and link scripts |
| [`ps4/smoke`](ps4/smoke) | The toolchain test |
| [`ps4/branding`](ps4/branding) | The logo and the script that draws it |
| [`third_party/winit`](third_party/winit) | The windowing library, with a PS4 backend |

The rest is Horizon itself. See its [architecture notes](docs/architecture.md) and [developer docs](docs/README.md).

## Credits

- [Horizon](https://github.com/horizon-rust/horizon), founded by Ludovic Marie and built by the Horizon Team and
  [its contributors](https://github.com/horizon-rust/horizon/graphs/contributors). Please don't report problems
  with this port to them.
- [OpenOrbis](https://github.com/OpenOrbis), [orbis-ports](https://github.com/orbis-ports) and
  [Mesa](https://www.mesa3d.org), whose work makes native PS4 homebrew like this possible.

## Licence

Horizon is released under the [GNU LGPL, version 3 or later](LICENSE), with earlier code also available under the
[MIT licence](LICENSES/MIT.txt). Dependencies keep their own licences: see the [notices](THIRD_PARTY_NOTICES.md).
The PS4's memory allocator (`ps4/shim/horizon_malloc.c`) is from musl, under the MIT licence.
The PS4 SDK is not part of this repository and has its own terms, including GPL-3.0 parts that are used when linking.

<sub><b>NOT AN OFFICIAL MINECRAFT PRODUCT. NOT APPROVED BY OR ASSOCIATED WITH MOJANG OR MICROSOFT.</b>
This is an unofficial project, not made or endorsed by the Horizon Team, and not affiliated with or approved by
Sony Interactive Entertainment, Mojang or Microsoft. "PS4" and "PlayStation" are trademarks of Sony Interactive
Entertainment. Minecraft is a trademark of Mojang Synergies AB; its code and assets belong to Mojang and
Microsoft.</sub>
