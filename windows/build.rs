//! Compiles the window (`ui/helper.slint`) and embeds the icon and the application manifest
//! (common controls v6, per-monitor DPI awareness).

fn main() {
    println!("cargo:rerun-if-changed=res/app.rc");
    println!("cargo:rerun-if-changed=res/app.manifest");
    println!("cargo:rerun-if-changed=res/helper.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    if let Err(error) = slint_build::compile("ui/helper.slint") {
        eprintln!("could not compile ui/helper.slint: {error}");
        std::process::exit(1);
    }
    if let Err(error) =
        embed_resource::compile("res/app.rc", embed_resource::NONE).manifest_required()
    {
        eprintln!("could not embed res/app.rc: {error}");
        std::process::exit(1);
    }
}
