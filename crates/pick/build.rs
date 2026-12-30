//! Puts the icon in the program.
fn main() {
    println!("cargo:rerun-if-changed=alege.rc");
    println!("cargo:rerun-if-changed=assets/alege.ico");
    let _ = embed_resource::compile("alege.rc", embed_resource::NONE);
}
