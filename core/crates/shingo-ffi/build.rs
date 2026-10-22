fn main() {
    // Without a soname the executable would record the absolute build path.
    println!("cargo:rustc-cdylib-link-arg=-Wl,-soname,libshingocore.so");
}
