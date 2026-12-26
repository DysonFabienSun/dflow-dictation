fn main() {
    println!("cargo:rerun-if-changed=assets/dflow.rc");
    println!("cargo:rerun-if-changed=assets/dflow.manifest");
    println!("cargo:rerun-if-changed=assets/dflow.ico");
    println!("cargo:rerun-if-changed=assets/dflow-tray.ico");
    println!("cargo:rerun-if-changed=assets/dflow-notes.rc");
    println!("cargo:rerun-if-changed=assets/dflow-notes.ico");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile_for("assets/dflow.rc", ["dflow"], embed_resource::NONE)
            .manifest_required()
            .expect("could not embed the DFlow resources");
        embed_resource::compile_for(
            "assets/dflow-notes.rc",
            ["dflow-notes"],
            embed_resource::NONE,
        )
        .manifest_required()
        .expect("could not embed the DFlow Notes executable icon");
    }
}
