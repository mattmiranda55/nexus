fn main() {
    // `migrations!` reads this folder, which Cargo doesn't know about.
    println!("cargo::rerun-if-changed=database/migrations");
}
