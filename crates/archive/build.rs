//! Puts the icon in the program.
fn main() {
    println!("cargo:rerun-if-changed=arhive.rc");
    println!("cargo:rerun-if-changed=assets/arhive.ico");
    let _ = embed_resource::compile("arhive.rc", embed_resource::NONE);
}
