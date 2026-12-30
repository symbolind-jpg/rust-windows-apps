//! Puts the icon in the program.
fn main() {
    println!("cargo:rerun-if-changed=zile.rc");
    println!("cargo:rerun-if-changed=assets/zile.ico");
    let _ = embed_resource::compile("zile.rc", embed_resource::NONE);
}
