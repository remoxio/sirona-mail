// Finding a newer release and putting it in place of this program.
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use sm_core::about;

#[derive(Clone, Debug)]
pub struct Release {
    pub version: String,
    pub page: String,
    // The archive built for this computer, its folder's name and the checksum list; none when there is none.
    pub files: Option<(String, String, String)>,
}

// Big enough for the program, small enough to refuse a wrong link.
const MOST: usize = 400 << 20;

fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(600))
        .user_agent(format!("{}/{}", about::NAME.replace(' ', ""), about::VERSION))
        .build()
        .map_err(|error| error.to_string())
}

pub async fn newer_release() -> Option<Release> {
    let url = about::WEBSITE.replace("https://github.com/", "https://api.github.com/repos/");
    let text = client().ok()?.get(format!("{url}/releases/latest")).send().await.ok()?.error_for_status().ok()?;
    let release: serde_json::Value = serde_json::from_str(&text.text().await.ok()?).ok()?;
    let tag = release["tag_name"].as_str()?;
    if !about::newer(about::VERSION, tag) {
        return None;
    }
    let asset = |name: &str| {
        let assets = release["assets"].as_array()?;
        let found = assets.iter().find(|asset| asset["name"].as_str() == Some(name))?;
        found["browser_download_url"].as_str().map(str::to_string)
    };
    let version = tag.trim_start_matches('v').to_string();
    let folder = about::release_folder(&version);
    let files = folder.and_then(|folder| Some((asset(&format!("{folder}.tar.gz"))?, folder, asset(about::CHECKSUMS)?)));
    Some(Release { page: release["html_url"].as_str()?.to_string(), version, files })
}

async fn download(client: &reqwest::Client, url: &str) -> Result<Vec<u8>, String> {
    let mut answer =
        client.get(url).send().await.and_then(|answer| answer.error_for_status()).map_err(|e| e.to_string())?;
    let mut data = Vec::new();
    while let Some(chunk) = answer.chunk().await.map_err(|error| error.to_string())? {
        data.extend_from_slice(&chunk);
        if data.len() > MOST {
            return Err(format!("{url} is larger than a program can be"));
        }
    }
    Ok(data)
}

// The new version's files in place of this one's; the path to start again. The one running stays until it quits.
pub async fn install(release: Release) -> Result<PathBuf, String> {
    let (archive, folder, sums) = release.files.ok_or_else(|| sm_core::t!("app.update.no_file"))?;
    let exe = std::env::current_exe().and_then(|exe| exe.canonicalize()).map_err(|error| error.to_string())?;
    let client = client()?;
    let list = String::from_utf8(download(&client, &sums).await?).map_err(|error| error.to_string())?;
    let want =
        about::checksum_for(&list, &format!("{folder}.tar.gz")).ok_or_else(|| sm_core::t!("app.update.no_checksum"))?;
    let data = download(&client, &archive).await?;
    let got: String = Sha256::digest(&data).iter().map(|byte| format!("{byte:02x}")).collect();
    if got != want {
        return Err(sm_core::t!("app.update.bad_checksum"));
    }
    tokio::task::spawn_blocking(move || put_in_place(&exe, &folder, &data).map(|()| exe))
        .await
        .map_err(|e| e.to_string())?
}

// A language's Hunspell dictionary into `folder`, kept only when both files match the checksums built in.
pub async fn download_dictionary(language: String, folder: PathBuf) -> Result<(), String> {
    use sm_core::dictionaries::{SOURCE, for_language};
    let wanted = for_language(&language).ok_or_else(|| sm_core::t!("settings.spelling.none"))?;
    let client = client()?;
    let mut files = Vec::new();
    for (end, sum) in [("aff", wanted.aff), ("dic", wanted.dic)] {
        let data = download(&client, &format!("{SOURCE}/{}.{end}", wanted.path)).await?;
        let got: String = Sha256::digest(&data).iter().map(|byte| format!("{byte:02x}")).collect();
        if got != sum {
            return Err(sm_core::t!("settings.spelling.bad_checksum"));
        }
        files.push((folder.join(format!("{}.{end}", wanted.name)), data));
    }
    tokio::task::spawn_blocking(move || {
        std::fs::create_dir_all(&folder)?;
        files.iter().try_for_each(|(path, data)| crate::write_atomic(path, data, false))
    })
    .await
    .map_err(|error| error.to_string())?
    .map_err(|error| error.to_string())
}

fn beside(file: &Path, end: &str) -> PathBuf {
    let mut name = file.file_name().unwrap_or_default().to_os_string();
    name.push(end);
    file.with_file_name(name)
}

fn refused(dir: &Path) -> impl Fn(std::io::Error) -> String + '_ {
    move |error| match error.kind() {
        std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::ReadOnlyFilesystem => {
            sm_core::t!("app.update.not_writable", folder = dir.display().to_string())
        }
        _ => error.to_string(),
    }
}

// Unpacked beside the program, then each file renamed in: Windows lets a running program be renamed, not changed.
// The menu entry and icons (share/) stay as installed.
fn put_in_place(exe: &Path, folder: &str, archive: &[u8]) -> Result<(), String> {
    let dir = exe.parent().ok_or("the program has no folder")?;
    let work = dir.join(".sironamail-update");
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir(&work).map_err(refused(dir))?;
    let unpacked = tar::Archive::new(flate2::read::GzDecoder::new(archive)).unpack(&work);
    let swapped = unpacked.map_err(|error| error.to_string()).and_then(|()| swap_in(dir, &work.join(folder)));
    let _ = std::fs::remove_dir_all(&work);
    swapped
}

fn swap_in(dir: &Path, new: &Path) -> Result<(), String> {
    let files = std::fs::read_dir(new).map_err(|_| sm_core::t!("app.update.no_file"))?;
    let files: Vec<PathBuf> = files.flatten().map(|entry| entry.path()).filter(|path| path.is_file()).collect();
    if !files.iter().any(|file| file.file_name() == Some("sironamail".as_ref())) {
        return Err(sm_core::t!("app.update.no_file"));
    }
    for file in files {
        let target = dir.join(file.file_name().unwrap_or_default());
        let old = beside(&target, ".old");
        let _ = std::fs::remove_file(&old);
        let kept = !target.exists() || std::fs::rename(&target, &old).is_ok();
        if !kept || std::fs::rename(&file, &target).is_err() {
            let _ = std::fs::rename(&old, &target);
            return Err(refused(dir)(std::io::Error::from(std::io::ErrorKind::PermissionDenied)));
        }
    }
    Ok(())
}

// What an update replaced, once it no longer runs.
pub fn clear_old() {
    let Some(dir) = std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_path_buf)) else { return };
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if entry.file_name().to_string_lossy().ends_with(".old") {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

#[test]
fn unpacks_the_release_over_the_program_and_keeps_the_old_aside() {
    let dir = std::env::temp_dir().join(format!("sm-update-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("sironamail");
    std::fs::write(&exe, b"old").unwrap();
    let mut archive = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast()));
    for (name, data) in
        [("sirona-mail-2.0-linux-x86_64/sironamail", &b"new"[..]), ("sirona-mail-2.0-linux-x86_64/LICENSE", b"GPL")]
    {
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o755);
        archive.append_data(&mut header, name, data).unwrap();
    }
    let archive = archive.into_inner().unwrap().finish().unwrap();
    put_in_place(&exe, "sirona-mail-2.0-linux-x86_64", &archive).unwrap();
    assert_eq!(std::fs::read(&exe).unwrap(), b"new");
    assert_eq!(std::fs::read(dir.join("LICENSE")).unwrap(), b"GPL");
    assert_eq!(std::fs::read(beside(&exe, ".old")).unwrap(), b"old");
    assert!(!dir.join(".sironamail-update").exists());
    assert!(put_in_place(&exe, "elsewhere", &archive).is_err());
    std::fs::remove_dir_all(&dir).unwrap();
}
