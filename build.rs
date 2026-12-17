fn main() {
    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=assets/cp-player.ico");
        winresource::WindowsResource::new()
            .set_icon_with_id("assets/cp-player.ico", "101")
            .set("ProductName", "CP Player")
            .set("FileDescription", "CP Player")
            .compile()
            .expect("Windows SDK resource compiler failed");
    }
}
