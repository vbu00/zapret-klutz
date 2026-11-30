use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use crate::sys;

const SERVICE: &str = "zapret";
const STRATEGY_VALUE: &str = "zapret-discord-youtube";
const SERVICE_KEY: &str = r"SYSTEM\CurrentControlSet\Services\zapret";
const CONTROL_TIMEOUT: Duration = Duration::from_secs(15);

pub fn can_install_service(root: &Path) -> bool {
    root.join("bin").join("winws.exe").is_file()
        && crate::release::list_configs(root)
            .iter()
            .any(|name| crate::winws::extract_winws_args(root, name).is_some())
}

// ImagePath contains a Windows command line, with quotes interpreted again by
// the service process. Quote the entire argv entry and double backslashes
// before a literal quote or the closing quote.
fn quote_argument(value: &str) -> String {
    let mut quoted = String::from("\"");
    let mut backslashes = 0;
    for ch in value.chars() {
        if ch == '\\' {
            backslashes += 1;
            continue;
        }
        let count = if ch == '"' {
            backslashes * 2 + 1
        } else {
            backslashes
        };
        quoted.extend(std::iter::repeat('\\').take(count));
        quoted.push(ch);
        backslashes = 0;
    }
    quoted.extend(std::iter::repeat('\\').take(backslashes * 2));
    quoted.push('"');
    quoted
}

fn image_path(exe: &str, args: &[String]) -> String {
    std::iter::once(exe)
        .chain(args.iter().map(String::as_str))
        .map(quote_argument)
        .collect::<Vec<_>>()
        .join(" ")
}

fn prepare(root: &Path, file_name: &str) -> Result<String, String> {
    let root = std::path::absolute(root).map_err(|e| e.to_string())?;
    let exe = root.join("bin").join("winws.exe");
    if !exe.is_file() {
        return Err("В релизе нет bin\\winws.exe.".into());
    }
    let args = crate::winws::extract_winws_args(&root, file_name)
        .ok_or_else(|| format!("Не удалось прочитать аргументы стратегии «{file_name}»."))?;
    let image = image_path(&exe.to_string_lossy(), &args);
    if image.contains('\0') || image.encode_utf16().count() >= 32_767 {
        return Err("Недопустимая или слишком длинная командная строка службы.".into());
    }
    crate::maintenance::ensure_user_lists(&root);
    Ok(image)
}

fn sc(args: &[&str]) -> Result<(), String> {
    let (output, success) = sys::run_timeout("sc", args, CONTROL_TIMEOUT);
    if success {
        Ok(())
    } else {
        Err(format!(
            "Не удалось выполнить {} для службы «zapret». {}",
            args[0],
            output.trim()
        ))
    }
}

fn wait_for_state(expected: &str) -> Result<(), String> {
    let deadline = Instant::now() + CONTROL_TIMEOUT;
    loop {
        let state = sys::svc_query(SERVICE);
        if state.state.as_deref() == Some(expected) {
            return Ok(());
        }
        if !state.exists || Instant::now() >= deadline {
            return Err(format!(
                "Служба «zapret» не перешла в состояние {expected} ({}).",
                state.state.as_deref().unwrap_or("не найдена")
            ));
        }
        thread::sleep(Duration::from_millis(200));
    }
}

fn stop_service() -> Result<(), String> {
    let current = sys::svc_query(SERVICE);
    match current.state.as_deref() {
        None | Some("STOPPED") => Ok(()),
        Some("STOP_PENDING") => wait_for_state("STOPPED"),
        _ => {
            if let Err(error) = sc(&["stop", SERVICE]) {
                let state = sys::svc_query(SERVICE);
                if !matches!(state.state.as_deref(), Some("STOPPED" | "STOP_PENDING")) {
                    return Err(error);
                }
            }
            wait_for_state("STOPPED")
        }
    }
}

fn start_service() -> Result<(), String> {
    sc(&["start", SERVICE])?;
    thread::sleep(Duration::from_millis(300));
    wait_for_state("RUNNING")
}

#[cfg(windows)]
fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
fn read_image_path() -> Result<String, String> {
    use std::ptr::null_mut;
    use windows_sys::Win32::System::Registry::{
        RegGetValueW, HKEY_LOCAL_MACHINE, RRF_NOEXPAND, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ,
    };

    let key = wide(SERVICE_KEY);
    let name = wide("ImagePath");
    let flags = RRF_NOEXPAND | RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ;
    let mut bytes = 0;
    // QueryServiceConfigW has an 8 KiB output limit; ImagePath can exceed it.
    let result = unsafe {
        RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), name.as_ptr(), flags, null_mut(), null_mut(), &mut bytes)
    };
    if result != 0 {
        return Err(format!("Не удалось прочитать ImagePath службы ({result})."));
    }
    let mut buf = vec![0u16; (bytes as usize).div_ceil(2)];
    let result = unsafe {
        RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), name.as_ptr(), flags, null_mut(), buf.as_mut_ptr().cast(), &mut bytes)
    };
    if result != 0 {
        return Err(format!("Не удалось прочитать ImagePath службы ({result})."));
    }
    let end = buf.iter().position(|&ch| ch == 0).unwrap_or(buf.len());
    String::from_utf16(&buf[..end]).map_err(|e| e.to_string())
}

#[cfg(windows)]
fn write_strategy(file_name: &str) -> Result<(), String> {
    use windows_sys::Win32::System::Registry::{RegSetKeyValueW, HKEY_LOCAL_MACHINE, REG_SZ};

    let strategy = Path::new(file_name).file_stem().ok_or("Нет имени стратегии.")?;
    let key = wide(SERVICE_KEY);
    let name = wide(STRATEGY_VALUE);
    let value = wide(&strategy.to_string_lossy());
    let result = unsafe {
        RegSetKeyValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            name.as_ptr(),
            REG_SZ,
            value.as_ptr().cast(),
            (value.len() * 2) as u32,
        )
    };
    if result == 0 {
        Ok(())
    } else {
        Err(format!("Не удалось сохранить стратегию службы ({result})."))
    }
}

#[cfg(not(windows))]
fn read_image_path() -> Result<String, String> {
    Err("Служба zapret доступна только в Windows.".into())
}

#[cfg(not(windows))]
fn write_strategy(_: &str) -> Result<(), String> {
    Err("Служба zapret доступна только в Windows.".into())
}

fn verify_image_path(expected: &str) -> Result<(), String> {
    if read_image_path()? == expected {
        Ok(())
    } else {
        Err("Windows сохранила неполную командную строку службы «zapret».".into())
    }
}

fn with_cleanup(error: String, cleanup: Result<(), String>) -> String {
    match cleanup {
        Ok(()) => error,
        Err(cleanup_error) => format!("{error} Не удалось выполнить откат: {cleanup_error}"),
    }
}

pub fn install_service(
    root: &Path,
    file_name: &str,
    replace_existing: bool,
    before_start: impl FnOnce(),
) -> Result<(), String> {
    let previous = sys::svc_query(SERVICE);
    if previous.exists && !replace_existing {
        return Err("Служба Windows «zapret» уже установлена.".into());
    }
    let image = prepare(root, file_name)?;
    if previous.exists {
        let old_image = read_image_path()?;
        stop_service()?;
        let changed = sc(&["config", SERVICE, "binPath=", &image])
            .and_then(|()| verify_image_path(&image))
            .and_then(|()| start_service())
            .and_then(|()| write_strategy(file_name));
        if let Err(error) = changed {
            let rollback = stop_service()
                .and_then(|()| sc(&["config", SERVICE, "binPath=", &old_image]))
                .and_then(|()| verify_image_path(&old_image))
                .and_then(|()| {
                    if previous.state.as_deref() == Some("STOPPED") {
                        Ok(())
                    } else {
                        start_service()
                    }
                });
            return Err(with_cleanup(error, rollback));
        }
    } else {
        sc(&["create", SERVICE, "binPath=", &image, "start=", "auto"])?;
        let started = verify_image_path(&image).and_then(|()| {
            before_start();
            start_service().and_then(|()| write_strategy(file_name))
        });
        if let Err(error) = started {
            let cleanup = stop_service().and_then(|()| sc(&["delete", SERVICE]));
            return Err(with_cleanup(error, cleanup));
        }
    }
    Ok(())
}

// Disable and remove the service. WinDivert is shared with other programs;
// stopping it is enough to release the active driver for the next launch.
pub fn remove_service() {
    let _ = stop_service();
    let _ = sc(&["delete", SERVICE]);
    crate::winws::stop_winws();
    for name in ["WinDivert", "WinDivert14"] {
        sys::run("net", &["stop", name]);
    }
}

pub fn service_conflict() -> bool {
    sys::svc_query(SERVICE).exists
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[test]
    fn quotes_windows_arguments() {
        assert_eq!(quote_argument(r"C:\a b\"), r#""C:\a b\\""#);
        assert_eq!(quote_argument(r#"a"b"#), r#""a\"b""#);
    }

    #[test]
    fn image_path_preserves_all_long_strategy_arguments() {
        let exe = r"C:\QA long path\bin\winws.exe";
        let file = format!(r"--hostlist=C:\QA long path\{}\list.txt", "segment\\".repeat(25));
        let args: Vec<_> = (0..48).flat_map(|_| [file.clone(), "--new".to_string()]).collect();
        let image = image_path(exe, &args);
        assert!(image.encode_utf16().count() > 8191);
        assert_eq!(image.matches(&quote_argument(&file)).count(), 48);
        assert_eq!(image.matches(r#""--new""#).count(), 48);
        assert!(image.starts_with(r#""C:\QA long path\bin\winws.exe" "#));
    }
}
