//! Windows-only experiment for opening a trusted workspace root and traversing
//! descendants relative to retained directory handles.
//!
//! This crate is deliberately isolated from the application. Passing these
//! tests is necessary but not sufficient to approve fs_at as a security
//! boundary.

#![cfg(windows)]

#[cfg(test)]
use std::{
    fs::{self, File, OpenOptions as StdOpenOptions},
    io::Read,
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};

#[cfg(test)]
use fs_at::{read_dir, OpenOptions, OpenOptionsWriteMode};

#[cfg(test)]
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
#[cfg(test)]
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
#[cfg(test)]
const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;

#[cfg(test)]
fn has_reparse_attribute(file_attributes: u32) -> bool {
    file_attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(test)]
fn reject_reparse_point(file: &File) -> std::io::Result<()> {
    let metadata = file.metadata()?;
    if has_reparse_attribute(metadata.file_attributes()) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "reparse points are not permitted in the workspace",
        ));
    }
    Ok(())
}

#[cfg(test)]
fn open_root(path: &Path) -> std::io::Result<File> {
    // Windows requires FILE_FLAG_BACKUP_SEMANTICS to open a directory.
    // OPEN_REPARSE_POINT ensures metadata describes the configured entry
    // itself, so a symlink/junction root can be rejected rather than followed.
    let root = StdOpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    if !root.metadata()?.is_dir() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotADirectory,
            "workspace root is not a directory",
        ));
    }
    reject_reparse_point(&root)?;
    Ok(root)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_root_and_traverses_one_component_at_a_time() {
        let temp = tempfile::tempdir().expect("create temporary directory");
        let nested = temp.path().join("nested");
        fs::create_dir(&nested).expect("create nested directory");
        fs::write(nested.join("note.txt"), b"workspace spike").expect("write fixture");

        let root = open_root(temp.path()).expect("open root directory handle");
        let child = OpenOptions::default()
            .read(true)
            .open_dir_at(&root, "nested")
            .expect("open nested directory relative to root handle");
        assert!(child.metadata().expect("child metadata").is_dir());
        reject_reparse_point(&child).expect("ordinary directory is not a reparse point");

        let mut file = OpenOptions::default()
            .read(true)
            .open_at(&child, "note.txt")
            .expect("open leaf relative to retained child handle");
        reject_reparse_point(&file).expect("ordinary file is not a reparse point");

        let mut contents = Vec::new();
        file.read_to_end(&mut contents)
            .expect("read through opened handle");
        assert_eq!(contents, b"workspace spike");
    }

    #[test]
    fn create_new_does_not_replace_an_existing_file() {
        let temp = tempfile::tempdir().expect("create temporary directory");
        let root = open_root(temp.path()).expect("open root");
        fs::write(temp.path().join("existing.txt"), b"original").expect("write fixture");

        let result = OpenOptions::default()
            .write(OpenOptionsWriteMode::Write)
            .create_new(true)
            .open_at(&root, "existing.txt");
        assert!(
            result.is_err(),
            "create_new must reject an existing directory entry"
        );
        assert_eq!(
            fs::read(temp.path().join("existing.txt")).expect("read original"),
            b"original"
        );
    }

    #[test]
    fn detects_junction_when_opened_without_following() {
        use std::process::Command;

        let temp = tempfile::tempdir().expect("create temporary directory");
        let target = temp.path().join("target");
        let junction = temp.path().join("junction");
        fs::create_dir(&target).expect("create target directory");
        fs::write(target.join("sentinel.txt"), b"outside").expect("write target fixture");

        // Creating a directory junction does not require the symlink privilege
        // on standard Windows installations.
        let output = Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                junction.to_str().expect("junction path is valid UTF-8"),
                target.to_str().expect("target path is valid UTF-8"),
            ])
            .output()
            .expect("run mklink to create junction");
        assert!(
            output.status.success(),
            "mklink /J failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );

        let root = open_root(temp.path()).expect("open workspace root");
        let opened = OpenOptions::default()
            .read(true)
            .follow(false)
            .open_dir_at(&root, "junction");

        // On current Windows runners fs_at may fail to resolve a directory
        // reparse point with ERROR_CANT_RESOLVE_FILENAME (1921), rather than
        // returning a handle to the reparse-point entry. Both outcomes are
        // fail-closed: either the opened handle identifies a reparse point,
        // or traversal is refused before reaching the junction target.
        let rejected = match opened {
            Ok(handle) => reject_reparse_point(&handle).is_err(),
            Err(error) => error.raw_os_error() == Some(1921),
        };
        assert!(
            rejected,
            "directory junction must not be traversed to its target"
        );
    }

    #[test]
    fn opens_final_file_symlink_without_following_and_identifies_reparse_point() {
        use std::os::windows::fs::symlink_file;

        let temp = tempfile::tempdir().expect("create temporary directory");
        let target = temp.path().join("target.txt");
        let link = temp.path().join("link.txt");
        fs::write(&target, b"outside-target").expect("write target fixture");

        if let Err(error) = symlink_file(&target, &link) {
            // Some Windows environments do not grant symbolic-link creation.
            // Skip only the documented missing-privilege case; all other
            // failures indicate a test or environment problem and must fail.
            if error.raw_os_error() == Some(1314) {
                eprintln!("skipping: creating a file symlink requires a privilege unavailable to this runner");
                return;
            }
            panic!("create file symlink failed: {error}");
        }

        let root = open_root(temp.path()).expect("open workspace root");
        let opened = OpenOptions::default()
            .read(true)
            .follow(false)
            .open_at(&root, "link.txt");

        // fs_at 0.2.1 deliberately converts a no-follow symlink open into an
        // error after identifying the reparse point internally. It does not
        // return a handle for caller-side metadata inspection on this path.
        assert!(
            opened.is_err(),
            "follow(false) must reject a final-component file symlink"
        );
    }

    #[test]
    fn rejects_final_directory_symlink_without_following() {
        use std::os::windows::fs::symlink_dir;

        let temp = tempfile::tempdir().expect("create temporary directory");
        let target = temp.path().join("target");
        let link = temp.path().join("link");
        fs::create_dir(&target).expect("create target directory");
        fs::write(target.join("sentinel.txt"), b"outside").expect("write target fixture");

        if let Err(error) = symlink_dir(&target, &link) {
            if error.raw_os_error() == Some(1314) {
                eprintln!("skipping: creating a directory symlink requires a privilege unavailable to this runner");
                return;
            }
            panic!("create directory symlink failed: {error}");
        }

        let root = open_root(temp.path()).expect("open workspace root");
        let opened = OpenOptions::default()
            .read(true)
            .follow(false)
            .open_dir_at(&root, "link");

        let rejected = match opened {
            Ok(handle) => reject_reparse_point(&handle).is_err(),
            Err(error) => {
                error.raw_os_error() == Some(1921)
                    || error.kind() == std::io::ErrorKind::NotADirectory
            }
        };
        assert!(
            rejected,
            "follow(false) must reject a final-component directory symlink"
        );
        assert_eq!(
            fs::read(target.join("sentinel.txt")).expect("read target fixture"),
            b"outside"
        );
    }

    #[test]
    fn rejects_junction_as_workspace_root() {
        use std::process::Command;

        let temp = tempfile::tempdir().expect("create temporary directory");
        let target = temp.path().join("real-root");
        let junction = temp.path().join("workspace-root");
        fs::create_dir(&target).expect("create target directory");

        let output = Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                junction.to_str().expect("junction path is valid UTF-8"),
                target.to_str().expect("target path is valid UTF-8"),
            ])
            .output()
            .expect("run mklink to create root junction");
        assert!(
            output.status.success(),
            "mklink /J failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );

        let result = open_root(&junction);
        let rejected = match result {
            Ok(_) => false,
            Err(error) => {
                error.kind() == std::io::ErrorKind::PermissionDenied
                    || error.kind() == std::io::ErrorKind::NotADirectory
                    || error.raw_os_error() == Some(1921)
            }
        };
        assert!(
            rejected,
            "a junction must not be accepted as workspace root"
        );
    }
    #[test]
    fn enumerates_entries_from_retained_directory_handle_and_reopens_by_handle() {
        let temp = tempfile::tempdir().expect("create temporary directory");
        fs::write(temp.path().join("listed.txt"), b"listed-content").expect("write listed file");
        fs::create_dir(temp.path().join("subdir")).expect("create listed directory");

        let mut root = open_root(temp.path()).expect("open workspace root");
        let names = read_dir(&mut root)
            .expect("enumerate using retained directory handle")
            .map(|entry| {
                entry
                    .expect("read directory entry")
                    .name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect::<Vec<_>>();
        assert!(names.iter().any(|name| name == "listed.txt"));
        assert!(names.iter().any(|name| name == "subdir"));

        // DirEntry exposes names only. Reopen candidates relative to the
        // retained parent handle and validate the opened handle before I/O.
        let listed = OpenOptions::default()
            .read(true)
            .follow(false)
            .open_at(&root, "listed.txt")
            .expect("reopen listed file relative to directory handle");
        assert!(listed.metadata().expect("listed file metadata").is_file());
        reject_reparse_point(&listed).expect("listed file is not a reparse point");
    }

    #[test]
    fn directory_enumeration_does_not_make_a_junction_safe_to_open() {
        use std::process::Command;

        let temp = tempfile::tempdir().expect("create temporary directory");
        let target = temp.path().join("outside-target");
        let junction = temp.path().join("redirect");
        fs::create_dir(&target).expect("create outside target");
        fs::write(target.join("sentinel.txt"), b"outside").expect("write outside sentinel");

        let output = Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                junction.to_str().expect("junction path is valid UTF-8"),
                target.to_str().expect("target path is valid UTF-8"),
            ])
            .output()
            .expect("run mklink to create junction");
        assert!(
            output.status.success(),
            "mklink /J failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );

        let mut root = open_root(temp.path()).expect("open workspace root");
        let names = read_dir(&mut root)
            .expect("enumerate workspace root")
            .map(|entry| {
                entry
                    .expect("read directory entry")
                    .name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect::<Vec<_>>();
        assert!(names.iter().any(|name| name == "redirect"));

        // Enumeration returns names, not trusted handles. Reopening the
        // listed name must still apply no-follow semantics.
        let redirected = OpenOptions::default()
            .read(true)
            .follow(false)
            .open_dir_at(&root, "redirect");
        let rejected = match redirected {
            Ok(handle) => reject_reparse_point(&handle).is_err(),
            Err(error) => error.raw_os_error() == Some(1921),
        };
        assert!(
            rejected,
            "a listed junction must be rejected rather than traversed"
        );
        assert_eq!(
            fs::read(target.join("sentinel.txt")).expect("read outside sentinel"),
            b"outside",
            "the fixture target remains unchanged"
        );
    }

    #[test]
    fn rejects_junction_in_an_intermediate_directory_component() {
        use std::process::Command;

        let temp = tempfile::tempdir().expect("create temporary directory");
        let nested = temp.path().join("nested");
        let target = temp.path().join("outside-target");
        let junction = nested.join("redirect");
        fs::create_dir(&nested).expect("create nested directory");
        fs::create_dir(&target).expect("create outside target");
        fs::write(target.join("sentinel.txt"), b"outside").expect("write outside sentinel");

        let output = Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                junction.to_str().expect("junction path is valid UTF-8"),
                target.to_str().expect("target path is valid UTF-8"),
            ])
            .output()
            .expect("run mklink to create nested junction");
        assert!(
            output.status.success(),
            "mklink /J failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );

        let root = open_root(temp.path()).expect("open workspace root");
        let nested_handle = OpenOptions::default()
            .read(true)
            .open_dir_at(&root, "nested")
            .expect("open ordinary intermediate directory");
        reject_reparse_point(&nested_handle).expect("nested directory is not a reparse point");

        let redirected = OpenOptions::default()
            .read(true)
            .follow(false)
            .open_dir_at(&nested_handle, "redirect");
        let rejected = match redirected {
            Ok(handle) => reject_reparse_point(&handle).is_err(),
            Err(error) => error.raw_os_error() == Some(1921),
        };
        assert!(
            rejected,
            "junction in an intermediate component must be rejected before accessing its target"
        );
    }

    #[test]
    fn retained_directory_handle_is_not_redirected_by_rename_and_replacement() {
        let temp = tempfile::tempdir().expect("create temporary directory");
        let parent = temp.path().join("parent");
        let moved = temp.path().join("parent-moved");
        fs::create_dir(&parent).expect("create original parent");
        fs::write(parent.join("sentinel.txt"), b"original-directory")
            .expect("write original sentinel");

        let root = open_root(temp.path()).expect("open workspace root");
        let retained = OpenOptions::default()
            .read(true)
            .open_dir_at(&root, "parent")
            .expect("open parent directory handle");
        reject_reparse_point(&retained).expect("original parent is not a reparse point");

        // fs_at 0.2.1 currently opens handles with FILE_SHARE_DELETE,
        // so a same-volume rename should remain possible while this handle is
        // retained. Requiring the rename prevents a sharing violation from
        // being misreported as proof of handle-pinning semantics.
        fs::rename(&parent, &moved).expect("rename directory while retained handle is open");
        fs::create_dir(&parent).expect("create replacement parent");
        fs::write(parent.join("sentinel.txt"), b"replacement-directory")
            .expect("write replacement sentinel");

        let mut through_handle = OpenOptions::default()
            .read(true)
            .open_at(&retained, "sentinel.txt")
            .expect("open sentinel relative to retained handle");
        let mut bytes = Vec::new();
        through_handle
            .read_to_end(&mut bytes)
            .expect("read sentinel through retained handle");
        assert_eq!(
            bytes, b"original-directory",
            "a retained directory handle must continue to identify the originally opened directory"
        );
        assert_eq!(
            fs::read(parent.join("sentinel.txt")).expect("read replacement path"),
            b"replacement-directory",
            "the replacement path must refer to the new directory"
        );
    }

    #[test]
    fn rejects_non_directory_as_workspace_root() {
        let temp = tempfile::tempdir().expect("create temporary directory");
        let file_path = temp.path().join("not-a-directory");
        fs::write(&file_path, b"x").expect("create file");
        assert_eq!(
            open_root(&file_path)
                .expect_err("file must not be accepted as root")
                .kind(),
            std::io::ErrorKind::NotADirectory
        );
    }
}

#[cfg(test)]
mod reparse_attribute_tests {
    use super::{has_reparse_attribute, FILE_ATTRIBUTE_REPARSE_POINT};

    #[test]
    fn rejects_the_reparse_attribute_independently_of_tag_value() {
        assert!(has_reparse_attribute(FILE_ATTRIBUTE_REPARSE_POINT));
        assert!(has_reparse_attribute(
            FILE_ATTRIBUTE_REPARSE_POINT | 0x0000_0001
        ));
        assert!(has_reparse_attribute(
            FILE_ATTRIBUTE_REPARSE_POINT | 0xA000_0000
        ));
    }

    #[test]
    fn accepts_attributes_without_the_reparse_bit() {
        assert!(!has_reparse_attribute(0));
        assert!(!has_reparse_attribute(0x0000_0001));
        assert!(!has_reparse_attribute(0x0000_0010));
    }
}
