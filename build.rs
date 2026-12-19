fn main() {
    println!("cargo:rerun-if-changed=app.rc");
    println!("cargo:rerun-if-changed=assets/timer.ico");
    embed_resource::compile("app.rc", embed_resource::NONE);
}
