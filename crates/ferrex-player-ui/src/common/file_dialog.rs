//! Desktop file selection. A host without a picker follows the same path
//! as a cancelled dialog, before any file is opened.
use std::path::PathBuf;

#[cfg(feature = "desktop-integration")]
pub(crate) async fn open(
    title: &str,
    kind: &str,
    extensions: &[&str],
) -> Option<PathBuf> {
    let file = rfd::AsyncFileDialog::new()
        .set_title(title)
        .add_filter(kind, extensions)
        .pick_file()
        .await?;
    Some(file.path().to_owned())
}

#[cfg(feature = "desktop-integration")]
pub(crate) async fn save(
    title: &str,
    name: &str,
    filter: Option<(&str, &[&str])>,
) -> Option<PathBuf> {
    let mut dialog = rfd::AsyncFileDialog::new()
        .set_title(title)
        .set_file_name(name);
    if let Some((kind, extensions)) = filter {
        dialog = dialog.add_filter(kind, extensions);
    }
    Some(dialog.save_file().await?.path().to_owned())
}

#[cfg(not(feature = "desktop-integration"))]
pub(crate) async fn open(_: &str, _: &str, _: &[&str]) -> Option<PathBuf> {
    None
}

#[cfg(not(feature = "desktop-integration"))]
pub(crate) async fn save(
    _: &str,
    _: &str,
    _: Option<(&str, &[&str])>,
) -> Option<PathBuf> {
    None
}
