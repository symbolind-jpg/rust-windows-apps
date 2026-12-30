//! Puts the icon in the program.
fn main() {
    println!("cargo:rerun-if-changed=fonturi.rc");
    println!("cargo:rerun-if-changed=assets/fonturi.ico");
    let _ = embed_resource::compile("fonturi.rc", embed_resource::NONE);
}
