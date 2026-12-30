//! Puts the icon in the program.
fn main() {
    println!("cargo:rerun-if-changed=copii.rc");
    println!("cargo:rerun-if-changed=assets/copii.ico");
    let _ = embed_resource::compile("copii.rc", embed_resource::NONE);
}
