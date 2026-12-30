//! Puts the icon in the program.
fn main() {
    println!("cargo:rerun-if-changed=forja.rc");
    println!("cargo:rerun-if-changed=assets/forja.ico");
    let _ = embed_resource::compile("forja.rc", embed_resource::NONE);
}
