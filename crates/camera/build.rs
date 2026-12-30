//! Puts the icon in the program.
fn main() {
    println!("cargo:rerun-if-changed=vizor.rc");
    println!("cargo:rerun-if-changed=assets/vizor.ico");
    let _ = embed_resource::compile("vizor.rc", embed_resource::NONE);
}
