fn main() {
    slint_build::compile("ui/app.slint").expect("failed to compile Slint UI");

    // Embed the same icon used by the Slint window into the Windows
    // executable. Other platforms do not need a linker resource, and `winres`
    // is only a Windows build-dependency.
    #[cfg(windows)]
    {
        let mut resource = winres::WindowsResource::new();
        resource.set_icon("../../assets/app-icon.ico");
        resource.compile().expect("failed to embed RustCraft app icon");
    }
}
