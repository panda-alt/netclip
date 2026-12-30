use std::{ffi::OsStr, io, mem, os::windows::ffi::OsStrExt, path::Path, sync::{Mutex, OnceLock}, time::{Duration, Instant}};
use windows::{core::{BSTR, Interface}, Win32::System::{Com::{CoInitializeEx, CoUninitialize, CoCreateInstance, CoInitializeSecurity, COINIT_MULTITHREADED, COINIT_APARTMENTTHREADED, CLSCTX_INPROC_SERVER, RPC_C_AUTHN_LEVEL_PKT_PRIVACY, RPC_C_IMP_LEVEL_IMPERSONATE, EOAC_NONE}, Variant::VARIANT, TaskScheduler::*}};
use windows_sys::Win32::{
    Foundation::{CloseHandle, LocalFree, WAIT_OBJECT_0, HANDLE, ERROR_FILE_NOT_FOUND, ERROR_SUCCESS},
    Security::{LookupAccountNameW, GetTokenInformation, TokenUser, TokenGroups, TokenElevation, TOKEN_ELEVATION, TOKEN_USER, TOKEN_GROUPS, TOKEN_QUERY, IsWellKnownSid, WinBuiltinAdministratorsSid, Authorization::ConvertSidToStringSidW},
    System::{Registry::{HKEY_CURRENT_USER, RegGetValueW, RegDeleteKeyValueW, RRF_RT_REG_SZ}, Threading::{GetCurrentProcess, OpenProcessToken, GetExitCodeProcess, WaitForSingleObject, INFINITE}},
    UI::Shell::{ShellExecuteExW, SHELLEXECUTEINFOW, SEE_MASK_NOCLOSEPROCESS},
};
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const MARKER: &str = "Netclip Rust login task v1";
const HELPER: &str = "--netclip-startup-helper-v1";

fn wide(s: &OsStr) -> Vec<u16> { s.encode_wide().chain(Some(0)).collect() }
fn valid_sid(s: &str) -> bool {
    let mut parts = s.split('-');
    if parts.next() != Some("S") || parts.next() != Some("1") { return false; }
    let numbers: Vec<_> = parts.collect();
    (2..=16).contains(&numbers.len()) && numbers.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) && p.parse::<u64>().is_ok())
}
struct Handle(HANDLE);
impl Drop for Handle { fn drop(&mut self) { unsafe { CloseHandle(self.0); } } }
fn token_info(token: HANDLE, class: i32) -> io::Result<Vec<usize>> {
    let mut size = 0;
    unsafe { GetTokenInformation(token, class, std::ptr::null_mut(), 0, &mut size); }
    if size == 0 { return Err(io::Error::last_os_error()); }
    let mut data = vec![0usize; (size as usize).div_ceil(mem::size_of::<usize>())];
    if unsafe { GetTokenInformation(token, class, data.as_mut_ptr().cast(), size, &mut size) } == 0 { return Err(io::Error::last_os_error()); }
    Ok(data)
}
fn is_elevated() -> io::Result<bool> {
    unsafe {
        let mut token = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 { return Err(io::Error::last_os_error()); }
        let token = Handle(token);
        let data = token_info(token.0, TokenElevation)?;
        Ok((*data.as_ptr().cast::<TOKEN_ELEVATION>()).TokenIsElevated != 0)
    }
}
fn identity() -> io::Result<(String, bool)> {
    unsafe {
        let mut token = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 { return Err(io::Error::last_os_error()); }
        let token = Handle(token);
        let user = token_info(token.0, TokenUser)?;
        let sid = (*(user.as_ptr().cast::<TOKEN_USER>())).User.Sid;
        let mut text = std::ptr::null_mut();
        if ConvertSidToStringSidW(sid, &mut text) == 0 { return Err(io::Error::last_os_error()); }
        let mut len = 0;
        while *text.add(len) != 0 { len += 1; }
        let sid = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
        LocalFree(text.cast());
        if !valid_sid(&sid) { return Err(io::Error::other("登录用户 SID 无效")); }
        let groups = token_info(token.0, TokenGroups)?;
        let groups = &*groups.as_ptr().cast::<TOKEN_GROUPS>();
        let admin = std::slice::from_raw_parts(groups.Groups.as_ptr(), groups.GroupCount as usize).iter()
            .any(|g| (g.Attributes & (0x4 | 0x10)) != 0 && IsWellKnownSid(g.Sid, WinBuiltinAdministratorsSid) != 0);
        Ok((sid, admin))
    }
}
fn old_command(exe: &Path) -> Vec<u16> {
    let mut command = vec![b'"' as u16];
    command.extend(exe.as_os_str().encode_wide());
    command.extend("\" --hidden".encode_utf16());
    command.push(0);
    command
}
fn remove_own_run(exe: &Path) -> io::Result<()> {
    let key = wide(OsStr::new(RUN_KEY));
    let name = wide(OsStr::new("Netclip"));
    let mut size = 0;
    let result = unsafe { RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), std::ptr::null_mut(), &mut size) };
    if result == ERROR_FILE_NOT_FOUND { return Ok(()); }
    if result != ERROR_SUCCESS { return Err(io::Error::from_raw_os_error(result as i32)); }
    let mut data = vec![0u16; (size as usize + 1) / 2];
    let result = unsafe { RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), data.as_mut_ptr().cast(), &mut size) };
    if result != ERROR_SUCCESS { return Err(io::Error::from_raw_os_error(result as i32)); }
    while data.last() == Some(&0) { data.pop(); }
    let mut expected = old_command(exe);
    expected.pop();
    if !String::from_utf16_lossy(&data).eq_ignore_ascii_case(&String::from_utf16_lossy(&expected)) { return Ok(()); }
    let result = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()) };
    if result == ERROR_SUCCESS || result == ERROR_FILE_NOT_FOUND { Ok(()) } else { Err(io::Error::from_raw_os_error(result as i32)) }
}
struct Apartment;
impl Apartment {
    fn new() -> windows::core::Result<Self> {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()?; }
        Ok(Self)
    }
    fn shell() -> windows::core::Result<Self> {
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?; }
        Ok(Self)
    }
}
impl Drop for Apartment { fn drop(&mut self) { unsafe { CoUninitialize(); } } }
fn task_name(sid: &str) -> BSTR { BSTR::from(format!("Netclip-Rust-{sid}")) }
fn connect() -> windows::core::Result<ITaskService> {
    static SECURITY: OnceLock<Result<(), i32>> = OnceLock::new();
    let security = SECURITY.get_or_init(|| unsafe {
        match CoInitializeSecurity(None, -1, None, None, RPC_C_AUTHN_LEVEL_PKT_PRIVACY,
            RPC_C_IMP_LEVEL_IMPERSONATE, None, EOAC_NONE, None) {
            Ok(()) => Ok(()),
            Err(e) if e.code().0 == 0x80010119u32 as i32 => Ok(()), // RPC_E_TOO_LATE
            Err(e) => Err(e.code().0),
        }
    });
    if let Err(code) = security { return Err(windows::core::Error::from_hresult(windows::core::HRESULT(*code))); }
    unsafe {
        let service: ITaskService = CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)?;
        let empty = VARIANT::default();
        service.Connect(&empty, &empty, &empty, &empty)?;
        Ok(service)
    }
}
fn bstr_value(f: impl FnOnce(*mut BSTR) -> windows::core::Result<()>) -> windows::core::Result<String> {
    let mut value = BSTR::new();
    f(&mut value)?;
    Ok(value.to_string())
}
fn eq_path(a: &str, b: &str) -> bool { a.eq_ignore_ascii_case(b) }
// Task Scheduler may return an account name even when registered using a SID.
fn same_user(value: &str, sid: &str) -> windows::core::Result<bool> {
    if valid_sid(value) { return Ok(value.eq_ignore_ascii_case(sid)); }
    if value.is_empty() { return Ok(false); }
    let name = wide(OsStr::new(value));
    unsafe {
        let (mut bytes, mut domain_len, mut usage) = (0, 0, 0);
        LookupAccountNameW(std::ptr::null(), name.as_ptr(), std::ptr::null_mut(), &mut bytes,
            std::ptr::null_mut(), &mut domain_len, &mut usage);
        if bytes == 0 { return Err(windows::core::Error::from_win32()); }
        let mut buffer = vec![0usize; (bytes as usize).div_ceil(mem::size_of::<usize>())];
        let mut domain = vec![0u16; domain_len as usize];
        if LookupAccountNameW(std::ptr::null(), name.as_ptr(), buffer.as_mut_ptr().cast(), &mut bytes,
            domain.as_mut_ptr(), &mut domain_len, &mut usage) == 0 {
            return Err(windows::core::Error::from_win32());
        }
        let mut text = std::ptr::null_mut();
        if ConvertSidToStringSidW(buffer.as_mut_ptr().cast(), &mut text) == 0 {
            return Err(windows::core::Error::from_win32());
        }
        let mut len = 0;
        while *text.add(len) != 0 { len += 1; }
        let resolved = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
        LocalFree(text.cast());
        Ok(resolved.eq_ignore_ascii_case(sid))
    }
}
fn owned(task: &IRegisteredTask, sid: &str) -> windows::core::Result<Option<(String, String)>> {
    unsafe {
        let def = task.Definition()?;
        let info = def.RegistrationInfo()?;
        if bstr_value(|p| info.Description(p))? != MARKER { return Ok(None); }
        let principal = def.Principal()?;
        if !same_user(&bstr_value(|p| principal.UserId(p))?, sid)? { return Ok(None); }
        let actions = def.Actions()?;
        let mut count = 0;
        actions.Count(&mut count)?;
        if count != 1 { return Ok(None); }
        let action = actions.get_Item(1)?;
        let mut kind = TASK_ACTION_TYPE::default();
        action.Type(&mut kind)?;
        if kind != TASK_ACTION_EXEC { return Ok(None); }
        let exec: IExecAction = action.cast()?;
        let path = bstr_value(|p| exec.Path(p))?;
        let args = bstr_value(|p| exec.Arguments(p))?;
        let dir = bstr_value(|p| exec.WorkingDirectory(p))?;
        let p = Path::new(&path);
        // Only accept the known portable executable shape. Never execute the old path.
        if !p.is_absolute() || !p.file_name().is_some_and(|n| n.eq_ignore_ascii_case("netclip.exe")) ||
            args != "--hidden" || !p.parent().is_some_and(|d| eq_path(&d.to_string_lossy(), &dir)) { return Ok(None); }
        Ok(Some((path, dir)))
    }
}
fn get_task(folder: &ITaskFolder, name: &BSTR) -> windows::core::Result<Option<IRegisteredTask>> {
    unsafe { match folder.GetTask(name) {
        Ok(t) => Ok(Some(t)),
        Err(e) if e.code().0 == 0x80070002u32 as i32 => Ok(None),
        Err(e) => Err(e),
    }}
}
fn conflict() -> windows::core::Error { windows::core::Error::new(windows::core::HRESULT(0x8004A001u32 as i32), "同名计划任务不属于本程序，已保留") }
fn path_text(p: &Path) -> io::Result<&str> { p.to_str().ok_or_else(|| io::Error::other("程序路径包含无效 Unicode")) }
fn status_for(sid: &str, exe: &Path) -> io::Result<bool> {
    let exe_text = path_text(exe)?;
    let dir = path_text(exe.parent().ok_or_else(|| io::Error::other("无法确定程序目录"))?)?;
    let query = || -> windows::core::Result<bool> {
        let _apartment = Apartment::new()?;
        unsafe {
            let service = connect()?;
            let folder = service.GetFolder(&BSTR::from("\\"))?;
            let Some(task) = get_task(&folder, &task_name(sid))? else { return Ok(false); };
            let Some((path, workdir)) = owned(&task, sid)? else { return Err(conflict()); };
            let def = task.Definition()?;
            let principal = def.Principal()?;
            let (mut logon, mut level) = (TASK_LOGON_TYPE::default(), TASK_RUNLEVEL_TYPE::default());
            principal.LogonType(&mut logon)?;
            principal.RunLevel(&mut level)?;
            let triggers = def.Triggers()?;
            let mut count = 0;
            triggers.Count(&mut count)?;
            if count != 1 { return Ok(false); }
            let trigger = triggers.get_Item(1)?;
            let mut kind = TASK_TRIGGER_TYPE2::default();
            let mut enabled = Default::default();
            trigger.Type(&mut kind)?;
            trigger.Enabled(&mut enabled)?;
            if kind != TASK_TRIGGER_LOGON { return Ok(false); }
            let logon_trigger: ILogonTrigger = trigger.cast()?;
            let trigger_sid = bstr_value(|p| logon_trigger.UserId(p))?;
            Ok(task.Enabled()?.0 != 0 && enabled.0 != 0 && logon == TASK_LOGON_INTERACTIVE_TOKEN &&
                level == TASK_RUNLEVEL_HIGHEST && same_user(&trigger_sid, sid)? &&
                eq_path(&path, exe_text) && eq_path(&workdir, dir))
        }
    };
    query().map_err(|e| io::Error::other(e.to_string()))
}
fn definition(service: &ITaskService, sid: &str, exe: &Path, highest: bool, test: bool) -> windows::core::Result<ITaskDefinition> {
    unsafe {
        let def = service.NewTask(0)?;
        def.RegistrationInfo()?.SetDescription(&BSTR::from(MARKER))?;
        let principal = def.Principal()?;
        principal.SetUserId(&BSTR::from(sid))?;
        principal.SetLogonType(TASK_LOGON_INTERACTIVE_TOKEN)?;
        principal.SetRunLevel(if highest { TASK_RUNLEVEL_HIGHEST } else { TASK_RUNLEVEL_LUA })?;
        let settings = def.Settings()?;
        settings.SetDisallowStartIfOnBatteries(false.into())?;
        settings.SetStopIfGoingOnBatteries(false.into())?;
        settings.SetStartWhenAvailable(true.into())?;
        settings.SetExecutionTimeLimit(&BSTR::from("PT0S"))?;
        if test {
            settings.SetEnabled(false.into())?;
        } else {
            let trigger = def.Triggers()?.Create(TASK_TRIGGER_LOGON)?;
            let trigger: ILogonTrigger = trigger.cast()?;
            trigger.SetUserId(&BSTR::from(sid))?;
        }
        let action = def.Actions()?.Create(TASK_ACTION_EXEC)?;
        let action: IExecAction = action.cast()?;
        let path = exe.to_str().ok_or_else(|| windows::core::Error::from_hresult(windows::core::HRESULT(0x80070057u32 as i32)))?;
        let dir = exe.parent().and_then(Path::to_str).ok_or_else(|| windows::core::Error::from_hresult(windows::core::HRESULT(0x80070057u32 as i32)))?;
        action.SetPath(&BSTR::from(path))?;
        action.SetArguments(&BSTR::from("--hidden"))?;
        action.SetWorkingDirectory(&BSTR::from(dir))?;
        Ok(def)
    }
}
fn change_task(enable: bool, sid: &str, exe: &Path) -> windows::core::Result<()> {
    let _apartment = Apartment::new()?;
    unsafe {
        let service = connect()?;
        let folder = service.GetFolder(&BSTR::from("\\"))?;
        let name = task_name(sid);
        let existing = get_task(&folder, &name)?;
        if let Some(task) = &existing { if owned(task, sid)?.is_none() { return Err(conflict()); } }
        if enable {
            let def = definition(&service, sid, exe, true, false)?;
            let empty = VARIANT::default();
            let user = VARIANT::from(BSTR::from(sid));
            // CREATE and UPDATE separately avoid overwriting an unexpected task created in the meantime.
            let flags = if existing.is_some() { TASK_UPDATE } else { TASK_CREATE };
            folder.RegisterTaskDefinition(&name, &def, flags.0, &user, &empty, TASK_LOGON_INTERACTIVE_TOKEN, &empty)?;
        } else if existing.is_some() {
            folder.DeleteTask(&name, 0)?;
        }
        Ok(())
    }
}
fn elevate(enable: bool, sid: &str) -> io::Result<()> {
    let _apartment = Apartment::shell().map_err(|e| io::Error::other(e.to_string()))?;
    let exe = wide(std::env::current_exe()?.as_os_str());
    let verb = wide(OsStr::new("runas"));
    let args = wide(OsStr::new(&format!("{HELPER} {} {sid}", if enable { "enable" } else { "disable" })));
    let mut info: SHELLEXECUTEINFOW = unsafe { mem::zeroed() };
    info.cbSize = mem::size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask = SEE_MASK_NOCLOSEPROCESS;
    info.lpVerb = verb.as_ptr();
    info.lpFile = exe.as_ptr();
    info.lpParameters = args.as_ptr();
    info.nShow = 0;
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        let error = io::Error::last_os_error();
        return if error.raw_os_error() == Some(1223) { Err(io::Error::new(io::ErrorKind::PermissionDenied, "已取消管理员授权")) } else { Err(error) };
    }
    if info.hProcess.is_null() { return Err(io::Error::other("未获得提权进程句柄")); }
    let process = Handle(info.hProcess);
    if unsafe { WaitForSingleObject(process.0, INFINITE) } != WAIT_OBJECT_0 { return Err(io::Error::last_os_error()); }
    let mut code = 1;
    if unsafe { GetExitCodeProcess(process.0, &mut code) } == 0 { return Err(io::Error::last_os_error()); }
    match code {
        0 => Ok(()),
        42 => Err(io::Error::other("同名计划任务不属于本程序，已保留")),
        44 => Err(io::Error::new(io::ErrorKind::PermissionDenied, "授权账户与登录用户不一致")),
        _ => Err(io::Error::other(format!("任务计划程序操作失败（退出码 {code}）"))),
    }
}
// Handle any helper invocation before normal startup, including malformed invocations.
pub fn helper_entry() -> Option<i32> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.first().is_none_or(|a| a != HELPER) { return None; }
    let parsed = || -> Option<(bool, &str)> {
        if args.len() != 3 { return None; }
        let enable = match args[1].to_str()? { "enable" => true, "disable" => false, _ => return None };
        let sid = args[2].to_str()?;
        valid_sid(sid).then_some((enable, sid))
    };
    let Some((enable, sid)) = parsed() else { return Some(43); };
    let Ok((actual, admin)) = identity() else { return Some(43); };
    if actual != sid || !admin || !is_elevated().unwrap_or(false) { return Some(44); }
    let Ok(exe) = std::env::current_exe() else { return Some(43); };
    if !exe.file_name().is_some_and(|n| n.eq_ignore_ascii_case("netclip.exe")) { return Some(43); }
    Some(match change_task(enable, sid, &exe) {
        Ok(()) => 0,
        Err(e) if e.code().0 == 0x8004A001u32 as i32 => 42,
        Err(_) => 43,
    })
}
#[derive(Default)]
struct StatusCache {
    value: Option<Result<bool, String>>,
    checked: Option<Instant>,
    refreshing: bool,
    generation: u64,
}
static STATUS: OnceLock<Mutex<StatusCache>> = OnceLock::new();
fn status_cache() -> &'static Mutex<StatusCache> { STATUS.get_or_init(Default::default) }
fn query_status() -> io::Result<bool> {
    let (sid, _) = identity()?;
    status_for(&sid, &std::env::current_exe()?)
}

pub fn enabled() -> io::Result<bool> {
    let mut cache = status_cache().lock().unwrap_or_else(|e| e.into_inner());
    let stale = cache.checked.is_none_or(|t| t.elapsed() >= Duration::from_secs(60));
    if stale && !cache.refreshing {
        cache.refreshing = true;
        let generation = cache.generation;
        if let Err(error) = std::thread::Builder::new().name("startup-status".into()).spawn(move || {
            let value = query_status().map_err(|e| e.to_string());
            let mut cache = status_cache().lock().unwrap_or_else(|e| e.into_inner());
            if cache.generation == generation {
                cache.value = Some(value);
                cache.checked = Some(Instant::now());
                cache.refreshing = false;
            }
        }) {
            cache.refreshing = false;
            cache.checked = Some(Instant::now());
            cache.value = Some(Err(error.to_string()));
        }
    }
    match &cache.value {
        Some(Ok(value)) => Ok(*value),
        Some(Err(error)) => Err(io::Error::other(error.clone())),
        None => Err(io::Error::new(io::ErrorKind::WouldBlock, "正在读取登录任务状态")),
    }
}
pub fn set(enable: bool) -> io::Result<()> {
    let (sid, admin) = identity()?;
    if enable && !admin {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "当前登录用户不属于本机管理员组，无法以管理员权限登录自启"));
    }
    let exe = std::env::current_exe()?;
    elevate(enable, &sid)?;
    {
        let mut cache = status_cache().lock().unwrap_or_else(|e| e.into_inner());
        cache.generation += 1;
        cache.value = None;
        cache.checked = None;
        cache.refreshing = false;
    }
    let actual = query_status();
    {
        let mut cache = status_cache().lock().unwrap_or_else(|e| e.into_inner());
        cache.value = Some(actual.as_ref().copied().map_err(|e| e.to_string()));
        cache.checked = Some(Instant::now());
    }
    if actual? != enable { return Err(io::Error::other("计划任务状态与请求不一致")); }
    remove_own_run(&exe).map_err(|e| io::Error::other(format!("登录任务已更新，但旧自启项清理失败：{e}")))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validates_sid_and_portable_command() {
        assert!(valid_sid("S-1-5-21-123-456-1001"));
        for sid in ["S-1-", "S-1-5-21;exit", "S-1-5-21 ", "S-1-5--1"] { assert!(!valid_sid(sid)); }
        assert_eq!(String::from_utf16(&old_command(Path::new(r"C:\Portable Files\微信\netclip.exe"))).unwrap(),
            "\"C:\\Portable Files\\微信\\netclip.exe\" --hidden\0");
    }
    #[test]
    fn resolves_current_account() {
        let (sid, _) = identity().unwrap();
        let output = std::process::Command::new("whoami").output().unwrap();
        let account = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        assert!(same_user(&sid, &sid).unwrap());
        assert!(same_user(&account, &sid).unwrap());
        assert!(!same_user("", &sid).unwrap());
    }
    #[test]
    fn inspect_existing_task_read_only() {
        let (sid, _) = identity().unwrap();
        let _apartment = Apartment::new().unwrap();
        let service = connect().unwrap();
        let folder = unsafe { service.GetFolder(&BSTR::from("\\")) }.unwrap();
        if let Some(task) = get_task(&folder, &task_name(&sid)).unwrap() {
            let result = owned(&task, &sid).unwrap();
            assert!(result.is_some(), "existing named task does not match application ownership");
        }
    }
    #[test]
    #[ignore = "Requires explicit NETCLIP_COM_SELFTEST=1; creates a disabled temporary task"]
    fn isolated_com_selftest() {
        assert_eq!(std::env::var("NETCLIP_COM_SELFTEST").as_deref(), Ok("1"));
        let (sid, _) = identity().unwrap();
        let exe = std::env::current_exe().unwrap().with_file_name("netclip.exe");
        let _apartment = Apartment::new().unwrap();
        let service = connect().unwrap();
        let folder = unsafe { service.GetFolder(&BSTR::from("\\")) }.unwrap();
        let highest = definition(&service, &sid, &exe, true, false).unwrap();
        unsafe {
            let principal = highest.Principal().unwrap();
            let mut level = TASK_RUNLEVEL_TYPE::default();
            let mut logon = TASK_LOGON_TYPE::default();
            principal.RunLevel(&mut level).unwrap();
            principal.LogonType(&mut logon).unwrap();
            assert_eq!(level, TASK_RUNLEVEL_HIGHEST);
            assert_eq!(logon, TASK_LOGON_INTERACTIVE_TOKEN);
        }
        let name = BSTR::from(format!("Netclip-SelfTest-{:032x}", windows::core::GUID::new().unwrap().to_u128()));
        // Exercise the same ownership fields as a production task. Keep the
        // task disabled throughout and disable its logon trigger as well.
        let def = definition(&service, &sid, &exe, is_elevated().unwrap(), false).unwrap();
        unsafe {
            def.Settings().unwrap().SetEnabled(false.into()).unwrap();
            def.Triggers().unwrap().get_Item(1).unwrap().SetEnabled(false.into()).unwrap();
        }
        let empty = VARIANT::default();
        let user = VARIANT::from(BSTR::from(sid.as_str()));
        // CREATE never overwrites an existing task. This definition is disabled
        // and has a disabled logon trigger. No Run call is made.
        let task = unsafe { folder.RegisterTaskDefinition(&name, &def, TASK_CREATE.0, &user, &empty, TASK_LOGON_INTERACTIVE_TOKEN, &empty) }.unwrap();
        struct Cleanup<'a> { folder: &'a ITaskFolder, name: &'a BSTR, active: bool }
        impl Drop for Cleanup<'_> {
            fn drop(&mut self) {
                if self.active {
                    if let Err(e) = unsafe { self.folder.DeleteTask(self.name, 0) } {
                        eprintln!("Temporary self-test task cleanup failed for {}: {e}", self.name);
                    }
                }
            }
        }
        let mut cleanup = Cleanup { folder: &folder, name: &name, active: true };
        unsafe {
            assert_eq!(task.Enabled().unwrap().0, 0);
            let triggers = task.Definition().unwrap().Triggers().unwrap();
            let mut count = -1;
            triggers.Count(&mut count).unwrap();
            assert_eq!(count, 1);
            let trigger = triggers.get_Item(1).unwrap();
            let mut enabled = Default::default();
            trigger.Enabled(&mut enabled).unwrap();
            assert_eq!(enabled.0, 0);
            let registered = get_task(&folder, &name).unwrap().unwrap();
            fn assert_trigger_user(task: &IRegisteredTask, sid: &str) {
                unsafe {
                    let trigger = task.Definition().unwrap().Triggers().unwrap().get_Item(1).unwrap();
                    let logon: ILogonTrigger = trigger.cast().unwrap();
                    let user = bstr_value(|p| logon.UserId(p)).unwrap();
                    assert!(same_user(&user, sid).unwrap());
                }
            }
            assert!(owned(&registered, &sid).unwrap().is_some());
            assert_trigger_user(&registered, &sid);
            let empty = VARIANT::default();
            folder.RegisterTaskDefinition(&name, &def, TASK_UPDATE.0, &user, &empty, TASK_LOGON_INTERACTIVE_TOKEN, &empty).unwrap();
            let updated = get_task(&folder, &name).unwrap().unwrap();
            assert!(owned(&updated, &sid).unwrap().is_some());
            assert_trigger_user(&updated, &sid);
            assert_eq!(updated.Enabled().unwrap().0, 0);
            folder.DeleteTask(&name, 0).expect("temporary task cleanup failed");
        }
        cleanup.active = false;
        assert!(get_task(&folder, &name).unwrap().is_none());
    }
}

