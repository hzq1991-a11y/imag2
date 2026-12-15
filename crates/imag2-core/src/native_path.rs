use std::path::PathBuf;

/// Apply native separators at filesystem boundaries, before joining paths or
/// reporting them. No filesystem access, lossy Unicode conversion or resolution
/// of `..`. Keep manifest entries and URLs in their original portable form.
pub fn native_path(path: impl Into<PathBuf>) -> PathBuf {
    let path = path.into();
    #[cfg(windows)]
    if path.as_os_str().as_encoded_bytes().contains(&b'/') {
        use std::os::windows::ffi::{OsStrExt, OsStringExt};
        // Leave URL-like user input alone. A single letter is a drive prefix.
        if path.to_str().is_some_and(|s| {
            s.split_once("://")
                .is_some_and(|(scheme, _)| scheme.len() > 1 && !scheme.contains(['/', '\\', ':']))
        }) {
            return path;
        }
        let mut units: Vec<_> = path.as_os_str().encode_wide().collect();
        for unit in &mut units {
            if *unit == b'/' as u16 {
                *unit = b'\\' as u16;
            }
        }
        return std::ffi::OsString::from_wide(&units).into();
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_path_keeps_non_path_text_and_platform_semantics() {
        let url = "https://example.invalid/a/b?test=1";
        assert_eq!(native_path(url).as_os_str(), url);
        #[cfg(not(windows))]
        assert_eq!(native_path(r"a\b/c").as_os_str(), r"a\b/c");
        #[cfg(windows)]
        for (input, expected) in [
            (r"C:/相册\图片/🌅.png", r"C:\相册\图片\🌅.png"),
            (r"//server/share\file", r"\\server\share\file"),
            (r"\\?\UNC\server\share/dir", r"\\?\UNC\server\share\dir"),
            (r"\\?\C:\相册/dir", r"\\?\C:\相册\dir"),
            (r"./dir\../", r".\dir\..\"),
        ] {
            // Path equality would hide mixed separators on Windows.
            assert_eq!(native_path(input).as_os_str(), expected);
        }
    }

    #[cfg(windows)]
    #[test]
    fn native_path_preserves_unpaired_surrogates() {
        use std::os::windows::ffi::OsStringExt;
        let raw = |sep: u8| std::ffi::OsString::from_wide(&[0xd800, sep as u16, 0xdfff]);
        assert_eq!(native_path(raw(b'/')).as_os_str(), raw(b'\\'));
    }
}
