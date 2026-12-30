//! Puts the icon in the program.
fn main() {
    println!("cargo:rerun-if-changed=birou.rc");
    println!("cargo:rerun-if-changed=assets/birou.ico");
    let _ = embed_resource::compile("birou.rc", embed_resource::NONE);
}
