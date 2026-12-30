//! Compiles the window (`ui/helper.slint`).

fn main() {
    if let Err(error) = slint_build::compile("ui/helper.slint") {
        eprintln!("could not compile ui/helper.slint: {error}");
        std::process::exit(1);
    }
}
