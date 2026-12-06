# Substien

Substien is a Windows x64 compatibility layer based on CNF-Larp and VIctory. This source release includes changes to pipeline warmup, texture streaming, Direct3D 12 synchronization, audio, and shutdown. See [credits and provenance](CREDITS.md).

The build produces `larp.exe`. Substien can be used independently of Sub Launch.

## Build

Use Windows 10 or 11, the Rust toolchain pinned in this repository, and the Visual Studio C++ build tools with a Windows SDK. From the repository root, run:

```powershell
cargo build --locked --release -p larp
.	arget
eleaselarp.exe run --help
```

The preview supports inspection and translation using files you are entitled to use. Title execution is unavailable because game-derived runtime adaptations were removed. The decoder still supports a user-supplied local BCPack table for code paths that need it.

```powershell
$env:LARP_BCPACK_TABLES = 'D:local-datacpack-tables.bin'
.	arget
eleaselarp.exe run 'D:your-titlegame_scarlett_master.exe' --console series-x
```

This repository distributes source only. Game files, title-derived replacement shaders and runtime routines, recorded pipeline catalogues, compiled caches, and the BCPack table stay local. The public source therefore differs from the private playtest configuration. The runner builds without those inputs, and the preview does not launch the game.

## Licence

[GPL-3.0-or-later](LICENSE). Bundled third-party files retain their own copyright notices and licence terms. See [CREDITS.md](CREDITS.md) for details.
