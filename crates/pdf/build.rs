//! Puts the icon in the program.
fn main() {
    println!("cargo:rerun-if-changed=pdfuri.rc");
    println!("cargo:rerun-if-changed=assets/pdfuri.ico");
    let _ = embed_resource::compile("pdfuri.rc", embed_resource::NONE);
}
