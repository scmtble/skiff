use gpui::{AssetSource, Result, SharedString};
use std::borrow::Cow;

macro_rules! embedded_icons {
    ($($name:literal),* $(,)?) => {
        pub fn get_icon_bytes(path: &str) -> Option<&'static [u8]> {
            match path {
                $(
                    concat!("icons/", $name, ".svg") => Some(include_bytes!(concat!("../assets/icons/", $name, ".svg"))),
                )*
                _ => None,
            }
        }

        pub fn list_icon_paths() -> Vec<SharedString> {
            vec![
                $(
                    SharedString::from(concat!("icons/", $name, ".svg")),
                )*
            ]
        }
    };
}

embedded_icons!(
    "skiff",
    "kubernetes",
    "helm",
    "activity",
    "cpu",
    "server",
    "layers",
    "network",
    "sliders",
    "hard-drive",
    "shield",
    "wrench",
    "puzzle",
    "git-branch",
    "terminal",
    "search",
    "plus",
    "refresh",
    "trash",
    "settings",
    "sun",
    "moon",
    "chevron-right",
    "chevron-down",
    "x",
    "copy",
    "check",
    "lock",
    "unlock",
    "star",
    "folder",
    "file-text",
    "play",
    "pause",
    "download",
    "external-link",
    "grid",
    "list",
    "arrow-left",
    "arrow-right",
    "keyboard",
    "plug",
    "provider-aws",
    "provider-azure",
    "provider-gcp",
    "provider-do",
    "provider-oracle",
    "provider-docker",
    "provider-minikube",
    "provider-orbstack",
    "git-compare",
    "alert-triangle",
    "globe",
    "edit",
    "eye",
    "eye-off",
    "square",
    "device-desktop-analytics",
    "reload",
    "link",
    "adjustments-horizontal",
);

pub fn embedded_fonts() -> Vec<Cow<'static, [u8]>> {
    vec![
        Cow::Borrowed(include_bytes!("../assets/fonts/Inter.ttf")),
        Cow::Borrowed(include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf")),
        Cow::Borrowed(include_bytes!("../assets/fonts/JetBrainsMono-Medium.ttf")),
    ]
}

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some(bytes) = get_icon_bytes(path) {
            return Ok(Some(Cow::Borrowed(bytes)));
        }
        Ok(None)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        if path.is_empty() || path == "icons" || path == "icons/" {
            return Ok(list_icon_paths());
        }
        Ok(vec![])
    }
}
