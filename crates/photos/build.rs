//! Puts the icon in the program.
fn main() {
    println!("cargo:rerun-if-changed=poze.rc");
    println!("cargo:rerun-if-changed=assets/poze.ico");
    let _ = embed_resource::compile("poze.rc", embed_resource::NONE);
}
