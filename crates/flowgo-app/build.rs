fn main() {
    println!("cargo:rerun-if-changed=flowgo.rc");
    println!("cargo:rerun-if-changed=assets/flowgo.ico");
    embed_resource::compile("flowgo.rc", embed_resource::NONE)
        .manifest_required()
        .expect("compile flowGo icon resource");
}
