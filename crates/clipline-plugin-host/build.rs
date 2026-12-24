fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    // This sidecar must also run on Windows without the VC++ redistributable.
    static_vcruntime::metabuild();
}
