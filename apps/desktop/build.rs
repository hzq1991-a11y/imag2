fn main() {
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        println!("cargo:rerun-if-changed=icon.rc");
        println!("cargo:rerun-if-changed=imag2.ico");
        embed_resource::compile("icon.rc", embed_resource::NONE)
            .manifest_required()
            .expect("failed to embed imag2 Windows icon");
    }
}
