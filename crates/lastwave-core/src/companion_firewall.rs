//! Windows Firewall blocks phones unless a rule lets LastWave in. The installer
//! is per-user and cannot add one, so the settings page asks for permission here.

use base64::{engine::general_purpose::STANDARD, Engine};
use windows::{
    core::{w, HSTRING, PCWSTR},
    Win32::{
        Foundation::{CloseHandle, ERROR_CANCELLED, WAIT_OBJECT_0},
        System::Threading::{GetExitCodeProcess, WaitForSingleObject},
        UI::{
            Shell::{ShellExecuteExW, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW},
            WindowsAndMessaging::SW_HIDE,
        },
    },
};

use crate::companion::PORT;

const TIMEOUT_MS: u32 = 60_000;
const CUSTOM_BLOCK: u32 = 2;

/// Dismissing Windows' own firewall prompt leaves "... Query User{...}" block
/// rules, and block rules win over allow rules, so those are removed. A block rule
/// someone made on purpose is kept, and nothing is changed.
fn script(exe: &str) -> String {
    // PowerShell accepts curly quotes as string delimiters too.
    let exe: String = exe
        .chars()
        .flat_map(|c| {
            let quote = matches!(c, '\'' | '\u{2018}'..='\u{201B}');
            std::iter::repeat(c).take(if quote { 2 } else { 1 })
        })
        .collect();
    format!(
        "$ErrorActionPreference = 'Stop'\n\
         $exe = '{exe}'\n\
         try {{\n\
         $blocks = @(Get-NetFirewallApplicationFilter -Program $exe -ErrorAction SilentlyContinue | \
         Get-NetFirewallRule | Where-Object {{ $_.Direction -eq 'Inbound' -and $_.Action -eq 'Block' }})\n\
         if ($blocks | Where-Object {{ $_.Enabled -eq 'True' -and $_.Name -notlike '*Query User{{*' }}) \
         {{ exit {CUSTOM_BLOCK} }}\n\
         $blocks | Where-Object {{ $_.Name -like '*Query User{{*' }} | Remove-NetFirewallRule\n\
         Remove-NetFirewallRule -Name 'LastWave-Desktop-Remote' -ErrorAction SilentlyContinue\n\
         New-NetFirewallRule -Name 'LastWave-Desktop-Remote' -DisplayName 'LastWave Desktop remote' \
         -Direction Inbound -Action Allow -Protocol TCP -LocalPort {PORT} -RemoteAddress LocalSubnet \
         -Program $exe | Out-Null\n\
         }} catch {{ exit 1 }}\n"
    )
}

/// Shows the Windows permission prompt and waits for the rule to be added.
pub fn allow() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let utf16: Vec<u8> = script(&exe.to_string_lossy())
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let program = HSTRING::from(format!(r"{root}\System32\WindowsPowerShell\v1.0\powershell.exe"));
    let arguments = HSTRING::from(format!(
        "-NoProfile -NonInteractive -EncodedCommand {}",
        STANDARD.encode(utf16)
    ));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(program.as_ptr()),
        lpParameters: PCWSTR(arguments.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    // SAFETY: both strings outlive the call, and the process handle is closed once.
    unsafe {
        ShellExecuteExW(&mut info).map_err(|error| {
            if error.code() == ERROR_CANCELLED.to_hresult() {
                "Windows needs your permission to let your phone in.".to_string()
            } else {
                format!("Could not change Windows Firewall: {error}")
            }
        })?;
        let mut exit_code = 1;
        let finished = WaitForSingleObject(info.hProcess, TIMEOUT_MS) == WAIT_OBJECT_0
            && GetExitCodeProcess(info.hProcess, &mut exit_code).is_ok();
        let _ = CloseHandle(info.hProcess);
        match exit_code {
            0 if finished => Ok(()),
            CUSTOM_BLOCK if finished => Err(
                "A custom Windows Firewall rule blocks LastWave. Change that rule first.".into(),
            ),
            _ => Err("Windows did not add the firewall rule.".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::script;

    #[test]
    fn a_quote_in_the_install_path_cannot_end_the_string() {
        let script = script("C:\\Users\\O'Neil\\a\u{2019}b\\lastwave.exe");
        assert!(script.contains("$exe = 'C:\\Users\\O''Neil\\a\u{2019}\u{2019}b\\lastwave.exe'\n"));
    }
}
