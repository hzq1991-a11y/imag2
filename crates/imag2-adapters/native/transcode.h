#pragma once

// Shared with hardware/native.rs. The integer affine map takes output pixel
// (u,v) to (x + xx*u + xy*v, y + yx*u + yy*v) in the decoded source.
enum Quantization : int { Standard = 0, Iq = 1, IqPlus = 2 };
struct Transcode {
    int src_hevc, dst_hevc, width, height, depth, quality, speed;
    int out_w, out_h, x, y, xx, xy, yx, yy;
    int quantization;
};
static_assert(sizeof(Transcode) == 64);
