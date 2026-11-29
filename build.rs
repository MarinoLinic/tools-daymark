fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon("assets/daymark.ico");
        resource
            .set("ProductName", "Daymark")
            .set("FileDescription", "Daymark local activity tracker");
        if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("gnu") {
            resource.set_windres_path("windres");
            resource.set_ar_path("ar");
        }
        resource.compile().expect("compile application icon");
    }
}
