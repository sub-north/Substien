# Substien

Substien is a Windows x64 compatibility layer based on CNF-Larp and VIctory. It brings together fixes for shader warm-up, texture streaming, Direct3D 12 synchronization, audio, and shutdown.

This source preview builds a standalone `larp.exe` for inspecting and translating supported title files. Game execution is disabled in this preview.

## Build 9 source update

- Reuse stencil copy footprints and borrow existing mip layouts for whole-texture detiling.
- Keep raw-memory descriptor records with their owning heap to protect the bookkeeping when heaps are retired.
- Experimental options add a background texture preparation deadline, bounded waits for previously presented planes, a bounded reserve of prior graphics pipelines, and release of idle graphics shader bytecode. The default rendering policies remain in place unless these options are enabled.
- `larp warm --used` precompiles previously requested pipelines on native Windows from a compatible local cache. It requires existing pipeline recipes, shader data and prior-use records in `LARP_CACHE_DIR`. Use the same console and card-memory profile as the original capture. Set `LARP_SHADER_REPLACE` to the matching local replacement-shader folder, or to an existing empty folder if the original capture used no replacements. This source preview ships no replacement shaders. The command writes generated caches locally and runs without loading or executing the title.

## Build 8 source update

- DirectStorage retries selected temporary file-read errors with bounded backoff. Requests keep their original order and complete once.
- Set `LARP_DXC_JOBS` to raise the parallel replacement-shader compiler limit when building a tree with replacement shader sources. The default is one worker, and large shaders still compile one at a time.

## Build

On Windows 10 or 11, install Rust and the Visual Studio C++ Build Tools with a Windows SDK. The repository pins the Rust toolchain.

```powershell
cargo build --locked --release -p larp
.\target\release\larp.exe run --help
```

The build works without a BCPack table. If a decoder needs it, set `LARP_BCPACK_TABLES` to the path of your local table.

## Licence and credits

Substien is licensed under [GPL-3.0-or-later](LICENSE). See [credits and notices](CREDITS.md) for upstream authorship and third-party terms.
