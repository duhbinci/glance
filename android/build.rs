fn main() {
    if let Err(error) = slint_build::compile("ui/app.slint") {
        eprintln!("failed to compile Slint interface: {error}");
        std::process::exit(1);
    }
}
