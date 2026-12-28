fn main() {
    let src = std::path::Path::new("grammar/src");
    cc::Build::new()
        .include(src)
        .file(src.join("parser.c"))
        .file(src.join("scanner.c"))
        // Slower than the compilation, on a generated parser.
        .warnings(false)
        .compile("tree-sitter-rpmspec");
    println!("cargo:rerun-if-changed=grammar/src");
}
