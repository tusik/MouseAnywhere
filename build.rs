fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=assets/MouseAnywhere.ico");
        winresource::WindowsResource::new()
            .set_icon("assets/MouseAnywhere.ico")
            .set("FileDescription", "MouseAnywhere")
            .set("ProductName", "MouseAnywhere")
            .compile()
            .expect("could not embed the MouseAnywhere executable icon");
    }
}
