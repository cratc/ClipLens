fn main() {
    // Embedded frontend (../ui) is baked in by tauri::generate_context!; rebuild when it changes.
    println!("cargo:rerun-if-changed=../ui");
    tauri_build::build()
}
