# Native dependencies

Runtime DLLs are not stored in the source repository. The Windows release archive includes the pinned prebuilt runtimes under `third_party/`, including libvips 8.19.0 x64 All, libjxl 0.13.0, and the HEIC verification libraries. Source builds can install user-scoped runtime archives with `imag2 deps --install` after building the CLI; on Windows the default destination is `%LOCALAPPDATA%\imag2\runtime`.

This directory includes:

- `dependencies.lock.json`: exact runtime versions, release URLs, SHA-256 hashes, and source references.
- `nv-codec-headers/`: NVIDIA headers used when compiling the optional native bridge, with their embedded MIT notices.
- `libvpl/`: Intel oneVPL headers and MIT license used at build time.
- `licenses/`: copies of the primary third-party license texts.

See [THIRD_PARTY_NOTICES.md](../THIRD_PARTY_NOTICES.md) for component licenses and [SOURCE-OFFER.md](../SOURCE-OFFER.md) for exact upstream source information. The release archive's `licenses/` directory and `third_party/libvips-all-8.19.0/vips-dev-8.19/versions.json` contain additional notices and transitive versions.
