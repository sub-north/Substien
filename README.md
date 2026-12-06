# Substien

Substien is a Windows x64 compatibility layer based on CNF-Larp and VIctory. It brings together fixes for shader warm-up, texture streaming, Direct3D 12 synchronization, audio, and shutdown.

This source preview builds a standalone `larp.exe` for inspecting and translating supported title files. Game execution is disabled in this preview.

## Build

On Windows 10 or 11, install Rust and the Visual Studio C++ Build Tools with a Windows SDK. The repository pins the Rust toolchain.

```powershell
cargo build --locked --release -p larp
.\target\release\larp.exe run --help
```

The build works without a BCPack table. If a decoder needs it, set `LARP_BCPACK_TABLES` to the path of your local table.

## Licence and credits

Substien is licensed under [GPL-3.0-or-later](LICENSE). See [credits and notices](CREDITS.md) for upstream authorship and third-party terms.
