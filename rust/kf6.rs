use std::path::PathBuf;
/// The folder KDE Frameworks 6 keep their headers in, such as
/// /usr/include/KF6, found through KCoreAddons' pkg-config file unless
/// KF6_INCLUDE_DIR names it.
pub fn kf6_include_root() -> PathBuf {
    println!("cargo::rerun-if-env-changed=KF6_INCLUDE_DIR");
    if let Some(dir) = std::env::var_os("KF6_INCLUDE_DIR") {
        return PathBuf::from(dir);
    }
    let from_pkg_config = std::process::Command::new("pkg-config")
        .args(["--cflags-only-I", "KF6CoreAddons"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| {
            String::from_utf8(output.stdout)
                .expect("pkg-config prints UTF-8")
                .split_whitespace()
                .filter_map(|flag| flag.strip_prefix("-I"))
                .find(|dir| dir.ends_with("KCoreAddons"))
                .and_then(|dir| PathBuf::from(dir).parent().map(PathBuf::from))
        });
    // Debian and Ubuntu ship no pkg-config file for KCoreAddons.
    let root = from_pkg_config.unwrap_or_else(|| PathBuf::from("/usr/include/KF6"));
    assert!(
        root.join("KCoreAddons").is_dir(),
        "no KDE Frameworks 6 headers in {}: install kcoreaddons, or set KF6_INCLUDE_DIR",
        root.display()
    );
    root
}
