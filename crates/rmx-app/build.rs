//! Builds rmx's icon into the Windows executable, for Explorer, the taskbar and the title bar.

fn main() {
    println!("cargo::rerun-if-changed=rmx.rc");
    println!("cargo::rerun-if-changed=../../packaging/windows/rmx.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile("rmx.rc", embed_resource::NONE).manifest_required().unwrap();
    }
}
