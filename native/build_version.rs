//! The release baseline used for version comparisons. Dev cuts carry their exact
//! commit separately. Plain Cargo builds and release.yml use the package version.
pub const VERSION: &str = match option_env!("BACKPLANE_DEV_VERSION") {
    Some(v) if !v.is_empty() => v,
    _ => env!("CARGO_PKG_VERSION"),
};
/// Whether this build may replace itself with a published release. One built with `BACKPLANE_BUILD_NO_UPDATE=1` never does: a build of a
/// fork, say, whose own work the next release would take away. It says "off", as `BACKPLANE_NO_UPDATE=1` at run time does.
pub const SELF_UPDATE: bool = match option_env!("BACKPLANE_BUILD_NO_UPDATE") { Some(v) => !matches!(v.as_bytes(), b"1"), None => true };
