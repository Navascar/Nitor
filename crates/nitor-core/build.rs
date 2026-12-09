//! Збирає переклади `lang/en/*.tsv` в один файл для `i18n.rs`.

fn main() {
    let dir = std::path::Path::new("lang/en");
    println!("cargo:rerun-if-changed={}", dir.display());
    let mut files: Vec<_> = std::fs::read_dir(dir).map(|d| d.flatten().map(|e| e.path()).collect()).unwrap_or_default();
    files.retain(|p| p.extension().is_some_and(|x| x == "tsv"));
    files.sort();
    let mut out = String::new();
    for p in files {
        println!("cargo:rerun-if-changed={}", p.display());
        out += &std::fs::read_to_string(&p).unwrap();
        out.push('\n');
    }
    std::fs::write(std::path::Path::new(&std::env::var("OUT_DIR").unwrap()).join("en.tsv"), out).unwrap();
}
