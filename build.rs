use std::{env, fs, path::Path};

fn main() {
    println!("cargo:rerun-if-env-changed=DFLOW_RELEASE");
    let version = env!("CARGO_PKG_VERSION");
    let release = env::var("DFLOW_RELEASE").as_deref() == Ok("1");
    let suffix = if release { "" } else { "-dev" };
    let display_version = format!("{version}{suffix}");
    println!("cargo:rustc-env=DFLOW_VERSION={display_version}");
    println!("cargo:rerun-if-changed=assets/dflow.rc");
    println!("cargo:rerun-if-changed=assets/dflow.manifest");
    println!("cargo:rerun-if-changed=assets/dflow.ico");
    println!("cargo:rerun-if-changed=assets/dflow-tray.ico");
    println!("cargo:rerun-if-changed=assets/dflow-notes.rc");
    println!("cargo:rerun-if-changed=assets/dflow-notes.ico");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let numeric_version = format!("{},0", version.replace('.', ","));
        let root = env::var("CARGO_MANIFEST_DIR").expect("missing manifest directory");
        let out = env::var_os("OUT_DIR").expect("missing output directory");
        for (bin, name, description) in [
            ("dflow", "DFlow", "DFlow voice dictation"),
            ("dflow-notes", "DFlow Notes", "DFlow terminal note editor"),
        ] {
            let resource = format!(
                r#"#include "{root}/assets/{bin}.rc"

1 VERSIONINFO
FILEVERSION {numeric_version}
PRODUCTVERSION {numeric_version}
FILEOS 0x40004
FILETYPE 1
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040904B0"
        BEGIN
            VALUE "FileVersion", "{display_version}"
            VALUE "ProductVersion", "{display_version}"
            VALUE "ProductName", "{name}"
            VALUE "FileDescription", "{description}"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x0409, 1200
    END
END
"#,
                root = root.replace('\\', "/"),
            );
            let path = Path::new(&out).join(format!("{bin}.rc"));
            fs::write(&path, resource).expect("could not write version resources");
            embed_resource::compile_for(&path, [bin], embed_resource::NONE)
                .manifest_required()
                .expect("could not embed executable resources");
        }
    }
}
