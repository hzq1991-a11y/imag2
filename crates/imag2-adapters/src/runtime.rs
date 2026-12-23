//! Shared search policy. An image's parent and the process CWD are not runtime roots.
use imag2_core::native_path;
use std::{
    env,
    path::{Path, PathBuf},
};

pub const VIPS: &str = "libvips-all-8.19.0/vips-dev-8.19/bin/libvips-42.dll";
pub const JXL: &str = "libjxl-0.13.0/x64-windows/bin/jxl.dll";
pub const HEIF: &str = "heif-verify/bin/heif.dll";
pub const JPEGLI: &str = "jpegli-0.12.0/bin/jpegli.dll";

pub fn user_root() -> Option<PathBuf> {
    env::var_os("LOCALAPPDATA")
        .map(native_path)
        .filter(|p| p.is_absolute())
        .map(|p| p.join("imag2").join("runtime"))
}

fn search_roots(exe: Option<&Path>, user: Option<PathBuf>, project: &Path) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(dir) = exe.and_then(Path::parent) {
        roots.push(native_path(dir).join("third_party"));
    }
    roots.extend(user);
    if exe.is_some_and(|p| p.starts_with(project.join("target"))) {
        roots.push(native_path(project).join("third_party"));
    }
    roots
}

pub fn roots() -> Vec<PathBuf> {
    let project = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap();
    search_roots(env::current_exe().ok().as_deref(), user_root(), project)
}

pub fn system32() -> Option<PathBuf> {
    env::var_os("SystemRoot")
        .map(native_path)
        .filter(|p| p.is_absolute())
        .map(|p| p.join("System32"))
}

pub(crate) fn system_dirs() -> impl Iterator<Item = PathBuf> {
    let paths = env::var_os("PATH").unwrap_or_default();
    system32().into_iter().chain(
        env::split_paths(&paths)
            .filter(|p| p.is_absolute())
            .map(native_path)
            .collect::<Vec<_>>(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn relocated_program_does_not_search_build_machine() {
        let project = Path::new("project");
        let user = PathBuf::from("user");
        let dirs = |exe: &str| search_roots(Some(Path::new(exe)), Some(user.clone()), project);
        assert_eq!(
            dirs("project/out/imag2.exe"),
            [PathBuf::from("project/out/third_party"), user.clone()]
        );
        assert_eq!(
            dirs("project/target/debug/deps/test.exe")[2],
            project.join("third_party")
        );
    }
}
