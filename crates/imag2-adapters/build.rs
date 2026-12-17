fn main() {
    println!("cargo:rerun-if-changed=native");
    if std::env::var("TARGET").as_deref() != Ok("x86_64-pc-windows-msvc") {
        return;
    }
    let mut build = cc::Build::new();
    for sdk in ["nv-codec-headers", "libvpl"] {
        let dir = format!("../../third_party/{sdk}/include");
        println!("cargo:rerun-if-changed={dir}");
        build.include(dir);
    }
    for source in [
        "native/nvidia.cpp",
        "native/nvidia_jpeg_probe.cpp",
        "native/intel.cpp",
        "native/geometry_ptx.h",
        "native/variance_ptx.h",
        "native/transcode.h",
    ] {
        println!("cargo:rerun-if-changed={source}");
    }
    build
        .cpp(true)
        .std("c++17")
        .flag("/EHsc")
        .flag("/utf-8")
        .files([
            "native/nvidia.cpp",
            "native/nvidia_jpeg_probe.cpp",
            "native/intel.cpp",
        ])
        .compile("imag2_video");
}
