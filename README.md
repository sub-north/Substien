# Substien

Substien is a Windows x64 compatibility layer based on CNF-Larp and VIctory. It brings together fixes for shader warm-up, texture streaming, Direct3D 12 synchronization, audio, and shutdown.

This source preview builds a standalone `larp.exe` for inspecting and translating supported title files. Game execution is disabled in this preview.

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
