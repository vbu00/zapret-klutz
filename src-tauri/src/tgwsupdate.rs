//! Compatible headless proxy releases, kept separate from the bundled fallback.
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Release {
    pub version: String,
    pub url: String,
    pub size: u64,
    pub sha256: String,
}

fn version_parts(version: &str) -> Option<Vec<u32>> {
    let parts = version.split('.').map(str::parse).collect::<Result<Vec<u32>, _>>().ok()?;
    (parts.len() >= 2 && parts.len() <= 4 && version.len() <= 40).then_some(parts)
}

fn directory(app: &AppHandle) -> Result<PathBuf, String> {
    app.path().app_local_data_dir().map(|p| p.join("tgws-updates")).map_err(|e| e.to_string())
}

fn binary_in(dir: &Path, release: &Release) -> Result<PathBuf, String> {
    version_parts(&release.version).ok_or("Недопустимая версия Telegram-прокси.")?;
    Ok(dir.join(&release.version).join("TgWsProxyHeadless.exe"))
}

fn binary(app: &AppHandle, release: &Release) -> Result<PathBuf, String> {
    binary_in(&directory(app)?, release)
}

fn valid_file(app: &AppHandle, release: &Release) -> bool {
    let Ok(path) = binary(app, release) else { return false };
    valid_binary(&path, release)
}

fn valid_binary(path: &std::path::Path, release: &Release) -> bool {
    release.size > 0
        && release.sha256.len() == 64
        && release.sha256.bytes().all(|b| b.is_ascii_hexdigit())
        && fs::metadata(path).map(|m| m.len() == release.size).unwrap_or(false)
        && crate::sys::sha256_file(path).map(|h| h.eq_ignore_ascii_case(&release.sha256)).unwrap_or(false)
}

pub fn read_selection(app: &AppHandle) -> Result<Option<Vec<u8>>, String> {
    read_selection_in(&directory(app)?)
}

fn read_selection_in(dir: &Path) -> Result<Option<Vec<u8>>, String> {
    match fs::read(dir.join("manifest.json")) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

pub fn restore_selection(app: &AppHandle, selection: Option<&[u8]>) -> Result<(), String> {
    restore_selection_in(&directory(app)?, selection)
}

fn restore_selection_in(dir: &Path, selection: Option<&[u8]>) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let dest = dir.join("manifest.json");
    match selection {
        Some(bytes) => {
            let tmp = dir.join("manifest.tmp");
            fs::write(&tmp, bytes).map_err(|e| e.to_string())?;
            fs::rename(&tmp, &dest).map_err(|e| e.to_string())
        }
        None => match fs::remove_file(dest) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.to_string()),
        },
    }
}

fn selected(app: &AppHandle) -> Option<Release> {
    let release: Release = serde_json::from_slice(read_selection(app).ok()??.as_slice()).ok()?;
    let path = binary(app, &release).ok()?;
    let metadata = fs::metadata(&path).ok()?;
    let modified = metadata.modified().ok()?;
    // Tray refreshes frequently. Hash again when the file or selection changes.
    type Validation = (PathBuf, std::time::SystemTime, u64, String);
    static VALIDATED: std::sync::Mutex<Option<Validation>> = std::sync::Mutex::new(None);
    let key = (path, modified, metadata.len(), release.sha256.clone());
    let mut validated = VALIDATED.lock().unwrap_or_else(|e| e.into_inner());
    if metadata.len() != release.size {
        return None;
    }
    if validated.as_ref() != Some(&key) {
        if !valid_file(app, &release) { return None; }
        *validated = Some(key);
    }
    Some(release)
}

pub fn installed_path(app: &AppHandle) -> Option<PathBuf> {
    binary(app, &selected(app)?).ok()
}

pub fn installed_version(app: &AppHandle) -> String {
    selected(app).map(|r| r.version).unwrap_or_else(|| crate::tgws::BUNDLED_VERSION.into())
}

fn pick_release(releases: &serde_json::Value) -> Option<Release> {
    releases.as_array()?.iter()
        .filter(|r| r["draft"] != true && r["prerelease"] != true)
        .flat_map(|r| r["assets"].as_array().into_iter().flatten())
        .filter_map(|asset| {
            let name = asset["name"].as_str()?;
            let version = name.strip_prefix("TgWsProxyHeadless_")?.strip_suffix("_x64.exe")?;
            version_parts(version)?;
            let url = asset["browser_download_url"].as_str()?;
            let suffix = url.strip_prefix("https://github.com/vbu00/zapret-klutz/releases/download/")?;
            if !suffix.ends_with(name) || suffix.contains('?') || suffix.contains('#') {
                return None;
            }
            let size = asset["size"].as_u64().filter(|size| *size > 0)?;
            Some(Release { version: version.into(), url: url.into(), size, sha256: crate::releases::parse_digest(asset)? })
        })
        .max_by_key(|r| version_parts(&r.version).unwrap_or_default())
}

pub fn latest() -> Result<Release, String> {
    let text = crate::maintenance::http_get("https://api.github.com/repos/vbu00/zapret-klutz/releases?per_page=10")?;
    let data = serde_json::from_str(&text).map_err(|e| format!("Не удалось прочитать версии прокси: {e}"))?;
    pick_release(&data).ok_or_else(|| "Совместимое обновление Telegram-прокси пока не опубликовано в релизах Klutz.".into())
}

pub fn prepare(app: &AppHandle) -> Result<Release, String> {
    let release = latest()?;
    let current = version_parts(&installed_version(app)).unwrap_or_default();
    if version_parts(&release.version).unwrap_or_default() <= current {
        return Err("Установлена актуальная совместимая версия Telegram-прокси.".into());
    }
    let dir = directory(app)?;
    let app2 = app.clone();
    prepare_in(&dir, &release, move |pct| {
        let _ = app2.emit("tgws-download-progress", pct);
    })?;
    Ok(release)
}

/// Скачивание кандидата и его самопроверка, отделённые от окна Tauri:
/// тот же путь, что в бою, но корень каталога обновлений и приёмник
/// прогресса приходят извне — тест прогоняет всё это через локальный
/// HTTPS-сервер с настоящим 11-мегабайтным бинарником.
fn prepare_in(dir: &Path, release: &Release, on_progress: impl Fn(u8) + Send + Sync + 'static) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let temp = dir.join("download.tmp.exe");
    let result: Result<(), String> = (|| {
        crate::releases::download_file_with_progress(&release.url, &temp, release.size, Some(&release.sha256), on_progress)?;
        let (help, success) = crate::sys::run_timeout(&temp.to_string_lossy(), &["--help"], Duration::from_secs(15));
        if !success || !help.contains("--secret") || !help.contains("--host") || !help.contains("--port") {
            return Err("Скачанный прокси не прошёл проверку командного интерфейса.".into());
        }
        let dest = binary_in(dir, release)?;
        fs::create_dir_all(dest.parent().ok_or("Нет папки обновления.")?).map_err(|e| e.to_string())?;
        fs::rename(&temp, dest).map_err(|e| e.to_string())?;
        Ok(())
    })();
    if result.is_err() { let _ = fs::remove_file(&temp); }
    result
}

pub fn activate(app: &AppHandle, release: &Release) -> Result<(), String> {
    activate_in(&directory(app)?, release)
}

fn activate_in(dir: &Path, release: &Release) -> Result<(), String> {
    let path = binary_in(dir, release)?;
    if !valid_binary(&path, release) {
        return Err("Файл обновления Telegram-прокси повреждён.".into());
    }
    let old = read_selection_in(dir)?;
    if let Some(bytes) = old.as_deref() {
        fs::write(dir.join("previous.json"), bytes).map_err(|e| e.to_string())?;
    }
    let bytes = serde_json::to_vec(release).map_err(|e| e.to_string())?;
    restore_selection_in(dir, Some(&bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn changed_binary_fails_selection_validation() {
        let path = std::env::temp_dir().join(format!("klutz-tg-integrity-{}.exe", std::process::id()));
        fs::write(&path, b"abc").unwrap();
        let release = Release {
            version: "1.12.0".into(), url: String::new(), size: 3,
            sha256: crate::sys::sha256_file(&path).unwrap(),
        };
        assert!(valid_binary(&path, &release));
        fs::write(&path, b"xyz").unwrap();
        assert!(!valid_binary(&path, &release));
        fs::remove_file(path).unwrap();
    }
    #[test]
    fn reject_paths_and_gui_assets() {
        assert!(version_parts("../1.2").is_none());
        assert!(version_parts("1.2.exe").is_none());
        assert!(version_parts("1.12.0").is_some());
        assert!(pick_release(&serde_json::json!([{"assets":[{"name":"TgWsProxy_windows.exe"}]}])).is_none());
    }
    #[test]
    fn require_digest_and_official_compatible_asset() {
        let asset = serde_json::json!({
            "name":"TgWsProxyHeadless_1.12.0_x64.exe", "size":123,
            "browser_download_url":"https://github.com/vbu00/zapret-klutz/releases/download/tgws-1.12.0/TgWsProxyHeadless_1.12.0_x64.exe",
            "digest":format!("sha256:{}", "a".repeat(64))
        });
        assert_eq!(pick_release(&serde_json::json!([{"assets":[asset.clone()]}])).unwrap().version, "1.12.0");
        let mut missing = asset.clone();
        missing["digest"] = serde_json::Value::Null;
        assert!(pick_release(&serde_json::json!([{"assets":[missing]}])).is_none());
        assert!(pick_release(&serde_json::json!([{"prerelease":true,"assets":[asset]}])).is_none());
    }

    /// E2E: настоящий 11-мегабайтный бинарник 1.12.0 из QA-сборки скачивается
    /// через локальный HTTPS-сервер с self-signed сертификатом. curl доверяет
    /// ему только внутри теста — через стык TEST_EXTRA_CURL_ARGS (`--cacert`);
    /// в релизной сборке стыка нет, https и адреса GitHub остаются строгими.
    #[cfg(windows)]
    #[test]
    fn e2e_download_1_12_0_through_local_https() {
        use std::os::windows::process::CommandExt;
        use std::process::{Command, Stdio};

        const HTTPS_SERVER_PY: &str = r#"
import datetime, http.server, ipaddress, json, os, ssl, sys
from cryptography import x509
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import rsa
from cryptography.x509.oid import NameOID

workdir, root = sys.argv[1], sys.argv[2]
key = rsa.generate_private_key(public_exponent=65537, key_size=2048)
name = x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, "127.0.0.1")])
now = datetime.datetime.now(datetime.timezone.utc)
cert = (x509.CertificateBuilder()
        .subject_name(name).issuer_name(name)
        .public_key(key.public_key())
        .serial_number(x509.random_serial_number())
        .not_valid_before(now - datetime.timedelta(days=1))
        .not_valid_after(now + datetime.timedelta(days=2))
        .add_extension(x509.SubjectAlternativeName(
            [x509.IPAddress(ipaddress.IPv4Address("127.0.0.1"))]), critical=False)
        .sign(key, hashes.SHA256()))
cert_path = os.path.join(workdir, "cert.pem")
key_path = os.path.join(workdir, "key.pem")
open(cert_path, "wb").write(cert.public_bytes(serialization.Encoding.PEM))
open(key_path, "wb").write(key.private_bytes(
    serialization.Encoding.PEM, serialization.PrivateFormat.PKCS8,
    serialization.NoEncryption()))

class Quiet(http.server.SimpleHTTPRequestHandler):
    def log_message(self, *a):
        pass

os.chdir(root)
httpd = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Quiet)
ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
ctx.load_cert_chain(cert_path, key_path)
httpd.socket = ctx.wrap_socket(httpd.socket, server_side=True)
tmp_ready = os.path.join(workdir, "ready.tmp")
with open(tmp_ready, "w") as f:
    json.dump({"port": httpd.server_address[1], "cacert": cert_path}, f)
os.replace(tmp_ready, os.path.join(workdir, "ready.json"))
httpd.serve_forever()
"#;

        let artifact = Path::new(
            r"C:\Users\vbu00\Documents\Codex\qwen-workbench\klutz-qa\release-assets\TgWsProxyHeadless_1.12.0_x64.exe",
        );
        if !artifact.exists() {
            eprintln!("ПРОПУСК: QA-артефакт не найден: {}", artifact.display());
            return;
        }
        let scratch = std::env::temp_dir().join(format!("klutz-tg-e2e-{}", std::process::id()));
        let _ = fs::remove_dir_all(&scratch);
        let serve = scratch.join("serve");
        let updates = scratch.join("updates");
        let srvwork = scratch.join("srv");
        for d in [&serve, &updates, &srvwork] {
            fs::create_dir_all(d).unwrap();
        }

        let bytes = fs::read(artifact).unwrap();
        let size = bytes.len() as u64;
        let sha = crate::sys::sha256_file(artifact).unwrap();
        assert!(size > 10_000_000, "артефакт меньше ожидаемых ~11 МБ: {size}");
        // Перекрёстная сверка с манифестом QA-сборки, если он рядом.
        if let Ok(meta) = fs::read_to_string(artifact.with_file_name("TgWsProxyHeadless_1.12.0_build.json")) {
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&meta) {
                assert_eq!(v["sizeBytes"].as_u64(), Some(size), "размер не совпал с build.json");
                assert!(
                    v["sha256"].as_str().map(|s| s.eq_ignore_ascii_case(&sha)).unwrap_or(false),
                    "SHA-256 не совпал с build.json"
                );
            }
        }
        fs::write(serve.join("good.exe"), &bytes).unwrap();
        let mut corrupt = bytes.clone();
        let mid = corrupt.len() / 2;
        corrupt[mid] ^= 0xFF;
        fs::write(serve.join("corrupt.exe"), &corrupt).unwrap();
        drop(bytes);
        drop(corrupt);

        let script = scratch.join("https_file_server.py");
        fs::write(&script, HTTPS_SERVER_PY).unwrap();
        let child = Command::new("python")
            .arg(&script)
            .arg(&srvwork)
            .arg(&serve)
            .creation_flags(crate::sys::CREATE_NO_WINDOW)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("не удалось запустить python https server");
        struct Guard { child: std::process::Child, scratch: PathBuf }
        impl Drop for Guard {
            fn drop(&mut self) {
                let _ = self.child.kill();
                let _ = self.child.wait();
                *crate::releases::TEST_EXTRA_CURL_ARGS.lock().unwrap() = Vec::new();
                let _ = fs::remove_dir_all(&self.scratch);
            }
        }
        let mut guard = Guard { child, scratch: scratch.clone() };
        let ready = srvwork.join("ready.json");
        let info;
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        loop {
            if let Ok(t) = fs::read_to_string(&ready) {
                info = t;
                break;
            }
            assert!(std::time::Instant::now() < deadline, "HTTPS-сервер не поднялся за 60 секунд");
            assert!(guard.child.try_wait().unwrap().is_none(), "python завершился, не подняв сервер");
            std::thread::sleep(Duration::from_millis(200));
        }
        let v: serde_json::Value = serde_json::from_str(&info).unwrap();
        let port = v["port"].as_u64().unwrap();
        let cacert = v["cacert"].as_str().unwrap().to_string();
        // Только внутри теста: доверие к локальному CA. Аргументы production
        // (--proto =https и пр.) остаются нетронутыми.
        *crate::releases::TEST_EXTRA_CURL_ARGS.lock().unwrap() = vec!["--cacert".into(), cacert];

        let release = Release {
            version: "1.12.0".into(),
            url: format!("https://127.0.0.1:{port}/good.exe"),
            size,
            sha256: sha.clone(),
        };
        let manifest_version = |dir: &Path| -> String {
            let bytes = read_selection_in(dir).unwrap().expect("нет выбора");
            serde_json::from_slice::<Release>(&bytes).unwrap().version
        };

        // ── Успех: 11 МБ по HTTPS, размер, SHA-256, самопроверка --help ──
        let progress = std::sync::Arc::new(std::sync::Mutex::new(Vec::<u8>::new()));
        let p2 = progress.clone();
        prepare_in(&updates, &release, move |p| p2.lock().unwrap().push(p)).unwrap();
        let installed = binary_in(&updates, &release).unwrap();
        assert_eq!(fs::metadata(&installed).unwrap().len(), size);
        assert!(crate::sys::sha256_file(&installed).unwrap().eq_ignore_ascii_case(&sha));
        {
            let events = progress.lock().unwrap();
            assert!(events.iter().any(|&p| p > 0), "не было событий прогресса скачивания");
            assert_eq!(*events.last().unwrap(), 100);
        }
        assert!(!updates.join("download.tmp.exe").exists(), "остался временный файл");

        // http:// отвергается даже с тестовым стыком: --proto =https в силе.
        let http_rel = Release { url: format!("http://127.0.0.1:{port}/good.exe"), ..release.clone() };
        let err = prepare_in(&updates, &http_rel, |_| {}).unwrap_err();
        assert!(err.contains("Скачивание не удалось"), "неожиданная ошибка: {err}");

        // ── Активация сохраняет прежний выбор; откат возвращает его ──
        let old = Release { version: "1.11.0".into(), url: String::new(), size: 1, sha256: "a".repeat(64) };
        let old_bytes = serde_json::to_vec(&old).unwrap();
        restore_selection_in(&updates, Some(&old_bytes)).unwrap();
        activate_in(&updates, &release).unwrap();
        assert_eq!(manifest_version(&updates), "1.12.0");
        assert_eq!(fs::read(updates.join("previous.json")).unwrap(), old_bytes,
            "прежний выбор не сохранён в previous.json");
        // Путь отката install_tgws_update: снимок возвращается как был.
        restore_selection_in(&updates, Some(&old_bytes)).unwrap();
        assert_eq!(manifest_version(&updates), "1.11.0");

        // ── Порченый файл: SHA-256 не сходится — выбор и прежний бинарник целы ──
        let bad = Release { url: format!("https://127.0.0.1:{port}/corrupt.exe"), ..release.clone() };
        let err = prepare_in(&updates, &bad, |_| {}).unwrap_err();
        assert!(err.contains("Контрольная сумма"), "неожиданная ошибка: {err}");
        assert!(!updates.join("download.tmp.exe").exists(), "порченая закачка оставила временный файл");
        assert_eq!(manifest_version(&updates), "1.11.0", "выбор изменился после неудачного скачивания");
        assert!(valid_binary(&installed, &release), "прежний бинарник пострадал");

        // Несовпадение размера ловится так же.
        let small = Release { size: size - 1, ..release.clone() };
        let err = prepare_in(&updates, &small, |_| {}).unwrap_err();
        assert!(err.contains("Размер"), "неожиданная ошибка: {err}");
        assert_eq!(manifest_version(&updates), "1.11.0");

        // ── Испортили уже установленный файл: активация отказывает, выбор прежний ──
        let mut installed_bytes = fs::read(&installed).unwrap();
        installed_bytes[0] ^= 0xFF;
        fs::write(&installed, &installed_bytes).unwrap();
        let err = activate_in(&updates, &release).unwrap_err();
        assert!(err.contains("повреждён"), "неожиданная ошибка: {err}");
        assert_eq!(manifest_version(&updates), "1.11.0", "выбор изменился после отказанной активации");
    }
}
