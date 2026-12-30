//! Puts the icon in the program.
fn main() {
    println!("cargo:rerun-if-changed=notite.rc");
    println!("cargo:rerun-if-changed=assets/notite.ico");
    let _ = embed_resource::compile("notite.rc", embed_resource::NONE);
}
