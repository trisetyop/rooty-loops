use std::path::{Path, PathBuf};

/// File masukan: argumen ke-`index` (mulai 1), atau `example/<name>` di akar
/// repo (folder itu sengaja tidak ikut git).
pub fn input(index: usize, name: &str) -> PathBuf {
    let path = std::env::args_os()
        .nth(index)
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../example")
                .join(name)
        });
    if !path.is_file() {
        eprintln!(
            "File tidak ditemukan: {}\nBeri path-nya sebagai argumen ke-{index}, atau taruh di folder example/ dengan nama {name}.",
            path.display()
        );
        std::process::exit(1);
    }
    path
}
