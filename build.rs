fn main() {
    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=bridge");
        let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
        let target = std::env::var("TARGET").unwrap();
        assert_eq!(
            target, "x86_64-pc-windows-msvc",
            "CP Player Bridge requires Windows x64 MSVC"
        );
        let status = std::process::Command::new(std::env::var_os("RUSTC").unwrap())
            .args([
                "--edition=2021",
                "--crate-type=cdylib",
                "--crate-name=cp_player_bridge",
                "-Cpanic=abort",
                "-Copt-level=2",
                "-Cdebuginfo=0",
                "--target",
                &target,
                "bridge/lib.rs",
                "-o",
            ])
            .arg(out.join("cp-player-bridge.dll"))
            .status()
            .expect("build CP Player Bridge");
        assert!(status.success(), "CP Player Bridge build failed");
        println!("cargo:rerun-if-changed=assets/cp-player.ico");
        winresource::WindowsResource::new()
            .set_icon_with_id("assets/cp-player.ico", "101")
            .set("ProductName", "CP Player")
            .set("FileDescription", "CP Player")
            .compile()
            .expect("Windows SDK resource compiler failed");
    }
}
