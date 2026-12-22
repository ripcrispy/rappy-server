//! On Windows, embed the icon (assets/rappy-server.rc) in both programs: Explorer shows it, the tray loads it.

fn main() {
    println!("cargo:rerun-if-changed=assets/rappy-server.rc");
    println!("cargo:rerun-if-changed=assets/rappy-server.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile("assets/rappy-server.rc", embed_resource::NONE)
            .manifest_optional()
            .expect(
                "cannot compile the Windows icon resource (rc.exe from the Windows SDK is needed)",
            );
    }
}
