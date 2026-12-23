// Minimal C ABI around the jpegli encoder. imag2 loads the resulting DLL
// lazily with libloading; no C++ types or CRT objects cross the boundary.
//
// The bridge only encodes tightly packed 8-bit RGB scanlines. Decoding, pixel
// operations, colour management, metadata and verification stay in libvips.

#include <csetjmp>
#include <cstdio>
#include <cstdlib>
#include <cstring>

#include "lib/jpegli/encode.h"

namespace {

thread_local char last_error[256] = {0};

void clear_error() { last_error[0] = '\0'; }

void set_error(const char* message) {
  if (message == nullptr) {
    message = "unknown jpegli error";
  }
  std::strncpy(last_error, message, sizeof(last_error) - 1);
  last_error[sizeof(last_error) - 1] = '\0';
}

struct ErrorManager {
  jpeg_error_mgr pub;
  std::jmp_buf jump;
};

// jpegli's default error_exit calls exit(); replace it so a bad input can
// never terminate the host process.
void on_error_exit(j_common_ptr cinfo) {
  auto* manager = reinterpret_cast<ErrorManager*>(cinfo->err);
  char message[JMSG_LENGTH_MAX] = {0};
  (*cinfo->err->format_message)(cinfo, message);
  set_error(message);
  std::longjmp(manager->jump, 1);
}

void on_output_message(j_common_ptr) {}
void on_emit_message(j_common_ptr, int) {}

}  // namespace

extern "C" {

#define IMAG2_JPEGLI_EXPORT __declspec(dllexport)

// Bump when a signature or semantic in this bridge changes.
IMAG2_JPEGLI_EXPORT unsigned int imag2_jpegli_bridge_abi(void) { return 1; }

// Version of the statically linked jpegli encoder (lib/CMakeLists.txt).
IMAG2_JPEGLI_EXPORT const char* imag2_jpegli_version(void) { return "0.12.0"; }

// Message for the most recent failure on the calling thread; never null.
IMAG2_JPEGLI_EXPORT const char* imag2_jpegli_last_error(void) { return last_error; }

// Frees a buffer returned by imag2_jpegli_encode_rgb8.
IMAG2_JPEGLI_EXPORT void imag2_jpegli_free(void* buffer) { std::free(buffer); }

// Encodes width * height RGB8 pixels (3 bytes per pixel, no padding) into a
// JPEG byte stream allocated by jpegli. Returns 0 on success and stores the
// buffer in *out / *out_len; the caller releases it with imag2_jpegli_free.
// Returns non-zero on failure; imag2_jpegli_last_error() has the reason.
IMAG2_JPEGLI_EXPORT int imag2_jpegli_encode_rgb8(const unsigned char* rgb, size_t rgb_len,
                                                 unsigned int width, unsigned int height,
                                                 int quality, unsigned char** out,
                                                 size_t* out_len) {
  clear_error();
  if (out != nullptr) {
    *out = nullptr;
  }
  if (out_len != nullptr) {
    *out_len = 0;
  }
  if (rgb == nullptr || out == nullptr || out_len == nullptr) {
    set_error("invalid argument");
    return 1;
  }
  if (width == 0 || height == 0 || width > 65535 || height > 65535) {
    set_error("unsupported image dimensions");
    return 2;
  }
  if (quality < 1 || quality > 100) {
    set_error("quality must be 1..100");
    return 3;
  }
  const size_t stride = static_cast<size_t>(width) * 3;
  if (rgb_len < stride * height) {
    set_error("RGB buffer is smaller than width * height * 3");
    return 4;
  }

  jpeg_compress_struct cinfo;
  ErrorManager manager;
  std::memset(&cinfo, 0, sizeof(cinfo));
  std::memset(&manager, 0, sizeof(manager));
  cinfo.err = jpegli_std_error(&manager.pub);
  manager.pub.error_exit = on_error_exit;
  manager.pub.output_message = on_output_message;
  manager.pub.emit_message = on_emit_message;

  unsigned char* volatile buffer = nullptr;
  unsigned long volatile buffer_size = 0;
  if (setjmp(manager.jump) != 0) {
    jpegli_destroy_compress(&cinfo);
    if (buffer != nullptr) {
      std::free(const_cast<unsigned char*>(buffer));
    }
    return 5;
  }

  jpegli_CreateCompress(&cinfo, JPEG_LIB_VERSION, sizeof(jpeg_compress_struct));
  jpegli_mem_dest(&cinfo, const_cast<unsigned char**>(&buffer),
                  const_cast<unsigned long*>(&buffer_size));
  cinfo.image_width = width;
  cinfo.image_height = height;
  cinfo.input_components = 3;
  cinfo.in_color_space = JCS_RGB;
  jpegli_set_defaults(&cinfo);
  jpegli_set_quality(&cinfo, quality, TRUE);
  jpegli_start_compress(&cinfo, TRUE);
  while (cinfo.next_scanline < cinfo.image_height) {
    JSAMPROW row = const_cast<JSAMPROW>(rgb + static_cast<size_t>(cinfo.next_scanline) * stride);
    jpegli_write_scanlines(&cinfo, &row, 1);
  }
  jpegli_finish_compress(&cinfo);
  jpegli_destroy_compress(&cinfo);
  *out = const_cast<unsigned char*>(buffer);
  *out_len = static_cast<size_t>(buffer_size);
  return 0;
}

}  // extern "C"
