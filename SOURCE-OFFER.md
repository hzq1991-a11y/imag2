# Third-party source availability

The Windows release archive distributes unmodified prebuilt third-party libraries together with imag2. The imag2 source code is available in this repository and in the GitHub source archives for the corresponding release tag.

The exact binary versions and upstream release URLs are recorded in [`third_party/dependencies.lock.json`](third_party/dependencies.lock.json). The versions of components inside libvips are recorded in `third_party/libvips-all-8.19.0/vips-dev-8.19/versions.json` in the release archive. License texts are included in the archive under `licenses/` and the component directories.

Exact upstream source archives for the primary components:

* libvips 8.19.0: https://github.com/libvips/libvips/releases/download/v8.19.0/vips-8.19.0.tar.xz
  * Windows build recipe and its pinned transitive sources: https://github.com/libvips/build-win64-mxe (tag/release corresponding to 8.19.0)
  * SHA-256 of the libvips source archive: `a2eb91459bd12bbe25c5a76e186efb410f56291bec4b8939a40f80228c153464`
* libjxl 0.13.0: https://github.com/libjxl/libjxl/tree/v0.13.0 and the source archive recorded in `dependencies.lock.json`
* jpegli 0.12.0: https://github.com/google/jpegli/commit/c7d342c25d3587ac0110c915989ad94f414b6c8d (with the pinned Highway commit 271a9a0ed9de1232d9117f1572c3fe28f8542ec1, libjpeg-turbo commit 8ecba3647edb6dd940463fedf38ca33a8e2a73d1 and Little CMS commit 5176347635785e53ee5cee92328f76fda766ecc6 recorded in `dependencies.lock.json`); the imag2 bridge is `third_party/jpegli-bridge/`
* little cms 2.20: https://github.com/mm2/Little-CMS/releases/tag/lcms2.20
* libheif 1.23.7: https://github.com/strukturag/libheif/releases/tag/v1.23.7
* libde265 1.1.3: https://github.com/strukturag/libde265/releases/tag/v1.1.3
* libvpl 2.17.0 headers: https://github.com/intel/libvpl/tree/v2.17.0
* nv-codec-headers n13.1.15.0: https://github.com/FFmpeg/nv-codec-headers/tree/n13.1.15.0
* Compact ICC Profiles: https://github.com/saucecontrol/Compact-ICC-Profiles/tree/bdd84663061bc4ae95ca70decff54f581e27f702

For libraries included in the libvips x64 All bundle, the exact versions are listed in its `versions.json`; their corresponding source code is available from each upstream project at that version and from the libvips Windows build recipes above.

Written source offer: for at least three years after publication of a release, the maintainer will provide, on request through the repository's GitHub Issues, a machine-readable copy of the corresponding source code for any third-party binary included in that release, at no charge beyond the cost of transmission. Requests should identify the release tag and component.
