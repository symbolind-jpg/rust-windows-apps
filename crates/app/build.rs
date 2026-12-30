//! Puts the icon in the program.
fn main() {
    println!("cargo:rerun-if-changed=setari.rc");
    println!("cargo:rerun-if-changed=assets/setari.ico");
    let _ = embed_resource::compile("setari.rc", embed_resource::NONE);
}
