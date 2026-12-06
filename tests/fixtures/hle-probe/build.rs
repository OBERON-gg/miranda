fn main() {
    println!("cargo:rustc-link-arg-cdylib=/DELAYLOAD:miranda-probe-delayed.dll");
    println!("cargo:rustc-link-lib=delayimp");
}
