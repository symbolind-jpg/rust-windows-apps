//! Puts the icon in the program.
fn main() {
    println!("cargo:rerun-if-changed=filme.rc");
    println!("cargo:rerun-if-changed=assets/filme.ico");
    let _ = embed_resource::compile("filme.rc", embed_resource::NONE);
}
