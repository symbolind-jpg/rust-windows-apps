//! Puts the icon in the program.
fn main() {
    println!("cargo:rerun-if-changed=reportofon.rc");
    println!("cargo:rerun-if-changed=assets/reportofon.ico");
    let _ = embed_resource::compile("reportofon.rc", embed_resource::NONE);
}
