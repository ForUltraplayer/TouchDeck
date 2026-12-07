// @file win_firewall.rs
// @brief Windows Firewall inbound block rule for a data source's web server port. The status is
//        read through INetFwPolicy2 (no admin needed); adding or deleting the rule runs
//        System32\netsh.exe elevated through the UAC prompt. The netsh parameters come from a
//        fixed template and a port number only: no shell, no text from the address.

use crate::win_com::ComGuard;
use serde::Serialize;
use windows::core::{w, BSTR, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND, WAIT_OBJECT_0};
use windows::Win32::NetworkManagement::WindowsFirewall::{
    INetFwPolicy2, NetFwPolicy2, NET_FW_ACTION_BLOCK, NET_FW_PROFILE2_DOMAIN,
    NET_FW_PROFILE2_PRIVATE, NET_FW_PROFILE2_PUBLIC, NET_FW_RULE_DIR_IN,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
use windows::Win32::UI::Shell::{
    ShellExecuteExW, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;

const TCP: i32 = 6;
// HRESULT_FROM_WIN32(ERROR_FILE_NOT_FOUND): what Rules.Item answers for a name it does not have
const NOT_FOUND: i32 = 0x8007_0002_u32 as i32;
const NETSH_WAIT_MS: u32 = 60_000;

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct FirewallStatus {
    pub port: u16,
    pub rule_name: String,
    /// A rule with this name exists, in whatever state.
    pub rule_exists: bool,
    /// That rule is on and blocks inbound TCP to exactly this port.
    pub blocked: bool,
    /// The firewall is on in every profile in use now; off, no rule does anything.
    pub firewall_on: bool,
}

/// Port 0 cannot be listened on; the type already rules out the rest.
pub fn valid_port(port: u16) -> Result<u16, String> {
    if port == 0 {
        Err("port must be 1-65535".into())
    } else {
        Ok(port)
    }
}

pub fn rule_name(port: u16) -> String {
    format!("TouchDeck - Block LHM web server (TCP {port})")
}

fn add_params(port: u16) -> String {
    format!(
        "advfirewall firewall add rule name=\"{}\" dir=in action=block protocol=TCP localport={port} profile=any",
        rule_name(port)
    )
}

fn delete_params(port: u16) -> String {
    format!("advfirewall firewall delete rule name=\"{}\"", rule_name(port))
}

pub fn status(port: u16) -> Result<FirewallStatus, String> {
    let port = valid_port(port)?;
    let _com = ComGuard::sta();
    let name = rule_name(port);
    unsafe {
        let policy: INetFwPolicy2 =
            CoCreateInstance(&NetFwPolicy2, None, CLSCTX_INPROC_SERVER).map_err(|e| e.to_string())?;
        let rule = match policy.Rules().and_then(|rules| rules.Item(&BSTR::from(name.as_str()))) {
            Ok(rule) => Some(rule),
            Err(e) if e.code().0 == NOT_FOUND => None,
            Err(e) => return Err(e.to_string()),
        };
        let blocked = match &rule {
            Some(rule) => {
                rule.Enabled().map_err(|e| e.to_string())?.as_bool()
                    && rule.Direction().map_err(|e| e.to_string())? == NET_FW_RULE_DIR_IN
                    && rule.Action().map_err(|e| e.to_string())? == NET_FW_ACTION_BLOCK
                    && rule.Protocol().map_err(|e| e.to_string())? == TCP
                    && rule.LocalPorts().map_err(|e| e.to_string())?.to_string() == port.to_string()
            }
            None => false,
        };
        let current = policy.CurrentProfileTypes().map_err(|e| e.to_string())?;
        let in_use: Vec<_> = [NET_FW_PROFILE2_DOMAIN, NET_FW_PROFILE2_PRIVATE, NET_FW_PROFILE2_PUBLIC]
            .into_iter()
            .filter(|p| current & p.0 != 0)
            .collect();
        let mut firewall_on = !in_use.is_empty();
        for profile in in_use {
            firewall_on &= policy.get_FirewallEnabled(profile).map_err(|e| e.to_string())?.as_bool();
        }
        Ok(FirewallStatus { port, rule_name: name, rule_exists: rule.is_some(), blocked, firewall_on })
    }
}

/// Adds the rule unless one with the same name is already there.
pub fn block(port: u16, owner: isize) -> Result<(), String> {
    if status(port)?.rule_exists {
        return Ok(());
    }
    run_elevated_netsh(&add_params(port), owner)
}

/// Deletes only the rules with this name.
pub fn unblock(port: u16, owner: isize) -> Result<(), String> {
    if !status(port)?.rule_exists {
        return Ok(());
    }
    run_elevated_netsh(&delete_params(port), owner)
}

// The output of an elevated, hidden netsh cannot be read here: success is its exit code, and
// the caller reads the status again for the truth. Refusing the UAC prompt fails ShellExecuteEx
// with ERROR_CANCELLED.
fn run_elevated_netsh(params: &str, owner: isize) -> Result<(), String> {
    let _com = ComGuard::sta();
    let mut dir = [0u16; 260];
    let len = unsafe { GetSystemDirectoryW(Some(&mut dir)) } as usize;
    if len == 0 || len >= dir.len() {
        return Err(windows::core::Error::from_win32().to_string());
    }
    let file: Vec<u16> = dir[..len].iter().copied().chain("\\netsh.exe\0".encode_utf16()).collect();
    let params: Vec<u16> = params.encode_utf16().chain([0]).collect();
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        hwnd: HWND(owner as _),
        lpVerb: w!("runas"),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(params.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    unsafe {
        ShellExecuteExW(&mut info).map_err(|e| e.to_string())?;
        if info.hProcess.is_invalid() {
            return Err("netsh did not start".into());
        }
        let waited = WaitForSingleObject(info.hProcess, NETSH_WAIT_MS);
        let mut code = 0u32;
        let read = GetExitCodeProcess(info.hProcess, &mut code);
        let _ = CloseHandle(info.hProcess);
        if waited != WAIT_OBJECT_0 {
            return Err("netsh did not finish".into());
        }
        read.map_err(|e| e.to_string())?;
        if code != 0 {
            return Err(format!("netsh exit code {code}"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn port_zero_is_refused_and_the_range_ends_are_kept() {
        assert!(valid_port(0).is_err());
        assert_eq!(valid_port(1), Ok(1));
        assert_eq!(valid_port(8085), Ok(8085));
        assert_eq!(valid_port(65535), Ok(65535));
        assert!(status(0).is_err());
        assert!(block(0, 0).is_err());
        assert!(unblock(0, 0).is_err());
    }

    #[test]
    fn rule_name_carries_the_port() {
        assert_eq!(rule_name(8085), "TouchDeck - Block LHM web server (TCP 8085)");
        assert_eq!(rule_name(1), "TouchDeck - Block LHM web server (TCP 1)");
        assert_eq!(rule_name(65535), "TouchDeck - Block LHM web server (TCP 65535)");
    }

    #[test]
    fn netsh_parameters_are_the_fixed_template() {
        assert_eq!(
            add_params(8085),
            "advfirewall firewall add rule name=\"TouchDeck - Block LHM web server (TCP 8085)\" \
             dir=in action=block protocol=TCP localport=8085 profile=any"
        );
        assert_eq!(
            delete_params(8085),
            "advfirewall firewall delete rule name=\"TouchDeck - Block LHM web server (TCP 8085)\""
        );
    }

    // Read-only against this PC's firewall: needs no admin and changes nothing.
    #[test]
    fn status_reads_without_admin() {
        let s = status(65531).expect("read the firewall policy");
        assert_eq!(s.port, 65531);
        assert!(!s.rule_exists && !s.blocked);
    }
}
