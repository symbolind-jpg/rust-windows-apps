//! Puts the icon in the program.
fn main() {
    println!("cargo:rerun-if-changed=documente.rc");
    println!("cargo:rerun-if-changed=assets/documente.ico");
    let _ = embed_resource::compile("documente.rc", embed_resource::NONE);
}
