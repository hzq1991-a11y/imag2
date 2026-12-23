cmake_minimum_required(VERSION 3.16...3.27)
project(imag2_jpegli_bridge LANGUAGES C CXX)

# Build only the static jpegli encoder plus the small C ABI bridge. Tools,
# tests, benchmarks, docs and the libjpeg-compatible shared library are not
# needed. The sources live in ../sources/jpegli (pinned commit, see
# third_party/dependencies.lock.json).
set(BUILD_SHARED_LIBS OFF CACHE BOOL "" FORCE)
set(BUILD_TESTING OFF CACHE BOOL "" FORCE)
set(JPEGLI_ENABLE_FUZZERS OFF CACHE BOOL "" FORCE)
set(JPEGLI_ENABLE_DEVTOOLS OFF CACHE BOOL "" FORCE)
set(JPEGLI_ENABLE_TOOLS OFF CACHE BOOL "" FORCE)
set(JPEGLI_ENABLE_JPEGLI_LIBJPEG OFF CACHE BOOL "" FORCE)
set(JPEGLI_ENABLE_DOXYGEN OFF CACHE BOOL "" FORCE)
set(JPEGLI_ENABLE_MANPAGES OFF CACHE BOOL "" FORCE)
set(JPEGLI_ENABLE_BENCHMARK OFF CACHE BOOL "" FORCE)
set(JPEGLI_ENABLE_JNI OFF CACHE BOOL "" FORCE)
set(JPEGLI_ENABLE_SJPEG OFF CACHE BOOL "" FORCE)
set(JPEGLI_ENABLE_OPENEXR OFF CACHE BOOL "" FORCE)
set(JPEGLI_ENABLE_SKCMS OFF CACHE BOOL "" FORCE)
set(JPEGLI_ENABLE_TCMALLOC OFF CACHE BOOL "" FORCE)
set(JPEGLI_ENABLE_LTO OFF CACHE BOOL "" FORCE)
set(JPEGLI_WARNINGS_AS_ERRORS OFF CACHE BOOL "" FORCE)
set(JPEGLI_BUNDLE_LIBPNG OFF CACHE BOOL "" FORCE)
set(JPEGLI_FORCE_SYSTEM_HWY OFF CACHE BOOL "" FORCE)
set(JPEGLI_FORCE_SYSTEM_LCMS2 OFF CACHE BOOL "" FORCE)
set(JPEGLI_FORCE_SYSTEM_GTEST OFF CACHE BOOL "" FORCE)

# Static CRT: the DLL has no VC++ redistributable dependency and nothing but
# raw pointers crosses the C ABI.
if(MSVC)
  set(CMAKE_MSVC_RUNTIME_LIBRARY "MultiThreaded$<$<CONFIG:Debug>:Debug>" CACHE STRING "" FORCE)
endif()

set(JPEGLI_SOURCE_DIR "${CMAKE_CURRENT_SOURCE_DIR}/../sources/jpegli" CACHE PATH "")
if(NOT EXISTS "${JPEGLI_SOURCE_DIR}/CMakeLists.txt")
  message(FATAL_ERROR "jpegli sources are missing at ${JPEGLI_SOURCE_DIR}")
endif()
add_subdirectory("${JPEGLI_SOURCE_DIR}" jpegli EXCLUDE_FROM_ALL)

add_library(imag2_jpegli SHARED imag2_jpegli.cpp)
target_compile_features(imag2_jpegli PRIVATE cxx_std_17)
target_include_directories(imag2_jpegli PRIVATE "${JPEGLI_SOURCE_DIR}")
target_link_libraries(imag2_jpegli PRIVATE jpegli-static)
set_target_properties(imag2_jpegli PROPERTIES
  OUTPUT_NAME "jpegli"
  PREFIX ""
  RUNTIME_OUTPUT_DIRECTORY "${CMAKE_BINARY_DIR}/bin"
  RUNTIME_OUTPUT_DIRECTORY_RELEASE "${CMAKE_BINARY_DIR}/bin"
  RUNTIME_OUTPUT_DIRECTORY_DEBUG "${CMAKE_BINARY_DIR}/bin"
)
