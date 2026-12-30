//! Puts the icon in the program.
fn main() {
    println!("cargo:rerun-if-changed=ceas.rc");
    println!("cargo:rerun-if-changed=assets/ceas.ico");
    let _ = embed_resource::compile("ceas.rc", embed_resource::NONE);
}
