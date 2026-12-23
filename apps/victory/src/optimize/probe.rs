//! What Windows says about this PC. Each question stands alone: one that fails leaves its fact unknown.

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt as _;
use std::path::PathBuf;

use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::{DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW};
use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
use windows::Win32::System::SystemInformation::{GetSystemDirectoryW, GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::core::{Interface, PCWSTR, w};

use super::rules::{Card, Facts};

/// The card the layer takes (`victory_shader::emit::host::hardware_adapter`): the first whose name holds
/// `VICTORY_ADAPTER`, else the one with the most memory of its own. The start paths clear that switch from their
/// surroundings and take it from the settings file, so `asked_for` is the file's.
fn card(asked_for: Option<&str>, running: bool) -> Option<Card> {
    let named = asked_for.map(|n| n.trim().to_lowercase()).filter(|n| !n.is_empty());
    // SAFETY: plain DXGI and Direct3D queries with valid out pointers.
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        let mut best: Option<(IDXGIAdapter1, DXGI_ADAPTER_DESC1, String)> = None;
        for i in 0.. {
            let Ok(adapter) = factory.EnumAdapters1(i) else { break };
            let Ok(desc) = adapter.GetDesc1() else { continue };
            if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
                continue;
            }
            let end = desc.Description.iter().position(|&c| c == 0).unwrap_or(desc.Description.len());
            let name = String::from_utf16_lossy(&desc.Description[..end]);
            let asked = named.as_ref().is_some_and(|n| name.to_lowercase().contains(n.as_str()));
            if asked || best.as_ref().is_none_or(|b| desc.DedicatedVideoMemory > b.1.DedicatedVideoMemory) {
                best = Some((adapter, desc, name));
            }
            if asked {
                break;
            }
        }
        let (adapter, desc, name) = best?;
        let driver = adapter.CheckInterfaceSupport(&IDXGIDevice::IID).ok().map(|v| {
            let part = |shift: u32| (v >> shift) & 0xffff;
            format!("{}.{}.{}.{}", part(48), part(32), part(16), part(0))
        });
        let budget_mib = adapter.cast::<IDXGIAdapter3>().ok().and_then(|a| {
            let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
            a.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut info).ok()?;
            Some(info.Budget >> 20)
        });
        // Not while the game runs: that makes a second device on a card near its budget.
        let mut device: Option<ID3D12Device> = None;
        if !running {
            let _ = D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device);
        }
        let rt_tier = device.and_then(|d| {
            let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS5::default();
            d.CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS5, (&raw mut options).cast(), size_of_val(&options) as u32).ok()?;
            Some(options.RaytracingTier.0)
        });
        Some(Card { name, vendor: desc.VendorId, own_mib: desc.DedicatedVideoMemory as u64 >> 20, budget_mib, driver, rt_tier })
    }
}

fn ram_mib() -> Option<u64> {
    let mut status = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    // SAFETY: room for the answer, its size set.
    unsafe { GlobalMemoryStatusEx(&mut status) }.ok()?;
    Some(status.ullTotalPhys >> 20)
}

fn windows_build() -> Option<u32> {
    let mut text = [0u16; 32];
    let mut bytes = size_of_val(&text) as u32;
    // SAFETY: a string value read into a buffer of the size given.
    unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion"),
            w!("CurrentBuildNumber"),
            RRF_RT_REG_SZ,
            None,
            Some(text.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    }
    .ok()
    .ok()?;
    String::from_utf16_lossy(&text).trim_end_matches('\0').parse().ok()
}

fn monitor() -> Option<(u32, u32, u32)> {
    let mut mode = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
    // SAFETY: the primary screen's current mode into a structure of the size given.
    unsafe { EnumDisplaySettingsW(PCWSTR::null(), ENUM_CURRENT_SETTINGS, &mut mode) }
        .as_bool()
        .then_some((mode.dmPelsWidth, mode.dmPelsHeight, mode.dmDisplayFrequency))
}

/// Windows' own `tasklist`, in the folder Windows itself names: a bare name is also looked for beside this program,
/// and `SystemRoot` is only what the surroundings say.
fn tasklist() -> Option<PathBuf> {
    let mut folder = [0u16; 260];
    // SAFETY: a buffer, its length given with it.
    let n = unsafe { GetSystemDirectoryW(Some(&mut folder)) } as usize;
    // (0: failed; the buffer's length or more: it did not fit.)
    (n > 0 && n < folder.len()).then(|| PathBuf::from(OsString::from_wide(&folder[..n])).join("tasklist.exe"))
}

/// Another `victory.exe` than this one. Windows not saying counts as one: nothing is written then.
pub fn game_running() -> bool {
    let Some(tasklist) = tasklist() else { return true };
    let asked = std::process::Command::new(tasklist)
        .args(["/FI", "IMAGENAME eq victory.exe", "/NH", "/FI", &format!("PID ne {}", std::process::id())])
        .output();
    !asked.is_ok_and(|o| o.status.success() && !String::from_utf8_lossy(&o.stdout).to_lowercase().contains("victory.exe"))
}

pub fn facts(adapter: Option<&str>, running: bool) -> Facts {
    Facts {
        card: card(adapter, running),
        ram_mib: ram_mib(),
        processors: std::thread::available_parallelism().ok().map(|n| n.get()),
        windows_build: windows_build(),
        monitor: monitor(),
        agility: std::env::current_exe().ok().map(|exe| exe.with_file_name("D3D12").join("D3D12Core.dll").is_file()),
        game_running: running,
        ..Facts::default()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_process_list_can_be_asked_for() {
        assert!(super::tasklist().is_some_and(|t| t.is_file() && t.ends_with("tasklist.exe")));
    }
}
