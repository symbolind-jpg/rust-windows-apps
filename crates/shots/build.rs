//! Puts the icon in the program.
fn main() {
    println!("cargo:rerun-if-changed=capturi.rc");
    println!("cargo:rerun-if-changed=assets/capturi.ico");
    let _ = embed_resource::compile("capturi.rc", embed_resource::NONE);
}
