// Tesseract is C++: with the `ocr` feature the binary links the C++ runtime
// (the static libtesseract does not say so itself). As a link argument, so
// it comes after the static libraries on the linker's command line: a
// library flag would go before them, where `--as-needed` drops it.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var_os("CARGO_FEATURE_OCR").is_some() {
        println!("cargo:rustc-link-arg=-lstdc++");
    }
}
