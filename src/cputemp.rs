// The CPU temperature without another program open.
//
// Only a driver can read it, and the PawnIO driver only talks to
// administrators. So a small Windows service does the reading, and the app
// stays without administrator rights:
//
//   PawnIO driver -> service (this exe, copied to Program Files) -> registry -> app
//
// The service takes no input from other programs. It reads one sensor and
// writes one number under HKLM, where everyone can read and only
// administrators can write. The copy in Program Files matters: a service that
// ran from a folder the user can write to would let any program replace it
// and get full rights.
//
// PawnIO isn't included. The user installs it from its own site. The module it
// runs is in assets/pawnio, with its license.

use std::cell::Cell;
use std::io::{Error, Result};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use windows::core::{w, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_CANCELLED, ERROR_SERVICE_DOES_NOT_EXIST, HANDLE, WAIT_ABANDONED,
    WAIT_OBJECT_0,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::Com::{
    CoInitializeEx, CoTaskMemFree, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
};
use windows::Win32::System::Services::{
    ChangeServiceConfig2W, SC_HANDLE, SERVICE_CONFIG_REQUIRED_PRIVILEGES_INFO,
    SERVICE_REQUIRED_PRIVILEGES_INFOW,
};
use windows::Win32::System::Threading::{
    CreateMutexW, GetExitCodeProcess, ReleaseMutex, WaitForSingleObject, INFINITE,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::UI::Shell::{
    FOLDERID_ProgramFiles, SHGetKnownFolderPath, ShellExecuteExW, KF_FLAG_DEFAULT,
    SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
};
use windows_service::service::{
    Service, ServiceAccess, ServiceAction, ServiceActionType, ServiceControl, ServiceControlAccept,
    ServiceErrorControl, ServiceExitCode, ServiceFailureActions, ServiceFailureResetPeriod,
    ServiceInfo, ServiceStartType, ServiceState, ServiceStatus, ServiceType,
};
use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};
use windows_service::{define_windows_service, service_dispatcher};
use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_ALL_ACCESS, REG_OPTION_VOLATILE};
use winreg::{RegKey, HKEY};

const SERVICE: &str = "DisplayPushTemperature";
const RUN: &str = "--temperature-service";
const INSTALL: &str = "--install-temperature-service";
const REMOVE: &str = "--remove-temperature-service";

/// Where the service leaves its number. Gone after a restart, so nothing old
/// is ever left behind and nothing is written to disk.
const SHARED: &str = r"SOFTWARE\DisplayPushTemperature";
const TENTHS: &str = "TenthsOfCelsius";
const PROBLEM: &str = "Problem";
/// Changes with every reading. Windows doesn't count writing the same number
/// again as a change, so a steady temperature would look old without it.
const COUNT: &str = "Count";

/// Runs the service, or sets it up or removes it when started as
/// administrator for that. Returns the exit code, or `None` for a normal start.
pub fn handle_command(args: &[String]) -> Option<i32> {
    let result = match args.get(1)?.as_str() {
        RUN => service_dispatcher::start(SERVICE, ffi_service_main).map_err(plain),
        INSTALL => install(),
        REMOVE => remove(),
        _ => return None,
    };
    Some(match result {
        Ok(()) => 0,
        Err(e) => e.raw_os_error().filter(|code| *code != 0).unwrap_or(1),
    })
}

fn plain(e: windows_service::Error) -> Error {
    match e {
        windows_service::Error::Winapi(e) => e,
        e => Error::other(e.to_string()),
    }
}

// ---- What the app sees ----

/// The temperature in °C, if the service shared one recently.
pub fn read(max_age: Duration) -> Option<f32> {
    read_from(HKEY_LOCAL_MACHINE, SHARED, max_age)
}

fn read_from(root: HKEY, path: &str, max_age: Duration) -> Option<f32> {
    let key = RegKey::predef(root).open_subkey(path).ok()?;
    let written = key.query_info().ok()?.get_last_write_time_chrono(); // UTC
    let age = chrono::Utc::now().naive_utc() - written;
    if age.to_std().unwrap_or_default() > max_age {
        return None;
    }
    let tenths: u32 = key.get_value(TENTHS).ok()?;
    Some(tenths as f32 / 10.0)
}

/// How far the setup is.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Setup {
    /// The PawnIO driver is there.
    pub driver: bool,
    /// Our service is there.
    pub service: bool,
    /// What the service says is wrong.
    pub problem: Option<String>,
}

impl Setup {
    pub fn check() -> Self {
        let machine = RegKey::predef(HKEY_LOCAL_MACHINE);
        let service = format!(r"SYSTEM\CurrentControlSet\Services\{SERVICE}");
        let problem = machine.open_subkey(SHARED).and_then(|k| k.get_value(PROBLEM)).ok();
        Self {
            driver: match open_driver() {
                Ok(_) => true,
                // It's there, it just doesn't talk to us.
                Err(e) => e.raw_os_error() == Some(ERROR_ACCESS_DENIED.0 as i32),
            },
            service: machine.open_subkey(service).is_ok(),
            problem,
        }
    }
}

/// Whether the module knows this PC's CPU: AMD families 17h to 1Ah, which is
/// every Ryzen so far.
pub fn cpu_is_supported() -> bool {
    matches!(cpu(), Some((0x17..=0x1A, _)))
}

/// Family and name of an AMD CPU.
#[allow(unused_unsafe)] // newer compilers call these safe
fn cpu() -> Option<(u32, String)> {
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::__cpuid;
        // SAFETY: every 64-bit x86 CPU has this instruction.
        let ask = |n| unsafe { __cpuid(n) };
        let vendor = ask(0);
        if [vendor.ebx, vendor.edx, vendor.ecx].map(u32::to_le_bytes).concat() != b"AuthenticAMD" {
            return None;
        }
        let signature = ask(1).eax;
        let family = match signature >> 8 & 0xF {
            0xF => 0xF + (signature >> 20 & 0xFF),
            family => family,
        };
        let name: Vec<u8> = (0x8000_0002..=0x8000_0004)
            .flat_map(|n| {
                let part = ask(n);
                [part.eax, part.ebx, part.ecx, part.edx].map(u32::to_le_bytes).concat()
            })
            .collect();
        Some((family, String::from_utf8_lossy(&name).trim_matches(['\0', ' ']).to_string()))
    }
    #[cfg(not(target_arch = "x86_64"))]
    None
}

#[derive(Clone, Copy, PartialEq)]
pub enum Change {
    SetUp,
    Remove,
}

/// Asks Windows for permission, then sets up or removes the service. Windows
/// shows its own question, so this doesn't wait: the answer comes later.
pub fn start_change(change: Change) -> Receiver<std::result::Result<(), String>> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let flag = if change == Change::SetUp { INSTALL } else { REMOVE };
        let _ = tx.send(as_administrator(flag).map_err(|e| {
            if e.raw_os_error() == Some(ERROR_CANCELLED.0 as i32) {
                String::from("Windows didn't get permission, so nothing changed.")
            } else {
                format!("That didn't work: {e}")
            }
        }));
    });
    rx
}

fn as_administrator(flag: &str) -> Result<()> {
    let exe = HSTRING::from(std::env::current_exe()?.as_path());
    let flag = HSTRING::from(flag);
    let mut run = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(exe.as_ptr()),
        lpParameters: PCWSTR(flag.as_ptr()),
        ..Default::default()
    };
    let mut code = 0;
    // SAFETY: the strings outlive the call, and the process handle is ours.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        ShellExecuteExW(&mut run).map_err(from_windows)?;
        if run.hProcess.is_invalid() {
            return Err(Error::other("Windows didn't start it"));
        }
        let process = OwnedHandle::from_raw_handle(run.hProcess.0);
        WaitForSingleObject(HANDLE(process.as_raw_handle()), INFINITE);
        GetExitCodeProcess(HANDLE(process.as_raw_handle()), &mut code).map_err(from_windows)?;
    }
    match code {
        0 => Ok(()),
        1 => Err(Error::other("Windows gave no reason")),
        code => Err(Error::from_raw_os_error(code as i32)),
    }
}

/// Keeps the plain Windows error number, which says more than the wrapped one.
fn from_windows(e: windows::core::Error) -> Error {
    let code = e.code().0 as u32;
    match code >> 16 {
        0x8007 => Error::from_raw_os_error((code & 0xFFFF) as i32),
        _ => Error::other(e.message()),
    }
}

// ---- Setting up and removing, as administrator ----

/// `C:\Program Files\DisplayPush`. Asked from Windows, not the environment,
/// which other programs can change.
fn folder() -> Result<PathBuf> {
    // SAFETY: Windows gives us a string that we have to free.
    unsafe {
        let path = SHGetKnownFolderPath(&FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, None)
            .map_err(from_windows)?;
        let text = path.to_string();
        CoTaskMemFree(Some(path.0.cast()));
        Ok(PathBuf::from(text.map_err(Error::other)?).join("DisplayPush"))
    }
}

const EXE: &str = "displaypush-temperature.exe";

fn install() -> Result<()> {
    let access = ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE;
    let manager = ServiceManager::local_computer(None::<&str>, access).map_err(plain)?;
    let existing = open_service(&manager)?;
    if let Some(service) = &existing {
        stop(service)?;
    }
    let folder = folder()?;
    std::fs::create_dir_all(&folder)?;
    let exe = folder.join(EXE);
    let from = std::env::current_exe()?;
    // The old copy can stay locked for a moment after its service stops.
    patiently(|| std::fs::copy(&from, &exe))?;

    let info = ServiceInfo {
        name: SERVICE.into(),
        display_name: "DisplayPush CPU temperature".into(),
        service_type: ServiceType::OWN_PROCESS,
        start_type: ServiceStartType::AutoStart,
        error_control: ServiceErrorControl::Normal,
        executable_path: exe,
        launch_arguments: vec![RUN.into()],
        dependencies: vec![],
        account_name: None, // PawnIO only lets the system account and administrators in
        account_password: None,
    };
    let service = match existing {
        Some(service) => {
            service.change_config(&info).map_err(plain)?;
            service
        }
        None => manager.create_service(&info, ServiceAccess::ALL_ACCESS).map_err(plain)?,
    };
    service
        .set_description("Reads the CPU temperature for DisplayPush, through the PawnIO driver.")
        .map_err(plain)?;
    drop_privileges(&service)?;
    let again = |seconds| ServiceAction {
        action_type: ServiceActionType::Restart,
        delay: Duration::from_secs(seconds),
    };
    service
        .update_failure_actions(ServiceFailureActions {
            reset_period: ServiceFailureResetPeriod::After(Duration::from_secs(24 * 60 * 60)),
            reboot_msg: None,
            command: None,
            actions: Some(vec![again(5), again(60), again(600)]),
        })
        .map_err(plain)?;
    service.start::<&str>(&[]).map_err(plain)
}

/// The system account can do a lot that this service never needs, such as
/// loading drivers or reading any file. Windows takes those rights away at
/// every start.
fn drop_privileges(service: &Service) -> Result<()> {
    let mut keep: Vec<u16> = "SeChangeNotifyPrivilege\0\0".encode_utf16().collect();
    let info = SERVICE_REQUIRED_PRIVILEGES_INFOW { pmszRequiredPrivileges: PWSTR(keep.as_mut_ptr()) };
    // SAFETY: the service is open, and the list outlives the call.
    unsafe {
        ChangeServiceConfig2W(
            SC_HANDLE(service.raw_handle()),
            SERVICE_CONFIG_REQUIRED_PRIVILEGES_INFO,
            Some((&raw const info).cast()),
        )
    }
    .map_err(from_windows)
}

fn remove() -> Result<()> {
    let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
        .map_err(plain)?;
    if let Some(service) = open_service(&manager)? {
        stop(&service)?;
        service.delete().map_err(plain)?;
    }
    let folder = folder()?;
    let exe = folder.join(EXE);
    if exe.exists() {
        patiently(|| std::fs::remove_file(&exe))?;
    }
    // Only if it's empty: anything else in there isn't ours.
    let _ = std::fs::remove_dir(&folder);
    let _ = RegKey::predef(HKEY_LOCAL_MACHINE).delete_subkey(SHARED);
    Ok(())
}

fn open_service(manager: &ServiceManager) -> Result<Option<Service>> {
    match manager.open_service(SERVICE, ServiceAccess::ALL_ACCESS).map_err(plain) {
        Ok(service) => Ok(Some(service)),
        Err(e) if e.raw_os_error() == Some(ERROR_SERVICE_DOES_NOT_EXIST.0 as i32) => Ok(None),
        Err(e) => Err(e),
    }
}

fn stop(service: &Service) -> Result<()> {
    let is_stopped = || {
        let status = service.query_status().map_err(plain)?;
        Ok::<_, Error>(status.current_state == ServiceState::Stopped)
    };
    if is_stopped()? {
        return Ok(());
    }
    service.stop().map_err(plain)?;
    let start = Instant::now();
    while !is_stopped()? {
        if start.elapsed() > Duration::from_secs(15) {
            return Err(Error::other("the service didn't stop"));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

/// Tries for up to 10 seconds.
fn patiently<T>(mut action: impl FnMut() -> Result<T>) -> Result<T> {
    let start = Instant::now();
    loop {
        match action() {
            Err(_) if start.elapsed() < Duration::from_secs(10) => {
                std::thread::sleep(Duration::from_millis(200));
            }
            result => return result,
        }
    }
}

// ---- The service ----

define_windows_service!(ffi_service_main, service_main);

fn service_main(_: Vec<std::ffi::OsString>) {
    let (tx, stopped) = channel();
    let status = service_control_handler::register(SERVICE, move |event| match event {
        ServiceControl::Stop | ServiceControl::Shutdown => {
            let _ = tx.send(());
            ServiceControlHandlerResult::NoError
        }
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        _ => ServiceControlHandlerResult::NotImplemented,
    });
    let Ok(status) = status else { return };
    let say = |state, accepted, code| {
        status.set_service_status(ServiceStatus {
            service_type: ServiceType::OWN_PROCESS,
            current_state: state,
            controls_accepted: accepted,
            exit_code: ServiceExitCode::Win32(code),
            checkpoint: 0,
            wait_hint: Duration::ZERO,
            process_id: None,
        })
    };
    let accepted = ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN;
    if say(ServiceState::Running, accepted, 0).is_err() {
        return;
    }
    let result = Shared::create(HKEY_LOCAL_MACHINE, SHARED)
        .map(|shared| keep_reading(&shared, &stopped, Reader::open, Reader::read));
    let code = result.err().and_then(|e| e.raw_os_error()).unwrap_or(0) as u32;
    let _ = say(ServiceState::Stopped, ServiceControlAccept::empty(), code);
}

const INTERVAL: Duration = Duration::from_secs(1);
/// Between tries once it's clear that something is missing.
const SLOW: Duration = Duration::from_secs(10);
/// Failures in a row before the app hears about it.
const PATIENCE: u32 = 3;

/// Reads until told to stop. After a failure it starts over with a fresh
/// connection, for example after PawnIO was updated.
fn keep_reading<R>(
    shared: &Shared,
    stopped: &Receiver<()>,
    open: impl Fn() -> std::result::Result<R, String>,
    read: impl Fn(&R) -> std::result::Result<f32, String>,
) {
    let mut reader = None;
    let mut failures = 0;
    loop {
        let result = match reader.take() {
            Some(reader) => Ok(reader),
            None => open(),
        }
        .and_then(|r| {
            let celsius = read(&r)?;
            reader = Some(r);
            Ok(celsius)
        });
        match result {
            Ok(celsius) => {
                failures = 0;
                shared.temperature(celsius);
            }
            Err(why) => {
                failures += 1;
                if failures >= PATIENCE {
                    shared.problem(&why);
                }
            }
        }
        let wait = if failures >= PATIENCE { SLOW } else { INTERVAL };
        match stopped.recv_timeout(wait) {
            Err(RecvTimeoutError::Timeout) => {}
            _ => return,
        }
    }
}

/// The registry key that the app reads. Deleted when the service stops.
struct Shared {
    root: HKEY,
    path: String,
    key: RegKey,
    count: Cell<u32>,
}

impl Shared {
    fn create(root: HKEY, path: &str) -> Result<Self> {
        let parent = RegKey::predef(root);
        let (key, _) =
            parent.create_subkey_with_options_flags(path, REG_OPTION_VOLATILE, KEY_ALL_ACCESS)?;
        Ok(Self { root, path: path.into(), key, count: Cell::new(0) })
    }

    fn temperature(&self, celsius: f32) {
        let _ = self.key.set_value(TENTHS, &((celsius * 10.0).round() as u32));
        self.count.set(self.count.get().wrapping_add(1));
        let _ = self.key.set_value(COUNT, &self.count.get());
        let _ = self.key.delete_value(PROBLEM);
    }

    fn problem(&self, why: &str) {
        let _ = self.key.delete_value(TENTHS);
        let _ = self.key.set_value(PROBLEM, &why);
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        let _ = RegKey::predef(self.root).delete_subkey(&self.path);
    }
}

// ---- Talking to PawnIO ----

/// Signed by PawnIO's author. The driver refuses anything that isn't.
const MODULE: &[u8] = include_bytes!("../assets/pawnio/AMDFamily17.bin");

const fn control(function: u32) -> u32 {
    (41394 << 16) | (function << 2)
}
const LOAD: u32 = control(0x821);
const EXECUTE: u32 = control(0x841);

/// Where Ryzen CPUs keep their temperature.
const TEMPERATURE: u64 = 0x0005_9800;

fn open_driver() -> Result<OwnedHandle> {
    // SAFETY: the name is a fixed string, and the handle becomes ours.
    unsafe {
        let handle = CreateFileW(
            w!(r"\\?\GLOBALROOT\Device\PawnIO"),
            0xC000_0000, // read and write
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        )
        .map_err(from_windows)?;
        Ok(OwnedHandle::from_raw_handle(handle.0))
    }
}

struct Reader {
    driver: OwnedHandle,
    /// Other monitoring programs use the same pathway into the CPU. This
    /// lock, which they share, makes everyone take turns.
    turn: OwnedHandle,
    offset: f32,
}

impl Reader {
    fn open() -> std::result::Result<Self, String> {
        let (_, name) = cpu().ok_or("This CPU isn't supported.")?;
        let driver = open_driver().map_err(|e| format!("PawnIO isn't running: {e}"))?;
        ask(&driver, LOAD, MODULE, &mut [])
            .map_err(|e| format!("PawnIO didn't accept the CPU module: {e}"))?;
        // SAFETY: the name is a fixed string, and the handle becomes ours.
        let turn = unsafe { CreateMutexW(None, false, w!(r"Global\Access_PCI")) }
            .map_err(|e| format!("Couldn't take turns with other programs: {}", from_windows(e)))?;
        // SAFETY: just made, and nobody else has it.
        let turn = unsafe { OwnedHandle::from_raw_handle(turn.0) };
        Ok(Self { driver, turn, offset: offset(&name) })
    }

    fn read(&self) -> std::result::Result<f32, String> {
        let mut question = [0u8; 40]; // the function's name, then the address
        question[..14].copy_from_slice(b"ioctl_read_smn");
        question[32..].copy_from_slice(&TEMPERATURE.to_le_bytes());
        let mut answer = [0u8; 8];
        let turn = HANDLE(self.turn.as_raw_handle());
        // SAFETY: the lock stays open as long as `self`.
        let waited = unsafe { WaitForSingleObject(turn, 1000) };
        // "Abandoned" means its last user quit without letting go. It's ours now.
        if waited != WAIT_OBJECT_0 && waited != WAIT_ABANDONED {
            return Err("Another program is keeping the sensor busy.".into());
        }
        let result = ask(&self.driver, EXECUTE, &question, &mut answer);
        // SAFETY: we hold it, since the wait worked.
        let _ = unsafe { ReleaseMutex(turn) };
        match result {
            Ok(8) => {}
            Ok(_) => return Err("PawnIO gave an empty answer.".into()),
            Err(e) => return Err(format!("PawnIO couldn't read the sensor: {e}")),
        }
        let celsius = celsius(u64::from_le_bytes(answer) as u32) - self.offset;
        if (1.0..130.0).contains(&celsius) {
            Ok(celsius)
        } else {
            Err("The sensor gave a temperature that can't be right.".into())
        }
    }
}

fn ask(driver: &OwnedHandle, code: u32, question: &[u8], answer: &mut [u8]) -> Result<u32> {
    let mut got = 0;
    let room = answer.len() as u32;
    // SAFETY: both buffers live through the call, with their real sizes.
    unsafe {
        DeviceIoControl(
            HANDLE(driver.as_raw_handle()),
            code,
            Some(question.as_ptr().cast()),
            question.len() as u32,
            (room > 0).then(|| answer.as_mut_ptr().cast()),
            room,
            Some(&mut got),
            None,
        )
    }
    .map_err(from_windows)?;
    Ok(got)
}

/// The top 11 bits count in steps of 0.125. In some modes they start at -49.
fn celsius(raw: u32) -> f32 {
    let lowered = raw & (1 << 19) != 0 || raw >> 16 & 3 == 3;
    (raw >> 21) as f32 * 0.125 - if lowered { 49.0 } else { 0.0 }
}

/// A few early Ryzens report more than the real temperature, by a fixed amount.
fn offset(cpu: &str) -> f32 {
    let has = |names: &[&str]| names.iter().any(|n| cpu.contains(n));
    if has(&["Ryzen 5 1600X", "Ryzen 7 1700X", "Ryzen 7 1800X"]) {
        20.0
    } else if has(&["Threadripper 19", "Threadripper 29"]) {
        27.0
    } else if has(&["Ryzen 7 2700X"]) {
        10.0
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use winreg::enums::HKEY_CURRENT_USER;

    #[test]
    fn turns_the_sensor_into_degrees() {
        assert_eq!(celsius(400 << 21), 50.0);
        assert_eq!(celsius(800 << 21 | 1 << 19), 51.0);
        assert_eq!(celsius(800 << 21 | 3 << 16), 51.0);
        assert_eq!(offset("AMD Ryzen 7 2700X Eight-Core Processor"), 10.0);
        assert_eq!(offset("AMD Ryzen 9 9950X 16-Core Processor"), 0.0);
    }

    #[test]
    fn speaks_pawnios_language() {
        // From pawnio_um.h: CTL_CODE(41394, n, METHOD_BUFFERED, FILE_ANY_ACCESS)
        assert_eq!((LOAD, EXECUTE), (0xA1B2_2084, 0xA1B2_2104));
        assert_eq!(MODULE.len(), 10652);
    }

    #[test]
    fn shares_a_number_and_takes_it_back() {
        let path = r"Software\DisplayPush-temperature-test";
        let age = Duration::from_secs(15);
        let read = |age| read_from(HKEY_CURRENT_USER, path, age);
        let shared = Shared::create(HKEY_CURRENT_USER, path).unwrap();
        assert_eq!(read(age), None);
        shared.temperature(47.125);
        assert_eq!(read(age), Some(47.1));
        std::thread::sleep(Duration::from_millis(1200));
        assert_eq!(read(Duration::from_secs(1)), None, "too old");
        shared.temperature(47.125); // the same number still counts as new
        assert_eq!(read(Duration::from_secs(1)), Some(47.1));
        shared.problem("broken");
        assert_eq!(read(age), None);
        drop(shared);
        assert!(RegKey::predef(HKEY_CURRENT_USER).open_subkey(path).is_err());
    }

    #[test]
    fn a_hiccup_reconnects_without_bothering_the_app() {
        let path = r"Software\DisplayPush-temperature-loop-test";
        let shared = Shared::create(HKEY_CURRENT_USER, path).unwrap();
        let (tx, stopped) = channel();
        let (opened, reads) = (Cell::new(0), Cell::new(0));
        keep_reading(
            &shared,
            &stopped,
            || {
                opened.set(opened.get() + 1);
                Ok(())
            },
            |_| {
                reads.set(reads.get() + 1);
                match reads.get() {
                    2 => Err("busy".into()),
                    3 => {
                        tx.send(()).unwrap();
                        Ok(61.0)
                    }
                    _ => Ok(60.0),
                }
            },
        );
        assert_eq!((opened.get(), reads.get()), (2, 3));
        let age = Duration::from_secs(15);
        assert_eq!(read_from(HKEY_CURRENT_USER, path, age), Some(61.0));
        assert!(shared.key.get_value::<String, _>(PROBLEM).is_err());
    }

    #[test]
    fn a_lasting_problem_is_told() {
        let path = r"Software\DisplayPush-temperature-problem-test";
        let shared = Shared::create(HKEY_CURRENT_USER, path).unwrap();
        let (tx, stopped) = channel();
        let tries = Cell::new(0);
        let open = || {
            tries.set(tries.get() + 1);
            if tries.get() == PATIENCE {
                tx.send(()).unwrap();
            }
            Err::<(), _>(String::from("no driver"))
        };
        keep_reading(&shared, &stopped, open, |_| Ok(1.0));
        assert_eq!(shared.key.get_value::<String, _>(PROBLEM).unwrap(), "no driver");
    }

    #[test]
    fn normal_starts_are_left_alone() {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(handle_command(&args(&["app"])), None);
        assert_eq!(handle_command(&args(&["app", "--in-tray"])), None);
        // Only the first one counts, so a theme file's name can't trigger it.
        assert_eq!(handle_command(&args(&["app", "x", REMOVE])), None);
    }

    /// `cargo test --release this_pcs_cpu -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn describes_this_pcs_cpu() {
        println!("{:x?}, supported: {}", cpu(), cpu_is_supported());
        println!("{:?}, folder {:?}", Setup::check(), folder());
        println!("{:?}", Reader::open().and_then(|r| r.read()));
    }
}
