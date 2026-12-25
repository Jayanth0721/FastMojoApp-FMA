//! User-facing storage path formatting.
//!
//! Android runs the backend against the app-private `files` directory. Showing
//! raw paths such as `/data/user/0/com.fastmojoapp.app/files/uploads` in the UI
//! is noisy and wraps badly on phones, so display surfaces use these helpers
//! while API/state continue to hold the real paths.

const ANDROID_APP_FILES_SUFFIX: &str = "/com.fastmojoapp.app/files";
const ANDROID_APP_ROOT_LABEL: &str = "Internal storage/FastMojoApp";
const ANDROID_INTERNAL_LABEL: &str = "Internal storage";

fn android_app_files_prefix(path: &str) -> Option<(&str, &str)> {
    if let Some(after_user) = path.strip_prefix("/data/user/") {
        let digits_len = after_user
            .bytes()
            .take_while(|b| b.is_ascii_digit())
            .count();
        if digits_len > 0 {
            let iface = &after_user[digits_len..];
            if let Some(rest) = iface.strip_prefix(ANDROID_APP_FILES_SUFFIX) {
                if rest.is_empty() || rest.starts_with('/') {
                    let prefix_len =
                        "/data/user/".len() + digits_len + ANDROID_APP_FILES_SUFFIX.len();
                    return Some((&path[..prefix_len], rest));
                }
            }
        }
    }
    let pkg_prefix = format!("/data/data{ANDROID_APP_FILES_SUFFIX}");
    if let Some(rest) = path.strip_prefix(&pkg_prefix) {
        if rest.is_empty() || rest.starts_with('/') {
            return Some((&path[..pkg_prefix.len()], rest));
        }
    }
    None
}

fn android_external_prefix(path: &str) -> Option<(&str, &str)> {
    for prefix in ["/storage/emulated/0", "/storage/self/primary", "/sdcard"] {
        if let Some(rest) = path.strip_prefix(prefix) {
            if rest.is_empty() || rest.starts_with('/') {
                return Some((&path[..prefix.len()], rest));
            }
        }
    }
    None
}

fn friendly_folder_label(segment: &str) -> &str {
    if segment.eq_ignore_ascii_case("uploads") {
        "Uploads"
    } else if segment.eq_ignore_ascii_case("converted") {
        "Converted"
    } else if segment.eq_ignore_ascii_case("vault") {
        "Vault"
    } else {
        segment
    }
}

fn raw_workspace_folder(segment: &str) -> &str {
    if segment.eq_ignore_ascii_case("Uploads") {
        "uploads"
    } else if segment.eq_ignore_ascii_case("Converted") {
        "converted"
    } else if segment.eq_ignore_ascii_case("Vault") {
        "vault"
    } else {
        segment
    }
}

/// Formats an Android app-private or emulated-storage path for display.
///
/// Non-Android paths (Windows, LAN, NAS, archive virtual paths) are returned
/// unchanged.
pub fn friendly_storage_path(path: &str) -> String {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    if let Some((_prefix, rest)) = android_app_files_prefix(trimmed) {
        let rest = rest.trim_start_matches('/');
        if rest.is_empty() {
            return ANDROID_APP_ROOT_LABEL.to_string();
        }
        let (first, tail) = match rest.split_once('/') {
            Some((first, tail)) => (first, Some(tail)),
            None => (rest, None),
        };
        let label = friendly_folder_label(first);
        return match tail {
            Some(tail) if !tail.is_empty() => {
                format!("{ANDROID_APP_ROOT_LABEL}/{label}/{tail}")
            }
            _ => format!("{ANDROID_APP_ROOT_LABEL}/{label}"),
        };
    }

    if let Some((_prefix, rest)) = android_external_prefix(trimmed) {
        let rest = rest.trim_start_matches('/');
        if rest.is_empty() {
            return ANDROID_INTERNAL_LABEL.to_string();
        }
        return format!("{ANDROID_INTERNAL_LABEL}/{rest}");
    }

    path.to_string()
}

/// Converts a friendly display value back to the real path expected by the
/// backend, using the previous raw value as the Android prefix hint.
///
/// If the user typed an arbitrary new path, it is passed through unchanged.
pub fn raw_storage_input(display: &str, previous_raw: &str) -> String {
    let previous = previous_raw.trim();
    let shown = display;

    if let Some((app_root, _)) = android_app_files_prefix(previous) {
        if shown == ANDROID_APP_ROOT_LABEL {
            return app_root.to_string();
        }
        if let Some(rest) = shown.strip_prefix(&format!("{ANDROID_APP_ROOT_LABEL}/")) {
            let (first, tail) = match rest.split_once('/') {
                Some((first, tail)) => (first, Some(tail)),
                None => (rest, None),
            };
            let raw_first = raw_workspace_folder(first);
            return match tail {
                Some(tail) if !tail.is_empty() => {
                    format!("{app_root}/{raw_first}/{tail}")
                }
                _ => format!("{app_root}/{raw_first}"),
            };
        }
        return shown.to_string();
    }

    if let Some((base, _)) = android_external_prefix(previous) {
        if shown == ANDROID_INTERNAL_LABEL {
            return base.to_string();
        }
        if let Some(rest) = shown.strip_prefix(&format!("{ANDROID_INTERNAL_LABEL}/")) {
            return format!("{base}/{rest}");
        }
    }

    shown.to_string()
}

/// Splits a known Android storage path into a display breadcrumb prefix
/// `(label, target_path)` plus the remaining relative path.
pub fn android_breadcrumb_prefix(path: &str) -> Option<(String, String, String)> {
    if let Some((prefix, rest)) = android_app_files_prefix(path) {
        return Some((
            ANDROID_APP_ROOT_LABEL.to_string(),
            prefix.to_string(),
            rest.trim_start_matches('/').to_string(),
        ));
    }
    if let Some((prefix, rest)) = android_external_prefix(path) {
        return Some((
            ANDROID_INTERNAL_LABEL.to_string(),
            prefix.to_string(),
            rest.trim_start_matches('/').to_string(),
        ));
    }
    None
}

/// Friendly label for a breadcrumb segment (maps known workspace folders).
pub fn friendly_segment_label(segment: &str) -> &str {
    friendly_folder_label(segment)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_android_app_paths() {
        assert_eq!(
            friendly_storage_path("/data/user/0/com.fastmojoapp.app/files"),
            "Internal storage/FastMojoApp"
        );
        assert_eq!(
            friendly_storage_path("/data/user/10/com.fastmojoapp.app/files"),
            "Internal storage/FastMojoApp"
        );
        assert_eq!(
            friendly_storage_path("/data/data/com.fastmojoapp.app/files/uploads"),
            "Internal storage/FastMojoApp/Uploads"
        );
        assert_eq!(
            friendly_storage_path("/data/user/0/com.fastmojoapp.app/files/converted/report.pdf"),
            "Internal storage/FastMojoApp/Converted/report.pdf"
        );
        assert_eq!(
            friendly_storage_path("/data/user/0/com.fastmojoapp.app/files/vault/2026/note.md"),
            "Internal storage/FastMojoApp/Vault/2026/note.md"
        );
    }

    #[test]
    fn maps_android_external_paths() {
        assert_eq!(
            friendly_storage_path("/storage/emulated/0"),
            "Internal storage"
        );
        assert_eq!(
            friendly_storage_path("/storage/emulated/0/Download/file.pdf"),
            "Internal storage/Download/file.pdf"
        );
        assert_eq!(
            friendly_storage_path("/storage/self/primary/DCIM"),
            "Internal storage/DCIM"
        );
        assert_eq!(friendly_storage_path("/sdcard/Movies"), "Internal storage/Movies");
    }

    #[test]
    fn leaves_other_paths_untouched() {
        assert_eq!(
            friendly_storage_path("C:\\Users\\Jay\\FastMojoApp"),
            "C:\\Users\\Jay\\FastMojoApp"
        );
        assert_eq!(
            friendly_storage_path("nas://home/Media"),
            "nas://home/Media"
        );
        assert_eq!(
            friendly_storage_path("/data/user/0/other.app/files"),
            "/data/user/0/other.app/files"
        );
        assert_eq!(friendly_storage_path(""), "");
    }

    #[test]
    fn round_trips_friendly_inputs_to_raw_paths() {
        let raw_root = "/data/user/0/com.fastmojoapp.app/files";
        assert_eq!(
            raw_storage_input("Internal storage/FastMojoApp", raw_root),
            raw_root
        );
        assert_eq!(
            raw_storage_input("Internal storage/FastMojoApp/Uploads", raw_root),
            "/data/user/0/com.fastmojoapp.app/files/uploads"
        );
        assert_eq!(
            raw_storage_input("Internal storage/FastMojoApp/Converted/a.pdf", raw_root),
            "/data/user/0/com.fastmojoapp.app/files/converted/a.pdf"
        );
        assert_eq!(
            raw_storage_input(
                "Internal storage/FastMojoApp/Vault/notes",
                "/data/data/com.fastmojoapp.app/files"
            ),
            "/data/data/com.fastmojoapp.app/files/vault/notes"
        );
        assert_eq!(
            raw_storage_input(
                "Internal storage/Documents",
                "/storage/emulated/0/Download"
            ),
            "/storage/emulated/0/Documents"
        );
        assert_eq!(
            raw_storage_input("/storage/emulated/0/Chosen", raw_root),
            "/storage/emulated/0/Chosen"
        );
    }
}
