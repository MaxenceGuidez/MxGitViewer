use quick_xml::events::Event;
use std::path::{Path, PathBuf};

/// Executable name prefix and configuration directory prefix of each IDE.
const PRODUCTS: &[(&str, &str)] = &[
    ("webstorm", "WebStorm"),
    ("rider", "Rider"),
    ("idea", "I"),
    ("pycharm", "PyCharm"),
    ("phpstorm", "PhpStorm"),
    ("clion", "CLion"),
    ("rustrover", "RustRover"),
    ("goland", "GoLand"),
    ("rubymine", "RubyMine"),
    ("datagrip", "DataGrip"),
    ("dataspell", "DataSpell"),
];

/// Whether a running JetBrains IDE has this project open.
pub fn has_open(project: &Path) -> bool {
    let running: Vec<&str> = running_products();
    if running.is_empty() { return false; }
    let Some(configurations) = std::env::var_os("APPDATA").map(|path| PathBuf::from(path).join("JetBrains")) else {
        return false;
    };
    running.iter().any(|product| {
        latest_recent_projects(&configurations, product).is_some_and(|xml| lists_as_open(&xml, project))
    })
}

fn latest_recent_projects(configurations: &Path, product: &str) -> Option<String> {
    let file: PathBuf = std::fs::read_dir(configurations)
        .ok()?
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(product))
        .flat_map(|entry| {
            let options: PathBuf = entry.path().join("options");
            [options.join("recentProjects.xml"), options.join("recentSolutions.xml")]
        })
        .filter_map(|file| Some((file.metadata().ok()?.modified().ok()?, file)))
        .max_by_key(|(modified, _)| *modified)
        .map(|(_, file)| file)?;
    std::fs::read_to_string(file).ok()
}

fn normalize(path: &str) -> String {
    path.replace('\\', "/").trim_end_matches('/').to_lowercase()
}

fn lists_as_open(xml: &str, project: &Path) -> bool {
    let project: String = normalize(&project.to_string_lossy());
    let home: String = std::env::var("USERPROFILE").unwrap_or_default();
    let mut reader: quick_xml::Reader<&[u8]> = quick_xml::Reader::from_str(xml);
    let mut is_project: bool = false;
    loop {
        match reader.read_event() {
            Ok(Event::Start(element) | Event::Empty(element)) => {
                let value = |name: &str| -> Option<String> {
                    let attribute = element.try_get_attribute(name).ok()??;
                    let raw: &str = &attribute.value;
                    Some(quick_xml::escape::unescape(raw).ok()?.into_owned())
                };
                match element.name().as_ref() {
                    "entry" => {
                        let key: String = normalize(&value("key").unwrap_or_default().replace("$USER_HOME$", &home));
                        let is_solution_inside: bool =
                            key.ends_with(".sln") || key.ends_with(".slnx") || key.ends_with(".slnf");
                        let directory: &str =
                            if is_solution_inside { key.rsplit_once('/').map_or("", |(parent, _)| parent) } else { &key };
                        is_project = directory == project;
                    }
                    "RecentProjectMetaInfo" if is_project && value("opened").as_deref() == Some("true") => return true,
                    _ => {}
                }
            }
            Ok(Event::Eof) | Err(_) => return false,
            Ok(_) => {}
        }
    }
}

#[cfg(windows)]
fn running_products() -> Vec<&'static str> {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
    };
    let mut products: Vec<&'static str> = Vec::new();
    // SAFETY: the handle is checked before use and closed once
    unsafe {
        let snapshot: HANDLE = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE { return products; }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut has_entry: bool = Process32FirstW(snapshot, &mut entry) != 0;
        while has_entry {
            let length: usize = entry.szExeFile.iter().position(|&unit| unit == 0).unwrap_or(0);
            let name: String = String::from_utf16_lossy(&entry.szExeFile[..length]).to_lowercase();
            for (executable, product) in PRODUCTS {
                let is_running: bool =
                    name.strip_prefix(executable).is_some_and(|rest| rest == "64.exe" || rest == ".exe");
                if is_running && !products.contains(product) {
                    products.push(product);
                }
            }
            has_entry = Process32NextW(snapshot, &mut entry) != 0;
        }
        CloseHandle(snapshot);
    }
    products
}

#[cfg(not(windows))]
fn running_products() -> Vec<&'static str> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_open_directories_and_solutions() {
        let xml: &str = r#"<application><component><option><map>
            <entry key="D:/Projects/Web"><value><RecentProjectMetaInfo opened="true"/></value></entry>
            <entry key="D:/Projects/Closed"><value><RecentProjectMetaInfo/></value></entry>
            <entry key="D:/Projects/Game/Game.sln"><value><RecentProjectMetaInfo opened="true"/></value></entry>
        </map></option></component></application>"#;
        assert!(lists_as_open(xml, Path::new(r"D:\Projects\Web")));
        assert!(lists_as_open(xml, Path::new(r"d:\projects\game")));
        assert!(!lists_as_open(xml, Path::new(r"D:\Projects\Closed")));
    }
}
