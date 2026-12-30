//! Puts the icon in the program.
fn main() {
    println!("cargo:rerun-if-changed=biletele.rc");
    println!("cargo:rerun-if-changed=assets/biletele.ico");
    let _ = embed_resource::compile("biletele.rc", embed_resource::NONE);
}
