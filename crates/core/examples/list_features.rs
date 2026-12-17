fn main() {
    for index in 0..armuser_core::feature_count() {
        if let Some(name) = armuser_core::feature_name(index) {
            println!("{name}");
        } else {
            std::process::exit(1);
        }
    }
}
