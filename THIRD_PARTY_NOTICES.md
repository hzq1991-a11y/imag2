# Third-party notices

imag2's original source code is licensed under the GNU General Public License, version 3 or later (`GPL-3.0-or-later`). See [COPYING](COPYING). Third-party components remain under their own licenses; this project does not claim ownership of them.

## Why GPL-3.0-or-later

The complete Windows portable bundle includes the official libvips x64 All runtime, which contains copyleft components such as Poppler (`GPL-2.0-or-later`), FFTW (`GPL-2.0-or-later`), and libimagequant (`GPL-3.0-or-later`), alongside LGPL, Apache-2.0, BSD, MIT, zlib, and public-domain components. Apache-2.0 is compatible with GPLv3 but not with GPLv2-only. Therefore GPL-3.0-or-later is the compatible license that preserves the complete feature set, including PDF input through the libvips Poppler module. Separate components can still be used and redistributed under their own terms.

## Included runtime components

The release archive contains prebuilt runtime libraries and metadata from these pinned upstream distributions. The authoritative machine-readable list is [`third_party/dependencies.lock.json`](third_party/dependencies.lock.json); the complete versions of libraries inside the libvips bundle are recorded in the archive as `third_party/libvips-all-8.19.0/vips-dev-8.19/versions.json`.

| Component | Version | License / upstream terms |
| --- | --- | --- |
| imag2 | v32 | GPL-3.0-or-later |
| libvips | 8.19.0 | LGPL-2.1-or-later |
| libjxl | 0.13.0 | BSD-3-Clause; additional notices in upstream `licenses/` |
| jpegli (imag2 bridge build) | 0.12.0 | BSD-3-Clause (jpegli); bundled Highway Apache-2.0, libjpeg-turbo BSD-3-Clause, Little CMS MIT |
| Little CMS (lcms2) | 2.20 | MIT |
| libheif verify build | 1.23.7 | LGPL-3.0-or-later (library); MIT for some wrappers |
| libde265 verify build | 1.1.3 | LGPL-3.0-or-later (library); MIT for samples |
| libvpl headers | 2.17.0 | MIT |
| nv-codec-headers | n13.1.15.0 | MIT |
| Compact ICC Profiles | bdd84663061bc4ae95ca70decff54f581e27f702 | CC0-1.0 |

The release archive includes the original license and notice files under `licenses/` and the relevant `third_party/` directories. The libvips x64 All bundle additionally contains the following projects (versions as pinned in its `versions.json`): aom, archive, brotli, cairo, cfitsio, cgif, dicom, exif, expat, ffi, fftw, fontconfig, freetype, fribidi, glib, harfbuzz, heif, highway, imagemagick, imagequant, jxl, lcms, matio, mozjpeg, nifti, openexr, openjpeg, openslide, pango, pixman, png, poppler, proxy-libintl, raw (LibRaw), rsvg, sqlite, tiff, uhdr, vips, webp, xml2, zlib-ng, and zstd. Notable copyleft components include Poppler, FFTW and libimagequant; libvips, GLib, Pango, librsvg, cairo, LibRaw, libexif, libopenslide, libheif and libde265 have LGPL-family terms.

The JPEG (`jpegli`) encoder is a self-built x64 DLL from unmodified google/jpegli sources plus imag2's small C ABI bridge (`third_party/jpegli-bridge/`). It is loaded lazily on the first jpegli encode preflight; it is not loaded at startup or by other encoders. Its license texts ship beside the binary and under `licenses/jpegli/`.

The optional `ffmpeg` compatibility bridge (`imag2 deps --install --with-ffmpeg`) is **not bundled**. If a user installs it separately, its own GPL-3.0-or-later license applies.

Rust crates are compiled from the exact versions recorded in [`Cargo.lock`](Cargo.lock); each crate retains its own license and copyright notices. Their source packages are published on crates.io and linked from the lockfile.

Source acquisition instructions for the bundled components are in [SOURCE-OFFER.md](SOURCE-OFFER.md).
